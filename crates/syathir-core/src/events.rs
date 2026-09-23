//! Process-local event / listener bus.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::Arc;

use tokio::sync::RwLock;

use crate::error::{Result, SyathirError};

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
#[deprecated(since = "0.2.0", note = "Use syathir_event::EventBus instead")]
#[derive(Clone, Default)]
pub struct EventBus {
    handlers: Arc<RwLock<HashMap<TypeId, Vec<Handler>>>>,
}

#[allow(deprecated)]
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
                let event = any.downcast::<E>().map_err(|_| {
                    SyathirError::Internal("event type mismatch in EventBus".into())
                })?;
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

    /// Dispatch `event` to all listeners, running all even if some return errors.
    /// Logs errors and returns the first error encountered, if any.
    pub async fn dispatch_all<E>(&self, event: E) -> Result<()>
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

        let mut first_err = None;
        for h in handlers {
            if let Err(err) = h(Arc::clone(&event)).await {
                tracing::error!(error = %err, "Event listener failed during dispatch_all");
                if first_err.is_none() {
                    first_err = Some(err);
                }
            }
        }

        if let Some(err) = first_err {
            Err(err)
        } else {
            Ok(())
        }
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
#[allow(deprecated)]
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

    #[tokio::test]
    async fn test_dispatch_all_runs_subsequent_listeners_on_error() {
        use crate::error::SyathirError;
        let bus = EventBus::new();
        let tracker = Arc::new(AtomicUsize::new(0));

        let t1 = tracker.clone();
        bus.listen(move |_e: Arc<Ping>| {
            let _ = t1.fetch_add(1, Ordering::SeqCst);
            async move { Err(SyathirError::Config("Listener 1 failed".into())) }
        })
        .await;

        let t2 = tracker.clone();
        bus.listen(move |_e: Arc<Ping>| {
            let t = t2.clone();
            async move {
                t.fetch_add(10, Ordering::SeqCst);
                Ok(())
            }
        })
        .await;

        let res = bus.dispatch_all(Ping(1)).await;
        // Returns the error from listener 1
        assert!(res.is_err());
        // Both listener 1 (1) and listener 2 (10) executed! Total = 11
        assert_eq!(tracker.load(Ordering::SeqCst), 11);
    }
}
