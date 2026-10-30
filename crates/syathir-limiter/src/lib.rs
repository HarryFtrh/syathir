//! Rate Limiting & Abuse Prevention for Syathir Framework.

#![forbid(unsafe_code)]

pub use syathir_http::limiter::*;

#[cfg(feature = "database-driver")]
pub mod drivers;

#[cfg(feature = "database-driver")]
pub use drivers::{DatabaseLimiter, DEFAULT_LIMITER_TABLE};
