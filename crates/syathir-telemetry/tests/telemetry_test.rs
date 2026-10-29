use axum::body::Body;
use axum::http::{Request, StatusCode};
use axum::middleware::from_fn_with_state;
use axum::routing::get;
use axum::Router;
use std::sync::Arc;
use syathir_telemetry::{
    metrics_handler, metrics_middleware, request_id_middleware, telescope_middleware,
    telescope_routes, MetricsRegistry, Telescope, REQUEST_ID_HEADER,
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

    let res2 = app.clone().oneshot(req2).await.unwrap();
    assert_eq!(res2.status(), StatusCode::OK);
    assert_eq!(
        res2.headers()
            .get(REQUEST_ID_HEADER)
            .unwrap()
            .to_str()
            .unwrap(),
        "custom-trace-12345"
    );

    // Case 3: With incoming W3C Trace Context (traceparent) and Baggage
    let req3 = Request::builder()
        .uri("/ping")
        .header(
            "traceparent",
            "00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01",
        )
        .header("tracestate", "congo=t61rcWkgMzE,rojo=00f067aa0ba902b7")
        .header("baggage", "userId=alice,role=admin")
        .body(Body::empty())
        .unwrap();

    let res3 = app.oneshot(req3).await.unwrap();
    assert_eq!(res3.status(), StatusCode::OK);

    // W3C Trace Context must preserve trace_id and generate a fresh hop span_id
    let res_tp = res3
        .headers()
        .get("traceparent")
        .expect("traceparent header must be emitted")
        .to_str()
        .unwrap();
    assert!(res_tp.starts_with("00-4bf92f3577b34da6a3ce929d0e0e4736-"));
    assert!(res_tp.ends_with("-01"));

    // Baggage must be propagated
    let res_baggage = res3
        .headers()
        .get("baggage")
        .expect("baggage header must be emitted")
        .to_str()
        .unwrap();
    assert!(res_baggage.contains("userId=alice"));
    assert!(res_baggage.contains("role=admin"));

    // Legacy x-request-id reflects trace_id
    let res_xreq = res3
        .headers()
        .get(REQUEST_ID_HEADER)
        .unwrap()
        .to_str()
        .unwrap();
    assert_eq!(res_xreq, "4bf92f3577b34da6a3ce929d0e0e4736");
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

#[tokio::test]
async fn test_telescope_dashboard_and_middleware() {
    let telescope = Arc::new(Telescope::default());

    let app = Router::new()
        .route("/api/users", get(|| async { "user-list" }))
        .merge(telescope_routes(telescope.clone()))
        .layer(from_fn_with_state(telescope.clone(), telescope_middleware));

    // Hit the user endpoint
    let req = Request::builder()
        .uri("/api/users")
        .header("authorization", "Bearer super-secret-key")
        .body(Body::empty())
        .unwrap();
    let res = app.clone().oneshot(req).await.unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    // Yield to allow background recorder task to record
    tokio::time::sleep(tokio::time::Duration::from_millis(50)).await;

    // Hit /__syathir/telescope dashboard HTML
    let dash_req = Request::builder()
        .uri("/__syathir/telescope")
        .body(Body::empty())
        .unwrap();
    let dash_res = app.clone().oneshot(dash_req).await.unwrap();
    assert_eq!(dash_res.status(), StatusCode::OK);
    let html_bytes = axum::body::to_bytes(dash_res.into_body(), 50000).await.unwrap();
    let html_str = String::from_utf8(html_bytes.to_vec()).unwrap();
    assert!(html_str.contains("Syathir Telescope"));
    assert!(html_str.contains("Real-Time Monolith Introspection Engine"));

    // Hit /__syathir/telescope/api/entries
    let api_req = Request::builder()
        .uri("/__syathir/telescope/api/entries")
        .body(Body::empty())
        .unwrap();
    let api_res = app.clone().oneshot(api_req).await.unwrap();
    assert_eq!(api_res.status(), StatusCode::OK);
    let api_bytes = axum::body::to_bytes(api_res.into_body(), 50000).await.unwrap();
    let api_str = String::from_utf8(api_bytes.to_vec()).unwrap();
    assert!(api_str.contains("/api/users"));
    // Verify token was redacted
    assert!(api_str.contains("[REDACTED]"));
    assert!(!api_str.contains("super-secret-key"));
}
