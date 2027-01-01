use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::limiter::driver::{LimiterDriver, RateLimitStatus};
use crate::limiter::manager::{FailurePolicy, Limiter, TieredLimiter};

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

fn rate_limiter_unavailable_response() -> Response {
    crate::problem::ProblemDetails::new(StatusCode::SERVICE_UNAVAILABLE, "Service Unavailable")
        .r#type(syathir_core::problem_type_uri("rate-limiter-unavailable"))
        .detail("Rate limiter backend is temporarily unavailable. Please retry later.")
        .extension("error", json!("Service Unavailable"))
        .extension(
            "message",
            json!("Rate limiter backend is temporarily unavailable."),
        )
        .with_api_envelope()
        .into_response()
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
        Err(e) => match &limiter.failure_policy {
            FailurePolicy::FailOpen => {
                tracing::error!(error = %e, "Rate limiter error; failing open");
                return next.run(req).await;
            }
            FailurePolicy::FailClosed => {
                tracing::error!(error = %e, "Rate limiter error; failing closed");
                return rate_limiter_unavailable_response();
            }
            FailurePolicy::FallbackMemory(mem) => {
                tracing::warn!(
                    error = %e,
                    "Rate limiter backend error; falling back to local in-memory limiter"
                );
                match mem.hit(&key, limiter.limit, limiter.window).await {
                    Ok(s) => s,
                    Err(mem_err) => {
                        tracing::error!(
                            error = %mem_err,
                            "Fallback in-memory rate limiter error; failing closed"
                        );
                        return rate_limiter_unavailable_response();
                    }
                }
            }
        },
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
        Err(e) => match &limiter.failure_policy {
            FailurePolicy::FailOpen => {
                tracing::error!(error = %e, "Tiered rate limiter error; failing open");
                return next.run(req).await;
            }
            FailurePolicy::FailClosed => {
                tracing::error!(error = %e, "Tiered rate limiter error; failing closed");
                return rate_limiter_unavailable_response();
            }
            FailurePolicy::FallbackMemory(mem) => {
                tracing::warn!(
                    error = %e,
                    "Tiered rate limiter backend error; falling back to local in-memory limiter"
                );
                match mem.hit(&tier.key, tier.limit, tier.window).await {
                    Ok(s) => s,
                    Err(mem_err) => {
                        tracing::error!(
                            error = %mem_err,
                            "Fallback in-memory tiered rate limiter error; failing closed"
                        );
                        return rate_limiter_unavailable_response();
                    }
                }
            }
        },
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

    struct FailingDriver;

    #[async_trait::async_trait]
    impl LimiterDriver for FailingDriver {
        async fn hit(
            &self,
            _key: &str,
            _limit: u64,
            _window: std::time::Duration,
        ) -> syathir_core::Result<RateLimitStatus> {
            Err(syathir_core::SyathirError::Internal(
                "simulated backend outage".into(),
            ))
        }

        async fn reset(&self, _key: &str) -> syathir_core::Result<()> {
            Err(syathir_core::SyathirError::Internal(
                "simulated backend outage".into(),
            ))
        }
    }

    #[tokio::test]
    async fn rate_limit_middleware_fail_closed_returns_503_json() {
        let limiter = Limiter::per_minute(5)
            .with_driver(std::sync::Arc::new(FailingDriver))
            .with_failure_policy(FailurePolicy::FailClosed);
        let app = Router::new()
            .route("/ping", get(|| async { "pong" }))
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                rate_limit_middleware,
            ));

        let res = app
            .oneshot(Request::builder().uri("/ping").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);
        let body = axum::body::to_bytes(res.into_body(), 16 * 1024)
            .await
            .unwrap();
        let val: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!(val["status"], 503);
    }

    #[tokio::test]
    async fn rate_limit_middleware_default_fallback_memory_enforces_limit() {
        let limiter = Limiter::per_minute(1)
            .by_header("x-client-id")
            .with_driver(std::sync::Arc::new(FailingDriver));
        let app = Router::new()
            .route("/ping", get(|| async { "pong" }))
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                rate_limit_middleware,
            ));

        let r1 = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/ping")
                    .header("x-client-id", "c1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);

        let r2 = app
            .oneshot(
                Request::builder()
                    .uri("/ping")
                    .header("x-client-id", "c1")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::TOO_MANY_REQUESTS);
    }

    #[tokio::test]
    async fn tiered_rate_limit_middleware_honors_fail_closed_and_fallback_memory() {
        let fail_closed = TieredLimiter::new(|_: &Request| RateLimitTier::per_minute("basic", 1))
            .with_driver(std::sync::Arc::new(FailingDriver))
            .with_failure_policy(FailurePolicy::FailClosed);
        let app_closed = Router::new().route("/data", get(|| async { "ok" })).layer(
            axum::middleware::from_fn_with_state(fail_closed, tiered_rate_limit_middleware),
        );
        let res = app_closed
            .oneshot(Request::builder().uri("/data").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::SERVICE_UNAVAILABLE);

        let fallback = TieredLimiter::new(|_: &Request| RateLimitTier::per_minute("basic", 1))
            .with_driver(std::sync::Arc::new(FailingDriver));
        let app_fallback = Router::new().route("/data", get(|| async { "ok" })).layer(
            axum::middleware::from_fn_with_state(fallback, tiered_rate_limit_middleware),
        );
        let r1 = app_fallback
            .clone()
            .oneshot(Request::builder().uri("/data").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r1.status(), StatusCode::OK);
        let r2 = app_fallback
            .oneshot(Request::builder().uri("/data").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(r2.status(), StatusCode::TOO_MANY_REQUESTS);
    }
}
