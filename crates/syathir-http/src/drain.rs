use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::header::CONNECTION;
use axum::http::{HeaderValue, Version};
use axum::middleware::Next;
use axum::response::Response;

/// `ConnectionDrainState` type for drain.
#[derive(Debug, Clone, Default)]
pub struct ConnectionDrainState {
    draining: Arc<AtomicBool>,
}

impl ConnectionDrainState {
    pub fn new() -> Self {
        Self {
            draining: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn start_draining(&self) {
        self.draining.store(true, Ordering::SeqCst);
    }

    pub fn is_draining(&self) -> bool {
        self.draining.load(Ordering::SeqCst)
    }
}

pub async fn connection_drain_middleware(
    State(drain_state): State<ConnectionDrainState>,
    req: Request,
    next: Next,
) -> Response {
    let is_http1 = matches!(
        req.version(),
        Version::HTTP_09 | Version::HTTP_10 | Version::HTTP_11
    );
    let mut response = next.run(req).await;
    // RFC 9113 §8.2.2 forbids `Connection` header fields on HTTP/2+ responses.
    if is_http1 && drain_state.is_draining() {
        response
            .headers_mut()
            .insert(CONNECTION, HeaderValue::from_static("close"));
    }
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::StatusCode;
    use axum::routing::get;
    use axum::Router;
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

        let req = axum::http::Request::builder()
            .uri("/test")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert!(!res.headers().contains_key(CONNECTION));

        drain_state.start_draining();
        let req = axum::http::Request::builder()
            .uri("/test")
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers().get(CONNECTION).unwrap(), "close");

        // RFC 9113: HTTP/2 responses MUST NOT include `Connection: close`.
        let h2_req = axum::http::Request::builder()
            .version(Version::HTTP_2)
            .uri("/test")
            .body(axum::body::Body::empty())
            .unwrap();
        let h2_res = app.oneshot(h2_req).await.unwrap();
        assert_eq!(h2_res.status(), StatusCode::OK);
        assert!(!h2_res.headers().contains_key(CONNECTION));
    }
}
