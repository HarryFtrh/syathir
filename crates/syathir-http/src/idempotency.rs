use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::RwLock;

use crate::scope::IsolationScopes;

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

fn fallback_store() -> IdempotencyStore {
    static FALLBACK: std::sync::OnceLock<IdempotencyStore> = std::sync::OnceLock::new();
    FALLBACK.get_or_init(IdempotencyStore::default).clone()
}

pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 = syathir_core::config::DEFAULT_IDEMPOTENCY_TTL_SECS;

pub const MAX_IDEMPOTENCY_ENTRIES: usize = 10_000;

pub const MAX_IDEMPOTENCY_TOTAL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct IdempotencyInner {
    records: HashMap<String, StoredRecord>,
    total_bytes: usize,
    last_prune: Option<std::time::Instant>,
}

const IDEMPOTENCY_PRUNE_COOLDOWN: std::time::Duration = std::time::Duration::from_secs(5);

fn default_body_limit_bytes() -> usize {
    syathir_core::env_parse(
        "APP_BODY_LIMIT_BYTES",
        syathir_core::DEFAULT_BODY_LIMIT_BYTES,
    )
    .unwrap_or(syathir_core::DEFAULT_BODY_LIMIT_BYTES)
}

impl IdempotencyInner {
    fn entry_size(rec: &StoredRecord) -> usize {
        match &rec.record {
            IdempotencyRecord::Processing => 0,
            IdempotencyRecord::Completed { body, .. } => body.len(),
        }
    }

    fn remove_key(&mut self, key: &str) {
        if let Some(old) = self.records.remove(key) {
            self.total_bytes = self.total_bytes.saturating_sub(Self::entry_size(&old));
        }
    }

    fn prune_expired(&mut self, ttl: std::time::Duration) {
        let mut removed_bytes = 0usize;
        self.records.retain(|_, v| {
            if v.created_at.elapsed() <= ttl {
                true
            } else {
                removed_bytes = removed_bytes.saturating_add(Self::entry_size(v));
                false
            }
        });
        self.total_bytes = self.total_bytes.saturating_sub(removed_bytes);
        self.last_prune = Some(std::time::Instant::now());
    }

    fn maybe_prune_expired(
        &mut self,
        ttl: std::time::Duration,
        now: std::time::Instant,
        max_entries: usize,
        max_total_bytes: usize,
    ) {
        let due = self
            .last_prune
            .is_none_or(|t| now.saturating_duration_since(t) >= IDEMPOTENCY_PRUNE_COOLDOWN);
        let near_cap = self.records.len() >= max_entries || self.total_bytes >= max_total_bytes;
        if due || near_cap {
            self.prune_expired(ttl);
        }
    }

    fn evict_oldest_completed(&mut self) -> bool {
        let oldest_completed_key = self
            .records
            .iter()
            .filter(|(_, v)| matches!(v.record, IdempotencyRecord::Completed { .. }))
            .min_by_key(|(_, v)| v.created_at)
            .map(|(k, _)| k.clone());
        if let Some(evict_key) = oldest_completed_key {
            self.remove_key(&evict_key);
            true
        } else {
            false
        }
    }
}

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

#[cfg(feature = "redis")]
#[derive(serde::Serialize, serde::Deserialize)]
struct RedisIdempotencyPayload {
    state: String,
    request_hash: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    status_code: Option<u16>,
    headers: Option<Vec<(String, String)>>,
    body_b64: Option<String>,
}

/// Distributed Redis-backed [`IdempotencyBackend`] for multi-pod deployments.
#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisIdempotencyBackend {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
    ttl_ms: u64,
    processing_ttl_ms: u64,
}

#[cfg(feature = "redis")]
impl RedisIdempotencyBackend {
    pub fn new(
        redis_url: impl Into<String>,
        ttl: std::time::Duration,
    ) -> syathir_core::Result<Self> {
        let url = redis_url.into();
        let client = redis::Client::open(url.as_str()).map_err(|e| {
            syathir_core::SyathirError::Config(format!(
                "Invalid Redis URL for idempotency store: {e}"
            ))
        })?;
        let conn = syathir_redis::SharedRedisConn::new(client);
        let prefix = syathir_core::env_or("IDEMPOTENCY_REDIS_PREFIX", "syathir:idem:");
        let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1000);
        let max_processing_secs = (ttl_ms / 1000).max(1);
        let processing_ttl_secs =
            syathir_core::env_parse("IDEMPOTENCY_PROCESSING_TTL_SECS", 120u64)
                .unwrap_or(120)
                .clamp(1, max_processing_secs);
        let processing_ttl_ms = processing_ttl_secs.saturating_mul(1000).min(ttl_ms);
        Ok(Self {
            conn,
            prefix,
            ttl_ms,
            processing_ttl_ms,
        })
    }

    fn key(&self, raw: &str) -> String {
        format!("{}{}", self.prefix, raw)
    }
}

