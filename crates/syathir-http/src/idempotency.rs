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

/// Middleware that inspects `Idempotency-Key` or `X-Idempotency-Key` headers.
pub async fn idempotency_middleware(
    store: IdempotencyStore,
    req: Request,
    next: Next,
) -> Response {
    let key = req
        .headers()
        .get("Idempotency-Key")
        .or_else(|| req.headers().get("X-Idempotency-Key"))
        .and_then(|v| v.to_str().ok())
        .map(|s| s.to_string());

    let Some(idempotency_key) = key else {
        // No idempotency header present; pass through normally
        return next.run(req).await;
    };

    // Check existing state
    if let Some(existing) = store.get(&idempotency_key).await {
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
    if !store.acquire(&idempotency_key).await {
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
            store.clear(&idempotency_key).await;
            return (
                StatusCode::INTERNAL_SERVER_ERROR,
                "Failed to buffer response body for idempotency",
            )
                .into_response();
        }
    };

    // Do not cache transient server errors (5xx); clear the key so client can retry
    if (500..=599).contains(&status_code) {
        store.clear(&idempotency_key).await;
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
            &idempotency_key,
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
}
