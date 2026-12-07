//! Framework-facing extension traits on [`App`] — unifying database, auth, inertia, view, and services.
//!
//! Rather than a single monolithic "god trait", Syathir provides modular, feature-gated
//! extension traits for each application capability while unifying them under [`AppFramework`].

use std::sync::Arc;
use axum::Extension;
use syathir_http::App;

#[cfg(feature = "auth")]
use syathir_auth::{auth_router, bearer_auth, Auth};

#[cfg(feature = "orm")]
use syathir_orm::Db;

#[cfg(feature = "inertia")]
use syathir_http::inertia::InertiaConfig;

#[cfg(feature = "view")]
use syathir_http::view::ViewEngine;

#[cfg(feature = "mail")]
use syathir_services::mail::Mail;

#[cfg(feature = "storage")]
use syathir_services::storage::Storage;

#[cfg(feature = "queue")]
use syathir_services::queue::MemoryQueue;

#[cfg(all(feature = "queue", feature = "redis-queue"))]
use syathir_services::queue::RedisQueue;

#[cfg(all(feature = "queue", feature = "database-queue"))]
use syathir_services::queue::DatabaseQueue;

#[cfg(feature = "notify")]
use syathir_services::notify::Notifier;

#[cfg(feature = "cache")]
use syathir_services::cache::Cache;

#[cfg(feature = "limiter")]
use syathir_services::limiter::{Limiter, TieredLimiter};

#[cfg(feature = "event")]
use syathir_services::event::EventBus;

#[cfg(feature = "i18n")]
use syathir_core::i18n::Translator;

#[cfg(feature = "telemetry")]
use syathir_http::telemetry::{metrics_handler, metrics_middleware, MetricsRegistry};

#[cfg(feature = "search")]
use syathir_services::search::Search;

#[cfg(feature = "schedule")]
use syathir_services::schedule::Schedule;

/// Core application extension trait for general typed state wiring.
pub trait AppCoreExt {
    /// Attach any `Clone + Send + Sync` value as an Axum extension and service container entry.
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static;
}

impl AppCoreExt for App {
    fn with_extension<T>(self, value: T) -> Self
    where
        T: Clone + Send + Sync + 'static,
    {
        self.set_service(value.clone()).layer(Extension(value))
    }
}

#[cfg(feature = "auth")]
/// Authentication extension methods on [`App`].
pub trait AppAuthExt {
    /// Mount `/auth/login` + `/auth/me` + `/auth/logout`, inject [`Auth`], and run [`bearer_auth`].
    fn with_auth(self, auth: Auth) -> Self;
}

#[cfg(feature = "auth")]
impl AppAuthExt for App {
    fn with_auth(self, auth: Auth) -> Self {
        self.set_service(auth.clone())
            .nest("/auth", auth_router())
            .route(
                "/.well-known/oauth-authorization-server",
                axum::routing::get(syathir_auth::oauth_metadata),
            )
            .route(
                "/.well-known/openid-configuration",
                axum::routing::get(syathir_auth::oauth_metadata),
            )
            .route(
                "/.well-known/jwks.json",
                axum::routing::get(syathir_auth::jwks_handler),
            )
            .layer(axum::middleware::from_fn(bearer_auth))
            .layer(Extension(auth))
    }
}

#[cfg(feature = "orm")]
/// Database and persistence extension methods on [`App`].
pub trait AppDatabaseExt {
    /// Wire database connection: registers `Db` in container & extensions,
    /// and automatically attaches a `/readyz` readiness probe checking `db.ping()`.
    fn with_database(self, db: Db) -> Self;
}

#[cfg(feature = "orm")]
impl AppDatabaseExt for App {
    fn with_database(self, db: Db) -> Self {
        let db_for_probe = db.clone();
        self.set_service(db.clone())
            .with_extension(db)
            .with_readiness_probe(move || {
                let db = db_for_probe.clone();
                async move {
                    db.ping().await.map_err(|e| {
                        if syathir_core::is_production() {
                            tracing::error!(error = %e, "Database readiness probe failed");
                            "database unavailable".to_string()
                        } else {
                            e.to_string()
                        }
                    })
                }
            })
    }
}

#[cfg(feature = "inertia")]
/// Inertia.js protocol extension methods on [`App`].
pub trait AppInertiaExt {
    /// Configure Inertia.js server protocol with custom [`InertiaConfig`].
    fn with_inertia(self, config: InertiaConfig) -> Self;

    /// Configure Inertia.js server protocol with a specific asset version string.
    fn with_inertia_version(self, version: impl Into<String>) -> Self;
}

#[cfg(feature = "inertia")]
impl AppInertiaExt for App {
    fn with_inertia(self, config: InertiaConfig) -> Self {
        let config_arc = Arc::new(config);
        self.with_extension(config_arc)
    }

    fn with_inertia_version(self, version: impl Into<String>) -> Self {
        self.with_inertia(InertiaConfig::new(version))
    }
}

