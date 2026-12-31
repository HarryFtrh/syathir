use axum::extract::{FromRequestParts, Request};
use axum::http::request::Parts;
use axum::http::{Method, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use std::convert::Infallible;

use crate::problem::ProblemDetails;

pub const HEADER_EARLY_DATA: &str = "early-data";

fn trim_ascii_bytes(mut bytes: &[u8]) -> &[u8] {
    while let Some((first, rest)) = bytes.split_first() {
        if first.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    while let Some((last, rest)) = bytes.split_last() {
        if last.is_ascii_whitespace() {
            bytes = rest;
        } else {
            break;
        }
    }
    bytes
}

fn has_early_data_header(headers: &axum::http::HeaderMap) -> bool {
    headers.get_all(HEADER_EARLY_DATA).iter().any(|val| {
        val.as_bytes()
            .split(|&b| b == b',')
            .any(|tok| trim_ascii_bytes(tok) == b"1")
    })
}

/// `EarlyData` type for early data.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct EarlyData(pub bool);

impl<S> FromRequestParts<S> for EarlyData
where
    S: Send + Sync,
{
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        Ok(Self(has_early_data_header(&parts.headers)))
    }
}

pub async fn early_data_middleware(req: Request, next: Next) -> Response {
    if has_early_data_header(req.headers()) {
        let method = req.method();
        let is_safe = matches!(
            *method,
            Method::GET | Method::HEAD | Method::OPTIONS | Method::TRACE
        );

        if !is_safe {
            let problem = ProblemDetails::new(StatusCode::TOO_EARLY, "Too Early")
                .r#type(syathir_core::problem_type_uri("too-early"))
                .detail(
                    "State-modifying requests cannot be safely processed during TLS 1.3 0-RTT early data.",
                )
                .with_api_envelope();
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

    #[tokio::test]
    async fn test_early_data_non_ascii_obs_text_does_not_fail_open() {
        let app = Router::new()
            .route("/items", post(|| async { "item created" }))
            .layer(axum::middleware::from_fn(early_data_middleware));

        let val = axum::http::HeaderValue::from_bytes(b"\x80, 1").unwrap();
        let req = axum::http::Request::builder()
            .method("POST")
            .uri("/items")
            .header(HEADER_EARLY_DATA, val)
            .body(axum::body::Body::empty())
            .unwrap();

        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::TOO_EARLY);
    }
}
