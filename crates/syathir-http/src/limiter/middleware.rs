use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::limiter::driver::RateLimitStatus;
use crate::limiter::manager::{Limiter, TieredLimiter};

fn insert_rate_limit_headers(
    headers: &mut axum::http::HeaderMap,
    status: &RateLimitStatus,
    remaining: u64,
    include_retry_after: bool,
) {
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-limit"),
        HeaderValue::from(status.limit),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-remaining"),
        HeaderValue::from(remaining),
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
    if include_retry_after {
        headers.insert(
            axum::http::header::HeaderName::from_static("retry-after"),
            HeaderValue::from(status.reset_after_secs),
        );
    }
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-limit"),
        HeaderValue::from(status.limit),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-remaining"),
        HeaderValue::from(remaining),
    );
    headers.insert(
        axum::http::header::HeaderName::from_static("ratelimit-reset"),
        HeaderValue::from(status.reset_after_secs),
    );
}

fn rate_limit_exceeded_response(status: &RateLimitStatus) -> Response {
    let problem = crate::problem::ProblemDetails::new(
        StatusCode::TOO_MANY_REQUESTS,
        "Too Many Requests",
    )
    .r#type(syathir_core::problem_type_uri("rate-limit-exceeded"))
    .detail("Rate limit quota exceeded. Please wait before retrying.")
    .extension("retry_after", json!(status.reset_after_secs))
    .extension("limit", json!(status.limit))
    .extension("error", json!("Too Many Requests"))
    .extension("message", json!("Rate limit exceeded. Please try again later."))
    .with_api_envelope();

    let mut res = problem.into_response();
    insert_rate_limit_headers(res.headers_mut(), status, 0, true);
    res
}

pub async fn rate_limit_middleware(
    State(limiter): State<Limiter>,
    req: Request,
    next: Next,
) -> Response {
    let key = (limiter.key_extractor)(&req);
    let status = match limiter.check(&key).await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "Rate limiter error; failing open");
            return next.run(req).await;
        }
    };

    if !status.allowed {
        return rate_limit_exceeded_response(&status);
    }

    let mut res = next.run(req).await;
    if !res.headers().contains_key("ratelimit-limit") {
        insert_rate_limit_headers(res.headers_mut(), &status, status.remaining, false);
    }
    res
}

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
        return rate_limit_exceeded_response(&status);
    }

    let mut res = next.run(req).await;
    if !res.headers().contains_key("ratelimit-limit") {
        insert_rate_limit_headers(res.headers_mut(), &status, status.remaining, false);
    }
    res
}
