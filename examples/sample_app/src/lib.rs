pub mod config;
pub mod modules;

use std::sync::Arc;

use syathir::event::CloudEvent;
use syathir::http::futures_util;
use syathir::http::pagination::{PaginatedResponse, PaginationParams};
use syathir::http::problem::ProblemDetails;
use syathir::http::sse::{sse, SseEvent};
use syathir::module::AppModules;
use syathir::prelude::*;

use crate::modules::catalog::CatalogModule;

pub const DEMO_ADMIN_EMAIL: &str = "admin@syathir.dev";

#[derive(Clone)]
pub struct AppSecrets {
    pub admin_password: String,
    pub webhook_hmac_secret: Vec<u8>,
    pub standard_webhook_secret: String,
    pub http_signing_secret: Vec<u8>,
}

impl std::fmt::Debug for AppSecrets {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppSecrets")
            .field("admin_password", &"[REDACTED]")
            .field("webhook_hmac_secret", &"[REDACTED]")
            .field("standard_webhook_secret", &"[REDACTED]")
            .field("http_signing_secret", &"[REDACTED]")
            .finish()
    }
}

fn resolve_secret_env(var: &str, dev_prefix: &str, is_prod: bool) -> syathir::core::Result<String> {
    if let Ok(val) = std::env::var(var) {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return Ok(trimmed.to_string());
        }
    }
    if is_prod {
        return Err(SyathirError::Config(format!(
            "{var} must be set in production/staging"
        )));
    }
    let token = syathir::try_generate_secure_token()?;
    Ok(format!("{dev_prefix}{token}"))
}

impl AppSecrets {
    pub fn from_env() -> syathir::core::Result<Self> {
        Self::from_env_for(syathir::core::is_production_like())
    }

    pub fn from_env_for(is_prod: bool) -> syathir::core::Result<Self> {
        Ok(Self {
            admin_password: resolve_secret_env("DEMO_ADMIN_PASSWORD", "", is_prod)?,
            webhook_hmac_secret: resolve_secret_env("DEMO_WEBHOOK_HMAC_SECRET", "", is_prod)?
                .into_bytes(),
            standard_webhook_secret: resolve_secret_env(
                "DEMO_STANDARD_WEBHOOK_SECRET",
                "whsec_",
                is_prod,
            )?,
            http_signing_secret: resolve_secret_env("DEMO_HTTP_SIGNING_SECRET", "", is_prod)?
                .into_bytes(),
        })
    }
}

async fn require_csrf_for_cookie_session(req: Request, next: Next) -> Response {
    let has_bearer = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .is_some();

    if has_bearer {
        next.run(req).await
    } else {
        syathir::http::csrf_middleware(req, next).await
    }
}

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
    pub mailer: Arc<syathir::mail::MemoryMailer>,
}

pub async fn try_build_app(
    app_config: AppConfig,
) -> syathir::core::Result<(App, Arc<AppStateContext>)> {
    let is_prod = app_config.server.env.is_production_like() || syathir::core::is_production_like();
    let secrets = AppSecrets::from_env_for(is_prod)?;
    Ok(build_app_with_secrets(app_config, secrets).await)
}

pub async fn build_app(app_config: AppConfig) -> (App, Arc<AppStateContext>) {
    try_build_app(app_config)
        .await
        .expect("Failed to initialize application secrets")
}

