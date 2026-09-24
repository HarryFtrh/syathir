pub mod config;
pub mod modules;

use std::sync::Arc;
use syathir::module::AppModules;
use syathir::prelude::*;
use crate::modules::catalog::CatalogModule;

#[derive(Clone, serde::Serialize, serde::Deserialize, Debug)]
pub struct ProcessAuditJob {
    pub action: String,
    pub target_id: i64,
}

#[async_trait::async_trait]
impl Job for ProcessAuditJob {
    async fn handle(&self) -> syathir::core::Result<()> {
        tracing::info!(action = %self.action, target_id = self.target_id, "Processing audit job in background");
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
}

pub async fn build_app(app_config: AppConfig) -> (App, Arc<AppStateContext>) {
    // 1. Initialize SQLite In-Memory Database and run initial DDL migration
    let db = Db::memory().await.expect("Failed to initialize in-memory database");
    db.conn
        .execute_unprepared(
            r#"
            CREATE TABLE IF NOT EXISTS products (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                name TEXT NOT NULL,
                price INTEGER NOT NULL,
                stock INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS audit_logs (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                action TEXT NOT NULL,
                timestamp DATETIME DEFAULT CURRENT_TIMESTAMP
            );
            "#,
        )
        .await
        .expect("Failed to run schema DDL migrations");

    // 2. Initialize in-memory Cache
    let cache = Cache::memory();

    // 3. Initialize Domain Event Bus
    let event_bus = EventBus::new();

    // 4. Initialize Job Queue
    let queue = MemoryQueue::new();

    // 5. Initialize Storage Disk (Memory driver)
    let mut storage = Storage::new();
    let mem_disk = syathir::storage::Disk::new(Arc::new(syathir::storage::MemoryDisk::default()));
    storage.register("local", mem_disk);

    // 6. Initialize Rate Limiter (Limit 2 per minute for testing)
    let limiter = Limiter::per_minute(2);

    // 7. Initialize Internationalization (i18n)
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

    // 8. Initialize HTML View Engine
    let view_engine = syathir::view::ViewEngine::new();
    view_engine.register("welcome", include_str!("views/welcome.html"));

    // 9. Initialize Enterprise Authentication
    let auth = Auth::memory_user("admin@syathir.dev", "Administrator", "secret123");

    let context = Arc::new(AppStateContext {
        db: db.clone(),
        cache: cache.clone(),
        event_bus: event_bus.clone(),
        queue: queue.clone(),
        storage: storage.clone(),
        limiter: limiter.clone(),
        translator: translator.clone(),
        view_engine: view_engine.clone(),
    });

    // 10. Scaffold App with unified extensions
    let app = App::with_app_config(app_config)
        .with_health_checks()
        .with_database(db.clone())
        .with_cache(cache.clone())
        .with_event_bus(event_bus.clone())
        .with_memory_queue(queue.clone())
        .with_storage(storage.clone())
        .with_i18n(translator.clone())
        .with_view_engine(view_engine.clone())
        .with_auth(auth)
        .with_public_dir()
        // Root view: renders HTML template for browsers, or JSON for API clients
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
        // Queue dispatch test endpoint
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
                        Ok::<_, (StatusCode, String)>((StatusCode::ACCEPTED, Json(serde_json::json!({ "queued": true }))))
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
        // Internationalization endpoint
        .route(
            "/i18n/greet",
            get({
                let t = translator.clone();
                move |Query(params): Query<std::collections::HashMap<String, String>>| {
                    let t = t.clone();
                    async move {
                        let lang = params.get("lang").map(|s| s.as_str()).unwrap_or("en");
                        let greeting = t.trans(lang, "greeting", &[]).await;
                        Json(serde_json::json!({
                            "lang": lang,
                            "greeting": greeting
                        }))
                    }
                }
            }),
        )
        // Rate-limited sensitive route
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
        // Idempotent payment charge route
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
        // Mount Modular Monolith Catalog Bounded Context
        .module(&CatalogModule {
            db,
            cache,
            event_bus,
        });

    (app, context)
}