#[cfg(feature = "redis")]
#[async_trait::async_trait]
impl IdempotencyBackend for RedisIdempotencyBackend {
    async fn get(&self, key: &str) -> Option<IdempotencyRecord> {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};
        use redis::AsyncCommands;

        let mut conn = self.conn.get().await.ok()?;
        let raw: Option<String> = conn.get(self.key(key)).await.ok()?;
        let parsed: RedisIdempotencyPayload = serde_json::from_str(&raw?).ok()?;
        if parsed.state == "processing" {
            Some(IdempotencyRecord::Processing)
        } else {
            let body = parsed
                .body_b64
                .as_deref()
                .and_then(|b| BASE64.decode(b).ok())
                .map(Bytes::from)
                .unwrap_or_default();
            Some(IdempotencyRecord::Completed {
                status_code: parsed.status_code.unwrap_or(200),
                headers: parsed.headers.unwrap_or_default(),
                body,
            })
        }
    }

    async fn get_or_acquire_with_hash(
        &self,
        key: &str,
        request_hash: Option<&str>,
    ) -> IdempotencyLookup {
        let owner = uuid::Uuid::new_v4().to_string();
        self.get_or_acquire_with_hash_and_owner(key, request_hash, &owner)
            .await
    }

    async fn get_or_acquire_with_hash_and_owner(
        &self,
        key: &str,
        request_hash: Option<&str>,
        owner: &str,
    ) -> IdempotencyLookup {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

        let Ok(mut conn) = self.conn.get().await else {
            tracing::error!("RedisIdempotencyBackend failed to connect during acquire");
            return IdempotencyLookup::Unavailable;
        };
        let payload = RedisIdempotencyPayload {
            state: "processing".to_string(),
            request_hash: request_hash.map(ToString::to_string),
            owner: Some(owner.to_string()),
            status_code: None,
            headers: None,
            body_b64: None,
        };
        let Ok(encoded) = serde_json::to_string(&payload) else {
            tracing::error!("RedisIdempotencyBackend failed to serialize processing payload");
            return IdempotencyLookup::Unavailable;
        };
        // Atomic SET NX PX or return existing JSON.
        let script = redis::Script::new(
            "if redis.call('SET', KEYS[1], ARGV[1], 'NX', 'PX', tonumber(ARGV[2])) then \
               return nil; \
             end \
             return redis.call('GET', KEYS[1]);",
        );
        let existing: std::result::Result<Option<String>, _> = script
            .key(self.key(key))
            .arg(encoded)
            .arg(self.processing_ttl_ms)
            .invoke_async(&mut conn)
            .await;
        match existing {
            Ok(None) => IdempotencyLookup::Acquired,
            Ok(Some(raw)) => {
                let Ok(parsed) = serde_json::from_str::<RedisIdempotencyPayload>(&raw) else {
                    return IdempotencyLookup::Processing;
                };
                if let (Some(req_h), Some(ref stored_h)) = (request_hash, &parsed.request_hash) {
                    if req_h != stored_h {
                        return IdempotencyLookup::PayloadMismatch;
                    }
                }
                if parsed.state == "processing" {
                    IdempotencyLookup::Processing
                } else {
                    let body = parsed
                        .body_b64
                        .as_deref()
                        .and_then(|b| BASE64.decode(b).ok())
                        .map(Bytes::from)
                        .unwrap_or_default();
                    IdempotencyLookup::Completed(IdempotencyRecord::Completed {
                        status_code: parsed.status_code.unwrap_or(200),
                        headers: parsed.headers.unwrap_or_default(),
                        body,
                    })
                }
            }
            Err(err) => {
                tracing::error!(error = %err, "RedisIdempotencyBackend acquire Lua error");
                IdempotencyLookup::Unavailable
            }
        }
    }

    async fn complete_with_hash(
        &self,
        key: &str,
        request_hash: Option<String>,
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    ) {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

        let mut conn = match self.conn.get().await {
            Ok(c) => c,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    key = %key,
                    "RedisIdempotencyBackend failed to connect during complete; retaining processing lock until processing_ttl_ms expires"
                );
                return;
            }
        };
        let payload = RedisIdempotencyPayload {
            state: "completed".to_string(),
            request_hash,
            owner: None,
            status_code: Some(status_code),
            headers: Some(headers),
            body_b64: Some(BASE64.encode(&body)),
        };
        let encoded = match serde_json::to_string(&payload) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    key = %key,
                    "RedisIdempotencyBackend failed to serialize completed payload; retaining processing lock until processing_ttl_ms expires"
                );
                return;
            }
        };
        let res: std::result::Result<(), _> = redis::cmd("SET")
            .arg(self.key(key))
            .arg(encoded)
            .arg("PX")
            .arg(self.ttl_ms)
            .query_async(&mut conn)
            .await;
        if let Err(err) = res {
            tracing::warn!(
                error = %err,
                key = %key,
                "RedisIdempotencyBackend failed to persist completed record; retaining processing lock until processing_ttl_ms expires to prevent duplicate execution"
            );
        }
    }

    async fn clear(&self, key: &str) {
        use redis::AsyncCommands;
        if let Ok(mut conn) = self.conn.get().await {
            let _: std::result::Result<i32, _> = conn.del(self.key(key)).await;
        }
    }

    async fn clear_if_owner(&self, key: &str, owner: &str) {
        if let Ok(mut conn) = self.conn.get().await {
            let script = redis::Script::new(
                "local raw = redis.call('GET', KEYS[1]); \
                 if not raw then return 0; end \
                 local ok, parsed = pcall(cjson.decode, raw); \
                 if ok and type(parsed) == 'table' and parsed.state == 'processing' and parsed.owner == ARGV[1] then \
                   return redis.call('DEL', KEYS[1]); \
                 end \
                 return 0;",
            );
            let _: std::result::Result<i32, _> = script
                .key(self.key(key))
                .arg(owner)
                .invoke_async(&mut conn)
                .await;
        }
    }
}

