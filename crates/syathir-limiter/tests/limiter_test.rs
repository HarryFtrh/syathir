use axum::body::Body;
use axum::extract::Request;
use axum::http::StatusCode;
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use axum::Router;
use std::time::Duration;
use syathir_limiter::{
    rate_limit_middleware, tiered_rate_limit_middleware, Limiter, RateLimitTier, TieredLimiter,
};
use tower::ServiceExt;

#[tokio::test]
async fn test_limiter_memory_sliding_window_rejection() {
    let limiter = Limiter::new(3, Duration::from_secs(10)).by_ip();

    let app = Router::new()
        .route("/sensitive", get(|| async { "sensitive data" }))
        .layer(from_fn_with_state(limiter.clone(), rate_limit_middleware));

    let proxy_peer = axum::extract::ConnectInfo(std::net::SocketAddr::from(([127, 0, 0, 1], 8080)));

    // Request 1: OK (remaining 2)
    let req1 = Request::builder()
        .uri("/sensitive")
        .header("x-forwarded-for", "203.0.113.1")
        .extension(proxy_peer)
        .body(Body::empty())
        .unwrap();
    let res1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(res1.status(), StatusCode::OK);
    assert_eq!(
        res1.headers()
            .get("x-ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "2"
    );

    // Request 2: OK (remaining 1)
    let req2 = Request::builder()
        .uri("/sensitive")
        .header("x-forwarded-for", "203.0.113.1")
        .extension(proxy_peer)
        .body(Body::empty())
        .unwrap();
    let res2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    assert_eq!(
        res2.headers()
            .get("x-ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "1"
    );

    // Request 3: OK (remaining 0)
    let req3 = Request::builder()
        .uri("/sensitive")
        .header("x-forwarded-for", "203.0.113.1")
        .extension(proxy_peer)
        .body(Body::empty())
        .unwrap();
    let res3 = app.clone().oneshot(req3).await.unwrap();
    assert_eq!(res3.status(), StatusCode::OK);
    assert_eq!(
        res3.headers()
            .get("x-ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "0"
    );

    // Request 4: Too Many Requests (429)
    let req4 = Request::builder()
        .uri("/sensitive")
        .header("x-forwarded-for", "203.0.113.1")
        .extension(proxy_peer)
        .body(Body::empty())
        .unwrap();
    let res4 = app.clone().oneshot(req4).await.unwrap();
    assert_eq!(res4.status(), StatusCode::TOO_MANY_REQUESTS);
    let retry_after: u64 = res4
        .headers()
        .get("retry-after")
        .unwrap()
        .to_str()
        .unwrap()
        .parse()
        .unwrap();
    assert!((1..=10).contains(&retry_after));

    // Different IP via trusted proxy: still OK!
    let req_other = Request::builder()
        .uri("/sensitive")
        .header("x-forwarded-for", "203.0.113.2")
        .extension(proxy_peer)
        .body(Body::empty())
        .unwrap();
    let res_other = app.oneshot(req_other).await.unwrap();
    assert_eq!(res_other.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_limiter_custom_key_extractor() {
    let limiter = Limiter::per_minute(2).by_header("x-api-key");

    let status1 = limiter.check("key-abc").await.unwrap();
    assert!(status1.allowed);
    assert_eq!(status1.remaining, 1);

    let status2 = limiter.check("key-abc").await.unwrap();
    assert!(status2.allowed);
    assert_eq!(status2.remaining, 0);

    let status3 = limiter.check("key-abc").await.unwrap();
    assert!(!status3.allowed);
    assert_eq!(status3.remaining, 0);

    // Manual reset
    limiter.reset("key-abc").await.unwrap();
    let status4 = limiter.check("key-abc").await.unwrap();
    assert!(status4.allowed);
    assert_eq!(status4.remaining, 1);
}

#[tokio::test]
async fn test_memory_limiter_reset_after_tracks_oldest_timestamp() {
    let limiter = Limiter::new(2, Duration::from_secs(5));
    let s1 = limiter.check("client-1").await.unwrap();
    assert!(s1.allowed);
    assert_eq!(s1.reset_after_secs, 5);

    tokio::time::sleep(Duration::from_millis(1200)).await;
    let s2 = limiter.check("client-1").await.unwrap();
    assert!(s2.allowed);
    // Oldest hit was ~1.2s ago in a 5s window -> reset_after_secs should be <= 4
    assert!(s2.reset_after_secs <= 4);
}

#[tokio::test]
async fn test_tiered_rate_limit_middleware() {
    // Premium users get 5 requests / min, standard gets 2, guest gets 1
    let tiered_limiter = TieredLimiter::new(|req: &Request| {
        let auth = req
            .headers()
            .get("authorization")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("guest");

        if auth.starts_with("Bearer premium-") {
            RateLimitTier::per_minute(format!("tier:{auth}"), 5)
        } else if auth.starts_with("Bearer user-") {
            RateLimitTier::per_minute(format!("tier:{auth}"), 2)
        } else {
            RateLimitTier::per_minute("tier:guest", 1)
        }
    });

    let app = Router::new()
        .route("/api/resource", get(|| async { "resource" }))
        .layer(from_fn_with_state(
            tiered_limiter.clone(),
            tiered_rate_limit_middleware,
        ));

    // Guest request 1: OK
    let req1 = Request::builder()
        .uri("/api/resource")
        .body(Body::empty())
        .unwrap();
    let res1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(res1.status(), StatusCode::OK);

    // Guest request 2: 429
    let req2 = Request::builder()
        .uri("/api/resource")
        .body(Body::empty())
        .unwrap();
    let res2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::TOO_MANY_REQUESTS);

    // Standard user request 1: OK
    let req_u1 = Request::builder()
        .uri("/api/resource")
        .header("authorization", "Bearer user-123")
        .body(Body::empty())
        .unwrap();
    let res_u1 = app.clone().oneshot(req_u1).await.unwrap();
    assert_eq!(res_u1.status(), StatusCode::OK);

    // Standard user request 2: OK
    let req_u2 = Request::builder()
        .uri("/api/resource")
        .header("authorization", "Bearer user-123")
        .body(Body::empty())
        .unwrap();
    let res_u2 = app.clone().oneshot(req_u2).await.unwrap();
    assert_eq!(res_u2.status(), StatusCode::OK);

    // Standard user request 3: 429
    let req_u3 = Request::builder()
        .uri("/api/resource")
        .header("authorization", "Bearer user-123")
        .body(Body::empty())
        .unwrap();
    let res_u3 = app.clone().oneshot(req_u3).await.unwrap();
    assert_eq!(res_u3.status(), StatusCode::TOO_MANY_REQUESTS);

    // Premium user request 1: OK with limit = 5
    let req_p1 = Request::builder()
        .uri("/api/resource")
        .header("authorization", "Bearer premium-999")
        .body(Body::empty())
        .unwrap();
    let res_p1 = app.clone().oneshot(req_p1).await.unwrap();
    assert_eq!(res_p1.status(), StatusCode::OK);
    assert_eq!(
        res_p1
            .headers()
            .get("x-ratelimit-limit")
            .unwrap()
            .to_str()
            .unwrap(),
        "5"
    );
    assert_eq!(
        res_p1
            .headers()
            .get("x-ratelimit-remaining")
            .unwrap()
            .to_str()
            .unwrap(),
        "4"
    );
}

#[tokio::test]
async fn test_limiter_by_header() {
    let limiter = Limiter::new(2, Duration::from_secs(10)).by_header("x-api-key");
    let app = Router::new()
        .route("/api/data", get(|| async { "data" }))
        .layer(from_fn_with_state(limiter, rate_limit_middleware));

    // Client with api-key-A (request 1: OK)
    let req1 = Request::builder()
        .uri("/api/data")
        .header("x-api-key", "key-A")
        .body(Body::empty())
        .unwrap();
    let res1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(res1.status(), StatusCode::OK);

    // Client with api-key-A (request 2: OK)
    let req2 = Request::builder()
        .uri("/api/data")
        .header("x-api-key", "key-A")
        .body(Body::empty())
        .unwrap();
    let res2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);

    // Client with api-key-A (request 3: 429)
    let req3 = Request::builder()
        .uri("/api/data")
        .header("x-api-key", "key-A")
        .body(Body::empty())
        .unwrap();
    let res3 = app.clone().oneshot(req3).await.unwrap();
    assert_eq!(res3.status(), StatusCode::TOO_MANY_REQUESTS);

    // Client with different api-key-B: OK!
    let req_b = Request::builder()
        .uri("/api/data")
        .header("x-api-key", "key-B")
        .body(Body::empty())
        .unwrap();
    let res_b = app.clone().oneshot(req_b).await.unwrap();
    assert_eq!(res_b.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_limiter_by_key_closure() {
    let limiter = Limiter::new(1, Duration::from_secs(5))
        .by_key(|req| {
            req.headers()
                .get("x-tenant")
                .and_then(|h| h.to_str().ok())
                .unwrap_or("public")
                .to_string()
        });

    let app = Router::new()
        .route("/tenant-data", get(|| async { "tenant data" }))
        .layer(from_fn_with_state(limiter, rate_limit_middleware));

    let req1 = Request::builder()
        .uri("/tenant-data")
        .header("x-tenant", "corp-1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(req1).await.unwrap().status(), StatusCode::OK);

    let req2 = Request::builder()
        .uri("/tenant-data")
        .header("x-tenant", "corp-1")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(req2).await.unwrap().status(), StatusCode::TOO_MANY_REQUESTS);

    // Different tenant is unaffected
    let req_corp2 = Request::builder()
        .uri("/tenant-data")
        .header("x-tenant", "corp-2")
        .body(Body::empty())
        .unwrap();
    assert_eq!(app.clone().oneshot(req_corp2).await.unwrap().status(), StatusCode::OK);
}

#[tokio::test]
async fn test_limiter_rate_limit_headers_format() {
    let limiter = Limiter::new(10, Duration::from_secs(60)).by_ip();
    let app = Router::new()
        .route("/ping", get(|| async { "pong" }))
        .layer(from_fn_with_state(limiter, rate_limit_middleware));

    let req = Request::builder()
        .uri("/ping")
        .body(Body::empty())
        .unwrap();
    let res = app.oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    assert_eq!(res.headers().get("x-ratelimit-limit").unwrap(), "10");
    assert_eq!(res.headers().get("x-ratelimit-remaining").unwrap(), "9");
    assert!(res.headers().get("x-ratelimit-reset").is_some());
}


