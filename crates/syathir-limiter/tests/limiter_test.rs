use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use axum::Router;
use std::time::Duration;
use syathir_limiter::{rate_limit_middleware, Limiter};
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

