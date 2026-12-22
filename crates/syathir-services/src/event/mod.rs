pub mod bus;
pub mod cloudevents;
pub mod fake;
pub mod listener;
pub mod outbox;
pub mod queued;

pub use bus::{EventBus, WeakEventBus};
pub use cloudevents::{CloudEvent, CLOUDEVENTS_JSON_MEDIA_TYPE, CLOUDEVENTS_SPEC_VERSION};
pub use fake::EventFake;
pub use listener::Listener;
#[cfg(feature = "database-queue")]
pub use outbox::{DatabaseOutbox, OutboxRelay, DEFAULT_OUTBOX_TABLE};
pub use outbox::{OutboxDispatchReport, OutboxMessage, OutboxRelayConfig};
pub use queued::{
    register_event_jobs, set_queued_event_dispatcher, QueuedEventDispatcher, QueuedEventJob,
    ShouldQueue,
};
pub use syathir_core::contract::DomainEvent as Event;

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for EventBus {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<EventBus>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "EventBus extension missing — call app.with_event_bus(bus)",
        ))
    }
}
