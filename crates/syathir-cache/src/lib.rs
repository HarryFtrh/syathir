//! Syathir Cache — generic caching engine with Stale-While-Revalidate (SWR) support.
//!
//! Provides `Cache::flexible()` for zero-latency reads with asynchronous
//! background revalidation, SingleFlight stampede deduplication, and multi-tenant scoping.
//!
//! # Example
//!
//! ```rust,ignore
//! use syathir_cache::Cache;
//! use std::time::Duration;
//!
//! let cache = Cache::memory();
//!
//! // Generic SWR: fresh for 60s, stale grace for 300s
//! let products: Vec<Product> = cache.flexible(
//!     "catalog",
//!     [Duration::from_secs(60), Duration::from_secs(300)],
//!     || async {
//!         // Slow database query
//!         fetch_products_from_db().await
//!     }
//! ).await?;
//! ```

#![forbid(unsafe_code)]

pub mod driver;
pub mod drivers;
pub mod entry;
pub mod fake;
#[cfg(feature = "http")]
pub mod http;
pub mod lock;
pub mod manager;
pub mod singleflight;
pub mod tagged;

pub use driver::CacheDriver;
pub use drivers::MemoryDriver;
#[cfg(feature = "redis-driver")]
pub use drivers::RedisDriver;
#[cfg(feature = "database-driver")]
pub use drivers::{DatabaseDriver, DEFAULT_CACHE_TABLE};
pub use entry::CacheEntry;
pub use fake::CacheFake;
#[cfg(feature = "http")]
pub use http::swr_cache_control_middleware;
pub use lock::Lock;
pub use manager::Cache;
pub use singleflight::SingleFlight;
pub use tagged::TaggedCache;

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Cache {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Cache>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Cache extension missing — call app.with_cache(cache)",
        ))
    }
}

