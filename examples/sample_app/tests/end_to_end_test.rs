use sample_app::{build_app, AppStateContext};
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use syathir::http::axum;
use syathir::http::{header, Body, Bytes, HeaderMap, Request, Router, StatusCode};
use syathir::prelude::*;
use tokio::sync::Notify;
use tower::ServiceExt;

async fn setup_router() -> (Router, Arc<AppStateContext>) {
    let (app, context) = build_app(AppConfig::default()).await;
    (app.into_router(), context)
}

async fn send_req(router: &Router, req: Request<Body>) -> (StatusCode, HeaderMap, Bytes) {
    let res = router
        .clone()
        .oneshot(req)
        .await
        .expect("router oneshot must succeed");
    let status = res.status();
    let headers = res.headers().clone();
    let body = axum::body::to_bytes(res.into_body(), 1024 * 1024)
        .await
        .expect("response body must be readable");
    (status, headers, body)
}

fn parse_json(status: StatusCode, body: &Bytes) -> Value {
    serde_json::from_slice(body).unwrap_or_else(|e| {
        panic!(
            "expected valid JSON (status={status}), parse error={e}, body={}",
            String::from_utf8_lossy(body)
        )
    })
}

fn get_req(uri: &str) -> Request<Body> {
    Request::builder().uri(uri).body(Body::empty()).unwrap()
}

fn post_json_req(uri: &str, payload: &Value) -> Request<Body> {
    Request::builder()
        .method("POST")
        .uri(uri)
        .header(header::CONTENT_TYPE, "application/json")
        .body(Body::from(payload.to_string()))
        .unwrap()
}

#[tokio::test]
async fn test_health_security_headers_catalog_events_and_contract() {
    let (app, context) = build_app(AppConfig::default()).await;

    // Async-safe EventBus verification via Notify + timeout (immune to async dispatch race)
    let event_notify = Arc::new(Notify::new());
    let event_notify_clone = event_notify.clone();
    context
        .event_bus
        .listen_fn::<sample_app::modules::catalog::ProductCreatedEvent, _, _>(move |ev| {
            let notify = event_notify_clone.clone();
            let name = ev.name.clone();
            async move {
                assert_eq!(name, "Mechanical Keyboard");
                notify.notify_one();
                Ok(())
            }
        });

    use sample_app::modules::catalog::contract::CatalogContract;
    use syathir::module::AppContracts;
    let catalog_contract = app
        .require_contract::<dyn CatalogContract>()
        .expect("CatalogContract must be registered in the ServiceContainer");

    let router = app.into_router();

    // Single GET / check verifying both 200 OK and all security headers together
    let (root_status, root_hdrs, _) = send_req(&router, get_req("/")).await;
    assert_eq!(root_status, StatusCode::OK);
    assert_eq!(root_hdrs.get("cross-origin-opener-policy").unwrap(), "same-origin");
    assert_eq!(root_hdrs.get("cross-origin-resource-policy").unwrap(), "same-origin");
    assert_eq!(root_hdrs.get("alt-svc").unwrap(), "h3=\":443\"; ma=86400");
    assert!(root_hdrs
        .get("permissions-policy")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("camera=()"));

    let (ready_status, _, _) = send_req(&router, get_req("/readyz")).await;
    assert_eq!(ready_status, StatusCode::OK);

    // 422 validation error on invalid payload
    let (val_status, _, _) = send_req(
        &router,
        post_json_req("/catalog/products", &json!({ "name": "x", "price": 50, "stock": -5 })),
    )
    .await;
    assert_eq!(val_status, StatusCode::UNPROCESSABLE_ENTITY);

    // Create product and capture the dynamically assigned ID (no hardcoded `1`)
    let (create_status, _, create_body) = send_req(
        &router,
        post_json_req(
            "/catalog/products",
            &json!({ "name": "Mechanical Keyboard", "price": 1200000, "stock": 15 }),
        ),
    )
    .await;
    assert_eq!(create_status, StatusCode::CREATED);
    let create_json = parse_json(create_status, &create_body);
    let created_id = create_json["data"]["id"]
        .as_i64()
        .or_else(|| create_json["id"].as_i64())
        .expect("Created product response must include numeric id");

    // Wait on Notify with timeout (succeeds immediately for inline dispatch and safely for async dispatch)
    tokio::time::timeout(Duration::from_secs(2), event_notify.notified())
        .await
        .expect("Domain EventBus must dispatch ProductCreatedEvent within timeout");

    let summary = catalog_contract
        .get_product(created_id)
        .await
        .expect("Created product must exist via CatalogContract");
    assert_eq!(summary.name, "Mechanical Keyboard");
    assert_eq!(summary.price, 1200000);
    assert!(summary.in_stock);
    assert_eq!(catalog_contract.check_stock(created_id).await, 15);

    let (list_status, _, list_body) = send_req(&router, get_req("/catalog/products")).await;
    assert_eq!(list_status, StatusCode::OK);
    let list_json = parse_json(list_status, &list_body);
    assert_eq!(list_json["status"], "success");
    assert_eq!(list_json["data"][0]["name"], "Mechanical Keyboard");
}

