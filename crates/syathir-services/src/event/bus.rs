use crate::event::Event;
use crate::event::listener::{AnyListener, Listener, TypedListenerWrapper};
use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::{Arc, RwLock};
use syathir_core::Result;

type ListenerList = Vec<Arc<dyn AnyListener>>;
type ListenerMap = HashMap<TypeId, ListenerList>;
type DispatchedRecord = (TypeId, &'static str, Arc<dyn Any + Send + Sync>);

#[derive(Clone, Default)]
pub struct EventBus {
    listeners: Arc<RwLock<ListenerMap>>,
    queue: Option<Arc<dyn crate::queue::Queue>>,
    recorded: Arc<RwLock<Vec<DispatchedRecord>>>,
    fake_enabled: Arc<RwLock<bool>>,
}

impl EventBus {

    pub fn new() -> Self {
        Self::default()
    }

    pub fn fake(&self) {
        *self.fake_enabled.write().unwrap_or_else(|e| e.into_inner()) = true;
    }

    pub fn is_fake(&self) -> bool {
        *self.fake_enabled.read().unwrap_or_else(|e| e.into_inner())
    }

    pub fn assert_dispatched<E: Event>(&self) {
        let type_id = TypeId::of::<E>();
        let recorded = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        let count = recorded.iter().filter(|(t, _, _)| *t == type_id).count();
        assert!(
            count > 0,
            "Expected event '{}' to be dispatched, but it was not.",
            E::event_name()
        );
    }

    pub fn assert_not_dispatched<E: Event>(&self) {
        let type_id = TypeId::of::<E>();
        let recorded = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        let count = recorded.iter().filter(|(t, _, _)| *t == type_id).count();
        assert_eq!(
            count,
            0,
            "Expected event '{}' NOT to be dispatched, but it was dispatched {} time(s).",
            E::event_name(),
            count
        );
    }

    pub fn assert_dispatched_times<E: Event>(&self, expected_times: usize) {
        let type_id = TypeId::of::<E>();
        let recorded = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        let count = recorded.iter().filter(|(t, _, _)| *t == type_id).count();
        assert_eq!(
            count,
            expected_times,
            "Expected event '{}' to be dispatched {} time(s), but was dispatched {} time(s).",
            E::event_name(),
            expected_times,
            count
        );
    }

    pub fn assert_nothing_dispatched(&self) {
        let recorded = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        let count = recorded.len();
        assert_eq!(
            count,
            0,
            "Expected no events to have been dispatched, but found {} dispatched event(s).",
            count
        );
    }

    pub fn dispatched_events<E: Event>(&self) -> Vec<Arc<E>> {
        let type_id = TypeId::of::<E>();
        let recorded = self.recorded.read().unwrap_or_else(|e| e.into_inner());
        recorded
            .iter()
            .filter(|(t, _, _)| *t == type_id)
            .filter_map(|(_, _, any)| any.clone().downcast::<E>().ok())
            .collect()
    }

    pub fn with_queue(mut self, queue: Arc<dyn crate::queue::Queue>) -> Self {
        self.queue = Some(queue);
        self
    }

    pub async fn dispatch_queued<E: Event + crate::event::ShouldQueue>(&self, event: E) -> Result<()> {
        if self.is_fake() {
            return self.dispatch(event).await;
        }
        if let Some(ref queue) = self.queue {
            let payload = serde_json::to_string(&event).map_err(|e| {
                syathir_core::SyathirError::Internal(format!("Event serialization failed: {e}"))
            })?;
            let job = crate::event::QueuedEventJob::new(E::event_name(), payload);
            queue.push(Box::new(job)).await
        } else {
            self.dispatch(event).await
        }
    }

    pub fn listen<E: Event, L: Listener<E>>(&self, listener: L) {
        let type_id = TypeId::of::<E>();
        let wrapper = Arc::new(TypedListenerWrapper::new(listener));
        let mut map = self.listeners.write().unwrap_or_else(|e| e.into_inner());
        map.entry(type_id).or_default().push(wrapper);
    }

    pub fn listen_fn<E, F, Fut>(&self, handler: F)
    where
        E: Event,
        F: Fn(&E) -> Fut + Send + Sync + 'static,
        Fut: std::future::Future<Output = Result<()>> + Send + 'static,
    {
        struct FnListener<F>(F);
        #[async_trait::async_trait]
        impl<E: Event, F, Fut> Listener<E> for FnListener<F>
        where
            F: Fn(&E) -> Fut + Send + Sync + 'static,
            Fut: std::future::Future<Output = Result<()>> + Send + 'static,
        {
            async fn handle(&self, event: &E) -> Result<()> {
                (self.0)(event).await
            }
        }

        self.listen(FnListener(handler));
    }

    pub fn has_listeners<E: Event>(&self) -> bool {
        self.listener_count::<E>() > 0
    }

    pub fn listener_count<E: Event>(&self) -> usize {
        let type_id = TypeId::of::<E>();
        let map = self.listeners.read().unwrap_or_else(|e| e.into_inner());
        map.get(&type_id).map(|l| l.len()).unwrap_or(0)
    }

    pub fn clear_listeners<E: Event>(&self) {
        let type_id = TypeId::of::<E>();
        let mut map = self.listeners.write().unwrap_or_else(|e| e.into_inner());
        map.remove(&type_id);
    }

    pub fn clear_all_listeners(&self) {
        let mut map = self.listeners.write().unwrap_or_else(|e| e.into_inner());
        map.clear();
    }

    pub async fn dispatch<E: Event>(&self, event: E) -> Result<()> {
        let type_id = TypeId::of::<E>();
        let arc_event: Arc<dyn Any + Send + Sync> = Arc::new(event);

        if self.is_fake() {
            self.recorded
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .push((type_id, E::event_name(), arc_event));
            return Ok(());
        }

        let listeners = {
            let map = self.listeners.read().unwrap_or_else(|e| e.into_inner());
            map.get(&type_id).cloned().unwrap_or_default()
        };

        if listeners.is_empty() {
            tracing::debug!(
                event = E::event_name(),
                "Dispatched event with no listeners"
            );
            return Ok(());
        }

        let mut join_set = tokio::task::JoinSet::new();
        for listener in listeners {
            let ev = arc_event.clone();
            join_set.spawn(async move { listener.handle_any(ev).await });
        }

        let mut first_error = None;
        while let Some(res) = join_set.join_next().await {
            match res {
                Ok(Ok(())) => {}
                Ok(Err(err)) => {
                    tracing::error!(
                        event = E::event_name(),
                        error = %err,
                        "Event listener execution failed"
                    );
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
                Err(join_err) => {
                    let err = syathir_core::SyathirError::Internal(format!(
                        "Event listener task panicked or cancelled: {join_err}"
                    ));
                    tracing::error!(
                        event = E::event_name(),
                        error = %err,
                        "Event listener task failed"
                    );
                    if first_error.is_none() {
                        first_error = Some(err);
                    }
                }
            }
        }

        if let Some(err) = first_error {
            Err(err)
        } else {
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    struct OrderPlaced {
        order_id: String,
        amount: f64,
    }

    impl Event for OrderPlaced {
        fn event_name() -> &'static str {
            "order.placed"
        }
    }

    #[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
    struct OrderCancelled {
        order_id: String,
    }

    impl Event for OrderCancelled {
        fn event_name() -> &'static str {
            "order.cancelled"
        }
    }

    #[tokio::test]
    async fn test_event_bus_fake_assertions() {
        let bus = EventBus::new();
        bus.fake();
        assert!(bus.is_fake());

        bus.assert_not_dispatched::<OrderPlaced>();
        bus.assert_not_dispatched::<OrderCancelled>();

        bus.dispatch(OrderPlaced {
            order_id: "ORD-1".into(),
            amount: 99.5,
        })
        .await
        .unwrap();

        bus.dispatch(OrderPlaced {
            order_id: "ORD-2".into(),
            amount: 149.0,
        })
        .await
        .unwrap();

        bus.assert_dispatched::<OrderPlaced>();
        bus.assert_dispatched_times::<OrderPlaced>(2);
        bus.assert_not_dispatched::<OrderCancelled>();

        let dispatched = bus.dispatched_events::<OrderPlaced>();
        assert_eq!(dispatched.len(), 2);
        assert_eq!(dispatched[0].order_id, "ORD-1");
        assert_eq!(dispatched[1].order_id, "ORD-2");
    }
}