#[derive(Clone)]
pub struct IdempotencyStore {
    inner: Arc<RwLock<IdempotencyInner>>,
    backend: Option<Arc<dyn IdempotencyBackend>>,
    ttl: std::time::Duration,
    max_entries: usize,
    max_total_bytes: usize,
}

impl Default for IdempotencyStore {
    fn default() -> Self {
        let ttl_secs =
            syathir_core::env_parse("IDEMPOTENCY_TTL_SECS", DEFAULT_IDEMPOTENCY_TTL_SECS)
                .unwrap_or(DEFAULT_IDEMPOTENCY_TTL_SECS);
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
        Self {
            ttl,
            ..Self::default()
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
            if stored.created_at.elapsed() <= self.ttl {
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
        state.maybe_prune_expired(self.ttl, now, self.max_entries, self.max_total_bytes);

        if let Some(existing) = state.records.get(key) {
            if existing.created_at.elapsed() > self.ttl {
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
                created_at: std::time::Instant::now(),
            },
        );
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
        state.prune_expired(self.ttl);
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
            .get::<IdempotencyStore>()
            .cloned()
            .unwrap_or_else(fallback_store))
    }
}

pub async fn idempotency_middleware(req: Request, next: Next) -> Response {
    if matches!(
        *req.method(),
        axum::http::Method::GET
            | axum::http::Method::HEAD
            | axum::http::Method::OPTIONS
            | axum::http::Method::TRACE
    ) {
        return next.run(req).await;
    }

    let store = match req.extensions().get::<IdempotencyStore>().cloned() {
        Some(s) => s,
        None => {
            tracing::warn!(
                "IdempotencyStore extension not mounted; falling back to shared process-wide store. Mount Extension(IdempotencyStore::new()) explicitly."
            );
            fallback_store()
        }
    };
    let key = req
        .headers()
        .get("Idempotency-Key")
        .or_else(|| req.headers().get("X-Idempotency-Key"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(idempotency_key) = key else {
        return next.run(req).await;
    };

    let isolation_prefix = req
        .extensions()
        .get::<IsolationScopes>()
        .map(|s| s.as_key())
        .unwrap_or_else(|| "global".to_string());

    let cookie_name = req
        .extensions()
        .get::<syathir_core::config::AuthConfig>()
        .map(|c| c.cookie_name.clone())
        .or_else(|| {
            req.extensions()
                .get::<std::sync::Arc<syathir_core::AppState>>()
                .map(|s| s.app_config.auth.cookie_name.clone())
        })
        .unwrap_or_else(|| {
            syathir_core::env_or(
                "AUTH_COOKIE_NAME",
                syathir_core::config::DEFAULT_SESSION_COOKIE_NAME,
            )
        });
    let auth_scope = req
        .extensions()
        .get::<syathir_core::VerifiedIdentity>()
        .map(|v| v.0.trim().to_string())
        .filter(|s| !s.is_empty())
        .or_else(|| {
            req.headers()
                .get("Authorization")
                .and_then(|v| v.to_str().ok())
                .map(|s| {
                    let trimmed = s.trim();
                    if let Some(rest) = trimmed
                        .strip_prefix("Bearer ")
                        .or_else(|| trimmed.strip_prefix("bearer "))
                    {
                        format!("bearer:{}", rest.trim())
                    } else {
                        trimmed.to_string()
                    }
                })
        })
        .or_else(|| {
            req.headers()
                .get("x-api-key")
                .or_else(|| req.headers().get("api-key"))
                .and_then(|v| v.to_str().ok())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(|k| format!("apikey:{k}"))
        })
        .or_else(|| {
            crate::security::extract_cookie_value(req.headers(), &cookie_name)
                .map(|val| format!("session:{val}"))
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "anon".to_string());

    let hashed_auth_scope = if auth_scope == "anon" {
        "anon".to_string()
    } else {
        use sha2::{Digest, Sha256};
        let digest = Sha256::digest(auth_scope.as_bytes());
        format!("sha256:{}", hex::encode(digest))
    };

    let (req_parts, req_body) = req.into_parts();
    let default_limit = default_body_limit_bytes();
    let env_max_req_bytes = syathir_core::env_parse("IDEMPOTENCY_MAX_REQUEST_BYTES", default_limit)
        .unwrap_or(default_limit);
    let max_req_bytes = match req_parts.extensions.get::<AppBodyLimit>() {
        Some(app_limit) => env_max_req_bytes.min(app_limit.0),
        None => env_max_req_bytes,
    };
    let req_body_bytes = match axum::body::to_bytes(req_body, max_req_bytes).await {
        Ok(b) => b,
        Err(_) => {
            return (
                StatusCode::PAYLOAD_TOO_LARGE,
                "Request body exceeds maximum allowed size for idempotency caching",
            )
                .into_response();
        }
    };

    use sha2::{Digest, Sha256};
    let body_hash = hex::encode(Sha256::digest(&req_body_bytes));

    let method = req_parts.method.as_str();
    let path = req_parts.uri.path();
    let query = req_parts.uri.query().unwrap_or("");

    let scoped_key = format!(
        "{}:{isolation_prefix}|{}:{hashed_auth_scope}|{}:{method}|{}:{path}|{}:{query}|{}:{idempotency_key}",
        isolation_prefix.len(),
        hashed_auth_scope.len(),
        method.len(),
        path.len(),
        query.len(),
        idempotency_key.len(),
    );

    let req = axum::extract::Request::from_parts(req_parts, axum::body::Body::from(req_body_bytes));

    let owner_token = uuid::Uuid::new_v4().to_string();
    match store
        .get_or_acquire_with_hash_and_owner(&scoped_key, Some(&body_hash), &owner_token)
        .await
    {
        IdempotencyLookup::Acquired => {}
        IdempotencyLookup::PayloadMismatch => {
            let mut resp = crate::problem::ProblemDetails::new(
                StatusCode::UNPROCESSABLE_ENTITY,
                "Unprocessable Entity",
            )
            .detail("Idempotency-Key was already used with a different request payload.")
            .with_api_envelope()
            .into_response();
            resp.headers_mut()
                .insert("idempotency-status", HeaderValue::from_static("mismatch"));
            return resp;
        }
        IdempotencyLookup::Processing => {
            let mut resp = crate::problem::ProblemDetails::new(StatusCode::CONFLICT, "Conflict")
                .detail("A request with this Idempotency-Key is currently being processed.")
                .with_api_envelope()
                .into_response();
            resp.headers_mut()
                .insert("idempotency-status", HeaderValue::from_static("processing"));
            return resp;
        }
        IdempotencyLookup::CapacityFull | IdempotencyLookup::Unavailable => {
            let mut resp = crate::problem::ProblemDetails::new(
                StatusCode::SERVICE_UNAVAILABLE,
                "Service Unavailable",
            )
            .detail("Idempotency store is temporarily unavailable or at capacity. Please retry.")
            .with_api_envelope()
            .into_response();
            resp.headers_mut().insert(
                "idempotency-status",
                HeaderValue::from_static("unavailable"),
            );
            resp.headers_mut().insert(
                axum::http::header::RETRY_AFTER,
                HeaderValue::from_static("1"),
            );
            return resp;
        }
        IdempotencyLookup::Completed(IdempotencyRecord::Completed {
            status_code,
            headers,
            body,
        }) => {
            let status =
                StatusCode::from_u16(status_code).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
            let mut resp = Response::builder()
                .status(status)
                .body(axum::body::Body::from(body))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());
            for (name, val) in headers {
                if name.eq_ignore_ascii_case("content-length") {
                    continue;
                }
                if let (Ok(hname), Ok(hval)) = (
                    HeaderName::from_bytes(name.as_bytes()),
                    HeaderValue::from_str(&val),
                ) {
                    resp.headers_mut().append(hname, hval);
                }
            }
            resp.headers_mut()
                .insert("idempotency-status", HeaderValue::from_static("cached"));
            return resp;
        }
        IdempotencyLookup::Completed(IdempotencyRecord::Processing) => {
            let mut resp = crate::problem::ProblemDetails::new(StatusCode::CONFLICT, "Conflict")
                .detail("A request with this Idempotency-Key is currently being processed.")
                .with_api_envelope()
                .into_response();
            resp.headers_mut()
                .insert("idempotency-status", HeaderValue::from_static("processing"));
            return resp;
        }
    }

    let mut lock_guard = IdempotencyProcessingGuard {
        store: store.clone(),
        key: scoped_key.clone(),
        owner: owner_token.clone(),
        completed: false,
    };

    let response = next.run(req).await;
    let status_code = response.status().as_u16();

    let mut cached_headers = Vec::new();
    for (k, v) in response.headers() {
        let name_lower = k.as_str().to_ascii_lowercase();
        if name_lower == "set-cookie"
            || name_lower == "date"
            || name_lower == "request-id"
            || name_lower == "x-request-id"
            || name_lower == "connection"
            || name_lower == "transfer-encoding"
            || name_lower == "content-length"
        {
            continue;
        }
        if let Ok(val_str) = v.to_str() {
            cached_headers.push((k.as_str().to_string(), val_str.to_string()));
        }
    }

    let (parts, body) = response.into_parts();
    let default_resp_limit = default_body_limit_bytes();
    let max_body_bytes = syathir_core::env_parse("IDEMPOTENCY_MAX_BODY_BYTES", default_resp_limit)
        .unwrap_or(default_resp_limit);
    let body_bytes = match axum::body::to_bytes(body, max_body_bytes).await {
        Ok(b) => b,
        Err(_) => {
            lock_guard.completed = true;
            if (500..=599).contains(&status_code) {
                store.clear_if_owner(&scoped_key, &owner_token).await;
            } else {
                // Mutation already succeeded downstream: record completion with empty body
                // so retries never double-execute the side effect.
                let mut marker_headers = cached_headers;
                marker_headers.push(("idempotency-body-omitted".to_string(), "true".to_string()));
                store
                    .complete_with_hash(
                        &scoped_key,
                        Some(body_hash),
                        status_code,
                        marker_headers,
                        Bytes::new(),
                    )
                    .await;
            }
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to buffer response body for idempotency",
            )
                .into_response();
        }
    };

    if (500..=599).contains(&status_code) {
        lock_guard.completed = true;
        store.clear_if_owner(&scoped_key, &owner_token).await;
        let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
        final_resp
            .headers_mut()
            .insert("idempotency-status", HeaderValue::from_static("bypassed"));
        return final_resp;
    }

    lock_guard.completed = true;
    store
        .complete_with_hash(
            &scoped_key,
            Some(body_hash),
            status_code,
            cached_headers,
            body_bytes.clone(),
        )
        .await;

    let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
    final_resp
        .headers_mut()
        .insert("idempotency-status", HeaderValue::from_static("saved"));
    final_resp
}

struct IdempotencyProcessingGuard {
    store: IdempotencyStore,
    key: String,
    owner: String,
    completed: bool,
}

impl Drop for IdempotencyProcessingGuard {
    fn drop(&mut self) {
        if !self.completed {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let store = self.store.clone();
                let key = self.key.clone();
                let owner = self.owner.clone();
                handle.spawn(async move {
                    store.clear_if_owner(&key, &owner).await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scope::ScopeMarker;

    #[tokio::test]
    async fn test_idempotency_store_lifecycle() {
        let store = IdempotencyStore::new();

        assert!(store.acquire("key-1").await);

        assert!(!store.acquire("key-1").await);

        store
            .complete(
                "key-1",
                StatusCode::OK.as_u16(),
                vec![("content-type".into(), "application/json".into())],
                Bytes::from_static(b"{\"status\":\"ok\"}"),
            )
            .await;

        let rec = store.get("key-1").await.unwrap();
        match rec {
            IdempotencyRecord::Completed {
                status_code, body, ..
            } => {
                assert_eq!(status_code, 200);
                assert_eq!(body, Bytes::from_static(b"{\"status\":\"ok\"}"));
            }
            _ => panic!("Expected Completed record"),
        }

        store.clear("key-1").await;
        assert!(store.acquire("key-1").await);
    }

    #[tokio::test]
    async fn test_idempotency_cross_tenant_isolation() {
        use crate::scope::{IsolationScopes, ScopeContext, TenantScope};
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));

        let make_app = |tenant_id: &'static str| {
            let c = counter.clone();
            let store = store.clone();
            let mut iso = IsolationScopes::default();
            iso.push(TenantScope::SCOPE_NAME, tenant_id);
            Router::new()
                .route(
                    "/pay",
                    post(move || {
                        let c = c.clone();
                        async move {
                            let count = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            axum::Json(serde_json::json!({ "count": count }))
                        }
                    }),
                )
                .layer(axum::middleware::from_fn(idempotency_middleware))
                .layer(axum::Extension(store))
                .layer(axum::Extension(ScopeContext::<TenantScope>::new(tenant_id)))
                .layer(axum::Extension(iso))
        };

        let app1 = make_app("tenant-1");
        let app2 = make_app("tenant-2");

        let req1 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .body(Body::empty())
            .unwrap();
        let resp1 = app1.oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        assert_eq!(resp1.headers().get("Idempotency-Status").unwrap(), "saved");

        let req2 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .body(Body::empty())
            .unwrap();
        let resp2 = app2.oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(resp2.headers().get("Idempotency-Status").unwrap(), "saved");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn test_idempotency_cross_branch_isolation() {
        use crate::scope::{IsolationScopes, LocationScope, ScopeContext, TenantScope};
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));

        let make_app = |location_id: &'static str| {
            let c = counter.clone();
            let store = store.clone();
            let mut iso = IsolationScopes::default();
            iso.push(TenantScope::SCOPE_NAME, "tenant-1");
            iso.push(LocationScope::SCOPE_NAME, location_id);
            Router::new()
                .route(
                    "/order",
                    post(move || {
                        let c = c.clone();
                        async move {
                            let count = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            axum::Json(serde_json::json!({ "count": count }))
                        }
                    }),
                )
                .layer(axum::middleware::from_fn(idempotency_middleware))
                .layer(axum::Extension(store))
                .layer(axum::Extension(ScopeContext::<TenantScope>::new(
                    "tenant-1",
                )))
                .layer(axum::Extension(ScopeContext::<LocationScope>::new(
                    location_id,
                )))
                .layer(axum::Extension(iso))
        };

        let app_branch_a = make_app("branch-a");
        let app_branch_b = make_app("branch-b");

        let req1 = Request::builder()
            .uri("/order")
            .method("POST")
            .header("Idempotency-Key", "inv-001")
            .body(Body::empty())
            .unwrap();
        let resp1 = app_branch_a.oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);

        let req2 = Request::builder()
            .uri("/order")
            .method("POST")
            .header("Idempotency-Key", "inv-001")
            .body(Body::empty())
            .unwrap();
        let resp2 = app_branch_b.oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(resp2.headers().get("Idempotency-Status").unwrap(), "saved");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn test_idempotency_ttl_expiration() {
        let store = IdempotencyStore::with_ttl(std::time::Duration::from_millis(50));
        assert!(store.acquire("temp-key").await);
        store
            .complete("temp-key", 200, vec![], Bytes::from_static(b"done"))
            .await;

        assert!(store.get("temp-key").await.is_some());
        tokio::time::sleep(std::time::Duration::from_millis(60)).await;

        assert!(store.get("temp-key").await.is_none());

        assert!(store.acquire("temp-key").await);
    }

    #[tokio::test]
    async fn test_idempotency_key_reuse_with_different_payload_returns_422() {
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c = counter.clone();
        let app = Router::new()
            .route(
                "/charge",
                post(move || {
                    let c = c.clone();
                    async move {
                        c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        axum::Json(serde_json::json!({ "ok": true }))
                    }
                }),
            )
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store));

        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/charge")
                    .header("Idempotency-Key", "pay-99")
                    .body(Body::from(r#"{"amount":100}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);

        let r2 = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/charge")
                    .header("Idempotency-Key", "pay-99")
                    .body(Body::from(r#"{"amount":999}"#))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert_eq!(r2.headers().get("Idempotency-Status").unwrap(), "mismatch");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_idempotency_capacity_full_returns_503_with_retry_after() {
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new().with_max_entries(16);
        for i in 0..16 {
            assert!(store.acquire(&format!("inflight-{i}")).await);
        }

        let app = Router::new()
            .route("/charge", post(|| async { "ok" }))
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store));

        let resp = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/charge")
                    .header("Idempotency-Key", "overflow-key")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();

        assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(
            resp.headers().get("idempotency-status").unwrap(),
            "unavailable"
        );
        assert_eq!(resp.headers().get("retry-after").unwrap(), "1");
    }

    #[tokio::test]
    async fn test_idempotency_respects_app_body_limit_extension() {
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let app = Router::new()
            .route("/upload", post(|| async { "ok" }))
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store))
            .layer(axum::Extension(AppBodyLimit(16)));

