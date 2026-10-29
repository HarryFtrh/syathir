//! Idempotency primitive for mutation requests.
//!
//! Handles `Idempotency-Key` or `X-Idempotency-Key` HTTP headers to prevent
//! duplicate execution on client network timeouts and retries.

use std::collections::HashMap;
use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use tokio::sync::RwLock;

use crate::scope::IsolationScopes;

/// Lifecycle state of an idempotent request.
#[derive(Clone, Debug)]
pub enum IdempotencyRecord {
    /// Request is currently being processed by another worker/thread.
    Processing,
    /// Request completed previously; cached status code, headers, and body.
    Completed {
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    },
}

/// Entry with creation timestamp for TTL eviction.
#[derive(Clone, Debug)]
pub struct StoredRecord {
    pub record: IdempotencyRecord,
    pub created_at: std::time::Instant,
}

/// Default TTL for idempotency records (24 hours in seconds).
pub const DEFAULT_IDEMPOTENCY_TTL_SECS: u64 =
    syathir_core::config::DEFAULT_IDEMPOTENCY_TTL_SECS;

/// Maximum number of entries retained in the in-memory idempotency store.
pub const MAX_IDEMPOTENCY_ENTRIES: usize = 10_000;

/// Thread-safe in-memory store for tracking request idempotency.
#[derive(Clone)]
pub struct IdempotencyStore {
    records: Arc<RwLock<HashMap<String, StoredRecord>>>,
    ttl: std::time::Duration,
}

impl Default for IdempotencyStore {
    fn default() -> Self {
        let ttl_secs = syathir_core::env_parse("IDEMPOTENCY_TTL_SECS", DEFAULT_IDEMPOTENCY_TTL_SECS)
            .unwrap_or(DEFAULT_IDEMPOTENCY_TTL_SECS);
        Self {
            records: Arc::new(RwLock::new(HashMap::new())),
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
            records: Arc::new(RwLock::new(HashMap::new())),
            ttl,
        }
    }

    /// Check if a key exists and return its current record status if not expired.
    pub async fn get(&self, key: &str) -> Option<IdempotencyRecord> {
        let read = self.records.read().await;
        if let Some(stored) = read.get(key) {
            if stored.created_at.elapsed() <= self.ttl {
                return Some(stored.record.clone());
            }
        }
        None
    }

    /// Try to acquire an in-flight processing lock for the given idempotency key.
    /// Prunes expired entries and returns `true` if lock acquired, `false` if active.
    pub async fn acquire(&self, key: &str) -> bool {
        let mut lock = self.records.write().await;
        let now = std::time::Instant::now();
        lock.retain(|_, v| v.created_at.elapsed() <= self.ttl);

        if lock.contains_key(key) {
            return false;
        }

        if lock.len() >= MAX_IDEMPOTENCY_ENTRIES {
            // Evict oldest completed entry first, or oldest entry overall if all are processing
            let oldest_completed_key = lock
                .iter()
                .filter(|(_, v)| matches!(v.record, IdempotencyRecord::Completed { .. }))
                .min_by_key(|(_, v)| v.created_at)
                .map(|(k, _)| k.clone())
                .or_else(|| {
                    lock.iter()
                        .min_by_key(|(_, v)| v.created_at)
                        .map(|(k, _)| k.clone())
                });
            if let Some(evict_key) = oldest_completed_key {
                lock.remove(&evict_key);
            }
        }

        lock.insert(
            key.to_string(),
            StoredRecord {
                record: IdempotencyRecord::Processing,
                created_at: now,
            },
        );
        true
    }

    /// Save the finished response for a key.
    pub async fn complete(
        &self,
        key: &str,
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    ) {
        let mut lock = self.records.write().await;
        lock.insert(
            key.to_string(),
            StoredRecord {
                record: IdempotencyRecord::Completed {
                    status_code,
                    headers,
                    body,
                },
                created_at: std::time::Instant::now(),
            },
        );
    }

    /// Clear a key (e.g. if processing panicked or failed).
    pub async fn clear(&self, key: &str) {
        let mut lock = self.records.write().await;
        lock.remove(key);
    }

