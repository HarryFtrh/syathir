//! Pluggable application services for Syathir.
//!
//! Each service is cleanly isolated behind its own Cargo feature flag so applications only
//! compile the services they actually use.

#![forbid(unsafe_code)]

#[cfg(feature = "storage")]
pub mod storage;
#[cfg(feature = "cache")]
pub mod cache;
#[cfg(feature = "queue")]
pub mod queue;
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
