#[cfg(feature = "http")]
pub mod ui;
#[cfg(feature = "http")]
pub use ui::*;

pub mod batch;
pub mod crypto;
pub mod drivers;
pub mod fake;
pub mod job;
pub mod middleware;
pub mod traits;
pub mod worker;

pub use crate::alerts::{
    AlertEvent, AlertKind, AlertSeverity, AlertSource, CallbackAlertSink, InMemoryAlertSink,
    ScheduleAlertSink, TracingAlertSink,
};
#[cfg(feature = "http-client")]
pub use crate::alerts::WebhookAlertSink;
#[cfg(feature = "notify")]
pub use crate::alerts::NotifierAlertSink;
pub use crate::retry::{BackoffStrategy, RetryCondition, RetryPolicy};
pub use batch::*;
pub use crypto::{
    decrypt_payload_or_plain, decrypt_payload_with_secret, encrypt_payload,
    encrypt_payload_with_secret, is_encrypted_payload, ENCRYPTED_PAYLOAD_PREFIX,
};
pub use drivers::memory::MemoryQueue;
#[cfg(feature = "redis-queue")]
pub use drivers::redis::RedisQueue;
#[cfg(feature = "database-queue")]
pub use drivers::database::DatabaseQueue;
pub use fake::*;
pub use job::*;
pub use middleware::{ThrottlesExceptions, WithoutOverlapping};
pub use syathir_core::{Result, SyathirError};
pub use traits::*;
pub use worker::*;

#[cfg(test)]
mod tests;
