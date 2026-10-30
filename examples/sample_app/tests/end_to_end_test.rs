use sample_app::build_app;
use serde_json::json;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use syathir::http::axum;
use syathir::http::{header, Body, Request, StatusCode};
use syathir::prelude::*;
use tower::ServiceExt;

#[tokio::test]
async fn test_full_framework_lifecycle_and_subsystems() {
    let app_config = AppConfig::default();
    let (app, context) = build_app(app_config).await;

    // Hook a listener on event_bus to verify domain event dispatch
    let event_received = Arc::new(AtomicBool::new(false));
    let event_received_clone = event_received.clone();
    context.event_bus.listen_fn::<sample_app::modules::catalog::ProductCreatedEvent, _, _>(
        move |ev| {
            let flag = event_received_clone.clone();
            let name = ev.name.clone();
            async move {
                assert_eq!(name, "Mechanical Keyboard");
                flag.store(true, Ordering::SeqCst);
                Ok(())
            }
        },
    );

    // Verify cross-module contract was registered in app
    use sample_app::modules::catalog::contract::CatalogContract;
    use syathir::module::AppContracts;
    let catalog_contract = app
        .require_contract::<dyn CatalogContract>()
        .expect("CatalogContract must be registered in the ServiceContainer");

    let router = app.into_router();

    // -------------------------------------------------------------
    // 1. HEALTH & DATABASE READINESS PROBE (/readyz automatically added by with_database)
    // -------------------------------------------------------------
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

    // -------------------------------------------------------------
    // 2. INPUT VALIDATION & DATABASE PERSISTENCE (Fail on invalid input -> 422)
    // -------------------------------------------------------------
    let invalid_payload = json!({
        "name": "x", // too short (min 3)
        "price": 50,  // too low (min 100)
        "stock": -5   // negative stock
    });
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
    assert_eq!(
        val_res.status(),
        StatusCode::UNPROCESSABLE_ENTITY,
        "Validator must reject invalid input with 422 Unprocessable Entity"
    );

    // Valid product creation -> 201 Created and persists to SQLite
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

    // Verify domain event was dispatched and caught by the listener
    assert!(
        event_received.load(Ordering::SeqCst),
        "Domain EventBus must have dispatched and processed the event"
    );

    // Cross-module CatalogContract verification
    let product_summary = catalog_contract.get_product(1).await;
    assert!(product_summary.is_some(), "Product with id 1 must exist via CatalogContract");
    let summary = product_summary.unwrap();
    assert_eq!(summary.name, "Mechanical Keyboard");
    assert_eq!(summary.price, 1200000);
    assert!(summary.in_stock);

    let stock = catalog_contract.check_stock(1).await;
    assert_eq!(stock, 15, "CatalogContract::check_stock must return 15");

    // -------------------------------------------------------------
    // 3. CACHE-ASIDE PERSISTENCE & RETRIEVAL
    // -------------------------------------------------------------
    let list_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/catalog/products")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(list_res.status(), StatusCode::OK);
    let body_bytes = axum::body::to_bytes(list_res.into_body(), 1024 * 64)
        .await
        .unwrap();
    let body_json: serde_json::Value = serde_json::from_slice(&body_bytes).unwrap();
    assert_eq!(body_json["status"], "success");
    assert_eq!(body_json["data"][0]["name"], "Mechanical Keyboard");

    // -------------------------------------------------------------
    // 4. ASYNCHRONOUS JOB QUEUE
    // -------------------------------------------------------------
    let queue_payload = json!({
        "action": "ORDER_PLACED_AUDIT",
        "target_id": 9999
    });
    let q_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/queue/dispatch")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(queue_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(q_res.status(), StatusCode::ACCEPTED);
    assert_eq!(context.queue.len().await, 1);

    // Pop and handle job via worker abstraction
    let job = context.queue.pop().await.unwrap().expect("Job should exist in queue");
    assert_eq!(job.job_name(), "process_audit");
    job.handle().await.expect("Job execution should succeed");
    assert_eq!(context.queue.len().await, 0);

    // -------------------------------------------------------------
    // 5. STORAGE DISK MANAGER (PUT / GET / INTEGRITY)
    // -------------------------------------------------------------
    let file_content = "Syathir Enterprise File Storage Content 2026";
    let store_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/storage/file")
                .body(Body::from(file_content))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(store_res.status(), StatusCode::CREATED);

    let get_file_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/storage/file")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(get_file_res.status(), StatusCode::OK);
    let file_bytes = axum::body::to_bytes(get_file_res.into_body(), 1024 * 64)
        .await
        .unwrap();
    assert_eq!(String::from_utf8_lossy(&file_bytes), file_content);

    // -------------------------------------------------------------
    // 6. ENTERPRISE AUTHENTICATION & FAIL-CLOSED TOKEN REVOCATION
    // -------------------------------------------------------------
    let login_payload = json!({
        "email": "admin@syathir.dev",
        "password": "secret123"
    });
    let login_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/login")
                .header(header::CONTENT_TYPE, "application/json")
                .body(Body::from(login_payload.to_string()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(login_res.status(), StatusCode::OK);

    let login_bytes = axum::body::to_bytes(login_res.into_body(), 1024 * 64)
        .await
        .unwrap();
    let login_body: serde_json::Value = serde_json::from_slice(&login_bytes).unwrap();
    let token = login_body["token"]
        .as_str()
        .expect("Token string required");

    // Authenticated request to /auth/me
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

    // Logout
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

    // Revocation Fail-Closed check: accessing /auth/me with revoked token MUST return 401
    let unauth_res = router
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
    assert_eq!(unauth_res.status(), StatusCode::UNAUTHORIZED);

    // -------------------------------------------------------------
    // 7. RATE LIMITING MIDDLEWARE (Limit: 2 per minute)
    // -------------------------------------------------------------
    let req1 = router
        .clone()
        .oneshot(Request::builder().uri("/limited/action").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(req1.status(), StatusCode::OK);

    let req2 = router
        .clone()
        .oneshot(Request::builder().uri("/limited/action").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(req2.status(), StatusCode::OK);

    let req3 = router
        .clone()
        .oneshot(Request::builder().uri("/limited/action").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(
        req3.status(),
        StatusCode::TOO_MANY_REQUESTS,
        "3rd request must be blocked with 429 Too Many Requests"
    );
    assert!(req3.headers().contains_key("x-ratelimit-limit"));

    // -------------------------------------------------------------
    // 8. IDEMPOTENCY MIDDLEWARE (Duplicate requests replay cached response)
    // -------------------------------------------------------------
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
        idem_req1.headers().get("X-Idempotency-Status").and_then(|v| v.to_str().ok()),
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
        idem_req2.headers().get("X-Idempotency-Status").and_then(|v| v.to_str().ok()),
        Some("cached"),
        "Duplicate request must return cached idempotency status"
    );

    // -------------------------------------------------------------
    // 9. INTERNATIONALIZATION (i18n)
    // -------------------------------------------------------------
    let i18n_en = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/i18n/greet?lang=en")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(i18n_en.status(), StatusCode::OK);
    let en_bytes = axum::body::to_bytes(i18n_en.into_body(), 1024 * 64)
        .await
        .unwrap();
    let en_json: serde_json::Value = serde_json::from_slice(&en_bytes).unwrap();
    assert_eq!(en_json["greeting"], "Welcome to Syathir!");

    let i18n_id = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/i18n/greet?lang=id")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(i18n_id.status(), StatusCode::OK);
    let id_bytes = axum::body::to_bytes(i18n_id.into_body(), 1024 * 64)
        .await
        .unwrap();
    let id_json: serde_json::Value = serde_json::from_slice(&id_bytes).unwrap();
    assert_eq!(id_json["greeting"], "Selamat datang di Syathir!");

    // -------------------------------------------------------------
    // 10. INTERACTIVE OPENAPI DOCUMENTATION (SCALAR & SWAGGER UI)
    // -------------------------------------------------------------
    let docs_res = router
        .clone()
        .oneshot(Request::builder().uri("/docs").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(docs_res.status(), StatusCode::OK);
    let docs_bytes = axum::body::to_bytes(docs_res.into_body(), 1024 * 64).await.unwrap();
    let docs_html = String::from_utf8_lossy(&docs_bytes);
    assert!(docs_html.contains("@scalar/api-reference"));

    let swagger_res = router
        .clone()
        .oneshot(Request::builder().uri("/docs/swagger").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(swagger_res.status(), StatusCode::OK);
    let swagger_bytes = axum::body::to_bytes(swagger_res.into_body(), 1024 * 64).await.unwrap();
    let swagger_html = String::from_utf8_lossy(&swagger_bytes);
    assert!(swagger_html.contains("swagger-ui-dist"));

    // -------------------------------------------------------------
    // 11. REAL-TIME MULTI-CHANNEL SSE BROADCAST ENGINE
    // -------------------------------------------------------------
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

    // -------------------------------------------------------------
    // 12. WEBHOOK SIGNATURE VERIFICATION WITH REPLAY PROTECTION
    // -------------------------------------------------------------
    let webhook_body = b"{\"event\":\"payment.success\",\"order_id\":8801}";
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();

    // Invalid signature -> 401 Unauthorized
    let unauth_webhook = router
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
    assert_eq!(unauth_webhook.status(), StatusCode::UNAUTHORIZED);

    // Valid HMAC calculation -> 200 OK
    use hmac::{Hmac, Mac};
    use sha2::Sha256;
    let mut mac = Hmac::<Sha256>::new_from_slice(b"secret_webhook_key_2026").unwrap();
    let mut signed_data = Vec::new();
    signed_data.extend_from_slice(now.to_string().as_bytes());
    signed_data.push(b'.');
    signed_data.extend_from_slice(webhook_body);
    mac.update(&signed_data);
    let valid_signature = hex::encode(mac.finalize().into_bytes());

    let auth_webhook = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/webhooks/payment")
                .header("x-signature", valid_signature)
                .header("x-timestamp", now.to_string())
                .body(Body::from(webhook_body.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(auth_webhook.status(), StatusCode::OK);

    // -------------------------------------------------------------
    // 13. BATCH QUEUE ENQUEUEING & UNIFIED QUEUE STATS
    // -------------------------------------------------------------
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
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/queue/stats")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stats_res.status(), StatusCode::OK);
    let stats_body = axum::body::to_bytes(stats_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    let stats_json: serde_json::Value = serde_json::from_slice(&stats_body).unwrap();
    assert!(
        stats_json["pending"].as_u64().unwrap_or(0) >= 3,
        "Pending queue count must reflect batch enqueueing"
    );

    // -------------------------------------------------------------
    // 14. QUEUED EMAIL DISPATCHING
    // -------------------------------------------------------------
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

    // -------------------------------------------------------------
    // 15. CHUNKED STREAMING STORAGE DOWNLOADS
    // -------------------------------------------------------------
    let test_content = b"Chunked streaming storage download payload verification 2026";
    let put_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/storage/file")
                .body(Body::from(test_content.to_vec()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(put_res.status(), StatusCode::CREATED);

    let stream_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/storage/stream/test_doc.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(stream_res.status(), StatusCode::OK);
    assert_eq!(
        stream_res
            .headers()
            .get(header::CONTENT_TYPE)
            .unwrap()
            .to_str()
            .unwrap(),
        "application/octet-stream"
    );
    let streamed_bytes = axum::body::to_bytes(stream_res.into_body(), 1024 * 1024)
        .await
        .unwrap();
    assert_eq!(streamed_bytes.as_ref(), test_content);

    // Stream download non-existent -> 404
    let not_found_stream = router
        .clone()
        .oneshot(
            Request::builder()
                .method("GET")
                .uri("/storage/stream/missing_file.bin")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(not_found_stream.status(), StatusCode::NOT_FOUND);

    // -------------------------------------------------------------
    // 16. PERSISTENT DATABASE TOKEN STORE VERIFICATION
    // -------------------------------------------------------------
    use syathir::auth::DatabaseTokenStore;
    use syathir::auth::TokenStore;
    let db_token_store = DatabaseTokenStore::new(Arc::new(context.db.conn.clone()));
    db_token_store
        .ensure_table()
        .await
        .expect("DatabaseTokenStore must auto-migrate schema and initialize");

    let issued_token = db_token_store
        .issue("enterprise_auditor_99")
        .await
        .expect("Must issue token into database store");
    assert!(!issued_token.is_empty());

    let validated_user = db_token_store
        .subject(&issued_token)
        .await
        .expect("Must validate token from database store");
    assert_eq!(
        validated_user,
        Some("enterprise_auditor_99".to_string()),
        "Validated user ID must match issued subject"
    );

    db_token_store
        .revoke(&issued_token)
        .await
        .expect("Must revoke token in database store");

    let revoked_user = db_token_store
        .subject(&issued_token)
        .await
        .expect("Revoked token validation must not error");
    assert_eq!(
        revoked_user, None,
        "Revoked token must return None on subsequent validation"
    );

    // -------------------------------------------------------------
    // 25. GLOBAL WEB STANDARDS E2E VERIFICATION (W3C, RFC, CNCF)
    // -------------------------------------------------------------
    // A. W3C Server-Sent Events (SSE) streaming verification
    let sse_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/stream").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(sse_res.status(), StatusCode::OK);
    assert_eq!(
        sse_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "text/event-stream; charset=utf-8"
    );
    assert_eq!(
        sse_res.headers().get("x-accel-buffering").unwrap(),
        "no"
    );

    // B. CNCF CloudEvents 1.0 verification
    let ce_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/cloudevents").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(ce_res.status(), StatusCode::OK);
    let ce_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(ce_res.into_body(), 10000).await.unwrap()
    ).unwrap();
    assert_eq!(ce_body["specversion"], "1.0");
    assert_eq!(ce_body["source"], "/services/catalog");
    assert_eq!(ce_body["type"], "com.syathir.catalog.product.viewed");

    // C. RFC 8288 Link pagination verification
    let paged_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/items?page=2&per_page=10").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(paged_res.status(), StatusCode::OK);
    let link_hdr = paged_res.headers().get("link").expect("Link header must exist").to_str().unwrap();
    assert!(link_hdr.contains("rel=\"first\""));
    assert!(link_hdr.contains("rel=\"prev\""));
    assert!(link_hdr.contains("rel=\"next\""));
    assert!(link_hdr.contains("rel=\"last\""));

    // D. RFC 9457 Problem Details verification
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
    let prob_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(prob_res.into_body(), 10000).await.unwrap()
    ).unwrap();
    assert_eq!(prob_body["title"], "Unprocessable Content");
    assert_eq!(prob_body["invalid_params"][0]["name"], "email");

    // E. W3C Clear-Site-Data on logout verification
    let logout_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/auth/logout")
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

    // ── 26. Modern Standards Round 2: Caching, Standard Webhooks, Health & Security ─
    // A. RFC 9111 HTTP Caching & SWR
    let cache_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/cached").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(cache_res.status(), StatusCode::OK);
    let cc_hdr = cache_res.headers().get("cache-control").unwrap().to_str().unwrap();
    assert!(cc_hdr.contains("public"));
    assert!(cc_hdr.contains("max-age=3600"));
    assert!(cc_hdr.contains("stale-while-revalidate=60"));
    let vary_hdr = cache_res.headers().get("vary").unwrap().to_str().unwrap();
    assert!(vary_hdr.contains("Accept-Encoding"));
    assert!(vary_hdr.contains("Origin"));

    // B. Standard Webhooks (standardwebhooks.com) verification
    let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
    let msg_id = "msg_test_round2_999";
    let payload = br#"{"order_id":"ORD-999","paid":true}"#;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let sig = syathir::http::WebhookVerifier::sign_standard_webhook(secret, msg_id, now, payload).unwrap();

    let wh_res = router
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
    assert_eq!(wh_res.status(), StatusCode::OK);

    // C. Modern Browser Security Headers & Alt-Svc
    let sec_res = router
        .clone()
        .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
        .await
        .unwrap();
    let hdrs = sec_res.headers();
    assert_eq!(hdrs.get("cross-origin-opener-policy").unwrap(), "same-origin");
    assert_eq!(hdrs.get("cross-origin-resource-policy").unwrap(), "same-origin");
    assert_eq!(hdrs.get("alt-svc").unwrap(), "h3=\":443\"; ma=86400");
    assert!(hdrs.get("permissions-policy").unwrap().to_str().unwrap().contains("camera=()"));

    // D. IETF application/health+json probe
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

    // ── 27. Modern Standards Round 3: RateLimit, SSE Last-Event-ID, Early-Data & Client Hints ─
    // A. W3C SSE Last-Event-ID resume verification
    let sse_resume_res = router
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
    assert_eq!(sse_resume_res.status(), StatusCode::OK);
    let sse_resume_bytes = axum::body::to_bytes(sse_resume_res.into_body(), 10000).await.unwrap();
    let sse_resume_text = String::from_utf8(sse_resume_bytes.to_vec()).unwrap();
    assert!(sse_resume_text.contains("resumed from tok_previous_99"));

    // B. RFC 8470 TLS 1.3 0-RTT Anti-Replay (Early-Data: 1 on POST rejected with 425)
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
    assert_eq!(
        early_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );

    // C. W3C Client Hints (Accept-CH & ClientHints extractor)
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
    let hints_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(hints_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(hints_body["is_mobile"], true);
    assert_eq!(hints_body["platform"], "Android");

    // D. Auth failure emits RFC 9457 application/problem+json
    let failed_auth_res = router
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
    assert_eq!(failed_auth_res.status(), StatusCode::UNAUTHORIZED);
    assert_eq!(
        failed_auth_res.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/problem+json"
    );

    // ── 28. Modern Standards Round 4: Introspection, Cache-Status, Proxy-Status, Reporting API
    // A. RFC 7662 OAuth 2.0 Token Introspection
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
    assert_eq!(introspect_res.status(), StatusCode::OK);
    let introspect_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(introspect_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(introspect_body["active"], false);

    // B. RFC 9211 Cache-Status Header
    let cs_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/cache-status-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(cs_res.status(), StatusCode::OK);
    let cs_hdr = cs_res.headers().get("cache-status").unwrap().to_str().unwrap();
    assert!(cs_hdr.contains("syathir-cache; hit"));
    assert!(cs_hdr.contains("ttl=3600"));

    // C. RFC 9209 Proxy-Status Header
    let ps_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/gateway-fail").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(ps_res.status(), StatusCode::BAD_GATEWAY);
    let ps_hdr = ps_res.headers().get("proxy-status").unwrap().to_str().unwrap();
    assert!(ps_hdr.contains("syathir; error=connection_refused"));
    assert!(ps_hdr.contains("next-hop=\"10.0.0.8:5432\""));

    // D. W3C Reporting API (application/reports+json)
    let report_payload = json!([{
        "type": "csp-violation",
        "age": 45,
        "url": "https://syathir.dev/app",
        "body": { "blockedURL": "http://insecure.cdn.com/bad.js" }
    }]);
    let report_res = router
        .clone()
        .oneshot(
            Request::builder()
                .method("POST")
                .uri("/reports")
                .header("content-type", "application/reports+json")
                .body(Body::from(serde_json::to_vec(&report_payload).unwrap()))
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(report_res.status(), StatusCode::NO_CONTENT);

    // ── 29. Modern Standards Round 5: OAuth Discovery, UUIDv7, RFC 9421 Signatures, Queue Trace
    // A. RFC 8414 OAuth 2.0 Authorization Server Metadata Discovery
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
        &axum::body::to_bytes(meta_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    assert!(meta_body["token_endpoint"].as_str().unwrap().contains("/auth/login"));
    assert!(meta_body["introspection_endpoint"].as_str().unwrap().contains("/auth/introspect"));

    // B. RFC 9562 UUIDv7 Time-Ordered Unique Identifier
    let u7_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/uuid7-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(u7_res.status(), StatusCode::OK);
    let u7_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(u7_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    let u7_str = u7_body["id"].as_str().unwrap();
    assert_eq!(u7_str.len(), 36);
    assert_eq!(&u7_str[14..15], "7"); // Version 7 check

    // C. RFC 9421 HTTP Message Signatures (Signature-Input & Signature)
    const SECRET: &[u8] = b"bank_shared_secret_key_2026";
    let (sig_input, sig) = syathir::http::HttpMessageSigner::sign(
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
                .header(syathir::http::HEADER_SIGNATURE, sig)
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sig_res.status(), StatusCode::OK);
    let sig_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(sig_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(sig_body["signature_verified"], true);

    // D. W3C Distributed Tracing across Queue JobPayload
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

    // ── 30. Modern Standards Round 6: Security.txt, ACME HTTP-01, RFC 9440 Client-Cert, RFC 8941/9651 SFV
    // A. RFC 9116 security.txt
    let sec_res = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/security.txt")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(sec_res.status(), StatusCode::OK);
    let sec_txt = String::from_utf8(
        axum::body::to_bytes(sec_res.into_body(), 10000).await.unwrap().to_vec(),
    )
    .unwrap();
    assert!(sec_txt.contains("Contact: mailto:security@syathir.dev"));
    assert!(sec_txt.contains("Expires: 2027-12-31T23:59:59Z"));
    assert!(sec_txt.contains("Preferred-Languages: en, id"));

    // Legacy /security.txt fallback
    let sec_fallback = router
        .clone()
        .oneshot(Request::builder().uri("/security.txt").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(sec_fallback.status(), StatusCode::OK);

    // B. RFC 8555 ACME HTTP-01 Webroot Challenge Responder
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
    let acme_body = String::from_utf8(
        axum::body::to_bytes(acme_res.into_body(), 10000).await.unwrap().to_vec(),
    )
    .unwrap();
    assert_eq!(acme_body, "acme-tok-01.key-auth-xyz");

    // Unregistered token should 404
    let acme_404 = router
        .clone()
        .oneshot(
            Request::builder()
                .uri("/.well-known/acme-challenge/nonexistent")
                .body(Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(acme_404.status(), StatusCode::NOT_FOUND);

    // C. RFC 9440 Client-Cert mTLS Gateway Header
    // 1. Missing header -> 401 Unauthorized
    let mtls_missing = router
        .clone()
        .oneshot(Request::builder().uri("/api/mtls-protected").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(mtls_missing.status(), StatusCode::UNAUTHORIZED);

    // 2. Valid Client-Cert header -> 200 OK
    let sample_der = b"RFC9440-DER-CERT-DATA-SAMPLE".to_vec();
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
        &axum::body::to_bytes(mtls_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    assert_eq!(mtls_body["status"], "authenticated");
    assert_eq!(mtls_body["der_len"], 28);
    assert_eq!(mtls_body["pem_prefix"], "-----BEGIN CERTIFICATE-----");

    // D. RFC 8941 & RFC 9651 Structured Fields for HTTP
    let sfv_res = router
        .clone()
        .oneshot(Request::builder().uri("/api/sfv-demo").body(Body::empty()).unwrap())
        .await
        .unwrap();
    assert_eq!(sfv_res.status(), StatusCode::OK);
    let sfv_body: serde_json::Value = serde_json::from_slice(
        &axum::body::to_bytes(sfv_res.into_body(), 10000).await.unwrap(),
    )
    .unwrap();
    let serialized_sfv = sfv_body["serialized"].as_str().unwrap();
    assert!(serialized_sfv.contains("priority=1;urgent"));
    assert!(serialized_sfv.contains("source=cloud-gateway"));
    assert!(serialized_sfv.contains("cacheable"));

    // Verify parsing back with SfParser
    let mut parser = syathir::http::SfParser::new(serialized_sfv);
    let parsed_dict = parser.parse_dictionary().unwrap();
    assert_eq!(
        parsed_dict.get("priority").unwrap().item,
        syathir::http::SfItem::Integer(1)
    );
    assert_eq!(
        parsed_dict.get("priority").unwrap().parameters[0].0,
        "urgent"
    );
    assert_eq!(
        parsed_dict.get("cacheable").unwrap().item,
        syathir::http::SfItem::Boolean(true)
    );
}
