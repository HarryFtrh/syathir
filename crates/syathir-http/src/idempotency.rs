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

/// Thread-safe in-memory store for tracking request idempotency.
#[derive(Clone, Default)]
pub struct IdempotencyStore {
    records: Arc<RwLock<HashMap<String, IdempotencyRecord>>>,
}

impl IdempotencyStore {
    pub fn new() -> Self {
        Self::default()
    }

    /// Check if a key exists and return its current record status.
    pub async fn get(&self, key: &str) -> Option<IdempotencyRecord> {
        self.records.read().await.get(key).cloned()
    }

    /// Try to acquire an in-flight processing lock for the given idempotency key.
    /// Returns `true` if lock acquired (new request), `false` if key already exists.
    pub async fn acquire(&self, key: &str) -> bool {
        let mut lock = self.records.write().await;
        if lock.contains_key(key) {
            false
        } else {
            lock.insert(key.to_string(), IdempotencyRecord::Processing);
            true
        }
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
            IdempotencyRecord::Completed {
                status_code,
                headers,
                body,
            },
        );
    }

    /// Clear a key (e.g. if processing panicked or failed).
    pub async fn clear(&self, key: &str) {
        let mut lock = self.records.write().await;
        lock.remove(key);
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
        Ok(parts.extensions.get::<IdempotencyStore>().cloned().unwrap_or_default())
    }
}

/// Middleware that inspects `Idempotency-Key` or `X-Idempotency-Key` headers.
/// Scopes keys per-tenant, per-subject, and per-endpoint to completely prevent cross-tenant cache pollution.
pub async fn idempotency_middleware(
    req: Request,
    next: Next,
) -> Response {
    let store = req.extensions().get::<IdempotencyStore>().cloned().unwrap_or_default();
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

    // Construct isolated scope key: {tenant_scope}:{auth_scope}:{method}:{path}:{idempotency_key}
    let tenant_scope = req
        .headers()
        .get("X-Tenant-ID")
        .or_else(|| req.headers().get("tenant-id"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("global");

    let auth_scope = req
        .headers()
        .get("Authorization")
        .and_then(|v| v.to_str().ok())
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
        .unwrap_or("anon");

    let method = req.method().as_str();
    let path = req.uri().path();
    let scoped_key = format!("{tenant_scope}:{auth_scope}:{method}:{path}:{idempotency_key}");

    // Check existing state
    if let Some(existing) = store.get(&scoped_key).await {
        match existing {
            IdempotencyRecord::Processing => {
                // In flight: return 409 Conflict to prevent concurrent duplicate execution
                let mut resp = (
                    StatusCode::CONFLICT,
                    axum::Json(serde_json::json!({
                        "error": "Conflict",
                        "message": "A request with this Idempotency-Key is currently being processed."
                    })),
                )
                    .into_response();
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
                let status = StatusCode::from_u16(status_code)
                    .unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
                let mut resp = (status, body).into_response();
                for (name, val) in headers {
                    if let (Ok(hname), Ok(hval)) = (
                        HeaderName::from_bytes(name.as_bytes()),
                        HeaderValue::from_str(&val),
                    ) {
                        resp.headers_mut().insert(hname, hval);
                    }
                }
                resp.headers_mut().insert(
                    "X-Idempotency-Status",
                    HeaderValue::from_static("cached"),
                );
                return resp;
            }
        }
    }

    // Try to acquire the processing lock
    if !store.acquire(&scoped_key).await {
        return (
            StatusCode::CONFLICT,
            axum::Json(serde_json::json!({
                "error": "Conflict",
                "message": "A request with this Idempotency-Key is already in progress."
            })),
        )
            .into_response();
    }

    // Execute the request
    let response = next.run(req).await;
    let status_code = response.status().as_u16();

    // Collect response headers to cache
    let mut cached_headers = Vec::new();
    for (k, v) in response.headers() {
        if let Ok(val_str) = v.to_str() {
            cached_headers.push((k.as_str().to_string(), val_str.to_string()));
        }
    }

    // Buffer response body bytes to cache and return
    let (parts, body) = response.into_parts();
    let body_bytes = match axum::body::to_bytes(body, 10 * 1024 * 1024).await {
        Ok(b) => b,
        Err(_) => {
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
        store.clear(&scoped_key).await;
        let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
        final_resp.headers_mut().insert(
            "X-Idempotency-Status",
            HeaderValue::from_static("bypassed"),
        );
        return final_resp;
    }

    // Store completed result for non-5xx responses (2xx, 3xx, 4xx)
    store
        .complete(
            &scoped_key,
            status_code,
            cached_headers,
            body_bytes.clone(),
        )
        .await;

    // Reconstruct response for caller
    let mut final_resp = Response::from_parts(parts, axum::body::Body::from(body_bytes));
    final_resp.headers_mut().insert(
        "X-Idempotency-Status",
        HeaderValue::from_static("saved"),
    );
    final_resp
}

#[cfg(test)]
mod tests {
    use super::*;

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
            IdempotencyRecord::Completed { status_code, body, .. } => {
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
        use axum::body::Body;
        use axum::routing::post;
        use axum::Router;
        use tower::ServiceExt;

        let store = IdempotencyStore::new();
        let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
        let c_clone = counter.clone();

        let app = Router::new()
            .route(
                "/pay",
                post(move || {
                    let c = c_clone.clone();
                    async move {
                        let count = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        axum::Json(serde_json::json!({ "count": count }))
                    }
                }),
            )
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store));

        // 1. Tenant 1 makes request with key "tx-123"
        let req1 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .header("X-Tenant-ID", "tenant-1")
            .body(Body::empty())
            .unwrap();
        let resp1 = app.clone().oneshot(req1).await.unwrap();
        assert_eq!(resp1.status(), StatusCode::OK);
        assert_eq!(
            resp1.headers().get("X-Idempotency-Status").unwrap(),
            "saved"
        );

        // 2. Tenant 2 makes request with SAME key "tx-123"
        // Under cross-tenant isolation, Tenant 2 MUST NOT receive Tenant 1's cached response!
        let req2 = Request::builder()
            .uri("/pay")
            .method("POST")
            .header("Idempotency-Key", "tx-123")
            .header("X-Tenant-ID", "tenant-2")
            .body(Body::empty())
            .unwrap();
        let resp2 = app.clone().oneshot(req2).await.unwrap();
        assert_eq!(resp2.status(), StatusCode::OK);
        // It was processed independently (saved, not cached from tenant 1)
        assert_eq!(
            resp2.headers().get("X-Idempotency-Status").unwrap(),
            "saved"
        );
        assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