macro_rules! impl_simple_service_ext {
    ($feat:literal, $trait_name:ident, $method:ident, $ty:ty, $doc:literal) => {
        #[cfg(feature = $feat)]
        #[doc = $doc]
        pub trait $trait_name {
            #[doc = $doc]
            fn $method(self, service: $ty) -> Self;
        }

        #[cfg(feature = $feat)]
        impl $trait_name for App {
            fn $method(self, service: $ty) -> Self {
                self.with_extension(service)
            }
        }
    };
}

impl_simple_service_ext!("view", AppViewExt, with_view_engine, ViewEngine, "Register custom [`ViewEngine`] for template rendering.");
impl_simple_service_ext!("mail", AppMailExt, with_mail, Mail, "Wire mail service: registers [`Mail`] in container & extensions.");
impl_simple_service_ext!("storage", AppStorageExt, with_storage, Storage, "Wire storage service: registers [`Storage`] disk manager in container & extensions.");
impl_simple_service_ext!("cache", AppCacheExt, with_cache, Cache, "Wire cache manager: registers [`Cache`] in container & extensions.");
impl_simple_service_ext!("event", AppEventExt, with_event_bus, EventBus, "Wire event bus: registers [`EventBus`] in container & extensions.");
impl_simple_service_ext!("search", AppSearchExt, with_search, Search, "Wire Search engine: registers [`Search`] in container & extensions.");
impl_simple_service_ext!("schedule", AppScheduleExt, with_scheduler, Schedule, "Wire task scheduler: registers [`Schedule`] in container & extensions.");
impl_simple_service_ext!("feature", AppFeatureExt, with_feature_flags, syathir_services::feature::FeatureManager, "Wire feature flags manager: registers [`syathir_services::feature::FeatureManager`] in container & extensions.");

#[cfg(feature = "queue")]
fn wire_queue_driver<Q>(app: App, queue: Q) -> App
where
    Q: syathir_services::queue::Queue + Clone + Send + Sync + 'static,
{
    let dyn_queue: Arc<dyn syathir_services::queue::Queue> = Arc::new(queue.clone());
    app.with_extension(queue).with_extension(dyn_queue)
}

#[cfg(feature = "queue")]
/// Asynchronous job queue extension methods on [`App`].
pub trait AppQueueExt {
    /// Wire in-memory queue: registers [`MemoryQueue`] in container & extensions.
    fn with_memory_queue(self, queue: MemoryQueue) -> Self;

    #[cfg(feature = "redis-queue")]
    /// Wire Redis distributed queue: registers [`RedisQueue`] in container & extensions.
    fn with_redis_queue(self, queue: RedisQueue) -> Self;

    #[cfg(feature = "database-queue")]
    /// Wire database queue: registers [`DatabaseQueue`] in container & extensions.
    fn with_database_queue(self, queue: DatabaseQueue) -> Self;

    /// Mount Syathir Queue Monitor Dashboard at the given path prefix (e.g. `"/queue"` or `"/admin/jobs"`).
    fn with_queue_dashboard(self, prefix: &str, queue: Arc<dyn syathir_services::queue::Queue>, app_name: &str) -> Self;
}