    /// Prune expired records older than TTL.
    pub async fn prune_expired(&self) {
        let mut lock = self.records.write().await;
        lock.retain(|_, v| v.created_at.elapsed() <= self.ttl);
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
            .unwrap_or_default())
    }
}

/// Middleware that inspects `Idempotency-Key` or `X-Idempotency-Key` headers.
/// Scopes keys per-tenant, per-location (branch), per-subject, and per-endpoint.
pub async fn idempotency_middleware(req: Request, next: Next) -> Response {
    // Skip safe/read-only HTTP methods immediately without acquiring an idempotency slot
    if matches!(
        *req.method(),
        axum::http::Method::GET
            | axum::http::Method::HEAD
            | axum::http::Method::OPTIONS
            | axum::http::Method::TRACE
    ) {
        return next.run(req).await;
    }

    let store = req
        .extensions()
        .get::<IdempotencyStore>()
        .cloned()
        .unwrap_or_default();
    let key = req
        .headers()
        .get("Idempotency-Key")
        .or_else(|| req.headers().get("X-Idempotency-Key"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());

    let Some(idempotency_key) = key else {
        // No idempotency header present; pass through normally
        return next.run(req).await;
    };

    // Build the scope isolation prefix from whatever IsolationScopes the auth /
    // scope middleware has populated. Works for any scope marker — Tenant,
    // Location, Organization, Branch, custom — with zero hardcoding here.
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
    let cookie_prefix = format!("{cookie_name}=");

    let auth_scope = req
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim().to_string())
        .or_else(|| {
            for cookie_header in req.headers().get_all(axum::http::header::COOKIE) {
                if let Ok(cookie_str) = cookie_header.to_str() {
                    for cookie in cookie_str.split(';') {
                        let cookie = cookie.trim();
                        if let Some(val) = cookie.strip_prefix(&cookie_prefix) {
                            let val = val.trim().trim_matches('"');
                            if !val.is_empty() {
                                return Some(format!("session:{val}"));
                            }
                        }
                    }
                }
            }
            None
        })
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "anon".to_string());

    let hashed_auth_scope = if auth_scope == "anon" {
        "anon".to_string()
    } else {
        use sha1::Digest;
        let mut hasher = sha1::Sha1::new();
        hasher.update(auth_scope.as_bytes());
        format!("hash:{:x}", hasher.finalize())
    };

    let (req_parts, req_body) = req.into_parts();
    let max_req_bytes = std::env::var("IDEMPOTENCY_MAX_REQUEST_BYTES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(2 * 1024 * 1024);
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

    use sha1::Digest;
    let mut req_hasher = sha1::Sha1::new();
    req_hasher.update(&req_body_bytes);
    let body_hash: String = req_hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();

    let method = req_parts.method.as_str();
    let path = req_parts.uri.path();
    let query = req_parts.uri.query().unwrap_or("");
    let scoped_key = format!("{isolation_prefix}:{hashed_auth_scope}:{method}:{path}:{query}:{body_hash}:{idempotency_key}");

    let req = axum::extract::Request::from_parts(req_parts, axum::body::Body::from(req_body_bytes));

    // Check existing state
    if let Some(existing) = store.get(&scoped_key).await {
        match existing {
            IdempotencyRecord::Processing => {
                // In flight: return 409 Conflict with RFC 9457 Problem Details
                let mut resp = crate::problem::ProblemDetails::new(StatusCode::CONFLICT, "Conflict")
                    .detail("A request with this Idempotency-Key is currently being processed.")
                    .into_response();
                resp.headers_mut().insert(
                    "idempotency-status",
                    HeaderValue::from_static("processing"),
                );
                resp.headers_mut().insert(
                    "X-Idempotency-Status",
                    HeaderValue::from_static("processing"),
                );
                return resp;
            }
            IdempotencyRecord::Completed {
                status_code,
                headers,
                body,
            } => {
                // Replay cached response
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
                resp.headers_mut()
                    .insert("X-Idempotency-Status", HeaderValue::from_static("cached"));
                return resp;
            }
        }
    }

    // Try to acquire the processing lock
    if !store.acquire(&scoped_key).await {
        let mut resp = crate::problem::ProblemDetails::new(StatusCode::CONFLICT, "Conflict")
            .detail("A request with this Idempotency-Key is already in progress.")
            .into_response();
        resp.headers_mut().insert(
            "idempotency-status",
            HeaderValue::from_static("processing"),
        );
        resp.headers_mut().insert(
            "X-Idempotency-Status",
            HeaderValue::from_static("processing"),
        );
        return resp;
    }

    let mut lock_guard = IdempotencyProcessingGuard {
        store: store.clone(),
        key: scoped_key.clone(),
        completed: false,
    };

    // Execute the request
    let response = next.run(req).await;
    let status_code = response.status().as_u16();

    // Collect response headers to cache (excluding security-sensitive or hop-by-hop headers)
    let mut cached_headers = Vec::new();
    for (k, v) in response.headers() {
        let name_lower = k.as_str().to_ascii_lowercase();
        if name_lower == "set-cookie"
            || name_lower == "date"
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

    // Buffer response body bytes to cache and return
    let (parts, body) = response.into_parts();
    let max_body_bytes = std::env::var("IDEMPOTENCY_MAX_BODY_BYTES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok())
        .unwrap_or(10 * 1024 * 1024);
    let body_bytes = match axum::body::to_bytes(body, max_body_bytes).await {
        Ok(b) => b,
        Err(_) => {
            lock_guard.completed = true;
            store.clear(&scoped_key).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to buffer response body for idempotency",
            )
                .into_response();
        }
    };

    // Do not cache transient server errors (5xx); clear the key so client can retry
    if (500..=599).contains(&status_code) {
        lock_guard.completed = true;
        store.clear(&scoped_key).await;
        let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
        final_resp
            .headers_mut()
            .insert("idempotency-status", HeaderValue::from_static("bypassed"));
        final_resp
            .headers_mut()
            .insert("X-Idempotency-Status", HeaderValue::from_static("bypassed"));
        return final_resp;
    }

    // Store completed result for non-5xx responses (2xx, 3xx, 4xx)
    lock_guard.completed = true;
    store
        .complete(&scoped_key, status_code, cached_headers, body_bytes.clone())
        .await;

    // Reconstruct response for caller
    let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
    final_resp
        .headers_mut()
        .insert("idempotency-status", HeaderValue::from_static("saved"));
    final_resp
        .headers_mut()
        .insert("X-Idempotency-Status", HeaderValue::from_static("saved"));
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

        // 1. Initial acquire succeeds
        assert!(store.acquire("key-1").await);

        // 2. Concurrent acquire fails
        assert!(!store.acquire("key-1").await);

        // 3. Complete stores result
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

        // 4. Clear key allows re-acquiring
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

        // Build two separate apps — each pre-loaded with a different tenant scope
        // (simulating what auth middleware would inject after verifying a JWT)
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

        // Tenant 1 makes request with key "tx-123"
        let req1 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .body(Body::empty())
            .unwrap();
        let resp1 = app1.oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        assert_eq!(
            resp1.headers().get("X-Idempotency-Status").unwrap(),
            "saved"
        );

        // Tenant 2 makes request with SAME key — must NOT get tenant 1's cached response
        let req2 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .body(Body::empty())
            .unwrap();
        let resp2 = app2.oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(
            resp2.headers().get("X-Idempotency-Status").unwrap(),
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

        // Branch A makes request with key "inv-001"
        let req1 = Request::builder()
            .uri("/order")
            .method("POST")
            .header("Idempotency-Key", "inv-001")
            .body(Body::empty())
            .unwrap();
        let resp1 = app_branch_a.oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);

        // Branch B same key — must NOT get branch A's cached response
        let req2 = Request::builder()
            .uri("/order")
            .method("POST")
            .header("Idempotency-Key", "inv-001")
            .body(Body::empty())
            .unwrap();
        let resp2 = app_branch_b.oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        assert_eq!(
            resp2.headers().get("X-Idempotency-Status").unwrap(),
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
        // Expired after 60ms (> 50ms TTL)
        assert!(store.get("temp-key").await.is_none());
        // Can re-acquire after expiration
        assert!(store.acquire("temp-key").await);
    }
}
