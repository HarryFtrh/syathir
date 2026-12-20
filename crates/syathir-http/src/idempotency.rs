use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::RwLock;

use crate::scope::IsolationScopes;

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
    pub created_at: std::time::Instant,
}

#[derive(Clone, Debug)]
pub enum IdempotencyLookup {
    Acquired,
    Processing,
    Completed(IdempotencyRecord),
    PayloadMismatch,
    CapacityFull,
}

fn fallback_store() -> IdempotencyStore {
    static FALLBACK: std::sync::OnceLock<IdempotencyStore> = std::sync::OnceLock::new();
    FALLBACK.get_or_init(IdempotencyStore::default).clone()
}

pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 =
    syathir_core::config::DEFAULT_IDEMPOTENCY_TTL_SECS;

pub const MAX_IDEMPOTENCY_ENTRIES: usize = 10_000;

pub const MAX_IDEMPOTENCY_TOTAL_BYTES: usize = 64 * 1024 * 1024;

#[derive(Default)]
struct IdempotencyInner {
    records: HashMap<String, StoredRecord>,
    total_bytes: usize,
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

#[derive(Clone)]
pub struct IdempotencyStore {
    inner: Arc<RwLock<IdempotencyInner>>,
    ttl: std::time::Duration,
}

impl Default for IdempotencyStore {
    fn default() -> Self {
        let ttl_secs = syathir_core::env_parse("IDEMPOTENCY_TTL_SECS", DEFAULT_IDEMPOTENCY_TTL_SECS)
            .unwrap_or(DEFAULT_IDEMPOTENCY_TTL_SECS);
        Self {
            inner: Arc::new(RwLock::new(IdempotencyInner::default())),
            ttl: std::time::Duration::from_secs(ttl_secs),
        }
    }
}

impl IdempotencyStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_ttl(ttl: std::time::Duration) -> Self {
        Self {
            inner: Arc::new(RwLock::new(IdempotencyInner::default())),
            ttl,
        }
    }

    pub async fn get(&self, key: &str) -> Option<IdempotencyRecord> {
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
            IdempotencyLookup::PayloadMismatch | IdempotencyLookup::CapacityFull => Err(()),
        }
    }

    pub async fn get_or_acquire_with_hash(
        &self,
        key: &str,
        request_hash: Option<&str>,
    ) -> IdempotencyLookup {
        let mut state = self.inner.write().await;
        let now = std::time::Instant::now();
        state.prune_expired(self.ttl);

        if let Some(existing) = state.records.get(key) {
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

        while state.records.len() >= MAX_IDEMPOTENCY_ENTRIES {
            if !state.evict_oldest_completed() {
                return IdempotencyLookup::CapacityFull;
            }
        }

        state.records.insert(
            key.to_string(),
            StoredRecord {
                record: IdempotencyRecord::Processing,
                request_hash: request_hash.map(ToString::to_string),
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
        let mut state = self.inner.write().await;
        let prev_hash = state
            .records
            .get(key)
            .and_then(|r| r.request_hash.clone());
        state.remove_key(key);

        let body_len = body.len();
        if body_len > MAX_IDEMPOTENCY_TOTAL_BYTES {
            return;
        }
        while state.total_bytes.saturating_add(body_len) > MAX_IDEMPOTENCY_TOTAL_BYTES {
            if !state.evict_oldest_completed() {
                break;
            }
        }

        state.total_bytes = state.total_bytes.saturating_add(body_len);
        state.records.insert(
            key.to_string(),
            StoredRecord {
                record: IdempotencyRecord::Completed {
                    status_code,
                    headers,
                    body,
                },
                request_hash: request_hash.or(prev_hash),
                created_at: std::time::Instant::now(),
            },
        );
    }

    pub async fn clear(&self, key: &str) {
        let mut state = self.inner.write().await;
        state.remove_key(key);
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
    let default_limit = syathir_core::SecurityConfig::default().body_limit_bytes;
    let max_req_bytes = syathir_core::env_parse("IDEMPOTENCY_MAX_REQUEST_BYTES", default_limit)
        .unwrap_or(default_limit);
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

    match store
        .get_or_acquire_with_hash(&scoped_key, Some(&body_hash))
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
            resp.headers_mut().insert(
                "idempotency-status",
                HeaderValue::from_static("mismatch"),
            );
            return resp;
        }
        IdempotencyLookup::Processing | IdempotencyLookup::CapacityFull => {
            let mut resp = crate::problem::ProblemDetails::new(StatusCode::CONFLICT, "Conflict")
                .detail("A request with this Idempotency-Key is currently being processed.")
                .with_api_envelope()
                .into_response();
            resp.headers_mut().insert(
                "idempotency-status",
                HeaderValue::from_static("processing"),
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
            let mut resp = (status, body).into_response();
            for (name, val) in headers {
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
            resp.headers_mut().insert(
                "idempotency-status",
                HeaderValue::from_static("processing"),
            );
            return resp;
        }
    }

    let mut lock_guard = IdempotencyProcessingGuard {
        store: store.clone(),
        key: scoped_key.clone(),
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
        {
            continue;
        }
        if let Ok(val_str) = v.to_str() {
            cached_headers.push((k.as_str().to_string(), val_str.to_string()));
        }
    }

    let (parts, body) = response.into_parts();
    let default_resp_limit = syathir_core::SecurityConfig::default().body_limit_bytes;
    let max_body_bytes = syathir_core::env_parse("IDEMPOTENCY_MAX_BODY_BYTES", default_resp_limit)
        .unwrap_or(default_resp_limit);
    let body_bytes = match axum::body::to_bytes(body, max_body_bytes).await {
        Ok(b) => b,
        Err(_) => {
            lock_guard.completed = true;
            if (500..=599).contains(&status_code) {
                store.clear(&scoped_key).await;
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
        store.clear(&scoped_key).await;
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
    completed: bool,
}

impl Drop for IdempotencyProcessingGuard {
    fn drop(&mut self) {
        if !self.completed {
            let store = self.store.clone();
            let key = self.key.clone();
            tokio::spawn(async move {
                store.clear(&key).await;
            });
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
        assert_eq!(
            resp1.headers().get("Idempotency-Status").unwrap(),
            "saved"
        );

        let req2 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .body(Body::empty())
            .unwrap();
        let resp2 = app2.oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(
            resp2.headers().get("Idempotency-Status").unwrap(),
            "saved"
        );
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
        assert_eq!(
            resp2.headers().get("Idempotency-Status").unwrap(),
            "saved"
        );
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
}
