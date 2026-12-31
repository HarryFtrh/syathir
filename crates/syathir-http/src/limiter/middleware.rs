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
    window_secs: u64,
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
    let policy_str = format!("{};w={}", status.limit, window_secs.max(1));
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
}

fn rate_limit_exceeded_response(status: &RateLimitStatus, window_secs: u64) -> Response {
    let problem =
        crate::problem::ProblemDetails::new(StatusCode::TOO_MANY_REQUESTS, "Too Many Requests")
            .r#type(syathir_core::problem_type_uri("rate-limit-exceeded"))
            .detail("Rate limit quota exceeded. Please wait before retrying.")
            .extension("retry_after", json!(status.reset_after_secs))
            .extension("limit", json!(status.limit))
            .extension("error", json!("Too Many Requests"))
            .extension(
                "message",
                json!("Rate limit exceeded. Please try again later."),
            )
            .with_api_envelope();

    let mut res = problem.into_response();
    insert_rate_limit_headers(res.headers_mut(), status, window_secs, 0, true);
    res
}

fn is_health_probe_path(path: &str) -> bool {
    matches!(
        path,
        "/health" | "/healthz" | "/live" | "/ready" | "/readyz" | "/health/live" | "/health/ready"
    )
}

pub async fn rate_limit_middleware(
    State(limiter): State<Limiter>,
    req: Request,
    next: Next,
) -> Response {
    if is_health_probe_path(req.uri().path()) {
        return next.run(req).await;
    }
    let key = (limiter.key_extractor)(&req);
    let window_secs = limiter.window.as_secs().max(1);
    let status = match limiter.check(&key).await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "Rate limiter error; failing open");
            return next.run(req).await;
        }
    };

    if !status.allowed {
        return rate_limit_exceeded_response(&status, window_secs);
    }

    let mut res = next.run(req).await;
    if !res.headers().contains_key("ratelimit-limit") {
        insert_rate_limit_headers(
            res.headers_mut(),
            &status,
            window_secs,
            status.remaining,
            false,
        );
    }
    res
}

pub async fn tiered_rate_limit_middleware(
    State(limiter): State<TieredLimiter>,
    req: Request,
    next: Next,
) -> Response {
    if is_health_probe_path(req.uri().path()) {
        return next.run(req).await;
    }
    let tier = (limiter.resolver)(&req);
    let window_secs = tier.window.as_secs().max(1);
    let status = match limiter.check(&tier).await {
        Ok(s) => s,
        Err(e) => {
            tracing::error!(error = %e, "Tiered rate limiter error; failing open");
            return next.run(req).await;
        }
    };

    if !status.allowed {
        return rate_limit_exceeded_response(&status, window_secs);
    }

    let mut res = next.run(req).await;
    if !res.headers().contains_key("ratelimit-limit") {
        insert_rate_limit_headers(
            res.headers_mut(),
            &status,
            window_secs,
            status.remaining,
            false,
        );
    }
    res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::limiter::manager::RateLimitTier;
    use axum::body::Body;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn rate_limit_middleware_returns_429_with_retry_after_and_ratelimit_headers() {
        let limiter = Limiter::per_minute(2).by_header("x-client-id");
        let app = Router::new()
            .route("/ping", get(|| async { "pong" }))
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                rate_limit_middleware,
            ));

        // 1st request: allowed, remaining = 1, no retry-after
        let req1 = Request::builder()
            .uri("/ping")
            .header("x-client-id", "c1")
            .body(Body::empty())
            .unwrap();
        let res1 = app.clone().oneshot(req1).await.unwrap();
        assert_eq!(res1.status(), StatusCode::OK);
        assert_eq!(res1.headers().get("ratelimit-limit").unwrap(), "2");
        assert_eq!(res1.headers().get("ratelimit-remaining").unwrap(), "1");
        assert!(res1.headers().contains_key("ratelimit-reset"));
        assert!(res1.headers().contains_key("ratelimit-policy"));
        assert!(!res1.headers().contains_key("retry-after"));

        // 2nd request: allowed, remaining = 0
        let req2 = Request::builder()
            .uri("/ping")
            .header("x-client-id", "c1")
            .body(Body::empty())
            .unwrap();
        let res2 = app.clone().oneshot(req2).await.unwrap();
        assert_eq!(res2.status(), StatusCode::OK);
        assert_eq!(res2.headers().get("ratelimit-remaining").unwrap(), "0");

        // 3rd request: HTTP 429 + retry-after + ratelimit headers
        let req3 = Request::builder()
            .uri("/ping")
            .header("x-client-id", "c1")
            .body(Body::empty())
            .unwrap();
        let res3 = app.clone().oneshot(req3).await.unwrap();
        assert_eq!(res3.status(), StatusCode::TOO_MANY_REQUESTS);
        assert_eq!(res3.headers().get("ratelimit-limit").unwrap(), "2");
        assert_eq!(res3.headers().get("ratelimit-remaining").unwrap(), "0");
        assert!(res3.headers().contains_key("ratelimit-reset"));
        assert!(res3.headers().contains_key("ratelimit-policy"));
        let retry_after: u64 = res3
            .headers()
            .get("retry-after")
            .unwrap()
            .to_str()
            .unwrap()
            .parse()
            .unwrap();
        assert!(retry_after >= 1);
    }

    #[tokio::test]
    async fn tiered_rate_limit_middleware_enforces_per_tier_429_and_headers() {
        let tiered = TieredLimiter::new(|req: &Request| {
            let tier = req
                .headers()
                .get("x-tier")
                .and_then(|v| v.to_str().ok())
                .unwrap_or("basic");
            match tier {
                "vip" => RateLimitTier::per_minute("vip", 2),
                _ => RateLimitTier::per_minute("basic", 1),
            }
        });
        let app = Router::new().route("/data", get(|| async { "ok" })).layer(
            axum::middleware::from_fn_with_state(tiered, tiered_rate_limit_middleware),
        );

        // basic tier: 1 allowed, 2nd returns 429 with retry-after
        let r1 = app
            .clone()
            .oneshot(Request::builder().uri("/data").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        assert_eq!(r1.headers().get("ratelimit-limit").unwrap(), "1");
        assert_eq!(r1.headers().get("ratelimit-remaining").unwrap(), "0");

        let r2 = app
            .clone()
            .oneshot(Request::builder().uri("/data").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::TOO_MANY_REQUESTS);
        assert!(r2.headers().contains_key("retry-after"));
        assert_eq!(r2.headers().get("ratelimit-limit").unwrap(), "1");

        // vip tier still allowed with limit 2
        let r3 = app
            .oneshot(
                Request::builder()
                    .uri("/data")
                    .header("x-tier", "vip")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r3.status(), StatusCode::OK);
        assert_eq!(r3.headers().get("ratelimit-limit").unwrap(), "2");
        assert_eq!(r3.headers().get("ratelimit-remaining").unwrap(), "1");
    }
}
