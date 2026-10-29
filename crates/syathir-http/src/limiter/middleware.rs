//! Axum middleware integration for Rate Limiter.

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode};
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
        let problem = crate::problem::ProblemDetails::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Too Many Requests",
        )
        .r#type("https://syathir.dev/problems/rate-limit-exceeded")
        .detail("Rate limit quota exceeded. Please wait before retrying.")
        .extension("retry_after", json!(status.reset_after_secs))
        .extension("limit", json!(status.limit))
        .extension("error", json!("Too Many Requests"))
        .extension("message", json!("Rate limit exceeded. Please try again later."));

        let mut res = problem.into_response();
        let headers = res.headers_mut();

        // IETF RateLimit Headers (draft-ietf-httpapi-ratelimit-headers)
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-limit"),
            HeaderValue::from(status.limit),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-remaining"),
            HeaderValue::from(0),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-reset"),
            HeaderValue::from(status.reset_after_secs),
        );
        let policy_str = format!("{};w={}", status.limit, status.reset_after_secs);
        if let Ok(p_val) = HeaderValue::from_str(&policy_str) {
            headers.insert(
                axum::http::header::HeaderName::from_static("ratelimit-policy"),
                p_val,
            );
        }

        // Standard Retry-After (RFC 9110)
        headers.insert(
            axum::http::header::HeaderName::from_static("retry-after"),
            HeaderValue::from(status.reset_after_secs),
        );

        // Legacy X-RateLimit headers (backward compatibility)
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

        return res;
    }

    let mut res = next.run(req).await;
    let headers = res.headers_mut();

    // IETF RateLimit Headers
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-limit"),
        HeaderValue::from(status.limit),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-remaining"),
        HeaderValue::from(status.remaining),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-reset"),
        HeaderValue::from(status.reset_after_secs),
    );
    let policy_str = format!("{};w={}", status.limit, status.reset_after_secs);
    if let Ok(p_val) = HeaderValue::from_str(&policy_str) {
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-policy"),
            p_val,
        );
    }

    // Legacy headers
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
        let problem = crate::problem::ProblemDetails::new(
            StatusCode::TOO_MANY_REQUESTS,
            "Too Many Requests",
        )
        .r#type("https://syathir.dev/problems/rate-limit-exceeded")
        .detail("Rate limit quota exceeded. Please wait before retrying.")
        .extension("retry_after", json!(status.reset_after_secs))
        .extension("limit", json!(status.limit))
        .extension("error", json!("Too Many Requests"))
        .extension("message", json!("Rate limit exceeded. Please try again later."));

        let mut res = problem.into_response();
        let headers = res.headers_mut();

        // IETF RateLimit Headers (draft-ietf-httpapi-ratelimit-headers)
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-limit"),
            HeaderValue::from(status.limit),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-remaining"),
            HeaderValue::from(0),
        );
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-reset"),
            HeaderValue::from(status.reset_after_secs),
        );
        let policy_str = format!("{};w={}", status.limit, status.reset_after_secs);
        if let Ok(p_val) = HeaderValue::from_str(&policy_str) {
            headers.insert(
                axum::http::header::HeaderName::from_static("ratelimit-policy"),
                p_val,
            );
        }

        // Standard Retry-After (RFC 9110)
        headers.insert(
            axum::http::header::HeaderName::from_static("retry-after"),
            HeaderValue::from(status.reset_after_secs),
        );

        // Legacy X-RateLimit headers (backward compatibility)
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

        return res;
    }

    let mut res = next.run(req).await;
    let headers = res.headers_mut();

    // IETF RateLimit Headers
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-limit"),
        HeaderValue::from(status.limit),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-remaining"),
        HeaderValue::from(status.remaining),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-reset"),
        HeaderValue::from(status.reset_after_secs),
    );
    let policy_str = format!("{};w={}", status.limit, status.reset_after_secs);
    if let Ok(p_val) = HeaderValue::from_str(&policy_str) {
        headers.insert(
            axum::http::header::HeaderName::from_static("ratelimit-policy"),
            p_val,
        );
    }

    // Legacy headers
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