#[cfg(feature = "queue")]
impl AppQueueExt for App {
    fn with_memory_queue(self, queue: MemoryQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    #[cfg(feature = "redis-queue")]
    fn with_redis_queue(self, queue: RedisQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    #[cfg(feature = "database-queue")]
    fn with_database_queue(self, queue: DatabaseQueue) -> Self {
        wire_queue_driver(self, queue)
    }

    fn with_queue_dashboard(self, prefix: &str, queue: Arc<dyn syathir_services::queue::Queue>, app_name: &str) -> Self {
        let state = syathir_services::queue::QueueDashboardState::new(queue, app_name);
        self.nest(prefix, syathir_services::queue::queue_dashboard_routes(state))
    }
}

#[cfg(feature = "notify")]
/// Real-time and persistent notification extension methods on [`App`].
pub trait AppNotifyExt {
    /// Wire notification dispatcher: registers [`Notifier`] in container & extensions.
    fn with_notifier(self, notifier: Notifier) -> Self;

    #[cfg(feature = "database-notification")]
    /// Wire persistent database notifications using the active [`Db`] connection.
    fn with_database_notifications(self, db: &Db) -> Self;
}

#[cfg(feature = "notify")]
impl AppNotifyExt for App {
    fn with_notifier(self, notifier: Notifier) -> Self {
        self.with_extension(notifier)
    }

    #[cfg(feature = "database-notification")]
    fn with_database_notifications(self, db: &Db) -> Self {
        let channel = std::sync::Arc::new(syathir_services::notify::SqlDatabaseChannel::new(db.conn.clone()));
        let mut notifier = Notifier::new().with_database(channel.clone());
        #[cfg(feature = "mail")]
        if let Some(mail) = self.services().get::<syathir_services::mail::Mail>() {
            notifier = notifier.with_mail((*mail).clone());
        }
        self.with_extension(notifier).with_extension(channel)
    }
}

#[cfg(feature = "limiter")]
/// Rate limiter extension methods on [`App`].
pub trait AppLimiterExt {
    /// Wire rate limiter: registers [`Limiter`] in container & extensions.
    fn with_limiter(self, limiter: Limiter) -> Self;

    /// Wire tiered rate limiter: registers [`TieredLimiter`] in container & extensions.
    fn with_tiered_limiter(self, limiter: TieredLimiter) -> Self;
}

#[cfg(feature = "limiter")]
impl AppLimiterExt for App {
    fn with_limiter(self, limiter: Limiter) -> Self {
        self.with_extension(limiter.clone())
            .layer(axum::middleware::from_fn_with_state(
                limiter,
                syathir_services::limiter::rate_limit_middleware,
            ))
    }

    fn with_tiered_limiter(self, limiter: TieredLimiter) -> Self {
        self.with_extension(limiter)
    }
}

#[cfg(feature = "i18n")]
/// Internationalization extension methods on [`App`].
pub trait AppI18nExt {
    /// Wire translator: registers [`Translator`] in container & extensions.
    fn with_i18n(self, translator: Translator) -> Self;
}

#[cfg(feature = "i18n")]
impl AppI18nExt for App {
    fn with_i18n(self, translator: Translator) -> Self {
        self.with_extension(translator)
            .layer(axum::middleware::from_fn(syathir_http::i18n::locale_middleware))
    }
}

#[cfg(feature = "telemetry")]
/// Observability and Prometheus telemetry extension methods on [`App`].
pub trait AppTelemetryExt {
    /// Wire telemetry: registers [`MetricsRegistry`] in container & extensions,
    /// mounts `GET /metrics` Prometheus exposition endpoint, and attaches metrics recording middleware.
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self;

    /// Register Syathir Inspector DevTools profiler and inspection dashboard.
    ///
    /// Mounts:
    /// - `GET /__syathir/inspector` (Interactive DevTools Dashboard)
    /// - `GET /__syathir/inspector/api/entries`
    /// - `DELETE /__syathir/inspector/api/clear`
    fn with_inspector(self, inspector: Arc<syathir_http::telemetry::Inspector>) -> Self;
}

#[cfg(feature = "telemetry")]
impl AppTelemetryExt for App {
    fn with_telemetry(self, registry: Arc<MetricsRegistry>) -> Self {
        let reg_for_handler = registry.clone();
        self.with_extension(registry.clone())
            .route(
                "/metrics",
                axum::routing::get(move |headers: axum::http::HeaderMap| {
                    let r = reg_for_handler.clone();
                    async move {
                        use axum::response::IntoResponse;
                        if syathir_core::is_production()
                            && !syathir_core::env_bool("METRICS_PUBLIC", false)
                        {
                            let expected = std::env::var("METRICS_TOKEN")
                                .ok()
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty());
                            let Some(expected_token) = expected else {
                                return (axum::http::StatusCode::NOT_FOUND, "Not Found")
                                    .into_response();
                            };
                            let provided = headers
                                .get(axum::http::header::AUTHORIZATION)
                                .and_then(|v| v.to_str().ok())
                                .and_then(|v| {
                                    v.strip_prefix("Bearer ")
                                        .or_else(|| v.strip_prefix("bearer "))
                                })
                                .map(str::trim)
                                .unwrap_or("");
                            let ok = provided.len() == expected_token.len()
                                && provided
                                    .as_bytes()
                                    .iter()
                                    .zip(expected_token.as_bytes())
                                    .fold(0u8, |acc, (a, b)| acc | (a ^ b))
                                    == 0;
                            if !ok {
                                return (axum::http::StatusCode::UNAUTHORIZED, "Unauthorized")
                                    .into_response();
                            }
                        }
                        metrics_handler(axum::extract::State(r))
                            .await
                            .into_response()
                    }
                }),
            )
            .layer(axum::middleware::from_fn_with_state(
                registry,
                metrics_middleware,
            ))
            .layer(axum::middleware::from_fn(
                syathir_http::telemetry::request_id_middleware,
            ))
    }

    fn with_inspector(self, inspector: Arc<syathir_http::telemetry::Inspector>) -> Self {
        self.with_extension(inspector.clone())
            .merge(syathir_http::telemetry::inspector_routes(inspector.clone()))
            .layer(axum::middleware::from_fn_with_state(
                inspector,
                syathir_http::telemetry::inspector_middleware,
            ))
    }
}

/// Unified umbrella integration trait for [`App`].
pub trait AppFramework: AppCoreExt + Sized {}

impl AppFramework for App {}

/// Automated, opinionated application bootstrapping trait.
pub trait AppBootExt {
    /// Boot an application instance with full convention-over-configuration auto-wiring.
    fn boot() -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    /// Boot an application instance using an explicit [`syathir_core::config::AppConfig`].
    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;
}

impl AppBootExt for App {
    fn boot() -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>> {
        Box::pin(async {
            let config = syathir_core::config::AppConfig::from_env()?;
            Self::boot_with_config(config).await
        })
    }

    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>> {
        Box::pin(async move {
            let mut app = App::with_app_config(config.clone()).with_health_checks();

            // 1. Storage
            #[cfg(feature = "storage")]
            {
                let mut storage = syathir_services::storage::Storage::with_local(&config.storage.local_root);
                let default_disk = config.storage.default_disk.trim();
                if !default_disk.is_empty() && default_disk != "local" {
                    match default_disk {
                        "memory" => {
                            let disk = syathir_services::storage::Disk::new(std::sync::Arc::new(
                                syathir_services::storage::MemoryDisk::default(),
                            ));
                            storage.register("memory", disk);
                        }
                        #[cfg(feature = "s3")]
                        "s3" => {
                            let s3_bucket = std::env::var("AWS_BUCKET").or_else(|_| std::env::var("S3_BUCKET"));
                            let s3_region = std::env::var("AWS_DEFAULT_REGION")
                                .or_else(|_| std::env::var("S3_REGION"))
                                .unwrap_or_else(|_| "us-east-1".to_string());
                            let s3_key = std::env::var("AWS_ACCESS_KEY_ID").or_else(|_| std::env::var("S3_ACCESS_KEY_ID"));
                            let s3_secret = std::env::var("AWS_SECRET_ACCESS_KEY").or_else(|_| std::env::var("S3_SECRET_ACCESS_KEY"));
                            let s3_endpoint = std::env::var("AWS_ENDPOINT").or_else(|_| std::env::var("S3_ENDPOINT")).ok();

                            if let (Ok(bucket), Ok(key), Ok(secret)) = (s3_bucket, s3_key, s3_secret) {
                                let mut s3_conf = syathir_services::storage::S3Config::new(bucket, s3_region, key, secret);
                                if let Some(endpoint) = s3_endpoint {
                                    s3_conf = s3_conf.endpoint(endpoint);
                                }
                                let s3_driver = syathir_services::storage::S3Driver::new(s3_conf)?;
                                storage.register("s3", syathir_services::storage::Disk::new(std::sync::Arc::new(s3_driver)));
                            } else {
                                return Err(syathir_core::SyathirError::Config(
                                    "STORAGE_DISK=s3 requires AWS_BUCKET, AWS_ACCESS_KEY_ID, and AWS_SECRET_ACCESS_KEY environment variables".into(),
                                ));
                            }
                        }
                        #[cfg(not(feature = "s3"))]
                        "s3" => {
                            return Err(syathir_core::SyathirError::Config(
                                "STORAGE_DISK is set to 's3', but the 's3' Cargo feature is not enabled on syathir / syathir-storage".into(),
                            ));
                        }
                        other => {
                            return Err(syathir_core::SyathirError::Config(format!(
                                "Unsupported storage default disk '{other}'"
                            )));
                        }
                    }
                }
                if !default_disk.is_empty() {
                    storage.set_default(default_disk);
                }
                app = app.with_storage(storage);
            }

            // 2. Database
            #[cfg(feature = "orm")]
            let maybe_db: Option<syathir_orm::Db> = if let Some(ref db_url) = config.database.url {
                if !db_url.trim().is_empty() {
                    let db_opts = syathir_orm::DbOptions {
                        max_connections: config.database.max_connections,
                        min_connections: config.database.min_connections,
                        connect_timeout: std::time::Duration::from_secs(
                            config.database.connect_timeout_secs,
                        ),
                        sqlx_logging: config.database.sqlx_logging,
                        ..Default::default()
                    };
                    let db = syathir_orm::Db::connect_with_options(db_url, db_opts).await?;
                    app = app.with_database(db.clone());
                    Some(db)
                } else {
                    None
                }
            } else {
                None
            };

            // 3. Cache
            #[cfg(feature = "cache")]
            {
                let cache_driver = config.cache.driver.trim().to_ascii_lowercase();
                let cache = match cache_driver.as_str() {
                    "database" | "db" => {
                        #[cfg(all(feature = "database-cache", feature = "orm"))]
                        {
                            let Some(ref db) = maybe_db else {
                                return Err(syathir_core::SyathirError::Config(
                                    "CACHE_DRIVER=database requires DATABASE_URL to be configured"
                                        .into(),
                                ));
                            };
                            let driver = syathir_services::cache::DatabaseDriver::new(db.conn.clone());
                            driver.ensure_table().await?;
                            syathir_services::cache::Cache::new(std::sync::Arc::new(driver))
                                .with_prefix(&config.cache.prefix)
                        }
                        #[cfg(not(all(feature = "database-cache", feature = "orm")))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "CACHE_DRIVER=database requires the `database-cache` and `orm` features to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    _ => syathir_services::cache::Cache::from_config(&config.cache)?,
                };
                app = app.with_cache(cache);
            }

            // 4. Job Queue (explicit driver selection via `config.queue.driver`)
            #[cfg(feature = "queue")]
            let job_registry = syathir_services::queue::JobRegistry::new();
            #[cfg(feature = "queue")]
            {
                #[cfg(feature = "event")]
                syathir_services::event::register_event_jobs(&job_registry);
                app = app.with_extension(job_registry.clone());

                let driver = config.queue.driver.trim().to_ascii_lowercase();
                match driver.as_str() {
                    "memory" | "sync" | "" => {
                        let queue = syathir_services::queue::MemoryQueue::new();
                        app = app.with_memory_queue(queue);
                    }
                    "redis" => {
                        #[cfg(feature = "redis-queue")]
                        {
                            let queue = syathir_services::queue::RedisQueue::try_from_env()?
                                .with_queue(&config.queue.default_queue);
                            app = app.with_redis_queue(queue);
                        }
                        #[cfg(not(feature = "redis-queue"))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "QUEUE_DRIVER=redis requires the `redis-queue` feature to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    "database" | "db" => {
                        #[cfg(all(feature = "database-queue", feature = "orm"))]
                        {
                            let Some(ref db) = maybe_db else {
                                return Err(syathir_core::SyathirError::Config(
                                    "QUEUE_DRIVER=database requires DATABASE_URL to be configured"
                                        .into(),
                                ));
                            };
                            let queue = syathir_services::queue::DatabaseQueue::try_from_env(db.conn.clone())?
                                .with_queue(&config.queue.default_queue);
                            queue.ensure_table().await?;
                            app = app.with_database_queue(queue);
                        }
                        #[cfg(not(all(feature = "database-queue", feature = "orm")))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "QUEUE_DRIVER=database requires the `database-queue` and `orm` features to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    other => {
                        return Err(syathir_core::SyathirError::Config(format!(
                            "Unsupported queue driver '{other}'. Valid values are 'memory', 'redis', or 'database'."
                        )));
                    }
                }
            }

            // 5. Event Bus
            #[cfg(feature = "event")]
            {
                let mut bus = syathir_services::event::EventBus::new();
                #[cfg(feature = "queue")]
                if let Some(dyn_queue) = app
                    .services()
                    .get::<std::sync::Arc<dyn syathir_services::queue::Queue>>()
                {
                    bus = bus.with_queue((*dyn_queue).clone());
                }
                app = app.with_event_bus(bus);
            }

            // 6. Inertia.js protocol
            #[cfg(feature = "inertia")]
            {
                app = app.with_inertia(syathir_http::inertia::InertiaConfig::default());
            }

            // 6. View Engine & optional default welcome landing page
            #[cfg(feature = "view")]
            {
                let engine = syathir_http::view::ViewEngine::default();
                app = app.with_view_engine(engine.clone());

                let show_welcome = std::env::var("APP_WELCOME_PAGE")
                    .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
                    .unwrap_or(false);

                if show_welcome {
                    use axum::response::IntoResponse;
                    let engine_clone = engine;
                    let app_name = config.server.name.clone();

                    app = app.route(
                        "/",
                        axum::routing::get(move |headers: axum::http::HeaderMap| {
                            let ve = engine_clone.clone();
                            let app_name = app_name.clone();
                            async move {
                                let accepts_json = headers
                                    .get(axum::http::header::ACCEPT)
                                    .and_then(|v| v.to_str().ok())
                                    .map(|s| s.contains("application/json") && !s.contains("text/html"))
                                    .unwrap_or(false);

                                if accepts_json {
                                    return (
                                        [(axum::http::header::CONTENT_TYPE, "application/json")],
                                        serde_json::json!({
                                            "framework": "Syathir",
                                            "app": app_name,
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
                                            "app_name": app_name,
                                            "status": "Healthy & Operational"
                                        }),
                                    )
                                    .unwrap_or_else(|e| {
                                        if syathir_core::is_production() {
                                            tracing::error!(error = %e, "Failed to render welcome template");
                                            "<h1>Internal Server Error</h1>".to_string()
                                        } else {
                                            format!(
                                                "<h1>Error rendering template: {}</h1>",
                                                syathir_http::security::escape_html(&e.to_string())
                                            )
                                        }
                                    });
                                axum::response::Html(html).into_response()
                            }
                        }),
                    );
                }
            }

            // 7. i18n
            #[cfg(feature = "i18n")]
            {
                let translator = syathir_core::i18n::Translator::from_config(&config.i18n);
                app = app.with_i18n(translator);
            }

            // 8. Auth (auto-wires persistent database auth when DATABASE_URL is configured)
            #[cfg(feature = "auth")]
            {
                let is_prod =
                    config.server.env.is_production() || syathir_core::is_production();
                let auth_driver = std::env::var("AUTH_DRIVER")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                let mut auth_wired = false;

                #[cfg(all(feature = "database-auth", feature = "orm"))]
                if auth_driver != "memory" {
                    if let Some(ref db) = maybe_db {
                        let auth = syathir_auth::Auth::from_database_ready(
                            std::sync::Arc::new(db.conn.clone()),
                        )
                        .await?
                        .with_config(config.auth.clone());
                        app = app.with_auth(auth);
                        auth_wired = true;
                    } else if auth_driver == "database" || auth_driver == "db" {
                        return Err(syathir_core::SyathirError::Config(
                            "AUTH_DRIVER=database requires DATABASE_URL to be configured".into(),
                        ));
                    }
                }

                if !auth_wired {
                    if !is_prod {
                        tracing::info!(
                            "No DATABASE_URL configured (or AUTH_DRIVER=memory): booting dev Auth::memory_user(dev@localhost). Set DATABASE_URL for persistent DB-backed auth."
                        );
                        let auth = syathir_auth::Auth::memory_user("dev@localhost", "Dev", "password")
                            .with_config(config.auth.clone());
                        app = app.with_auth(auth);
                    } else {
                        tracing::warn!("Production environment detected without DATABASE_URL: skipping ephemeral dev memory_user in boot(). Configure DATABASE_URL or wire a production UserProvider via with_auth().");
                    }
                }
            }

            // 9. Mail Service
            #[cfg(feature = "mail")]
            {
                let mail = syathir_services::mail::Mail::from_config(&config.mail)?;
                #[cfg(feature = "queue")]
                syathir_services::mail::register_mail_jobs(&job_registry, mail.clone());
                app = app.with_mail(mail);
            }

            // 10. Rate Limiter (supports memory, database, and redis drivers via LIMITER_DRIVER)
            #[cfg(feature = "limiter")]
            {
                let limiter_driver = std::env::var("LIMITER_DRIVER")
                    .or_else(|_| std::env::var("RATE_LIMIT_DRIVER"))
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                let mut limiter = syathir_services::limiter::Limiter::from_config(&config.limiter);
                match limiter_driver.as_str() {
                    "" | "memory" => {}
                    "database" | "db" => {
                        #[cfg(all(feature = "database-limiter", feature = "orm"))]
                        {
                            let Some(ref db) = maybe_db else {
                                return Err(syathir_core::SyathirError::Config(
                                    "LIMITER_DRIVER=database requires DATABASE_URL to be configured"
                                        .into(),
                                ));
                            };
                            let driver = syathir_services::limiter::DatabaseLimiter::new(db.conn.clone());
                            driver.ensure_table().await?;
                            limiter = limiter.with_driver(std::sync::Arc::new(driver));
                        }
                        #[cfg(not(all(feature = "database-limiter", feature = "orm")))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "LIMITER_DRIVER=database requires the `database-limiter` and `orm` features to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    "redis" => {
                        #[cfg(feature = "redis-limiter")]
                        {
                            let redis_url = config
                                .cache
                                .redis_url
                                .as_deref()
                                .ok_or_else(|| {
                                    syathir_core::SyathirError::Config(
                                        "LIMITER_DRIVER=redis requires REDIS_URL to be configured"
                                            .into(),
                                    )
                                })?;
                            let driver = syathir_services::limiter::RedisLimiter::new(redis_url)?;
                            limiter = limiter.with_driver(std::sync::Arc::new(driver));
                        }
                        #[cfg(not(feature = "redis-limiter"))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "LIMITER_DRIVER=redis requires the `redis-limiter` feature to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    other => {
                        return Err(syathir_core::SyathirError::Config(format!(
                            "Unsupported limiter driver '{other}'. Valid values are 'memory', 'database', or 'redis'."
                        )));
                    }
                }
                app = app.with_limiter(limiter);
            }

            // 11. Telemetry & Metrics (/metrics) and Inspector Profiler (/__syathir/inspector)
            #[cfg(feature = "telemetry")]
            {
                let registry = std::sync::Arc::new(syathir_http::telemetry::MetricsRegistry::new());
                app = app.with_telemetry(registry);

                let is_prod =
                    config.server.env.is_production() || syathir_core::is_production();
                if !is_prod || syathir_core::env_bool("INSPECTOR_ENABLED", false) {
                    let inspector = std::sync::Arc::new(syathir_http::telemetry::Inspector::default());
                    app = app.with_inspector(inspector);
                }
            }

            // 12. Task Scheduler (auto-wires distributed DB/Redis lock driver when configured)
            #[cfg(feature = "schedule")]
            {
                let lock_driver = std::env::var("SCHEDULE_LOCK_DRIVER")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                let mut scheduler = syathir_services::schedule::Schedule::new();
                match lock_driver.as_str() {
                    "memory" => {}
                    "redis" => {
                        #[cfg(feature = "redis-schedule")]
                        {
                            let redis_url = config
                                .cache
                                .redis_url
                                .as_deref()
                                .ok_or_else(|| {
                                    syathir_core::SyathirError::Config(
                                        "SCHEDULE_LOCK_DRIVER=redis requires REDIS_URL to be configured"
                                            .into(),
                                    )
                                })?;
                            let driver = syathir_services::schedule::RedisScheduleLockDriver::from_url(redis_url)?;
                            scheduler = scheduler.with_lock_driver(std::sync::Arc::new(driver));
                        }
                        #[cfg(not(feature = "redis-schedule"))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "SCHEDULE_LOCK_DRIVER=redis requires the `redis-schedule` feature to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    "database" | "db" => {
                        #[cfg(all(feature = "database-schedule", feature = "orm"))]
                        {
                            let Some(ref db) = maybe_db else {
                                return Err(syathir_core::SyathirError::Config(
                                    "SCHEDULE_LOCK_DRIVER=database requires DATABASE_URL to be configured"
                                        .into(),
                                ));
                            };
                            let driver = syathir_services::schedule::DatabaseScheduleLockDriver::new(db.conn.clone());
                            driver.ensure_table().await?;
                            scheduler = scheduler.with_lock_driver(std::sync::Arc::new(driver));
                        }
                        #[cfg(not(all(feature = "database-schedule", feature = "orm")))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "SCHEDULE_LOCK_DRIVER=database requires the `database-schedule` and `orm` features to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    "" => {
                        #[cfg(all(feature = "database-schedule", feature = "orm"))]
                        if let Some(ref db) = maybe_db {
                            let driver = syathir_services::schedule::DatabaseScheduleLockDriver::new(db.conn.clone());
                            driver.ensure_table().await?;
                            scheduler = scheduler.with_lock_driver(std::sync::Arc::new(driver));
                        }
                    }
                    other => {
                        return Err(syathir_core::SyathirError::Config(format!(
                            "Unsupported schedule lock driver '{other}'. Valid values are 'memory', 'database', or 'redis'."
                        )));
                    }
                }
                app = app.with_scheduler(scheduler);
            }

            // 13. Full-text Search (Search)
            #[cfg(feature = "search")]
            {
                #[cfg(feature = "orm")]
                let search = if config.search.driver.eq_ignore_ascii_case("database") {
                    if let Some(ref db) = maybe_db {
                        syathir_services::search::Search::database(db.conn.clone())
                    } else {
                        syathir_services::search::Search::from_config(&config.search)
                    }
                } else {
                    syathir_services::search::Search::from_config(&config.search)
                };

                #[cfg(not(feature = "orm"))]
                let search = syathir_services::search::Search::from_config(&config.search);

                app = app.with_search(search);
            }

            // 14. Standard Defaults: Security Headers + CORS + HTTP tracing + Body Limit + Maintenance Mode
            app = app.with_defaults().with_default_maintenance();

            // 15. Public static assets auto-serving (public/ mounted to /public and root assets fallback)
            app = app.with_public_dir();

            Ok(app)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{http::StatusCode, routing::get, Extension};

    #[derive(Clone)]
    struct CustomService(&'static str);

    #[tokio::test]
    async fn test_deferred_extensions_and_auth_apply_to_routes_added_later() {
        let mut app = App::with_config(syathir_core::Config::default())
            .with_extension(CustomService("from_with_extension"));

        #[cfg(feature = "auth")]
        {
            let auth = syathir_auth::Auth::memory_user("dev@example.com", "Admin", "secret123");
            app = app.with_auth(auth);
        }

        // Register a route AFTER `.with_extension` and `.with_auth`
        app = app.route(
            "/after-boot",
            get(|Extension(svc): Extension<CustomService>, syathir_auth::MaybeUser(user): syathir_auth::MaybeUser| async move {
                format!("{}:{}", svc.0, user.is_some())
            }),
        );

        let client = crate::testing::TestClient::new(app.into_router());
        let res = client.get("/after-boot").await;

        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.text(), "from_with_extension:false");
    }
}

#[cfg(all(feature = "http", feature = "orm"))]
#[derive(serde::Deserialize)]
struct AutoCrudQuery {
    #[serde(default = "auto_crud_default_page")]
    page: u64,
    #[serde(default = "auto_crud_default_per_page")]
    per_page: u64,
    #[serde(default)]
    q: Option<String>,
}

#[cfg(all(feature = "http", feature = "orm"))]
fn auto_crud_default_page() -> u64 {
    1
}

#[cfg(all(feature = "http", feature = "orm"))]
fn auto_crud_default_per_page() -> u64 {
    20
}

#[cfg(all(feature = "http", feature = "orm"))]
/// Extension trait adding one-line [`RouteGroupAutoCrudExt::auto_crud`] for any [`syathir_orm::Record`] model.
///
/// Automatically mounts 5 safe, hard-capped REST endpoints under `prefix`:
/// - `GET    {prefix}`      → paginated `Page<M>` (`?page=1&per_page=20`, capped at 100)
/// - `POST   {prefix}`      → `201 Created { "id": <i64> }`
/// - `GET    {prefix}/{id}` → `M::find_or_fail(&db, id)` (auto 404)
/// - `PUT    {prefix}/{id}` → updates non-PK fields matching URL `{id}`
/// - `DELETE {prefix}/{id}` → `M::delete_by_id(&db, id)`
pub trait RouteGroupAutoCrudExt {
    fn auto_crud<M>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static;

    /// Same as [`Self::auto_crud`], plus supports `?q=...` full-text/multi-word search across `search_cols`.
    fn auto_crud_searchable<M>(self, prefix: &str, search_cols: &'static [&'static str]) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static;
}

#[cfg(all(feature = "http", feature = "orm"))]
impl RouteGroupAutoCrudExt for syathir_http::RouteGroup {
    fn auto_crud<M>(self, prefix: &str) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static,
    {
        use syathir_http::{created, ok, ApiError, ApiResult, CreatedResult, Json, Path, Query};
        use syathir_orm::Db;

        async fn index<M: syathir_orm::Record + serde::Serialize + 'static>(
            db: Db,
            Query(q): Query<AutoCrudQuery>,
        ) -> ApiResult {
            let page = M::query(&db)
                .order_desc(M::PK)
                .paginate(q.page, q.per_page)
                .await?;
            ok(serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?)
        }

        async fn show<M: syathir_orm::Record + serde::Serialize + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let item = M::find_or_fail(&db, id).await?;
            ok(serde_json::to_value(item).map_err(|e| ApiError::internal(e.to_string()))?)
        }

        async fn store<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Json(body): Json<M>,
        ) -> CreatedResult {
            let id = body.insert(&db).await?;
            created(serde_json::json!({ "id": id }))
        }

        async fn update<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Path(id): Path<i64>,
            Json(body): Json<M>,
        ) -> ApiResult {
            let fields = body.update_fields();
            let pairs: Vec<(&str, syathir_orm::Value)> = fields.into_iter().collect();
            let updated = db
                .table(M::TABLE)
                .where_eq(M::PK, id)
                .update(&pairs)
                .await?;
            if updated == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "updated": updated }))
        }

        async fn destroy<M: syathir_orm::Record + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let deleted = M::delete_by_id(&db, id).await?;
            if deleted == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "deleted": deleted }))
        }

        self.crud(prefix, index::<M>, store::<M>, show::<M>, update::<M>, destroy::<M>)
    }

    fn auto_crud_searchable<M>(self, prefix: &str, search_cols: &'static [&'static str]) -> Self
    where
        M: syathir_orm::Record + serde::Serialize + serde::de::DeserializeOwned + 'static,
    {
        use syathir_http::{created, ok, ApiError, ApiResult, CreatedResult, Json, Path, Query};
        use syathir_orm::Db;

        let index = move |db: Db, Query(q): Query<AutoCrudQuery>| async move {
            let page = M::query(&db)
                .search(search_cols, q.q.as_deref())
                .order_desc(M::PK)
                .paginate(q.page, q.per_page)
                .await?;
            ok(serde_json::to_value(page).map_err(|e| ApiError::internal(e.to_string()))?)
        };

        async fn show<M: syathir_orm::Record + serde::Serialize + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let item = M::find_or_fail(&db, id).await?;
            ok(serde_json::to_value(item).map_err(|e| ApiError::internal(e.to_string()))?)
        }

        async fn store<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Json(body): Json<M>,
        ) -> CreatedResult {
            let id = body.insert(&db).await?;
            created(serde_json::json!({ "id": id }))
        }

        async fn update<M: syathir_orm::Record + serde::de::DeserializeOwned + 'static>(
            db: Db,
            Path(id): Path<i64>,
            Json(body): Json<M>,
        ) -> ApiResult {
            let fields = body.update_fields();
            let pairs: Vec<(&str, syathir_orm::Value)> = fields.into_iter().collect();
            let updated = db
                .table(M::TABLE)
                .where_eq(M::PK, id)
                .update(&pairs)
                .await?;
            if updated == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "updated": updated }))
        }

        async fn destroy<M: syathir_orm::Record + 'static>(
            db: Db,
            Path(id): Path<i64>,
        ) -> ApiResult {
            let deleted = M::delete_by_id(&db, id).await?;
            if deleted == 0 {
                return Err(ApiError::not_found(format!("{} not found", M::TABLE)));
            }
            ok(serde_json::json!({ "deleted": deleted }))
        }

        self.crud(prefix, index, store::<M>, show::<M>, update::<M>, destroy::<M>)
    }
}
