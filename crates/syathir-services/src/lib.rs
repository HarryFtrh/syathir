#![forbid(unsafe_code)]

#[cfg(any(
    feature = "redis-cache",
    feature = "redis-queue",
    feature = "redis-schedule",
    feature = "redis-feature"
))]
pub(crate) mod redis_conn;

#[cfg(any(feature = "schedule", feature = "queue"))]
pub mod alerts;
#[cfg(any(feature = "schedule", feature = "queue"))]
pub mod retry;

#[cfg(feature = "audit-sink")]
pub mod audit_sink;
#[cfg(feature = "storage")]
pub mod storage;
#[cfg(feature = "cache")]
pub mod cache;
#[cfg(feature = "queue")]
pub mod queue;
#[cfg(feature = "queue")]
pub mod workflow;
#[cfg(feature = "schedule")]
pub mod schedule;
#[cfg(feature = "mail")]
pub mod mail;
#[cfg(feature = "notify")]
pub mod notify;
#[cfg(feature = "search")]
pub mod search;
#[cfg(feature = "feature")]
pub mod feature;
#[cfg(feature = "limiter")]
pub mod limiter;
#[cfg(feature = "event")]
pub mod event;
