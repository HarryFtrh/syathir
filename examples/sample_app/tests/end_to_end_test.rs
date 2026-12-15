use sample_app::{build_app, AppStateContext};
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use syathir::http::axum;
use syathir::http::{header, Body, Request, Router, StatusCode};
use syathir::prelude::*;
use tower::ServiceExt;

async fn setup_test_app() -> (Router, Arc<AppStateContext>, App) {
    let app_config = AppConfig::default();
    let (app, context) = build_app(app_config).await;
    // Clone router only when caller doesn't need App; most callers use setup_router().
    let router = Router::new();
    (router, context, app)
}

async fn setup_router() -> (Router, Arc<AppStateContext>) {
    let app_config = AppConfig::default();
    let (app, context) = build_app(app_config).await;
    (app.into_router(), context)
}

#[tokio::test]
async fn test_health_catalog_validation_events_and_contract() {
    let (_, context, app) = setup_test_app().await;

    let event_received = Arc::new(AtomicBool::new(false));
    let event_received_clone = event_received.clone();
    context
        .event_bus
        .listen_fn::<sample_app::modules::catalog::ProductCreatedEvent, _, _>(move |ev| {
            let flag = event_received_clone.clone();
            let name = ev.name.clone();
            async move {
                assert_eq!(name, "Mechanical Keyboard");
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
        });

    use sample_app::modules::catalog::contract::CatalogContract;
    use syathir::module::AppContracts;
    let catalog_contract = app
        .require_contract::<dyn CatalogContract>()
        .expect("CatalogContract must be registered in the ServiceContainer");

    let router = app.into_router();

    let res = router
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(res.status(), StatusCode::OK);

    let ready_res = router
        .clone()
        .oneshot(Request::builder().uri("/readyz").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(ready_res.status(), StatusCode::OK);

    // 422 validation error on invalid payload
    let invalid_payload = json!({ "name": "x", "price": 50, "stock": -5 });
    let val_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/catalog/products")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(invalid_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(val_res.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Create product and capture the dynamically assigned ID (no hardcoded `1`)
    let valid_payload = json!({
        "name": "Mechanical Keyboard",
        "price": 1200000,
        "stock": 15
    });
    let create_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/catalog/products")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(valid_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(create_res.status(), StatusCode::CREATED);
    let create_bytes = axum::body::to_bytes(create_res.into_body(), 64 * 1024)
        .await
        .unwrap();
    let create_json: serde_json::Value = serde_json::from_slice(&create_bytes).unwrap();
    let created_id = create_json["data"]["id"]
        .as_i64()
        .or_else(|| create_json["id"].as_i64())
        .expect("Created product response must include numeric id");

    assert!(
        event_received.load(Ordering::SeqCst),
        "Domain EventBus must have dispatched and processed ProductCreatedEvent"
    );

    let summary = catalog_contract
        .get_product(created_id)
        .await
        .expect("Created product must exist via CatalogContract");
    assert_eq!(summary.name, "Mechanical Keyboard");
    assert_eq!(summary.price, 1200000);
    assert!(summary.in_stock);
    assert_eq!(catalog_contract.check_stock(created_id).await, 15);

    let list_res = router
        .clone()
        .oneshot(Request::builder().uri("/catalog/products").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(list_res.status(), StatusCode::OK);
    let list_bytes = axum::body::to_bytes(list_res.into_body(), 64 * 1024).await.unwrap();
    let list_json: serde_json::Value = serde_json::from_slice(&list_bytes).unwrap();
    assert_eq!(list_json["status"], "success");
    assert_eq!(list_json["data"][0]["name"], "Mechanical Keyboard");
}

#[tokio::test]
async fn test_auth_sessions_clear_site_data_mtls_and_db_token_store() {
    let (router, context) = setup_router().await;

    // Failed login returns RFC 9457 Problem Details
    let failed_auth = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(r#"{"email":"nobody@example.com","password":"bad"}"#))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(failed_auth.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        failed_auth.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );

    // Valid login -> /auth/me -> authenticated /auth/logout (with Clear-Site-Data) -> /auth/me 401
    let login_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "email": "admin@syathir.dev", "password": "secret123" }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_res.status(), StatusCode::OK);
    let login_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(login_res.into_body(), 64 * 1024).await.unwrap(),
    )
    .unwrap();
    let token = login_body["token"].as_str().expect("Token string required");

    let me_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/me")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(me_res.status(), StatusCode::OK);

    let logout_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/logout")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(logout_res.status(), StatusCode::OK);
    assert_eq!(
        logout_res.headers().get("clear-site-data").unwrap(),
        "\"cache\", \"cookies\", \"storage\""
    );

    let revoked_me = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/auth/me")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(revoked_me.status(), StatusCode::UNAUTHORIZED);

    // Token introspection + OAuth metadata discovery
    let introspect_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/introspect")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(serde_json::to_vec(&json!({ "token": "invalid_probe" })).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(introspect_res.status(), StatusCode::UNAUTHORIZED);

    let meta_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/oauth-authorization-server")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(meta_res.status(), StatusCode::OK);
    let meta_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(meta_res.into_body(), 10_000).await.unwrap(),
    )
    .unwrap();
    assert!(meta_body["token_endpoint"].as_str().unwrap().contains("/auth/login"));
    assert!(meta_body["introspection_endpoint"]
        .as_str()
        .unwrap()
        .contains("/auth/introspect"));

    // DatabaseTokenStore issue / validate / revoke lifecycle
    use syathir::auth::{DatabaseTokenStore, TokenStore};
    let db_token_store = DatabaseTokenStore::new(Arc::new(context.db.conn.clone()));
    db_token_store.ensure_table().await.unwrap();
    let issued_token = db_token_store.issue("enterprise_auditor_99").await.unwrap();
    assert_eq!(
        db_token_store.subject(&issued_token).await.unwrap(),
        Some("enterprise_auditor_99".to_string())
    );
    db_token_store.revoke(&issued_token).await.unwrap();
    assert_eq!(db_token_store.subject(&issued_token).await.unwrap(), None);

    // RFC 9440 mTLS client cert extraction
    let mtls_missing = router
        .clone()
        .oneshot(Request::builder().uri("/api/mtls-protected").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(mtls_missing.status(), StatusCode::UNAUTHORIZED);

    let mut sample_der = vec![0x30, 0x1a];
    sample_der.extend_from_slice(b"RFC9440-DER-CERT-DATA-SAMP");
    let cert = syathir::http::ClientCert { der_bytes: sample_der };
    let mtls_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/mtls-protected")
                .header(syathir::http::HEADER_CLIENT_CERT, cert.to_header_value())
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mtls_res.status(), StatusCode::OK);
    let mtls_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(mtls_res.into_body(), 10_000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(mtls_body["status"], "authenticated");
    assert_eq!(mtls_body["der_len"], 28);
    assert_eq!(mtls_body["pem_prefix"], "-----BEGIN CERTIFICATE-----");
}

#[tokio::test]
async fn test_queue_single_batch_execution_and_w3c_trace() {
    let (router, context) = setup_router().await;

    // Single job dispatch, pop, and execute
    let q_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/queue/dispatch")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(
                    json!({ "action": "ORDER_PLACED_AUDIT", "target_id": 9999 }).to_string(),
                ))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(q_res.status(), StatusCode::ACCEPTED);
    assert_eq!(context.queue.len().await, 1);

    let job = context.queue.pop().await.unwrap().expect("Job must exist");
    assert_eq!(job.job_name(), "process_audit");
    job.handle().await.unwrap();
    assert_eq!(context.queue.len().await, 0);

    // Batch dispatch -> stats -> actually pop & handle all 3 jobs
    let batch_jobs = json!([
        { "action": "batch_index_1", "target_id": 101 },
        { "action": "batch_index_2", "target_id": 102 },
        { "action": "batch_index_3", "target_id": 103 }
    ]);
    let batch_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/queue/batch")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(batch_jobs.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(batch_res.status(), StatusCode::ACCEPTED);

    let stats_res = router
        .clone()
        .oneshot(Request::builder().uri("/queue/stats").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(stats_res.status(), StatusCode::OK);
    let stats_json: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(stats_res.into_body(), 64 * 1024).await.unwrap(),
    )
    .unwrap();
    assert_eq!(stats_json["pending"].as_u64(), Some(3));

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

    // W3C traceparent / baggage propagation on JobPayload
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
    let (router, _context) = setup_router().await;

    let content = b"Syathir Enterprise File Storage & Streaming Content 2026";
    let store_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/storage/file")
                .body(Body::from(content.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(store_res.status(), StatusCode::CREATED);

    let get_res = router
        .clone()
        .oneshot(Request::builder().uri("/storage/file").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(get_res.status(), StatusCode::OK);
    let get_bytes = axum::body::to_bytes(get_res.into_body(), 64 * 1024).await.unwrap();
    assert_eq!(get_bytes.as_ref(), content);

    let stream_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/storage/stream/test_doc.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream_res.status(), StatusCode::OK);
    assert_eq!(
        stream_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/octet-stream"
    );
    let streamed = axum::body::to_bytes(stream_res.into_body(), 64 * 1024).await.unwrap();
    assert_eq!(streamed.as_ref(), content);

    let missing_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/storage/stream/missing_file.bin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(missing_res.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn test_mail_dispatch_and_realtime_broadcast_side_effects() {
    let (router, context) = setup_router().await;

    // Subscribe to broadcast channel BEFORE publishing and verify payload delivery
    let mut rx = context.broadcast_hub.subscribe("orders").await;

    let publish_payload = json!({
        "event": "order.created",
        "data": { "order_id": 8801, "total": 1499000 }
    });
    let publish_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/events/orders/publish")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(publish_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(publish_res.status(), StatusCode::OK);

    let received = tokio::time::timeout(std::time::Duration::from_secs(2), rx.recv())
        .await
        .expect("Broadcast subscriber must receive event within timeout")
        .expect("Broadcast channel must remain open");
    assert_eq!(received.event, "order.created");
    assert_eq!(received.data["order_id"], 8801);

    // Dispatch email and verify it was actually recorded in MemoryMailer
    let mail_payload = json!({
        "to": "dev@syathir.enterprise",
        "subject": "System Verification Complete",
        "body": "<h1>Syathir Operational Status: 100%</h1>"
    });
    let mail_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/mail/dispatch")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(mail_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(mail_res.status(), StatusCode::ACCEPTED);

    // Register this test's MemoryMailer for SendQueuedMailJob, then pop & execute the queued job
    let registry = JobRegistry::new();
    register_mail_jobs(&registry, context.mail.clone());
    let mail_job = context
        .queue
        .pop()
        .await
        .unwrap()
        .expect("Queued mail job must exist in queue");
    assert_eq!(mail_job.job_name(), "send_queued_mail");
    mail_job.handle().await.expect("Queued mail job must deliver via MemoryMailer");

    assert!(
        context.mailer.assert_sent_to("dev@syathir.enterprise").await,
        "Dispatched mail must be captured by MemoryMailer"
    );
    let sent = context.mailer.all().await;
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0].subject, "System Verification Complete");
}

#[tokio::test]
async fn test_rate_limiter_concurrent_and_idempotency() {
    let (router, _context) = setup_router().await;

    // Fire 5 concurrent requests against a 2 req/min limiter to verify race-free counting
    let mut handles = Vec::new();
    for _ in 0..5 {
        let r = router.clone();
        handles.push(tokio::spawn(async move {
            let res = r
                .oneshot(Request::builder().uri("/limited/action").body(Body::empty()).unwrap())
                .await
                .unwrap();
            (res.status(), res.headers().contains_key("ratelimit-limit"))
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
    assert_eq!(ok_count, 2, "Exactly 2 concurrent requests must succeed");
    assert_eq!(throttled_count, 3, "Remaining 3 concurrent requests must be throttled with 429");

    // Idempotency-Key deduplication
    let idem_req1 = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/payments/charge")
                .header("Idempotency-Key", "tx-order-001288")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(idem_req1.status(), StatusCode::OK);
    assert_ne!(
        idem_req1.headers().get("Idempotency-Status").and_then(|v| v.to_str().ok()),
        Some("cached")
    );

    let idem_req2 = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/payments/charge")
                .header("Idempotency-Key", "tx-order-001288")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(idem_req2.status(), StatusCode::OK);
    assert_eq!(
        idem_req2.headers().get("Idempotency-Status").and_then(|v| v.to_str().ok()),
        Some("cached")
    );
}

#[tokio::test]
async fn test_rfc_http_standards_webhooks_i18n_and_docs() {
    let (router, _context) = setup_router().await;

    // i18n
    for (lang, expected) in [("en", "Welcome to Syathir!"), ("id", "Selamat datang di Syathir!")] {
        let res = router
            .clone()
            .oneshot(
                Request::builder()
                    .uri(format!("/i18n/greet?lang={lang}"))
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let body: serde_json::Value = serde_json::from_slice(
            &axum::body::to_bytes(res.into_body(), 10_000).await.unwrap(),
        )
        .unwrap();
        assert_eq!(body["greeting"], expected);
    }

    // OpenAPI Scalar & Swagger UI
    let docs_res = router
        .clone()
        .oneshot(Request::builder().uri("/docs").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(docs_res.status(), StatusCode::OK);
    let docs_html = String::from_utf8_lossy(
        &axum::body::to_bytes(docs_res.into_body(), 64 * 1024).await.unwrap(),
    )
    .to_string();
    assert!(docs_html.contains("@scalar/api-reference"));

    let swagger_res = router
        .clone()
        .oneshot(Request::builder().uri("/docs/swagger").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(swagger_res.status(), StatusCode::OK);
    let swagger_html = String::from_utf8_lossy(
        &axum::body::to_bytes(swagger_res.into_body(), 64 * 1024).await.unwrap(),
    )
    .to_string();
    assert!(swagger_html.contains("swagger-ui-dist"));

    // Custom HMAC webhook verification
    let webhook_body = b"{\"event\":\"payment.success\",\"order_id\":8801}";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    let unauth_wh = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/webhooks/payment")
                .header("x-signature", "invalid_hmac_hex")
                .header("x-timestamp", now.to_string())
                .body(Body::from(webhook_body.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(unauth_wh.status(), StatusCode::UNAUTHORIZED);

    use hmac::{Hmac, KeyInit, Mac};
    use sha2::Sha256;
    let mut mac = Hmac::<Sha256>::new_from_slice(b"secret_webhook_key_2026").unwrap();
    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(now.to_string().as_bytes());
    signed_data.push(b'.');
    signed_data.extend_from_slice(webhook_body);
    mac.update(&signed_data);
    let valid_sig = hex::encode(mac.finalize().into_bytes());

    let auth_wh = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/webhooks/payment")
                .header("x-signature", valid_sig)
                .header("x-timestamp", now.to_string())
                .body(Body::from(webhook_body.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_wh.status(), StatusCode::OK);

    // Standard Webhooks
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let msg_id = "msg_test_round2_999";
    let payload = br#"{"order_id":"ORD-999","paid":true}"#;
    let sig = syathir::http::WebhookVerifier::sign_standard_webhook(secret, msg_id, now, payload)
        .unwrap();
    let std_wh = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/webhooks/standard")
                .header(syathir::http::HEADER_WEBHOOK_ID, msg_id)
                .header(syathir::http::HEADER_WEBHOOK_TIMESTAMP, now.to_string())
                .header(syathir::http::HEADER_WEBHOOK_SIGNATURE, sig)
                .body(Body::from(payload.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(std_wh.status(), StatusCode::OK);

    // RFC 9421 HTTP Message Signatures
    const SECRET: &[u8] = b"bank_shared_secret_key_2026";
    let (sig_input, sig_val) = syathir::http::HttpMessageSigner::sign(
        "bank-key-1",
        SECRET,
        "sig1",
        "POST",
        "/api/signed-transfer",
        "api.syathir.dev",
    )
    .unwrap();
    let sig_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/signed-transfer")
                .header(syathir::http::HEADER_SIGNATURE_INPUT, sig_input)
                .header(syathir::http::HEADER_SIGNATURE, sig_val)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sig_res.status(), StatusCode::OK);
    let sig_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(sig_res.into_body(), 10_000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(sig_body["signature_verified"], true);

    // SSE + Last-Event-ID resumption
    let sse_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/stream")
                .header(syathir::http::HEADER_LAST_EVENT_ID, "tok_previous_99")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sse_res.status(), StatusCode::OK);
    assert_eq!(
        sse_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(sse_res.headers().get("x-accel-buffering").unwrap(), "no");
    let sse_text = String::from_utf8(
        axum::body::to_bytes(sse_res.into_body(), 10_000).await.unwrap().to_vec(),
    )
    .unwrap();
    assert!(sse_text.contains("resumed from tok_previous_99"));

    // CloudEvents, Link Pagination, Problem Details, Cache/Proxy Status, Early-Data, Client Hints
    let ce_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/cloudevents").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(ce_res.status(), StatusCode::OK);
    let ce_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(ce_res.into_body(), 10_000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(ce_body["specversion"], "1.0");
    assert_eq!(ce_body["source"], "/services/catalog");

    let paged_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/items?page=2&per_page=10")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    let link_hdr = paged_res.headers().get("link").unwrap().to_str().unwrap();
    assert!(link_hdr.contains("rel=\"first\"") && link_hdr.contains("rel=\"last\""));

    let prob_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/problem-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(prob_res.status(), StatusCode::UNPROCESSABLE_ENTITY);
    assert_eq!(
        prob_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );

    let cache_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/cached").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let cc_hdr = cache_res.headers().get("cache-control").unwrap().to_str().unwrap();
    assert!(cc_hdr.contains("max-age=3600") && cc_hdr.contains("stale-while-revalidate=60"));

    let early_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/api/protected-order")
                .header(syathir::http::HEADER_EARLY_DATA, "1")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(early_res.status(), StatusCode::TOO_EARLY);

    let hints_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/api/device-info")
                .header(syathir::http::HEADER_SEC_CH_UA_MOBILE, "?1")
                .header(syathir::http::HEADER_SEC_CH_UA_PLATFORM, "\"Android\"")
                .header(syathir::http::HEADER_SEC_CH_DPR, "2.0")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(hints_res.status(), StatusCode::OK);
    assert!(hints_res.headers().contains_key("accept-ch"));

    let cs_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/cache-status-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert!(cs_res
        .headers()
        .get("cache-status")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("syathir-cache; hit"));

    let ps_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/gateway-fail").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(ps_res.status(), StatusCode::BAD_GATEWAY);
    assert!(ps_res
        .headers()
        .get("proxy-status")
        .unwrap()
        .to_str()
        .unwrap()
        .contains("error=connection_refused"));

    // Reporting API, Health JSON, Security headers, UUIDv7, security.txt, ACME, SFV
    let report_res = router
        .clone()
        .oneshot(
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
        .await
        .unwrap();
    assert_eq!(report_res.status(), StatusCode::NO_CONTENT);

    let health_res = router
        .clone()
        .oneshot(Request::builder().uri("/health/live").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(health_res.status(), StatusCode::OK);
    assert!(health_res
        .headers()
        .get(header::CONTENT_TYPE)
        .unwrap()
        .to_str()
        .unwrap()
        .contains("application/health+json"));

    let sec_hdr_res = router
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(sec_hdr_res.headers().get("cross-origin-opener-policy").unwrap(), "same-origin");
    assert_eq!(sec_hdr_res.headers().get("alt-svc").unwrap(), "h3=\":443\"; ma=86400");

    let u7_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/uuid7-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let u7_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(u7_res.into_body(), 10_000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(&u7_body["id"].as_str().unwrap()[14..15], "7");

    let sec_txt_res = router
        .clone()
        .oneshot(Request::builder().uri("/.well-known/security.txt").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(sec_txt_res.status(), StatusCode::OK);

    let acme_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/acme-challenge/acme-tok-01")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(acme_res.status(), StatusCode::OK);

    let sfv_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/sfv-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let sfv_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(sfv_res.into_body(), 10_000).await.unwrap(),
    )
    .unwrap();
    let serialized_sfv = sfv_body["serialized"].as_str().unwrap();
    let mut parser = syathir::http::SfParser::new(serialized_sfv);
    let parsed_dict = parser.parse_dictionary().unwrap();
    assert_eq!(parsed_dict.get("priority").unwrap().item, syathir::http::SfItem::Integer(1));
}