#[tokio::test]
async fn test_auth_sessions_clear_site_data_mtls_and_db_token_store_http() {
    let (router, context) = setup_router().await;

    // Failed login returns RFC 9457 Problem Details
    let (failed_status, failed_hdrs, _) = send_req(
        &router,
        post_json_req("/auth/login", &json!({ "email": "nobody@example.com", "password": "bad" })),
    )
    .await;
    assert_eq!(failed_status, StatusCode::UNAUTHORIZED);
    assert_eq!(
        failed_hdrs.get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );

    // Valid login -> /auth/me -> authenticated /auth/logout (with Clear-Site-Data) -> /auth/me 401
    let (login_status, _, login_bytes) = send_req(
        &router,
        post_json_req("/auth/login", &json!({ "email": "admin@syathir.dev", "password": "secret123" })),
    )
    .await;
    assert_eq!(login_status, StatusCode::OK);
    let login_json = parse_json(login_status, &login_bytes);
    let token = login_json["token"].as_str().expect("Token string required");

    let (me_status, _, _) = send_req(
        &router,
        Request::builder()
            .uri("/auth/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(me_status, StatusCode::OK);

    let (logout_status, logout_hdrs, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/auth/logout")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(logout_status, StatusCode::OK);
    assert_eq!(
        logout_hdrs.get("clear-site-data").unwrap(),
        "\"cache\", \"cookies\", \"storage\""
    );

    let (revoked_status, _, _) = send_req(
        &router,
        Request::builder()
            .uri("/auth/me")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(revoked_status, StatusCode::UNAUTHORIZED);

    // Token introspection + OAuth metadata discovery
    let (introspect_status, _, _) = send_req(
        &router,
        post_json_req("/auth/introspect", &json!({ "token": "invalid_probe" })),
    )
    .await;
    assert_eq!(introspect_status, StatusCode::UNAUTHORIZED);

    let (meta_status, _, meta_bytes) =
        send_req(&router, get_req("/.well-known/oauth-authorization-server")).await;
    assert_eq!(meta_status, StatusCode::OK);
    let meta_json = parse_json(meta_status, &meta_bytes);
    assert!(meta_json["token_endpoint"].as_str().unwrap().contains("/auth/login"));
    assert!(meta_json["introspection_endpoint"]
        .as_str()
        .unwrap()
        .contains("/auth/introspect"));

    // DatabaseTokenStore wired end-to-end through actual HTTP auth_router & bearer_auth middleware
    use syathir::auth::{auth_router, bearer_auth, DatabaseTokenStore};
    let db_token_store = DatabaseTokenStore::new(Arc::new(context.db.conn.clone()));
    db_token_store.ensure_table().await.unwrap();
    let db_auth = Auth::memory_user("dbuser@syathir.dev", "DB User", "dbpass123")
        .with_token_store(Arc::new(db_token_store));
    let db_auth_router = Router::new()
        .nest("/auth", auth_router())
        .layer(axum::middleware::from_fn(bearer_auth))
        .layer(Extension(db_auth));

    let (db_login_status, _, db_login_bytes) = send_req(
        &db_auth_router,
        post_json_req("/auth/login", &json!({ "email": "dbuser@syathir.dev", "password": "dbpass123" })),
    )
    .await;
    assert_eq!(db_login_status, StatusCode::OK);
    let db_token = parse_json(db_login_status, &db_login_bytes)["token"]
        .as_str()
        .expect("DB-backed login must issue token")
        .to_string();

    let (db_me_status, _, _) = send_req(
        &db_auth_router,
        Request::builder()
            .uri("/auth/me")
            .header(header::AUTHORIZATION, format!("Bearer {db_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(db_me_status, StatusCode::OK);

    let (db_logout_status, _, _) = send_req(
        &db_auth_router,
        Request::builder()
            .method("POST")
            .uri("/auth/logout")
            .header(header::AUTHORIZATION, format!("Bearer {db_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(db_logout_status, StatusCode::OK);

    let (db_revoked_status, _, _) = send_req(
        &db_auth_router,
        Request::builder()
            .uri("/auth/me")
            .header(header::AUTHORIZATION, format!("Bearer {db_token}"))
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(
        db_revoked_status,
        StatusCode::UNAUTHORIZED,
        "DatabaseTokenStore revocation must be enforced by HTTP bearer_auth middleware"
    );

    // RFC 9440 mTLS: missing header, corrupted base64/DER header (negative), and valid cert
    let (mtls_missing, _, _) = send_req(&router, get_req("/api/mtls-protected")).await;
    assert_eq!(mtls_missing, StatusCode::UNAUTHORIZED);

    let (mtls_corrupt, _, _) = send_req(
        &router,
        Request::builder()
            .uri("/api/mtls-protected")
            .header(syathir::http::HEADER_CLIENT_CERT, ":not-valid-base64!!!:")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert!(
        matches!(mtls_corrupt, StatusCode::BAD_REQUEST | StatusCode::UNAUTHORIZED),
        "Corrupted Client-Cert header must be rejected with 400 or 401, got {mtls_corrupt}"
    );

    let mut sample_der = vec![0x30, 0x1a];
    sample_der.extend_from_slice(b"RFC9440-DER-CERT-DATA-SAMP");
    let cert = syathir::http::ClientCert { der_bytes: sample_der };
    let (mtls_status, _, mtls_bytes) = send_req(
        &router,
        Request::builder()
            .uri("/api/mtls-protected")
            .header(syathir::http::HEADER_CLIENT_CERT, cert.to_header_value())
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(mtls_status, StatusCode::OK);
    let mtls_json = parse_json(mtls_status, &mtls_bytes);
    assert_eq!(mtls_json["status"], "authenticated");
    assert_eq!(mtls_json["der_len"], 28);
    assert_eq!(mtls_json["pem_prefix"], "-----BEGIN CERTIFICATE-----");
}

#[tokio::test]
async fn test_queue_single_batch_execution_and_w3c_trace() {
    let (router, context) = setup_router().await;

    let (q_status, _, _) = send_req(
        &router,
        post_json_req("/queue/dispatch", &json!({ "action": "ORDER_PLACED_AUDIT", "target_id": 9999 })),
    )
    .await;
    assert_eq!(q_status, StatusCode::ACCEPTED);
    assert_eq!(context.queue.len().await, 1);

    let job = context.queue.pop().await.unwrap().expect("Job must exist");
    assert_eq!(job.job_name(), "process_audit");
    job.handle().await.unwrap();
    assert_eq!(context.queue.len().await, 0);

    let batch_jobs = json!([
        { "action": "batch_index_1", "target_id": 101 },
        { "action": "batch_index_2", "target_id": 102 },
        { "action": "batch_index_3", "target_id": 103 }
    ]);
    let (batch_status, _, _) = send_req(&router, post_json_req("/queue/batch", &batch_jobs)).await;
    assert_eq!(batch_status, StatusCode::ACCEPTED);

    let (stats_status, _, stats_bytes) = send_req(&router, get_req("/queue/stats")).await;
    assert_eq!(stats_status, StatusCode::OK);
    assert_eq!(parse_json(stats_status, &stats_bytes)["pending"].as_u64(), Some(3));

    for _ in 0..3 {
        let batch_job = context
            .queue
            .pop()
            .await
            .unwrap()
            .expect("All 3 batch jobs must be poppable");
        assert_eq!(batch_job.job_name(), "process_audit");
        batch_job.handle().await.expect("Batch job execution must succeed");
    }
    assert_eq!(context.queue.len().await, 0);

    let job_payload = syathir::queue::JobPayload {
        id: "job_trace_test_01".into(),
        name: "test_job".into(),
        queue: "default".into(),
        payload: "{}".into(),
        attempts: 0,
        max_attempts: 3,
        available_at_ms: 1000,
        base_backoff_ms: 100,
        leased_at_ms: None,
        traceparent: None,
        baggage: None,
        retry_policy: None,
    }
    .with_w3c_trace(
        Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01".into()),
        Some("userId=alice".into()),
    );
    assert_eq!(
        job_payload.traceparent.as_deref(),
        Some("00-4bf92f3577b34da6a3ce929d0e0e4736-00f067aa0ba902b7-01")
    );
    assert_eq!(job_payload.baggage.as_deref(), Some("userId=alice"));
}

#[tokio::test]
async fn test_storage_upload_download_and_streaming_isolated() {
    // sample_app mounts MemoryDisk (pure in-memory, zero disk side-effects across tests)
    let (router, _context) = setup_router().await;

    let content = b"Syathir Enterprise File Storage & Streaming Content 2026";
    let (store_status, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/storage/file")
            .body(Body::from(content.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(store_status, StatusCode::CREATED);

    let (get_status, _, get_bytes) = send_req(&router, get_req("/storage/file")).await;
    assert_eq!(get_status, StatusCode::OK);
    assert_eq!(get_bytes.as_ref(), content);

    let (stream_status, stream_hdrs, stream_bytes) =
        send_req(&router, get_req("/storage/stream/test_doc.txt")).await;
    assert_eq!(stream_status, StatusCode::OK);
    assert_eq!(
        stream_hdrs.get(header::CONTENT_TYPE).unwrap(),
        "application/octet-stream"
    );
    assert_eq!(stream_bytes.as_ref(), content);

    let (missing_status, _, _) =
        send_req(&router, get_req("/storage/stream/missing_file.bin")).await;
    assert_eq!(missing_status, StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_mail_dispatch_and_realtime_broadcast_side_effects() {
    let (router, context) = setup_router().await;

    let mut rx = context.broadcast_hub.subscribe("orders").await;
    let (pub_status, _, _) = send_req(
        &router,
        post_json_req(
            "/events/orders/publish",
            &json!({ "event": "order.created", "data": { "order_id": 8801, "total": 1499000 } }),
        ),
    )
    .await;
    assert_eq!(pub_status, StatusCode::OK);

    let received = tokio::time::timeout(Duration::from_secs(2), rx.recv())
        .await
        .expect("Broadcast subscriber must receive event within timeout")
        .expect("Broadcast channel must remain open");
    assert_eq!(received.event, "order.created");
    assert_eq!(received.data["order_id"], 8801);

    let (mail_status, _, _) = send_req(
        &router,
        post_json_req(
            "/mail/dispatch",
            &json!({
                "to": "dev@syathir.enterprise",
                "subject": "System Verification Complete",
                "body": "<h1>Syathir Operational Status: 100%</h1>"
            }),
        ),
    )
    .await;
    assert_eq!(mail_status, StatusCode::ACCEPTED);

    let registry = JobRegistry::new();
    register_mail_jobs(&registry, context.mail.clone());
    let mail_job = context
        .queue
        .pop()
        .await
        .unwrap()
        .expect("Queued mail job must exist in queue");
    assert_eq!(mail_job.job_name(), "send_queued_mail");
    mail_job
        .handle()
        .await
        .expect("Queued mail job must deliver via MemoryMailer");

    assert!(context.mailer.assert_sent_to("dev@syathir.enterprise").await);
    let sent = context.mailer.all().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].subject, "System Verification Complete");
}

#[tokio::test]
async fn test_rate_limiter_concurrent_and_idempotency_conflict() {
    let (router, _context) = setup_router().await;

    // 5 concurrent tasks against a 2 req/min limiter
    let mut handles = Vec::new();
    for _ in 0..5 {
        let r = router.clone();
        handles.push(tokio::spawn(async move {
            let (status, hdrs, _) = send_req(&r, get_req("/limited/action")).await;
            (status, hdrs.contains_key("ratelimit-limit"))
        }));
    }

    let mut ok_count = 0usize;
    let mut throttled_count = 0usize;
    for h in handles {
        let (status, has_limit_header) = h.await.unwrap();
        assert!(has_limit_header, "RateLimit-Limit header must be present");
        match status {
            StatusCode::OK => ok_count += 1,
            StatusCode::TOO_MANY_REQUESTS => throttled_count += 1,
            other => panic!("Unexpected status from rate limiter: {other}"),
        }
    }
    assert_eq!(ok_count, 2);
    assert_eq!(throttled_count, 3);

    // Idempotency: 1st request succeeds, 2nd identical returns cached, 3rd with DIFFERENT payload returns 422
    let first_body = br#"{"amount":10000}"#;
    let (idem1_status, idem1_hdrs, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/payments/charge")
            .header("Idempotency-Key", "tx-order-001288")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(first_body.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(idem1_status, StatusCode::OK);
    assert_ne!(
        idem1_hdrs.get("Idempotency-Status").and_then(|v| v.to_str().ok()),
        Some("cached")
    );

    let (idem2_status, idem2_hdrs, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/payments/charge")
            .header("Idempotency-Key", "tx-order-001288")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(first_body.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(idem2_status, StatusCode::OK);
    assert_eq!(
        idem2_hdrs.get("Idempotency-Status").and_then(|v| v.to_str().ok()),
        Some("cached")
    );

    let (idem_conflict_status, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/payments/charge")
            .header("Idempotency-Key", "tx-order-001288")
            .header(header::CONTENT_TYPE, "application/json")
            .body(Body::from(br#"{"amount":99999}"#.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(
        idem_conflict_status,
        StatusCode::UNPROCESSABLE_ENTITY,
        "Reusing Idempotency-Key with a different payload must return 422"
    );
}

#[tokio::test]
async fn test_rfc_http_standards_webhooks_negative_cases_i18n_and_docs() {
    let (router, _context) = setup_router().await;

    // i18n
    for (lang, expected) in [("en", "Welcome to Syathir!"), ("id", "Selamat datang di Syathir!")] {
        let (st, _, bytes) = send_req(&router, get_req(&format!("/i18n/greet?lang={lang}"))).await;
        assert_eq!(st, StatusCode::OK);
        assert_eq!(parse_json(st, &bytes)["greeting"], expected);
    }

    // OpenAPI Scalar & Swagger UI
    let (docs_st, _, docs_bytes) = send_req(&router, get_req("/docs")).await;
    assert_eq!(docs_st, StatusCode::OK);
    assert!(String::from_utf8_lossy(&docs_bytes).contains("@scalar/api-reference"));

    let (sw_st, _, sw_bytes) = send_req(&router, get_req("/docs/swagger")).await;
    assert_eq!(sw_st, StatusCode::OK);
    assert!(String::from_utf8_lossy(&sw_bytes).contains("swagger-ui-dist"));

    // Custom HMAC webhook: invalid + valid
    let webhook_body = b"{\"event\":\"payment.success\",\"order_id\":8801}";
    let now_secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let (unauth_wh_st, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/webhooks/payment")
            .header("x-signature", "invalid_hmac_hex")
            .header("x-timestamp", now_secs.to_string())
            .body(Body::from(webhook_body.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(unauth_wh_st, StatusCode::UNAUTHORIZED);

    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    let mut mac = Hmac::<Sha256>::new_from_slice(b"secret_webhook_key_2026").unwrap();
    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(now_secs.to_string().as_bytes());
    signed_data.push(b'.');
    signed_data.extend_from_slice(webhook_body);
    mac.update(&signed_data);
    let valid_sig = hex::encode(mac.finalize().into_bytes());

    let (auth_wh_st, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/webhooks/payment")
            .header("x-signature", valid_sig)
            .header("x-timestamp", now_secs.to_string())
            .body(Body::from(webhook_body.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(auth_wh_st, StatusCode::OK);

    // Standard Webhooks: valid, replay attack (409), expired timestamp (401), malformed v1 prefix (401)
    let wh_secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let wh_msg_id = "msg_test_round2_999";
    let wh_payload = br#"{"order_id":"ORD-999","paid":true}"#;
    let wh_sig =
        syathir::http::WebhookVerifier::sign_standard_webhook(wh_secret, wh_msg_id, now_secs, wh_payload)
            .unwrap();

    let (std_wh_ok, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/webhooks/standard")
            .header(syathir::http::HEADER_WEBHOOK_ID, wh_msg_id)
            .header(syathir::http::HEADER_WEBHOOK_TIMESTAMP, now_secs.to_string())
            .header(syathir::http::HEADER_WEBHOOK_SIGNATURE, wh_sig.clone())
            .body(Body::from(wh_payload.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(std_wh_ok, StatusCode::OK);

    let (std_wh_replay, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/webhooks/standard")
            .header(syathir::http::HEADER_WEBHOOK_ID, wh_msg_id)
            .header(syathir::http::HEADER_WEBHOOK_TIMESTAMP, now_secs.to_string())
            .header(syathir::http::HEADER_WEBHOOK_SIGNATURE, wh_sig)
            .body(Body::from(wh_payload.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(std_wh_replay, StatusCode::CONFLICT, "Replayed webhook-id must be rejected");

    let expired_ts = now_secs.saturating_sub(600);
    let expired_sig = syathir::http::WebhookVerifier::sign_standard_webhook(
        wh_secret,
        "msg_expired_01",
        expired_ts,
        wh_payload,
    )
    .unwrap();
    let (std_wh_expired, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/webhooks/standard")
            .header(syathir::http::HEADER_WEBHOOK_ID, "msg_expired_01")
            .header(syathir::http::HEADER_WEBHOOK_TIMESTAMP, expired_ts.to_string())
            .header(syathir::http::HEADER_WEBHOOK_SIGNATURE, expired_sig)
            .body(Body::from(wh_payload.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(std_wh_expired, StatusCode::UNAUTHORIZED);

    let (std_wh_bad_prefix, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/webhooks/standard")
            .header(syathir::http::HEADER_WEBHOOK_ID, "msg_bad_prefix_01")
            .header(syathir::http::HEADER_WEBHOOK_TIMESTAMP, now_secs.to_string())
            .header(syathir::http::HEADER_WEBHOOK_SIGNATURE, "v9,notvalid")
            .body(Body::from(wh_payload.to_vec()))
            .unwrap(),
    )
    .await;
    assert_eq!(std_wh_bad_prefix, StatusCode::UNAUTHORIZED);

    // RFC 9421 HTTP Message Signatures: valid + tampered signature (401) + mismatched path (401)
    const SIGNING_SECRET: &[u8] = b"bank_shared_secret_key_2026";
    let (sig_input, sig_val) = syathir::http::HttpMessageSigner::sign(
        "bank-key-1",
        SIGNING_SECRET,
        "sig1",
        "POST",
        "/api/signed-transfer",
        "api.syathir.dev",
    )
    .unwrap();

    let (sig_ok, _, sig_bytes) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/signed-transfer")
            .header(syathir::http::HEADER_SIGNATURE_INPUT, sig_input.clone())
            .header(syathir::http::HEADER_SIGNATURE, sig_val)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sig_ok, StatusCode::OK);
    assert_eq!(parse_json(sig_ok, &sig_bytes)["signature_verified"], true);

    let (sig_tampered, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/signed-transfer")
            .header(syathir::http::HEADER_SIGNATURE_INPUT, sig_input)
            .header(syathir::http::HEADER_SIGNATURE, "sig1=:AAAAAAAAAAAAAAAAAAAAAA==:")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sig_tampered, StatusCode::UNAUTHORIZED);

    let (wrong_path_input, wrong_path_sig) = syathir::http::HttpMessageSigner::sign(
        "bank-key-1",
        SIGNING_SECRET,
        "sig1",
        "POST",
        "/api/other-endpoint",
        "api.syathir.dev",
    )
    .unwrap();
    let (sig_wrong_path, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/signed-transfer")
            .header(syathir::http::HEADER_SIGNATURE_INPUT, wrong_path_input)
            .header(syathir::http::HEADER_SIGNATURE, wrong_path_sig)
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sig_wrong_path, StatusCode::UNAUTHORIZED);

    // SSE: verify initial stream body frames AND Last-Event-ID resumption
    let (sse_init_st, sse_init_hdrs, sse_init_bytes) = send_req(&router, get_req("/api/stream")).await;
    assert_eq!(sse_init_st, StatusCode::OK);
    assert_eq!(
        sse_init_hdrs.get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(sse_init_hdrs.get("x-accel-buffering").unwrap(), "no");
    let sse_init_text = String::from_utf8_lossy(&sse_init_bytes);
    assert!(
        sse_init_text.contains("data:"),
        "Initial SSE stream must emit valid data: frames, got: {sse_init_text}"
    );

    let (sse_resume_st, _, sse_resume_bytes) = send_req(
        &router,
        Request::builder()
            .uri("/api/stream")
            .header(syathir::http::HEADER_LAST_EVENT_ID, "tok_previous_99")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(sse_resume_st, StatusCode::OK);
    assert!(String::from_utf8_lossy(&sse_resume_bytes).contains("resumed from tok_previous_99"));

    // CloudEvents, Link Pagination, Problem Details, Cache/Proxy Status, Early-Data, Client Hints
    let (ce_st, _, ce_bytes) = send_req(&router, get_req("/api/cloudevents")).await;
    assert_eq!(ce_st, StatusCode::OK);
    let ce_json = parse_json(ce_st, &ce_bytes);
    assert_eq!(ce_json["specversion"], "1.0");
    assert_eq!(ce_json["source"], "/services/catalog");

    let (paged_st, paged_hdrs, _) = send_req(&router, get_req("/api/items?page=2&per_page=10")).await;
    assert_eq!(paged_st, StatusCode::OK);
    let link_hdr = paged_hdrs.get("link").unwrap().to_str().unwrap();
    assert!(link_hdr.contains("rel=\"first\"") && link_hdr.contains("rel=\"last\""));

    let (prob_st, prob_hdrs, prob_bytes) = send_req(&router, get_req("/api/problem-demo")).await;
    assert_eq!(prob_st, StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(prob_hdrs.get(header::CONTENT_TYPE).unwrap(), "application/problem+json");
    assert_eq!(parse_json(prob_st, &prob_bytes)["invalid_params"][0]["name"], "email");

    let (cache_st, cache_hdrs, _) = send_req(&router, get_req("/api/cached")).await;
    assert_eq!(cache_st, StatusCode::OK);
    let cc_hdr = cache_hdrs.get("cache-control").unwrap().to_str().unwrap();
    assert!(cc_hdr.contains("max-age=3600") && cc_hdr.contains("stale-while-revalidate=60"));

    let (early_st, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/api/protected-order")
            .header(syathir::http::HEADER_EARLY_DATA, "1")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(early_st, StatusCode::TOO_EARLY);

    let (hints_st, hints_hdrs, hints_bytes) = send_req(
        &router,
        Request::builder()
            .uri("/api/device-info")
            .header(syathir::http::HEADER_SEC_CH_UA_MOBILE, "?1")
            .header(syathir::http::HEADER_SEC_CH_UA_PLATFORM, "\"Android\"")
            .header(syathir::http::HEADER_SEC_CH_DPR, "2.0")
            .body(Body::empty())
            .unwrap(),
    )
    .await;
    assert_eq!(hints_st, StatusCode::OK);
    assert!(hints_hdrs.contains_key("accept-ch"));
    assert_eq!(parse_json(hints_st, &hints_bytes)["platform"], "Android");

    let (cs_st, cs_hdrs, _) = send_req(&router, get_req("/api/cache-status-demo")).await;
    assert_eq!(cs_st, StatusCode::OK);
    assert!(cs_hdrs
        .get("cache-status")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("syathir-cache; hit"));

    let (ps_st, ps_hdrs, _) = send_req(&router, get_req("/api/gateway-fail")).await;
    assert_eq!(ps_st, StatusCode::BAD_GATEWAY);
    assert!(ps_hdrs
        .get("proxy-status")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("error=connection_refused"));

    // Reporting API, Health JSON, UUIDv7, security.txt, ACME, SFV (valid + malformed negative case)
    let (report_st, _, _) = send_req(
        &router,
        Request::builder()
            .method("POST")
            .uri("/reports")
            .header("content-type", "application/reports+json")
            .body(Body::from(
                serde_json::to_vec(&json!([{
                    "type": "csp-violation",
                    "age": 45,
                    "url": "https://syathir.dev/app",
                    "body": { "blockedURL": "http://insecure.cdn.com/bad.js" }
                }]))
                .unwrap(),
            ))
            .unwrap(),
    )
    .await;
    assert_eq!(report_st, StatusCode::NO_CONTENT);

    let (health_st, health_hdrs, _) = send_req(&router, get_req("/health/live")).await;
    assert_eq!(health_st, StatusCode::OK);
    assert!(health_hdrs
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("application/health+json"));

    let (u7_st, _, u7_bytes) = send_req(&router, get_req("/api/uuid7-demo")).await;
    assert_eq!(&parse_json(u7_st, &u7_bytes)["id"].as_str().unwrap()[14..15], "7");

    let (sec_txt_st, _, _) = send_req(&router, get_req("/.well-known/security.txt")).await;
    assert_eq!(sec_txt_st, StatusCode::OK);

    let (acme_st, _, _) =
        send_req(&router, get_req("/.well-known/acme-challenge/acme-tok-01")).await;
    assert_eq!(acme_st, StatusCode::OK);

    let (sfv_st, _, sfv_bytes) = send_req(&router, get_req("/api/sfv-demo")).await;
    let serialized_sfv = parse_json(sfv_st, &sfv_bytes)["serialized"]
        .as_str()
        .unwrap()
        .to_string();
    let mut parser = syathir::http::SfParser::new(&serialized_sfv);
    let parsed_dict = parser.parse_dictionary().unwrap();
    assert_eq!(parsed_dict.get("priority").unwrap().item, syathir::http::SfItem::Integer(1));

    // Negative SFV test: malformed client input must return Err
    let mut bad_sfv = syathir::http::SfParser::new("priority==\"unterminated");
    assert!(
        bad_sfv.parse_dictionary().is_err(),
        "Malformed SFV dictionary must return parse error"
    );
}
