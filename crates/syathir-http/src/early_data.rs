//! IETF RFC 8470 TLS 1.3 0-RTT Anti-Replay Protection.
//!
//! Complies with the official [RFC 8470](https://www.rfc-editor.org/rfc/rfc8470.html) specification.
//! When TLS 1.3 Early Data (0-RTT) is enabled on edge gateways (Cloudflare, Envoy, Nginx),
//! requests carry the `Early-Data: 1` header. State-modifying requests (POST, PUT, DELETE, PATCH)
//! sent in early data are vulnerable to network replay attacks.
//!
//! This middleware inspects `Early-Data: 1` and rejects non-safe HTTP methods with
//! `425 Too Early` and RFC 9457 Problem Details, prompting clients to safely retry after
//! the TLS handshake completes.

use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::convert::Infallible;

use crate::problem::ProblemDetails;

/// Standard IETF RFC 8470 Early-Data header name.
pub const HEADER_EARLY_DATA: &str = "early-data";

/// Inspect all `Early-Data` header occurrences (RFC 8470) and return `true` if ANY header
/// or comma-separated token equals `"1"` (prevents `Early-Data: 0` + proxy-appended `Early-Data: 1` bypass).
fn has_early_data_header(headers: &axum::http::HeaderMap) -> bool {
    headers.get_all(HEADER_EARLY_DATA).iter().any(|val| {
        val.to_str()
            .map(|s| s.split(',').any(|tok| tok.trim() == "1"))
            .unwrap_or(false)
    })
}

/// Extractor indicating whether the incoming request was transmitted via TLS 1.3 0-RTT early data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EarlyData(pub bool);

impl<S> FromRequestParts<S> for EarlyData
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> Result<Self, Self::Rejection> {
        Ok(Self(has_early_data_header(&parts.headers)))
    }
}

/// Axum middleware guarding state-modifying endpoints against TLS 1.3 0-RTT replay attacks.
pub async fn early_data_middleware(req: Request, next: Next) -> Response {
    if has_early_data_header(req.headers()) {
        let method = req.method();
        let is_safe = matches!(
            *method,
            Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
        );

        if !is_safe {
            let problem = ProblemDetails::new(StatusCode::TOO_EARLY, "Too Early")
                .r#type("https://syathir.dev/problems/too-early")
                .detail(
                    "State-modifying requests cannot be safely processed during TLS 1.3 0-RTT early data.",
                );
            return problem.into_response();
        }
    }

    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::routing::{get, post};
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_early_data_safe_get_allowed() {
        let app = Router::new()
            .route("/items", get(|| async { "items list" }))
            .layer(axum::middleware::from_fn(early_data_middleware));

        let req = axum::http::Request::builder()
            .uri("/items")
            .header(HEADER_EARLY_DATA, "1")
            .body(axum::body::Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn test_early_data_unsafe_post_rejected_with_425() {
        let app = Router::new()
            .route("/items", post(|| async { "item created" }))
            .layer(axum::middleware::from_fn(early_data_middleware));

        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/items")
            .header(HEADER_EARLY_DATA, "1")
            .body(axum::body::Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::TOO_EARLY);
        assert_eq!(
            res.headers().get("content-type").unwrap(),
            "application/problem+json"
        );
    }
}
