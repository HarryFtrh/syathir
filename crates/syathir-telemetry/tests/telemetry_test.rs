use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use axum::Router;
use std::sync::Arc;
use syathir_telemetry::{
    metrics_handler, metrics_middleware, request_id_middleware, MetricsRegistry, REQUEST_ID_HEADER,
};
use tower::ServiceExt;

#[tokio::test]
async fn test_request_id_generation_and_propagation() {
    let app = Router::new()
        .route("/ping", get(|| async { "pong" }))
        .layer(axum::middleware::from_fn(request_id_middleware));

    // Case 1: Without incoming X-Request-Id header (should generate new UUID)
    let req = Request::builder().uri("/ping").body(Body::empty()).unwrap();

    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);
    let gen_id = res.headers().get(REQUEST_ID_HEADER);
    assert!(gen_id.is_some());
    let id_str = gen_id.unwrap().to_str().unwrap();
    assert_eq!(id_str.len(), 36);

    // Case 2: With incoming X-Request-Id header (should preserve it)
    let req2 = Request::builder()
        .uri("/ping")
        .header(REQUEST_ID_HEADER, "custom-trace-12345")
        .body(Body::empty())
        .unwrap();

    let res2 = app.oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    assert_eq!(
        res2.headers()
            .get(REQUEST_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        "custom-trace-12345"
    );
}

#[tokio::test]
async fn test_prometheus_metrics_and_endpoint() {
    let registry = Arc::new(MetricsRegistry::new());

    let app = Router::new()
        .route("/api/hello", get(|| async { "hello world" }))
        .route("/metrics", get(metrics_handler))
        .layer(from_fn_with_state(registry.clone(), metrics_middleware))
        .with_state(registry.clone());

    // Hit the API endpoint
    let req = Request::builder()
        .uri("/api/hello")
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Allow tokio task to record metrics
    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;

    // Hit /metrics
    let metrics_req = Request::builder()
        .uri("/metrics")
        .body(Body::empty())
        .unwrap();
    let metrics_res = app.oneshot(metrics_req).await.unwrap();
    assert_eq!(metrics_res.status(), StatusCode::OK);

    let body_bytes = axum::body::to_bytes(metrics_res.into_body(), 10000)
        .await
        .unwrap();
    let body_str = String::from_utf8(body_bytes.to_vec()).unwrap();

    assert!(body_str
        .contains("http_requests_total{method=\"GET\",path=\"/api/hello\",status=\"200\"} 1"));
    assert!(body_str
        .contains("http_request_duration_seconds_count{method=\"GET\",path=\"/api/hello\"} 1"));
}
