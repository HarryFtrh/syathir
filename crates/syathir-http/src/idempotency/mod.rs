use std::sync::Arc;

use axum::body::Bytes;
use tokio::sync::RwLock;

mod memory;
mod middleware;
#[cfg(feature = "redis")]
mod redis;

#[cfg(test)]
mod tests;

pub use middleware::idempotency_middleware;
#[cfg(feature = "redis")]
pub use redis::RedisIdempotencyBackend;

use memory::IdempotencyInner;

/// Request extension recording the application's configured body size limit
/// (propagated by [`crate::App::with_body_limit`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AppBodyLimit(pub usize);

#[derive(Clone, Debug)]
pub enum IdempotencyRecord {
    Processing,

    Completed {
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    },
}

#[derive(Clone, Debug)]
pub struct StoredRecord {
    pub record: IdempotencyRecord,
    pub request_hash: Option<String>,
    pub owner: Option<String>,
    pub created_at: std::time::Instant,
}

#[derive(Clone, Debug)]
pub enum IdempotencyLookup {
    Acquired,
    Processing,
    Completed(IdempotencyRecord),
    PayloadMismatch,
    CapacityFull,
    Unavailable,
}

pub(super) fn fallback_store() -> IdempotencyStore {
    static FALLBACK: std::sync::OnceLock<IdempotencyStore> = std::sync::OnceLock::new();
    FALLBACK.get_or_init(IdempotencyStore::default).clone()
}

pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 = syathir_core::config::DEFAULT_IDEMPOTENCY_TTL_SECS;

pub const MAX_IDEMPOTENCY_ENTRIES: usize = 10_000;

pub const MAX_IDEMPOTENCY_TOTAL_BYTES: usize = 64 * 1024 * 1024;

#[async_trait::async_trait]
pub trait IdempotencyBackend: Send + Sync {
    async fn get(&self, key: &str) -> Option<IdempotencyRecord>;
    async fn get_or_acquire_with_hash(
        &self,
        key: &str,
        request_hash: Option<&str>,
    ) -> IdempotencyLookup;
    async fn get_or_acquire_with_hash_and_owner(
        &self,
        key: &str,
        request_hash: Option<&str>,
        owner: &str,
    ) -> IdempotencyLookup {
        let _ = owner;
        self.get_or_acquire_with_hash(key, request_hash).await
    }
    async fn complete_with_hash(
        &self,
        key: &str,
        request_hash: Option<String>,
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    );
    async fn clear(&self, key: &str);
    async fn clear_if_owner(&self, key: &str, owner: &str) {
        let _ = owner;
        self.clear(key).await;
    }
}

#[derive(Clone)]
pub struct IdempotencyStore {
    inner: Arc<RwLock<IdempotencyInner>>,
    backend: Option<Arc<dyn IdempotencyBackend>>,
    ttl: std::time::Duration,
    processing_ttl: std::time::Duration,
    max_entries: usize,
    max_total_bytes: usize,
}

impl Default for IdempotencyStore {
    fn default() -> Self {
        let ttl_secs =
            syathir_core::env_parse("IDEMPOTENCY_TTL_SECS", DEFAULT_IDEMPOTENCY_TTL_SECS)
                .unwrap_or(DEFAULT_IDEMPOTENCY_TTL_SECS);
        let proc_ttl_secs = syathir_core::env_parse("IDEMPOTENCY_PROCESSING_TTL_SECS", 120u64)
            .unwrap_or(120)
            .min(ttl_secs.max(1));
        let max_entries =
            syathir_core::env_parse("IDEMPOTENCY_MAX_ENTRIES", MAX_IDEMPOTENCY_ENTRIES)
                .unwrap_or(MAX_IDEMPOTENCY_ENTRIES)
                .max(16);
        let max_total_bytes =
            syathir_core::env_parse("IDEMPOTENCY_MAX_TOTAL_BYTES", MAX_IDEMPOTENCY_TOTAL_BYTES)
                .unwrap_or(MAX_IDEMPOTENCY_TOTAL_BYTES)
                .max(1024);
        Self {
            inner: Arc::new(RwLock::new(IdempotencyInner::default())),
            backend: None,
            ttl: std::time::Duration::from_secs(ttl_secs),
            processing_ttl: std::time::Duration::from_secs(proc_ttl_secs),
            max_entries,
            max_total_bytes,
        }
    }
}

