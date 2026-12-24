use std::sync::Arc;

use axum::body::Bytes;
use axum::extract::Request;
use axum::http::{HeaderValue, StatusCode};
use axum::response::IntoResponse;

use super::*;
use crate::scope::ScopeMarker;

#[tokio::test]
async fn test_idempotency_store_lifecycle() {
    let store = IdempotencyStore::new();

    assert!(store.acquire("key-1").await);

    assert!(!store.acquire("key-1").await);

    store
        .complete(
            "key-1",
            StatusCode::OK.as_u16(),
            vec![("content-type".into(), "application/json".into())],
            Bytes::from_static(b"{\"status\":\"ok\"}"),
        )
        .await;

    let rec = store.get("key-1").await.unwrap();
    match rec {
        IdempotencyRecord::Completed {
            status_code, body, ..
        } => {
            assert_eq!(status_code, 200);
            assert_eq!(body, Bytes::from_static(b"{\"status\":\"ok\"}"));
        }
        _ => panic!("Expected Completed record"),
    }

    store.clear("key-1").await;
    assert!(store.acquire("key-1").await);
}

#[tokio::test]
async fn test_idempotency_cross_tenant_isolation() {
    use crate::scope::{IsolationScopes, ScopeContext, TenantScope};
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new();
    let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));

    let make_app = |tenant_id: &'static str| {
        let c = counter.clone();
        let store = store.clone();
        let mut iso = IsolationScopes::default();
        iso.push(TenantScope::SCOPE_NAME, tenant_id);
        Router::new()
            .route(
                "/pay",
                post(move || {
                    let c = c.clone();
                    async move {
                        let count = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        axum::Json(serde_json::json!({ "count": count }))
                    }
                }),
            )
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store))
            .layer(axum::Extension(ScopeContext::<TenantScope>::new(tenant_id)))
            .layer(axum::Extension(iso))
    };

    let app1 = make_app("tenant-1");
    let app2 = make_app("tenant-2");

    let req1 = Request::builder()
        .uri("/pay")
        .method("POST")
        .header("Idempotency-Key", "tx-123")
        .body(Body::empty())
        .unwrap();
    let resp1 = app1.oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    assert_eq!(resp1.headers().get("Idempotency-Status").unwrap(), "saved");

    let req2 = Request::builder()
        .uri("/pay")
        .method("POST")
        .header("Idempotency-Key", "tx-123")
        .body(Body::empty())
        .unwrap();
    let resp2 = app2.oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(resp2.headers().get("Idempotency-Status").unwrap(), "saved");
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn test_idempotency_cross_branch_isolation() {
    use crate::scope::{IsolationScopes, LocationScope, ScopeContext, TenantScope};
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new();
    let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));

    let make_app = |location_id: &'static str| {
        let c = counter.clone();
        let store = store.clone();
        let mut iso = IsolationScopes::default();
        iso.push(TenantScope::SCOPE_NAME, "tenant-1");
        iso.push(LocationScope::SCOPE_NAME, location_id);
        Router::new()
            .route(
                "/order",
                post(move || {
                    let c = c.clone();
                    async move {
                        let count = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        axum::Json(serde_json::json!({ "count": count }))
                    }
                }),
            )
            .layer(axum::middleware::from_fn(idempotency_middleware))
            .layer(axum::Extension(store))
            .layer(axum::Extension(ScopeContext::<TenantScope>::new(
                "tenant-1",
            )))
            .layer(axum::Extension(ScopeContext::<LocationScope>::new(
                location_id,
            )))
            .layer(axum::Extension(iso))
    };

    let app_branch_a = make_app("branch-a");
    let app_branch_b = make_app("branch-b");

    let req1 = Request::builder()
        .uri("/order")
        .method("POST")
        .header("Idempotency-Key", "inv-001")
        .body(Body::empty())
        .unwrap();
    let resp1 = app_branch_a.oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);

    let req2 = Request::builder()
        .uri("/order")
        .method("POST")
        .header("Idempotency-Key", "inv-001")
        .body(Body::empty())
        .unwrap();
    let resp2 = app_branch_b.oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(resp2.headers().get("Idempotency-Status").unwrap(), "saved");
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
}

#[tokio::test]
async fn test_idempotency_ttl_expiration() {
    let store = IdempotencyStore::with_ttl(std::time::Duration::from_millis(50));
    assert!(store.acquire("temp-key").await);
    store
        .complete("temp-key", 200, vec![], Bytes::from_static(b"done"))
        .await;

    assert!(store.get("temp-key").await.is_some());
    tokio::time::sleep(std::time::Duration::from_millis(60)).await;

    assert!(store.get("temp-key").await.is_none());

    assert!(store.acquire("temp-key").await);
}

