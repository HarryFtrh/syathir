//! Graceful connection draining for cloud-native Kubernetes pod termination.
//!
//! When a Kubernetes pod receives `SIGTERM`, ingress controllers and ALBs need time to update
//! routing tables. By signaling `Connection: close` on in-flight responses during termination drain,
//! clients and proxies gracefully close keep-alive TCP sockets instead of sending new HTTP requests
//! into a dying pod, eliminating rolling-update HTTP 502 Bad Gateway errors.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::CONNECTION;
use axum::http::HeaderValue;
use axum::middleware::Next;
use axum::response::Response;

/// Connection drain coordinator tracking application termination state.
#[derive(Debug, Clone, Default)]
pub struct ConnectionDrainState {
    draining: Arc<AtomicBool>,
}

impl ConnectionDrainState {
    /// Create a new connection drain state tracker (defaults to non-draining).
    pub fn new() -> Self {
        Self {
            draining: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Mark the server as actively draining connections (e.g. when SIGTERM is received).
    pub fn start_draining(&self) {
        self.draining.store(true, Ordering::SeqCst);
    }

    /// Check if the server is actively draining connections.
    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }
}

/// Middleware that inspects [`ConnectionDrainState`] and attaches `Connection: close` if draining.
pub async fn connection_drain_middleware(
    State(drain_state): State<ConnectionDrainState>,
    req: Request,
    next: Next,
) -> Response {
    let is_draining = drain_state.is_draining();
    let mut response = next.run(req).await;
    if is_draining {
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::get;
    use axum::Router;
    use axum::http::StatusCode;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_drain_middleware() {
        let drain_state = ConnectionDrainState::new();

        let app = Router::new()
            .route("/test", get(|| async { (StatusCode::OK, "hello") }))
            .layer(axum::middleware::from_fn_with_state(
                drain_state.clone(),
                connection_drain_middleware,
            ));

        // 1. Normal state: no Connection: close
        let req = axum::http::Request::builder()
            .uri("/test")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(CONNECTION));

        // 2. Draining state: Connection: close attached
        drain_state.start_draining();
        let req = axum::http::Request::builder()
            .uri("/test")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers().get(CONNECTION).unwrap(), "close");
    }
}