        let oversized = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/upload")
                    .header("Idempotency-Key", "limit-test-1")
                    .body(Body::from("x".repeat(32)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);

        let within_limit = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/upload")
                    .header("Idempotency-Key", "limit-test-2")
                    .body(Body::from("x".repeat(16)))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(within_limit.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_idempotency_replay_strips_content_length_and_avoids_duplicate_content_type() {
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let app = Router::new()
            .route(
                "/orders",
                post(|| async {
                    let mut resp = axum::Json(serde_json::json!({ "id": 42 })).into_response();
                    resp.headers_mut()
                        .insert("content-length", HeaderValue::from_static("9999"));
                    resp
                }),
            )
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store));

        let req1 = Request::builder()
            .method("POST")
            .uri("/orders")
            .header("Idempotency-Key", "hdr-test-1")
            .body(Body::empty())
            .unwrap();
        let resp1 = app.clone().oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        assert_eq!(resp1.headers().get("idempotency-status").unwrap(), "saved");

        let req2 = Request::builder()
            .method("POST")
            .uri("/orders")
            .header("Idempotency-Key", "hdr-test-1")
            .body(Body::empty())
            .unwrap();
        let resp2 = app.oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(resp2.headers().get("idempotency-status").unwrap(), "cached");

        let content_types: Vec<&str> = resp2
            .headers()
            .get_all("content-type")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .collect();
        assert_eq!(
            content_types,
            vec!["application/json"],
            "replay must not duplicate content-type header"
        );
        let replay_cl = resp2
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok());
        assert!(
            replay_cl.is_none() || replay_cl == Some("9"),
            "stale content-length header (9999) must be stripped on replay, got {replay_cl:?}"
        );
        let body = axum::body::to_bytes(resp2.into_body(), 1024).await.unwrap();
        assert_eq!(body.as_ref(), br#"{"id":42}"#);
    }

    #[tokio::test]
    async fn test_idempotency_api_key_auth_scope_isolation() {
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c = counter.clone();
        let app = Router::new()
            .route(
                "/charge",
                post(move || {
                    let c = c.clone();
                    async move {
                        let n = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        axum::Json(serde_json::json!({ "n": n }))
                    }
                }),
            )
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store));

        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/charge")
                    .header("Idempotency-Key", "same-key")
                    .header("x-api-key", "key-alpha")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.headers().get("idempotency-status").unwrap(), "saved");

        let r2 = app
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/charge")
                    .header("Idempotency-Key", "same-key")
                    .header("x-api-key", "key-beta")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.headers().get("idempotency-status").unwrap(), "saved");
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
