//! Axum middleware integration for Rate Limiter.

use axum::extract::{Request, State};
use axum::http::{header, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::limiter::manager::{Limiter, TieredLimiter};

/// Apply rate limiting as an Axum middleware function.
pub async fn rate_limit_middleware(
    State(limiter): State<Limiter>,
    req: Request,
    next: Next,
) -> Response {
    let key = (limiter.key_extractor)(&req);
    let status = match limiter.check(&key).await {
        Ok(s) => s,
        Err(e) => {
            // In case of limiter backend failure, fail-open or log error
            tracing::error!(error = %e, "Rate limiter error; failing open");
            return next.run(req).await;
        }
    };

    if !status.allowed {
        let body = json!({
            "success": false,
            "error": "Too Many Requests",
            "message": "Rate limit exceeded. Please try again later.",
            "retry_after": status.reset_after_secs
        })
        .to_string();

        let mut res = (StatusCode::TOO_MANY_REQUESTS, body).into_response();
        let headers = res.headers_mut();

        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-ratelimit-limit"),
            HeaderValue::from(status.limit),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-ratelimit-remaining"),
            HeaderValue::from(0),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-ratelimit-reset"),
            HeaderValue::from(status.reset_after_secs),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("retry-after"),
            HeaderValue::from(status.reset_after_secs),
        );

        return res;
    }

    let mut res = next.run(req).await;
    let headers = res.headers_mut();

    headers.insert(
        axum::http::header::HeaderName::from_static("x-ratelimit-limit"),
        HeaderValue::from(status.limit),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("x-ratelimit-remaining"),
        HeaderValue::from(status.remaining),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("x-ratelimit-reset"),
        HeaderValue::from(status.reset_after_secs),
    );

    res
}

/// Apply tiered dynamic rate limiting as an Axum middleware function.
pub async fn tiered_rate_limit_middleware(
    State(limiter): State<TieredLimiter>,
    req: Request,
    next: Next,
) -> Response {
    let tier = (limiter.resolver)(&req);
    let status = match limiter.check(&tier).await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "Tiered rate limiter error; failing open");
            return next.run(req).await;
        }
    };

    if !status.allowed {
        let body = json!({
            "success": false,
            "error": "Too Many Requests",
            "message": "Rate limit exceeded. Please try again later.",
            "retry_after": status.reset_after_secs
        })
        .to_string();

        let mut res = (StatusCode::TOO_MANY_REQUESTS, body).into_response();
        let headers = res.headers_mut();

        headers.insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("application/json"),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-ratelimit-limit"),
            HeaderValue::from(status.limit),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-ratelimit-remaining"),
            HeaderValue::from(0),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("x-ratelimit-reset"),
            HeaderValue::from(status.reset_after_secs),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("retry-after"),
            HeaderValue::from(status.reset_after_secs),
        );

        return res;
    }

    let mut res = next.run(req).await;
    let headers = res.headers_mut();

    headers.insert(
        axum::http::header::HeaderName::from_static("x-ratelimit-limit"),
        HeaderValue::from(status.limit),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("x-ratelimit-remaining"),
        HeaderValue::from(status.remaining),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("x-ratelimit-reset"),
        HeaderValue::from(status.reset_after_secs),
    );

    res
}
