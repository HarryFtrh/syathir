//! Process-local event / listener bus.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tokio::sync::RwLock;

use crate::error::Result;

type BoxFuture = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
type Handler = Arc<dyn Fn(Arc<dyn Any + Send + Sync>) -> BoxFuture + Send + Sync>;

/// Typed pub/sub inside one process.
///
/// ```ignore
/// bus.listen(|e: Arc<OrderPaid>| async move { /* … */ Ok(()) }).await;
/// bus.dispatch(OrderPaid { id: 1 }).await?;
/// ```
///
/// Not distributed — use a queue/outbox for cross-instance events.
#[derive(Clone, Default)]
pub struct EventBus {
    handlers: Arc<RwLock<HashMap<TypeId, Vec<Handler>>>>,
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register an async listener for event type `E`.
    pub async fn listen<E, F, Fut>(&self, f: F)
    where
        E: Send + Sync + 'static,
        F: Fn(Arc<E>) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let f = Arc::new(f);
        let handler: Handler = Arc::new(move |any| {
            let f = f.clone();
            Box::pin(async move {
                let event = any
                    .downcast::<E>()
                    .expect("event type mismatch in EventBus");
                f(event).await
            })
        });
        self.handlers
            .write()
            .await
            .entry(TypeId::of::<E>())
            .or_default()
            .push(handler);
    }

    /// Dispatch `event` to all listeners of its type (registration order).
    pub async fn dispatch<E>(&self, event: E) -> Result<()>
    where
        E: Send + Sync + 'static,
    {
        let event: Arc<dyn Any + Send + Sync> = Arc::new(event);
        let handlers = self
            .handlers
            .read()
            .await
            .get(&TypeId::of::<E>())
            .cloned()
            .unwrap_or_default();
        for h in handlers {
            h(Arc::clone(&event)).await?;
        }
        Ok(())
    }

    pub async fn listener_count<E: 'static>(&self) -> usize {
        self.handlers
            .read()
            .await
            .get(&TypeId::of::<E>())
            .map(|v| v.len())
            .unwrap_or(0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    struct Ping(u32);

    #[tokio::test]
    async fn dispatches_to_listeners() {
        let bus = EventBus::new();
        static N: AtomicUsize = AtomicUsize::new(0);
        bus.listen(|e: Arc<Ping>| async move {
            N.fetch_add(e.0 as usize, Ordering::SeqCst);
            Ok(())
        })
        .await;
        bus.dispatch(Ping(3)).await.unwrap();
        bus.dispatch(Ping(2)).await.unwrap();
        assert_eq!(N.load(Ordering::SeqCst), 5);
        assert_eq!(bus.listener_count::<Ping>().await, 1);
    }
}
