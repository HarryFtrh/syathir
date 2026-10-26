//! Domain Event Bus & Dispatcher for Syathir Framework.
//!
//! Provides:
//! - Type-safe Event and Listener traits
//! - In-memory pub/sub decoupling
//! - `ShouldQueue` marker for seamless integration with `syathir-queue`

#![forbid(unsafe_code)]

pub mod bus;
pub mod event;
pub mod listener;
pub mod queued;

pub use bus::EventBus;
pub use event::Event;
pub use listener::Listener;
pub use queued::{
    register_event_jobs, set_queued_event_dispatcher, QueuedEventDispatcher, QueuedEventJob,
    ShouldQueue,
};