pub async fn build_app_with_secrets(
    app_config: AppConfig,
    secrets: AppSecrets,
) -> (App, Arc<AppStateContext>) {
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

    let cache = Cache::memory();

    let event_bus = EventBus::new();

    let queue = MemoryQueue::new();

    let mut storage = Storage::new();
    let mem_disk = syathir::storage::Disk::new(Arc::new(syathir::storage::MemoryDisk::default()));
    storage.register("local", mem_disk);

    let limiter = Limiter::per_minute(2);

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

    let view_engine = syathir::view::ViewEngine::new();
    view_engine.register("welcome", include_str!("views/welcome.html"));

    let auth = Auth::memory_user(DEMO_ADMIN_EMAIL, "Administrator", secrets.admin_password);
    let webhook_hmac_secret: Arc<[u8]> = Arc::from(secrets.webhook_hmac_secret);
    let standard_webhook_secret: Arc<str> = Arc::from(secrets.standard_webhook_secret);
    let http_signing_secret: Arc<[u8]> = Arc::from(secrets.http_signing_secret);

    let broadcast_hub = Arc::new(BroadcastHub::new());

    let mailer = syathir::mail::MemoryMailer::new();
    let mail = Mail::memory(mailer.clone());

    let acme_store = AcmeChallengeStore::new();
    acme_store.register("acme-tok-01", "acme-tok-01.key-auth-xyz");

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
        mailer: mailer.clone(),
    });

    let base_app = App::boot_with_options(
        app_config.clone(),
        syathir::BootOptions::default().without_auth_routes(),
    )
    .await
    .unwrap_or_else(|_| {
        App::with_app_config(app_config)
            .with_health_checks()
            .with_telemetry(Arc::new(MetricsRegistry::new()))
            .with_inspector(Arc::new(Inspector::default()))
            .with_public_dir()
    });

    let app = base_app
        .with_w3c_trace()
        .with_server_timing()
        .with_etag()
        .with_security_headers()

        .with_database(db.clone())
        .with_cache(cache.clone())
        .with_event_bus(event_bus.clone())
        .with_memory_queue(queue.clone())
        .with_storage(storage.clone())
        .with_mail(mail.clone())
        .with_i18n(translator.clone())
        .with_view_engine(view_engine.clone())
        .with_auth(auth)
        .with_extension(CsrfProtection::new())
        .with_acme_challenge(acme_store)
        .with_security_txt(
            SecurityTxtConfig::new("mailto:security@syathir.dev", "2027-12-31T23:59:59Z")
                .with_canonical("https://syathir.dev/.well-known/security.txt")
                .with_policy("https://syathir.dev/security-policy")
                .with_preferred_languages("en, id"),
        )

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

        .nest(
            "/queue",
            Router::new()
                .route(
                    "/dispatch",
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
                .route(
                    "/batch",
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
                .route(
                    "/stats",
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
                                    })),
                                ))
                            }
                        }
                    }),
                )
                .layer(from_fn(require_csrf_for_cookie_session))
                .layer(from_fn(require_auth)),
        )

        .nest(
            "/mail",
            Router::new()
                .route(
                    "/dispatch",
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
                .layer(from_fn(require_csrf_for_cookie_session))
                .layer(from_fn(require_auth)),
        )

        .nest(
            "/storage",
            Router::new()
                .route(
                    "/file",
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
                .route(
                    "/stream/{filename}",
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
                .layer(from_fn(require_csrf_for_cookie_session))
                .layer(from_fn(require_auth)),
        )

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
                .merge(
                    Router::new()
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
                        )
                        .layer(from_fn(require_csrf_for_cookie_session))
                        .layer(from_fn(require_auth)),
                ),
        )

        .route(
            "/webhooks/payment",
            post({
                let webhook_hmac_secret = webhook_hmac_secret.clone();
                move |headers: HeaderMap, body: Bytes| {
                    let webhook_hmac_secret = webhook_hmac_secret.clone();
                    async move {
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
                            &webhook_hmac_secret,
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
                    }
                }
            }),
        )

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

        .route(
            "/api/protected-order",
            post(|| async {
                (StatusCode::CREATED, Json(serde_json::json!({ "order_created": true })))
            })
            .layer(axum::middleware::from_fn(syathir::http::early_data_middleware)),
        )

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

        .route(
            "/api/items",
            get(|q: PaginationParams| async move {
                let items = vec!["item1", "item2", "item3"];
                let paged = PaginatedResponse::new(items, q.page, q.per_page, 50);
                paged.into_response_with_link("https://syathir.dev/api/items")
            }),
        )

        .route(
            "/api/problem-demo",
            get(|| async {
                ProblemDetails::new(StatusCode::UNPROCESSABLE_ENTITY, "Unprocessable Content")
                    .detail("Simulated validation error for testing RFC 9457")
                    .with_invalid_param("email", "must be a valid email format")
            }),
        )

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

        .route(
            "/api/webhooks/standard",
            post({
                let replay_guard = syathir::WebhookReplayGuard::new(300);
                let standard_webhook_secret = standard_webhook_secret.clone();
                move |headers: HeaderMap, body: Bytes| {
                    let replay_guard = replay_guard.clone();
                    let standard_webhook_secret = standard_webhook_secret.clone();
                    async move {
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

                        match WebhookVerifier::verify_standard_webhook(
                            &standard_webhook_secret,
                            msg_id,
                            timestamp,
                            &body,
                            sig,
                            300,
                        ) {
                            Ok(true) => {
                                if !replay_guard.check_and_record(msg_id) {
                                    return (
                                        StatusCode::CONFLICT,
                                        Json(serde_json::json!({ "verified": false, "error": "replay_detected" })),
                                    )
                                        .into_response();
                                }
                                (StatusCode::OK, Json(serde_json::json!({ "verified": true })))
                                    .into_response()
                            }
                            _ => (
                                StatusCode::UNAUTHORIZED,
                                Json(serde_json::json!({ "verified": false })),
                            )
                                .into_response(),
                        }
                    }
                }
            }),
        )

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
                            .next_hop("db-primary.internal:5432")
                            .details("postgres pool connection timed out"),
                    )
            }),
        )

        .route("/reports", post(browser_reports_handler))

        .route(
            "/api/uuid7-demo",
            get(|| async {
                let id = UuidV7::new();
                let ts = UuidV7::extract_timestamp_ms(&id);
                (StatusCode::OK, Json(serde_json::json!({ "id": id.to_string(), "timestamp_ms": ts })))
            }),
        )

        .route(
            "/api/signed-transfer",
            post({
                let http_signing_secret = http_signing_secret.clone();
                move |headers: HeaderMap| {
                    let http_signing_secret = http_signing_secret.clone();
                    async move {
                        let sig_input = headers.get(HEADER_SIGNATURE_INPUT).and_then(|v| v.to_str().ok()).unwrap_or_default();
                        let sig = headers.get(HEADER_SIGNATURE).and_then(|v| v.to_str().ok()).unwrap_or_default();

                        match HttpMessageSigner::verify(
                            &http_signing_secret,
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
                    }
                }
            }),
        )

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

        .module(&CatalogModule::default());

    (app, context)
}
