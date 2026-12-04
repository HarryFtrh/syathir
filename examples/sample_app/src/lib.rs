pub mod config;
pub mod modules;

use std::sync::Arc;

use syathir::module::AppModules;
use syathir::prelude::*;
use syathir::http::sse::{sse, SseEvent};
use syathir::http::problem::ProblemDetails;
use syathir::event::CloudEvent;
use syathir::http::pagination::{PaginatedResponse, PaginationParams};
use syathir::http::futures_util;

use crate::modules::catalog::CatalogModule;

// ─── Background Jobs ─────────────────────────────────────────────────────────

#[derive(Clone, serde::Serialize, serde::Deserialize, Debug)]
pub struct ProcessAuditJob {
    pub action: String,
    pub target_id: i64,
}

#[async_trait::async_trait]
impl Job for ProcessAuditJob {
    async fn handle(&self) -> syathir::core::Result<()> {
        tracing::info!(
            action = %self.action,
            target_id = self.target_id,
            "Processing audit job in background"
        );
        Ok(())
    }

    fn job_name(&self) -> &str {
        "process_audit"
    }
}

// ─── App Context ──────────────────────────────────────────────────────────────

/// Shared application state returned from `build_app` for use in tests and workers.
pub struct AppStateContext {
    pub db: Db,
    pub cache: Cache,
    pub event_bus: EventBus,
    pub queue: MemoryQueue,
    pub storage: Storage,
    pub limiter: Limiter,
    pub translator: Translator,
    pub view_engine: syathir::view::ViewEngine,
    pub broadcast_hub: Arc<BroadcastHub>,
    pub mail: Mail,
}

// ─── App Builder ──────────────────────────────────────────────────────────────

