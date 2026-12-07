//! Domain Event Bus & Dispatcher for Syathir Framework.
//!
//! Provides:
//! - Type-safe Event and Listener traits
//! - In-memory pub/sub decoupling
//! - `ShouldQueue` marker for seamless integration with `syathir-queue`


pub mod bus;
pub mod cloudevents;
#[allow(clippy::module_inception)]
pub mod event;
pub mod fake;
pub mod listener;
pub mod queued;

pub use bus::EventBus;
pub use cloudevents::{CloudEvent, CLOUDEVENTS_JSON_MEDIA_TYPE, CLOUDEVENTS_SPEC_VERSION};
pub use event::Event;
pub use fake::EventFake;
pub use listener::Listener;
pub use queued::{
    register_event_jobs, set_queued_event_dispatcher, QueuedEventDispatcher, QueuedEventJob,
    ShouldQueue,
};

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