impl IdempotencyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_backend(backend: Arc<dyn IdempotencyBackend>) -> Self {
        Self {
            backend: Some(backend),
            ..Self::default()
        }
    }

    #[cfg(feature = "redis")]
    pub fn redis(
        redis_url: impl Into<String>,
        ttl: std::time::Duration,
    ) -> syathir_core::Result<Self> {
        let backend = RedisIdempotencyBackend::new(redis_url, ttl)?;
        Ok(Self {
            backend: Some(Arc::new(backend)),
            ttl,
            ..Self::default()
        })
    }

    pub fn with_ttl(ttl: std::time::Duration) -> Self {
        let def = Self::default();
        Self {
            ttl,
            processing_ttl: def.processing_ttl.min(ttl),
            ..def
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(16);
        self
    }

    pub fn with_max_total_bytes(mut self, max_total_bytes: usize) -> Self {
        self.max_total_bytes = max_total_bytes.max(1024);
        self
    }

    pub async fn get(&self, key: &str) -> Option<IdempotencyRecord> {
        if let Some(ref backend) = self.backend {
            return backend.get(key).await;
        }
        let read = self.inner.read().await;
        if let Some(stored) = read.records.get(key) {
            let effective_ttl = match stored.record {
                IdempotencyRecord::Processing => self.processing_ttl,
                IdempotencyRecord::Completed { .. } => self.ttl,
            };
            if stored.created_at.elapsed() <= effective_ttl {
                return Some(stored.record.clone());
            }
        }
        None
    }

    #[allow(clippy::result_unit_err)]
    pub async fn get_or_acquire(&self, key: &str) -> Result<Option<IdempotencyRecord>, ()> {
        match self.get_or_acquire_with_hash(key, None).await {
            IdempotencyLookup::Acquired => Ok(None),
            IdempotencyLookup::Processing => Ok(Some(IdempotencyRecord::Processing)),
            IdempotencyLookup::Completed(rec) => Ok(Some(rec)),
            IdempotencyLookup::PayloadMismatch
            | IdempotencyLookup::CapacityFull
            | IdempotencyLookup::Unavailable => Err(()),
        }
    }

    pub async fn get_or_acquire_with_hash(
        &self,
        key: &str,
        request_hash: Option<&str>,
    ) -> IdempotencyLookup {
        let owner = uuid::Uuid::new_v4().to_string();
        self.get_or_acquire_with_hash_and_owner(key, request_hash, &owner)
            .await
    }

    pub async fn get_or_acquire_with_hash_and_owner(
        &self,
        key: &str,
        request_hash: Option<&str>,
        owner: &str,
    ) -> IdempotencyLookup {
        if let Some(ref backend) = self.backend {
            return backend
                .get_or_acquire_with_hash_and_owner(key, request_hash, owner)
                .await;
        }
        let mut state = self.inner.write().await;
        let now = std::time::Instant::now();
        state.maybe_prune_expired(
            self.ttl,
            self.processing_ttl,
            now,
            self.max_entries,
            self.max_total_bytes,
        );

        if let Some(existing) = state.records.get(key) {
            let effective_ttl = match existing.record {
                IdempotencyRecord::Processing => self.processing_ttl,
                IdempotencyRecord::Completed { .. } => self.ttl,
            };
            if existing.created_at.elapsed() > effective_ttl {
                state.remove_key(key);
            } else {
                if let (Some(req_h), Some(ref stored_h)) = (request_hash, &existing.request_hash) {
                    if req_h != stored_h {
                        return IdempotencyLookup::PayloadMismatch;
                    }
                }
                return match &existing.record {
                    IdempotencyRecord::Processing => IdempotencyLookup::Processing,
                    rec @ IdempotencyRecord::Completed { .. } => {
                        IdempotencyLookup::Completed(rec.clone())
                    }
                };
            }
        }

        while state.records.len() >= self.max_entries {
            if !state.evict_oldest_completed() {
                return IdempotencyLookup::CapacityFull;
            }
        }

        state.records.insert(
            key.to_string(),
            StoredRecord {
                record: IdempotencyRecord::Processing,
                request_hash: request_hash.map(ToString::to_string),
                owner: Some(owner.to_string()),
                created_at: now,
            },
        );
        IdempotencyLookup::Acquired
    }

    pub async fn acquire(&self, key: &str) -> bool {
        matches!(self.get_or_acquire(key).await, Ok(None))
    }

    pub async fn complete(
        &self,
        key: &str,
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    ) {
        self.complete_with_hash(key, None, status_code, headers, body)
            .await;
    }

    pub async fn complete_with_hash(
        &self,
        key: &str,
        request_hash: Option<String>,
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    ) {
        if let Some(ref backend) = self.backend {
            let (stored_headers, stored_body) = if body.len() > self.max_total_bytes {
                let mut marker_headers = headers;
                marker_headers.push(("idempotency-body-omitted".to_string(), "true".to_string()));
                (marker_headers, Bytes::new())
            } else {
                (headers, body)
            };
            backend
                .complete_with_hash(key, request_hash, status_code, stored_headers, stored_body)
                .await;
            return;
        }
        let mut state = self.inner.write().await;
        let prev_hash = state.records.get(key).and_then(|r| r.request_hash.clone());
        state.remove_key(key);

        let body_len = body.len();
        let (stored_headers, stored_body) = if body_len > self.max_total_bytes {
            // Mutation already succeeded downstream: record a lightweight Completed marker
            // so retries never re-execute the side effect even when the response exceeds cache budget.
            let mut marker_headers = headers;
            marker_headers.push(("idempotency-body-omitted".to_string(), "true".to_string()));
            (marker_headers, Bytes::new())
        } else {
            while state.total_bytes.saturating_add(body_len) > self.max_total_bytes {
                if !state.evict_oldest_completed() {
                    break;
                }
            }
            (headers, body)
        };

        let completed_at = std::time::Instant::now();
        state.total_bytes = state.total_bytes.saturating_add(stored_body.len());
        state.records.insert(
            key.to_string(),
            StoredRecord {
                record: IdempotencyRecord::Completed {
                    status_code,
                    headers: stored_headers,
                    body: stored_body,
                },
                request_hash: request_hash.or(prev_hash),
                owner: None,
                created_at: completed_at,
            },
        );
        state
            .completed_order
            .push_back((key.to_string(), completed_at));
    }

    pub async fn clear(&self, key: &str) {
        if let Some(ref backend) = self.backend {
            backend.clear(key).await;
            return;
        }
        let mut state = self.inner.write().await;
        state.remove_key(key);
    }

    pub async fn clear_if_owner(&self, key: &str, owner: &str) {
        if let Some(ref backend) = self.backend {
            backend.clear_if_owner(key, owner).await;
            return;
        }
        let mut state = self.inner.write().await;
        let matches_owner = state.records.get(key).is_some_and(|rec| {
            matches!(rec.record, IdempotencyRecord::Processing)
                && rec.owner.as_deref() == Some(owner)
        });
        if matches_owner {
            state.remove_key(key);
        }
    }

    pub async fn prune_expired(&self) {
        let mut state = self.inner.write().await;
        state.prune_expired(self.ttl, self.processing_ttl);
    }
}

impl<S> axum::extract::FromRequestParts<S> for IdempotencyStore
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        Ok(parts
            .extensions
            .get::<Self>()
            .cloned()
            .unwrap_or_else(fallback_store))
    }
}
