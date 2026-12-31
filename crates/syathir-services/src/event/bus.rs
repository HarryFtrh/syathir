use crate::event::listener::{AnyListener, Listener, TypedListenerWrapper};
use crate::event::Event;
use std::any::{Any, TypeId};
use std::cell::Cell;
use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, RwLock, Weak};
use syathir_core::Result;

const MAX_EVENT_DISPATCH_DEPTH: usize = 16;

tokio::task_local! {
    static EVENT_DISPATCH_DEPTH: Cell<usize>;
}

type ListenerList = Vec<Arc<dyn AnyListener>>;
type ListenerMap = HashMap<TypeId, ListenerList>;
type DispatchedRecord = (TypeId, &'static str, Arc<dyn Any + Send + Sync>);
type NamedEventDispatcher =
    Arc<dyn Fn(EventBus, String) -> Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

#[derive(Clone, Default)]
struct EventBusInner {
    listeners: Arc<RwLock<ListenerMap>>,
    named_dispatchers: Arc<RwLock<HashMap<String, NamedEventDispatcher>>>,
    queue: Option<Arc<dyn crate::queue::Queue>>,
    recorded: Arc<RwLock<Vec<DispatchedRecord>>>,
    fake_enabled: Arc<AtomicBool>,
}

/// `EventBus` type for bus.
#[derive(Clone, Default)]
pub struct EventBus {
    inner: Arc<EventBusInner>,
}

/// Non-owning weak handle to an [`EventBus`].
///
/// Listeners that need to emit downstream events should capture a `WeakEventBus`
/// (obtained via [`EventBus::downgrade`]) and call [`Self::upgrade`] when handling
/// an event, avoiding strong `Arc` reference cycles between the bus and its listeners.
#[derive(Clone, Default)]
pub struct WeakEventBus {
    inner: Weak<EventBusInner>,
}

impl WeakEventBus {
    /// Attempt to upgrade this weak handle to a strong [`EventBus`].
    /// Returns `None` if all strong [`EventBus`] instances have been dropped.
    pub fn upgrade(&self) -> Option<EventBus> {
        self.inner.upgrade().map(|inner| EventBus { inner })
    }
}

impl EventBus {
    pub fn new() -> Self {
        Self::default()
    }

    /// Create a non-owning [`WeakEventBus`] handle for use inside event listeners
    /// without forming a strong `Arc` reference cycle.
    pub fn downgrade(&self) -> WeakEventBus {
        WeakEventBus {
            inner: Arc::downgrade(&self.inner),
        }
    }

    pub fn fake(&self) {
        self.inner.fake_enabled.store(true, Ordering::Relaxed);
    }

    pub fn is_fake(&self) -> bool {
        self.inner.fake_enabled.load(Ordering::Relaxed)
    }

    pub fn assert_dispatched<E: Event>(&self) {
        let type_id = TypeId::of::<E>();
        let recorded = self
            .inner
            .recorded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = recorded.iter().filter(|(t, _, _)| *t == type_id).count();
        assert!(
            count > 0,
            "Expected event '{}' to be dispatched, but it was not.",
            E::event_name()
        );
    }

    pub fn assert_not_dispatched<E: Event>(&self) {
        let type_id = TypeId::of::<E>();
        let recorded = self
            .inner
            .recorded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let recorded = self
            .inner
            .recorded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let recorded = self
            .inner
            .recorded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let count = recorded.len();
        assert_eq!(
            count, 0,
            "Expected no events to have been dispatched, but found {count} dispatched event(s)."
        );
    }

    pub fn dispatched_events<E: Event>(&self) -> Vec<Arc<E>> {
        let type_id = TypeId::of::<E>();
        let recorded = self
            .inner
            .recorded
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        recorded
            .iter()
            .filter(|(t, _, _)| *t == type_id)
            .filter_map(|(_, _, any)| any.clone().downcast::<E>().ok())
            .collect()
    }

    pub fn with_queue(mut self, queue: Arc<dyn crate::queue::Queue>) -> Self {
        Arc::make_mut(&mut self.inner).queue = Some(queue);
        self
    }

    /// Register a `ShouldQueue` event type so `dispatch_by_name` and `QueuedEventJob`
    /// can deserialize and dispatch it when popped from the queue.
    pub fn register_queued_event<E: crate::event::ShouldQueue>(&self) {
        let name = E::event_name();
        {
            let map = self
                .inner
                .named_dispatchers
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if map.contains_key(name) {
                return;
            }
        }
        let dispatcher: NamedEventDispatcher = Arc::new(|bus: Self, payload: String| {
            Box::pin(async move {
                let event: E = serde_json::from_str(&payload).map_err(|e| {
                    syathir_core::SyathirError::Internal(format!(
                        "Failed to deserialize queued event '{}': {e}",
                        E::event_name()
                    ))
                })?;
                bus.dispatch(event).await
            })
        });
        let mut map = self
            .inner
            .named_dispatchers
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.entry(name.to_string()).or_insert(dispatcher);
    }

    /// Dispatch a previously registered `ShouldQueue` event by its event name and JSON payload.
    pub async fn dispatch_by_name(&self, event_name: &str, payload: &str) -> Result<()> {
        let dispatcher = {
            let map = self
                .inner
                .named_dispatchers
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.get(event_name).cloned()
        };
        match dispatcher {
            Some(d) => d(self.clone(), payload.to_string()).await,
            None => Err(syathir_core::SyathirError::Config(format!(
                "No queued event type registered on EventBus for '{event_name}'. Call bus.register_queued_event::<YourEvent>() during setup."
            ))),
        }
    }

    pub async fn dispatch_queued<E: Event + crate::event::ShouldQueue>(
        &self,
        event: E,
    ) -> Result<()> {
        self.register_queued_event::<E>();
        if self.is_fake() {
            return self.dispatch(event).await;
        }
        if let Some(ref queue) = self.inner.queue {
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
        let mut map = self
            .inner
            .listeners
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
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
        let map = self
            .inner
            .listeners
            .read()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.get(&type_id).map_or(0, std::vec::Vec::len)
    }

    pub fn clear_listeners<E: Event>(&self) {
        let type_id = TypeId::of::<E>();
        let mut map = self
            .inner
            .listeners
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.remove(&type_id);
    }

    pub fn clear_all_listeners(&self) {
        let mut map = self
            .inner
            .listeners
            .write()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        map.clear();
    }

    pub async fn dispatch<E: Event>(&self, event: E) -> Result<()> {
        let depth = EVENT_DISPATCH_DEPTH
            .try_with(std::cell::Cell::get)
            .unwrap_or(0);
        if depth >= MAX_EVENT_DISPATCH_DEPTH {
            tracing::error!(
                event = E::event_name(),
                depth,
                "EventBus recursion limit exceeded"
            );
            return Err(syathir_core::SyathirError::Internal(format!(
                "EventBus dispatch recursion limit ({MAX_EVENT_DISPATCH_DEPTH}) exceeded for event '{}'",
                E::event_name()
            )));
        }
        let next_depth = depth + 1;

        let type_id = TypeId::of::<E>();
        let arc_event: Arc<dyn Any + Send + Sync> = Arc::new(event);

        if self.is_fake() {
            self.inner
                .recorded
                .write()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .push((type_id, E::event_name(), arc_event));
            return Ok(());
        }

        let listeners = {
            let map = self
                .inner
                .listeners
                .read()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            map.get(&type_id).cloned().unwrap_or_default()
        };

        if listeners.is_empty() {
            tracing::debug!(
                event = E::event_name(),
                "Dispatched event with no listeners"
            );
            return Ok(());
        }

        if listeners.len() == 1 {
            let listener = listeners[0].clone();
            let fut = EVENT_DISPATCH_DEPTH.scope(Cell::new(next_depth), async move {
                listener.handle_any(arc_event).await
            });
            match crate::retry::CatchUnwindFuture(std::pin::pin!(fut)).await {
                Ok(Ok(())) => return Ok(()),
                Ok(Err(err)) => {
                    tracing::error!(
                        event = E::event_name(),
                        error = %err,
                        "Event listener execution failed"
                    );
                    return Err(err);
                }
                Err(panic_payload) => {
                    let msg = crate::retry::format_panic_payload(
                        &*panic_payload,
                        &format!("Event listener for '{}'", E::event_name()),
                    );
                    let err = syathir_core::SyathirError::Internal(msg);
                    tracing::error!(
                        event = E::event_name(),
                        error = %err,
                        "Event listener panicked"
                    );
                    return Err(err);
                }
            }
        }

        let parent_span = tracing::Span::current();
        let correlation = syathir_core::current_request_correlation();
        let trace_ctx = syathir_core::current_trace_context();

        let mut join_set = tokio::task::JoinSet::new();
        for listener in listeners {
            let ev = arc_event.clone();
            let span = parent_span.clone();
            let corr = correlation.clone();
            let trace = trace_ctx.clone();
            let fut = async move {
                let inner = syathir_core::scope_request_correlation(corr, async move {
                    EVENT_DISPATCH_DEPTH
                        .scope(Cell::new(next_depth), async move {
                            listener.handle_any(ev).await
                        })
                        .await
                });
                if let Some(active) = trace {
                    syathir_core::with_trace_context(active.context, active.baggage, || inner).await
                } else {
                    inner.await
                }
            };
            join_set.spawn(tracing::Instrument::instrument(fut, span));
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

    #[tokio::test]
    async fn test_weak_event_bus_avoids_reference_cycles() {
        let downstream_seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let weak_bus = {
            let bus = EventBus::new();
            let weak = bus.downgrade();
            let seen_clone = downstream_seen.clone();

            bus.listen_fn::<OrderCancelled, _, _>(move |_ev| {
                let seen = seen_clone.clone();
                async move {
                    seen.fetch_add(1, Ordering::SeqCst);
                    Ok(())
                }
            });

            let weak_for_listener = weak.clone();
            bus.listen_fn::<OrderPlaced, _, _>(move |ev| {
                let weak_inner = weak_for_listener.clone();
                let oid = ev.order_id.clone();
                async move {
                    if let Some(strong) = weak_inner.upgrade() {
                        strong.dispatch(OrderCancelled { order_id: oid }).await?;
                    }
                    Ok(())
                }
            });

            bus.dispatch(OrderPlaced {
                order_id: "ORD-99".into(),
                amount: 10.0,
            })
            .await
            .unwrap();
            assert_eq!(downstream_seen.load(Ordering::SeqCst), 1);
            assert!(weak.upgrade().is_some());
            weak
        };
        // All strong EventBus handles dropped; WeakEventBus must not keep the bus alive.
        assert!(weak_bus.upgrade().is_none());
    }

    #[tokio::test]
    async fn test_single_listener_panic_is_isolated_and_returns_error() {
        let bus = EventBus::new();
        bus.listen_fn::<OrderPlaced, _, _>(|_ev| async move {
            panic!("boom inside single listener");
        });

        let err = bus
            .dispatch(OrderPlaced {
                order_id: "ORD-PANIC".into(),
                amount: 42.0,
            })
            .await
            .unwrap_err();
        assert!(
            err.to_string().contains("panicked"),
            "expected panic error, got: {err}"
        );
        assert!(
            err.to_string().contains("boom inside single listener"),
            "expected panic payload message, got: {err}"
        );

        // Subsequent dispatches must still function normally.
        bus.clear_listeners::<OrderPlaced>();
        let seen = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let seen_clone = seen.clone();
        bus.listen_fn::<OrderPlaced, _, _>(move |_ev| {
            let seen = seen_clone.clone();
            async move {
                seen.fetch_add(1, Ordering::SeqCst);
                Ok(())
            }
        });
        bus.dispatch(OrderPlaced {
            order_id: "ORD-OK".into(),
            amount: 1.0,
        })
        .await
        .unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 1);
    }
}