/// Bootstrap the full application.
///
/// Framework services are wired onto `App` via `.with_*()` extension methods.
/// Modules then resolve their dependencies via `app.require::<T>()` inside
/// `Module::register()` — no manual field passing needed.
pub async fn build_app(app_config: AppConfig) -> (App, Arc<AppStateContext>) {
    // 1. SQLite in-memory DB + initial DDL
    let db = Db::memory()
        .await
        .expect("Failed to initialize in-memory database");
    db.conn
        .execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS products (
                id    INTEGER PRIMARY KEY AUTOINCREMENT,
                name  TEXT    NOT NULL,
                price INTEGER NOT NULL,
                stock INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit_logs (
                id        INTEGER  PRIMARY KEY AUTOINCREMENT,
                action    TEXT     NOT NULL,
                timestamp DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            "#,
        )
        .await
        .expect("Failed to run schema DDL migrations");

    // 2. In-memory Cache
    let cache = Cache::memory();

    // 3. Domain Event Bus
    let event_bus = EventBus::new();

    // 4. Job Queue
    let queue = MemoryQueue::new();

    // 5. Storage — memory disk registered as "local"
    let mut storage = Storage::new();
    let mem_disk = syathir::storage::Disk::new(Arc::new(syathir::storage::MemoryDisk::default()));
    storage.register("local", mem_disk);

    // 6. Rate Limiter
    let limiter = Limiter::per_minute(2);

    // 7. i18n Translator
    let translator = Translator::new()
        .with_default_locale("en")
        .with_fallback_locale("en");
    translator
        .load_json(
            "en",
            r#"{"greeting": "Welcome to Syathir!", "order": {"placed": "Order placed successfully."}}"#,
        )
        .await
        .expect("Failed to load en translations");
    translator
        .load_json(
            "id",
            r#"{"greeting": "Selamat datang di Syathir!", "order": {"placed": "Pesanan berhasil dibuat."}}"#,
        )
        .await
        .expect("Failed to load id translations");

    // 8. HTML View Engine
    let view_engine = syathir::view::ViewEngine::new();
    view_engine.register("welcome", include_str!("views/welcome.html"));

    // 9. Auth (in-memory user for demo)
    let auth = Auth::memory_user("admin@syathir.dev", "Administrator", "secret123");

    // 10. Real-time Multi-Channel Broadcast Engine
    let broadcast_hub = Arc::new(BroadcastHub::new());

    // 11. Mailer (in-memory for demo & tests)
    let mail = Mail::in_memory();

    // 12. ACME HTTP-01 Webroot Challenge Store (RFC 8555)
    let acme_store = AcmeChallengeStore::new();
    acme_store.register("acme-tok-01", "acme-tok-01.key-auth-xyz");

    // ── Return context for tests / workers ────────────────────────────────────
    let context = Arc::new(AppStateContext {
        db: db.clone(),
        cache: cache.clone(),
        event_bus: event_bus.clone(),
        queue: queue.clone(),
        storage: storage.clone(),
        limiter: limiter.clone(),
        translator: translator.clone(),
        view_engine: view_engine.clone(),
        broadcast_hub: broadcast_hub.clone(),
        mail: mail.clone(),
    });

    // ── Scaffold App ──────────────────────────────────────────────────────────
    //
    // NOTE: `.with_database()` / `.with_cache()` / `.with_event_bus()` each
    // register the service into the App's ServiceContainer so that
    // `CatalogModule::register` can call `app.require::<Db>()` without
    // receiving constructor arguments.
    let app = App::with_app_config(app_config)
        .with_health_checks()
        .with_telemetry(Arc::new(MetricsRegistry::new()))
        .with_inspector(Arc::new(Inspector::default()))
        .with_w3c_trace()
        .with_server_timing()
        .with_etag()
        .with_security_headers()
        // ── Wire framework services (must come BEFORE module mounts) ──────────
        .with_database(db.clone())
        .with_cache(cache.clone())
        .with_event_bus(event_bus.clone())
        .with_memory_queue(queue.clone())
        .with_storage(storage.clone())
        .with_mail(mail.clone())
        .with_i18n(translator.clone())
        .with_view_engine(view_engine.clone())
        .with_auth(auth)
        .with_acme_challenge(acme_store)
        .with_security_txt(
            SecurityTxtConfig::new("mailto:security@syathir.dev", "2027-12-31T23:59:59Z")
                .with_canonical("https://syathir.dev/.well-known/security.txt")
                .with_policy("https://syathir.dev/security-policy")
                .with_preferred_languages("en, id"),
        )
        .with_public_dir()
        // ── Application routes ────────────────────────────────────────────────
        .route(
            "/",
            get({
                let ve = view_engine.clone();
                move |headers: HeaderMap| {
                    let ve = ve.clone();
                    async move {
                        let accepts_json = headers
                            .get(header::ACCEPT)
                            .and_then(|v| v.to_str().ok())
                            .map(|s| s.contains("application/json") && !s.contains("text/html"))
                            .unwrap_or(false);

                        if accepts_json {
                            return (
                                [(header::CONTENT_TYPE, "application/json")],
                                serde_json::json!({
                                    "framework": "Syathir",
                                    "status": "healthy"
                                })
                                .to_string(),
                            )
                                .into_response();
                        }

                        let html = ve
                            .render(
                                "welcome",
                                &serde_json::json!({
                                    "app_name": "Syathir Console",
                                    "status": "Healthy & Operational"
                                }),
                            )
                            .unwrap_or_else(|e| format!("<h1>Error rendering template: {e}</h1>"));
                        Html(html).into_response()
                    }
                }
            }),
        )
        // Queue dispatch test
        .route(
            "/queue/dispatch",
            post({
                let q = queue.clone();
                move |Json(payload): Json<ProcessAuditJob>| {
                    let q = q.clone();
                    async move {
                        q.push(Box::new(payload)).await.map_err(|e| {
                            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                        Ok::<_, (StatusCode, String)>((
                            StatusCode::ACCEPTED,
                            Json(serde_json::json!({ "queued": true })),
                        ))
                    }
                }
            }),
        )
        // Batch Queue dispatch
        .route(
            "/queue/batch",
            post({
                let q = queue.clone();
                move |Json(payloads): Json<Vec<ProcessAuditJob>>| {
                    let q = q.clone();
                    async move {
                        let count = payloads.len();
                        let jobs: Vec<Box<dyn Job>> = payloads
                            .into_iter()
                            .map(|p| Box::new(p) as Box<dyn Job>)
                            .collect();
                        q.push_batch(jobs).await.map_err(|e| {
                            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                        Ok::<_, (StatusCode, String)>((
                            StatusCode::ACCEPTED,
                            Json(serde_json::json!({ "queued_count": count })),
                        ))
                    }
                }
            }),
        )
        // Queue Stats inspection
        .route(
            "/queue/stats",
            get({
                let q = queue.clone();
                move || {
                    let q = q.clone();
                    async move {
                        let stats = q.stats().await.map_err(|e| {
                            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                        Ok::<_, (StatusCode, String)>((
                            StatusCode::OK,
                            Json(serde_json::json!({
                                "pending": stats.pending,
                                "in_flight": stats.in_flight,
                                "failed": stats.failed
                            })).to_string(),
                        ))
                    }
                }
            }),
        )
        // Queued Mail dispatch
        .route(
            "/mail/dispatch",
            post({
                let m = mail.clone();
                let q = queue.clone();
                move |Json(payload): Json<serde_json::Value>| {
                    let m = m.clone();
                    let q = q.clone();
                    async move {
                        let to = payload.get("to").and_then(|v| v.as_str()).unwrap_or("user@example.com");
                        let subject = payload.get("subject").and_then(|v| v.as_str()).unwrap_or("System Notice");
                        let body = payload.get("body").and_then(|v| v.as_str()).unwrap_or("<p>Hello!</p>");
                        let msg = syathir::mail::Message::to(to).subject(subject).html(body);
                        m.send_queued(&q, msg).await.map_err(|e| {
                            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                        Ok::<_, (StatusCode, String)>((
                            StatusCode::ACCEPTED,
                            Json(serde_json::json!({ "queued": true, "recipient": to })),
                        ))
                    }
                }
            }),
        )
        // Storage test endpoints
        .route(
            "/storage/file",
            post({
                let s = storage.clone();
                move |body: Bytes| {
                    let s = s.clone();
                    async move {
                        s.put("test_doc.txt", &body).await.map_err(|e| {
                            (StatusCode::INTERNAL_SERVER_ERROR, e.to_string())
                        })?;
                        Ok::<_, (StatusCode, String)>((StatusCode::CREATED, "file stored"))
                    }
                }
            })
            .get({
                let s = storage.clone();
                move || {
                    let s = s.clone();
                    async move {
                        match s.get("test_doc.txt").await {
                            Ok(bytes) => Ok(bytes),
                            Err(_) => Err((StatusCode::NOT_FOUND, "file not found")),
                        }
                    }
                }
            }),
        )
        // Streaming Storage Download (chunked AsyncRead streaming)
        .route(
            "/storage/stream/{filename}",
            get({
                let s = storage.clone();
                move |Path(filename): Path<String>| {
                    let s = s.clone();
                    async move {
                        match s.get_stream(&filename).await {
                            Ok(reader) => {
                                let stream = tokio_util::io::ReaderStream::new(reader);
                                let body = Body::from_stream(stream);
                                Ok::<_, (StatusCode, &'static str)>((
                                    [(header::CONTENT_TYPE, "application/octet-stream")],
                                    body,
                                ))
                            }
                            Err(_) => Err((StatusCode::NOT_FOUND, "file not found")),
                        }
                    }
                }
            }),
        )
        // i18n demo endpoint
        .route(
            "/i18n/greet",
            get({
                let t = translator.clone();
                move |Query(params): Query<std::collections::HashMap<String, String>>| {
                    let t = t.clone();
                    async move {
                        let lang = params.get("lang").map(|s| s.as_str()).unwrap_or("en");
                        let greeting = t.trans(lang, "greeting", &[]).await;
                        Json(serde_json::json!({ "lang": lang, "greeting": greeting }))
                    }
                }
            }),
        )
        // Rate-limited route
        .nest(
            "/limited",
            Router::new()
                .route(
                    "/action",
                    get(|| async {
                        Json(serde_json::json!({ "status": "ok", "message": "allowed" }))
                    }),
                )
                .layer(axum::middleware::from_fn_with_state(
                    limiter,
                    syathir::limiter::rate_limit_middleware,
                )),
        )
        // Idempotency demo
        .nest(
            "/payments",
            Router::new()
                .route(
                    "/charge",
                    post(|| async {
                        Json(serde_json::json!({ "status": "paid", "tx_id": "tx_998877" }))
                    }),
                )
                .layer(axum::middleware::from_fn(syathir::http::idempotency_middleware))
                .layer(Extension(IdempotencyStore::new())),
        )
        // ── Interactive OpenAPI Documentation (Scalar & Swagger UI) ───────────
        .route(
            "/docs",
            get(|| async {
                Html(render_scalar_html("/docs/openapi.json", "Syathir API Reference"))
            }),
        )
        .route(
            "/docs/swagger",
            get(|| async {
                Html(render_swagger_html("/docs/openapi.json", "Syathir Swagger UI"))
            }),
        )
        .route(
            "/docs/openapi.json",
            get(|| async {
                Json(serde_json::json!({
                    "openapi": "3.1.0",
                    "info": {
                        "title": "Syathir Enterprise Sample API",
                        "version": "1.0.0",
                        "description": "Production modular monolith API built with the Syathir Rust framework."
                    },
                    "paths": {
                        "/readyz": {
                            "get": {
                                "summary": "Readiness Health Check",
                                "responses": { "200": { "description": "Operational" } }
                            }
                        },
                        "/catalog/products": {
                            "get": {
                                "summary": "List all products in catalog",
                                "responses": { "200": { "description": "List of products" } }
                            },
                            "post": {
                                "summary": "Create a new product",
                                "responses": {
                                    "201": { "description": "Product created" },
                                    "422": { "description": "Validation failed" }
                                }
                            }
                        },
                        "/webhooks/payment": {
                            "post": {
                                "summary": "Payment Gateway Webhook Callback",
                                "responses": {
                                    "200": { "description": "Webhook verified and processed" },
                                    "401": { "description": "Invalid signature or expired timestamp" }
                                }
                            }
                        }
                    }
                }))
            }),
        )
        // ── Real-Time SSE Multi-Channel Broadcast ─────────────────────────────
        .nest(
            "/events",
            Router::new()
                .route(
                    "/{channel}",
                    get({
                        let hub = broadcast_hub.clone();
                        move |Path(channel): Path<String>| {
                            let hub = hub.clone();
                            async move {
                                syathir::http::broadcast::sse_channel_handler(State(hub), Path(channel)).await
                            }
                        }
                    }),
                )
                .route(
                    "/{channel}/publish",
                    post({
                        let hub = broadcast_hub.clone();
                        move |Path(channel): Path<String>, Json(payload): Json<serde_json::Value>| {
                            let hub = hub.clone();
                            async move {
                                let event_name = payload["event"].as_str().unwrap_or("message");
                                let data = payload["data"].clone();
                                let receivers = hub.publish(&channel, event_name, data).await;
                                Json(serde_json::json!({ "published": true, "subscribers": receivers }))
                            }
                        }
                    }),
                ),
        )
        // ── Webhook Signature Verifier Demo ───────────────────────────────────
        .route(
            "/webhooks/payment",
            post(|headers: HeaderMap, body: Bytes| async move {
                const WEBHOOK_SECRET: &[u8] = b"secret_webhook_key_2026";
                let signature = headers
                    .get("x-signature")
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();

                let timestamp = headers
                    .get("x-timestamp")
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or_default();

                let verified = WebhookVerifier::verify_timestamped_hmac(
                    WEBHOOK_SECRET,
                    &body,
                    timestamp,
                    signature,
                    300,
                )
                .unwrap_or(false);

                if !verified {
                    return (
                        StatusCode::UNAUTHORIZED,
                        Json(serde_json::json!({ "error": "Invalid webhook signature or expired timestamp" })),
                    );
                }

                (
                    StatusCode::OK,
                    Json(serde_json::json!({ "status": "processed", "verified": true })),
                )
            }),
        )
        // ── W3C Server-Sent Events (SSE) AI Streaming Demo ────────────────────
        .route(
            "/api/stream",
            get(|last_id: LastEventId| async move {
                let mut chunks = Vec::new();
                if let Some(ref prev) = last_id.0 {
                    chunks.push(SseEvent::new(format!("resumed from {prev}")).event("system"));
                }
                chunks.extend(vec![
                    SseEvent::new("Halo ").event("token").id("tok_1"),
                    SseEvent::new("dari ").event("token").id("tok_2"),
                    SseEvent::new("Syathir!").event("token").id("tok_3"),
                ]);
                sse(futures_util::stream::iter(chunks))
            }),
        )
        // ── W3C Client Hints Demo ─────────────────────────────────────────────
        .route(
            "/api/device-info",
            get(|hints: ClientHints| async move {
                (
                    StatusCode::OK,
                    Json(serde_json::json!({
                        "is_mobile": hints.is_mobile,
                        "platform": hints.platform,
                        "dpr": hints.dpr,
                    })),
                )
            })
            .layer(axum::middleware::from_fn(syathir::http::client_hints_middleware)),
        )
        // ── RFC 8470 TLS 1.3 0-RTT Anti-Replay Demo ───────────────────────────
        .route(
            "/api/protected-order",
            post(|| async {
                (StatusCode::CREATED, Json(serde_json::json!({ "order_created": true })))
            })
            .layer(axum::middleware::from_fn(syathir::http::early_data_middleware)),
        )
        // ── CNCF CloudEvents 1.0 Demo ─────────────────────────────────────────
        .route(
            "/api/cloudevents",
            get(|| async {
                let event = CloudEvent::new(
                    "/services/catalog",
                    "com.syathir.catalog.product.viewed",
                    serde_json::json!({ "product_id": 42, "viewer": "anonymous" }),
                )
                .with_subject("product_42");
                (StatusCode::OK, Json(event))
            }),
        )
        // ── RFC 8288 Link Pagination Demo ─────────────────────────────────────
        .route(
            "/api/items",
            get(|q: PaginationParams| async move {
                let items = vec!["item1", "item2", "item3"];
                let paged = PaginatedResponse::new(items, q.page, q.per_page, 50);
                paged.into_response_with_link("https://syathir.dev/api/items")
            }),
        )
        // ── RFC 9457 Problem Details Demo ─────────────────────────────────────
        .route(
            "/api/problem-demo",
            get(|| async {
                ProblemDetails::new(StatusCode::UNPROCESSABLE_ENTITY, "Unprocessable Content")
                    .detail("Simulated validation error for testing RFC 9457")
                    .with_invalid_param("email", "must be a valid email format")
            }),
        )
        // ── RFC 9111 HTTP Caching & SWR Demo ──────────────────────────────────
        .route(
            "/api/cached",
            get(|| async {
                Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::from(r#"{"cached":true}"#))
                    .unwrap()
                    .with_cache_control(
                        CacheControl::public()
                            .max_age(std::time::Duration::from_secs(3600))
                            .stale_while_revalidate(std::time::Duration::from_secs(60)),
                    )
                    .with_vary(&["Accept-Encoding", "Origin"])
            }),
        )
        // ── Standard Webhooks Demo (standardwebhooks.com) ─────────────────────
        .route(
            "/api/webhooks/standard",
            post(|headers: HeaderMap, body: Bytes| async move {
                let msg_id = headers
                    .get(HEADER_WEBHOOK_ID)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();
                let timestamp = headers
                    .get(HEADER_WEBHOOK_TIMESTAMP)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|s| s.parse::<u64>().ok())
                    .unwrap_or_default();
                let sig = headers
                    .get(HEADER_WEBHOOK_SIGNATURE)
                    .and_then(|v| v.to_str().ok())
                    .unwrap_or_default();

                let secret = "whsec_MfKQ9r8GKYqrTwjUPD8ILPZIo2LaLaSw";
                match WebhookVerifier::verify_standard_webhook(secret, msg_id, timestamp, &body, sig, 300) {
                    Ok(true) => (StatusCode::OK, Json(serde_json::json!({ "verified": true }))).into_response(),
                    _ => (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "verified": false }))).into_response(),
                }
            }),
        )
        // ── RFC 9211 Cache-Status Demo ────────────────────────────────────────
        .route(
            "/api/cache-status-demo",
            get(|| async {
                Response::builder()
                    .status(StatusCode::OK)
                    .body(Body::from(r#"{"cached":true}"#))
                    .unwrap()
                    .with_cache_status(CacheStatus::hit("syathir-cache").ttl(3600))
            }),
        )
        // ── RFC 9209 Proxy-Status Demo ────────────────────────────────────────
        .route(
            "/api/gateway-fail",
            get(|| async {
                Response::builder()
                    .status(StatusCode::BAD_GATEWAY)
                    .body(Body::empty())
                    .unwrap()
                    .with_proxy_status(
                        ProxyStatus::new("syathir")
                            .error(ProxyStatusError::ConnectionRefused)
                            .next_hop("10.0.0.8:5432")
                            .details("postgres pool connection timed out"),
                    )
            }),
        )
        // ── W3C Reporting API Demo ────────────────────────────────────────────
        .route("/reports", post(browser_reports_handler))
        // ── RFC 9562 UUIDv7 Demo ──────────────────────────────────────────────
        .route(
            "/api/uuid7-demo",
            get(|| async {
                let id = UuidV7::new();
                let ts = UuidV7::extract_timestamp_ms(&id);
                (StatusCode::OK, Json(serde_json::json!({ "id": id.to_string(), "timestamp_ms": ts })))
            }),
        )
        // ── RFC 9421 HTTP Message Signatures Demo ─────────────────────────────
        .route(
            "/api/signed-transfer",
            post(|headers: HeaderMap| async move {
                const SECRET: &[u8] = b"bank_shared_secret_key_2026";
                let sig_input = headers.get(HEADER_SIGNATURE_INPUT).and_then(|v| v.to_str().ok()).unwrap_or_default();
                let sig = headers.get(HEADER_SIGNATURE).and_then(|v| v.to_str().ok()).unwrap_or_default();

                match HttpMessageSigner::verify(
                    SECRET,
                    "sig1",
                    "POST",
                    "/api/signed-transfer",
                    "api.syathir.dev",
                    sig_input,
                    sig,
                    300,
                ) {
                    Ok(true) => (StatusCode::OK, Json(serde_json::json!({ "signature_verified": true }))).into_response(),
                    _ => (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "signature_verified": false }))).into_response(),
                }
            }),
        )
        // ── RFC 9440 Client-Cert mTLS Gateway Header Demo ─────────────────────
        .route(
            "/api/mtls-protected",
            get(|RequireClientCert(cert): RequireClientCert| async move {
                (StatusCode::OK, Json(serde_json::json!({
                    "status": "authenticated",
                    "der_len": cert.der_bytes.len(),
                    "pem_prefix": &cert.to_pem()[..27]
                })))
            }),
        )
        // ── RFC 8941 & RFC 9651 Structured Fields for HTTP Demo ───────────────
        .route(
            "/api/sfv-demo",
            get(|| async move {
                let mut dict = SfDictionary::new();
                dict.insert("priority", SfValue::new(SfItem::Integer(1)).with_flag("urgent"));
                dict.insert("source", SfValue::new(SfItem::Token("cloud-gateway".into())));
                dict.insert("cacheable", SfValue::new(SfItem::Boolean(true)));
                (StatusCode::OK, Json(serde_json::json!({
                    "serialized": dict.serialize()
                })))
            }),
        )
        // ── Mount Catalog Bounded Context ─────────────────────────────────────
        // Zero-argument — CatalogModule resolves Db/Cache/EventBus from App
        .module(&CatalogModule::default());

    (app, context)
}