#[tokio::test]
async fn test_idempotency_key_reuse_with_different_payload_returns_422() {
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new();
    let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let c = counter.clone();
    let app = Router::new()
        .route(
            "/charge",
            post(move || {
                let c = c.clone();
                async move {
                    c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    axum::Json(serde_json::json!({ "ok": true }))
                }
            }),
        )
        .layer(axum::middleware::from_fn(idempotency_middleware))
        .layer(axum::Extension(store));

    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/charge")
                .header("Idempotency-Key", "pay-99")
                .body(Body::from(r#"{"amount":100}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.status(), StatusCode::OK);

    let r2 = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/charge")
                .header("Idempotency-Key", "pay-99")
                .body(Body::from(r#"{"amount":999}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(r2.headers().get("Idempotency-Status").unwrap(), "mismatch");
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 1);
}

#[tokio::test]
async fn test_idempotency_capacity_full_returns_503_with_retry_after() {
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new().with_max_entries(16);
    for i in 0..16 {
        assert!(store.acquire(&format!("inflight-{i}")).await);
    }

    let app = Router::new()
        .route("/charge", post(|| async { "ok" }))
        .layer(axum::middleware::from_fn(idempotency_middleware))
        .layer(axum::Extension(store));

    let resp = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/charge")
                .header("Idempotency-Key", "overflow-key")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();

    assert_eq!(resp.status(), StatusCode::SERVICE_UNAVAILABLE);
    assert_eq!(
        resp.headers().get("idempotency-status").unwrap(),
        "unavailable"
    );
    assert_eq!(resp.headers().get("retry-after").unwrap(), "1");
}

#[tokio::test]
async fn test_idempotency_respects_app_body_limit_extension() {
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new();
    let app = Router::new()
        .route("/upload", post(|| async { "ok" }))
        .layer(axum::middleware::from_fn(idempotency_middleware))
        .layer(axum::Extension(store))
        .layer(axum::Extension(AppBodyLimit(16)));

    let oversized = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/upload")
                .header("Idempotency-Key", "limit-test-1")
                .body(Body::from("x".repeat(32)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(oversized.status(), StatusCode::PAYLOAD_TOO_LARGE);

    let within_limit = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/upload")
                .header("Idempotency-Key", "limit-test-2")
                .body(Body::from("x".repeat(16)))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(within_limit.status(), StatusCode::OK);
}

#[tokio::test]
async fn test_idempotency_replay_strips_content_length_and_avoids_duplicate_content_type() {
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new();
    let app = Router::new()
        .route(
            "/orders",
            post(|| async {
                let mut resp = axum::Json(serde_json::json!({ "id": 42 })).into_response();
                resp.headers_mut()
                    .insert("content-length", HeaderValue::from_static("9999"));
                resp
            }),
        )
        .layer(axum::middleware::from_fn(idempotency_middleware))
        .layer(axum::Extension(store));

    let req1 = Request::builder()
        .method("POST")
        .uri("/orders")
        .header("Idempotency-Key", "hdr-test-1")
        .body(Body::empty())
        .unwrap();
    let resp1 = app.clone().oneshot(req1).await.unwrap();
    assert_eq!(resp1.status(), StatusCode::OK);
    assert_eq!(resp1.headers().get("idempotency-status").unwrap(), "saved");

    let req2 = Request::builder()
        .method("POST")
        .uri("/orders")
        .header("Idempotency-Key", "hdr-test-1")
        .body(Body::empty())
        .unwrap();
    let resp2 = app.oneshot(req2).await.unwrap();
    assert_eq!(resp2.status(), StatusCode::OK);
    assert_eq!(resp2.headers().get("idempotency-status").unwrap(), "cached");

    let content_types: Vec<&str> = resp2
        .headers()
        .get_all("content-type")
        .iter()
        .filter_map(|v| v.to_str().ok())
        .collect();
    assert_eq!(
        content_types,
        vec!["application/json"],
        "replay must not duplicate content-type header"
    );
    let replay_cl = resp2
        .headers()
        .get("content-length")
        .and_then(|v| v.to_str().ok());
    assert!(
        replay_cl.is_none() || replay_cl == Some("9"),
        "stale content-length header (9999) must be stripped on replay, got {replay_cl:?}"
    );
    let body = axum::body::to_bytes(resp2.into_body(), 1024).await.unwrap();
    assert_eq!(body.as_ref(), br#"{"id":42}"#);
}

#[tokio::test]
async fn test_idempotency_api_key_auth_scope_isolation() {
    use axum::body::Body;
    use axum::routing::post;
    use axum::Router;
    use tower::ServiceExt;

    let store = IdempotencyStore::new();
    let counter = Arc::new(std::sync::atomic::AtomicU32::new(0));
    let c = counter.clone();
    let app = Router::new()
        .route(
            "/charge",
            post(move || {
                let c = c.clone();
                async move {
                    let n = c.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    axum::Json(serde_json::json!({ "n": n }))
                }
            }),
        )
        .layer(axum::middleware::from_fn(idempotency_middleware))
        .layer(axum::Extension(store));

    let r1 = app
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/charge")
                .header("Idempotency-Key", "same-key")
                .header("x-api-key", "key-alpha")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r1.headers().get("idempotency-status").unwrap(), "saved");

    let r2 = app
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/charge")
                .header("Idempotency-Key", "same-key")
                .header("x-api-key", "key-beta")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(r2.headers().get("idempotency-status").unwrap(), "saved");
    assert_eq!(counter.load(std::sync::atomic::Ordering::SeqCst), 2);
}
