#[allow(unused_imports)]
use std::sync::Arc;
use axum::Extension;
use syathir_http::App;

#[cfg(feature = "auth")]
use syathir_auth::{auth_router, bearer_auth, Auth};

#[cfg(feature = "orm")]
use syathir_orm::{Db, ReplicatedDb};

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


mod ext;
pub use ext::*;

#[derive(Clone, Debug)]
pub struct BootOptions {
    pub mount_auth_routes: bool,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self {
            mount_auth_routes: true,
        }
    }
}

impl BootOptions {
    pub fn without_auth_routes(mut self) -> Self {
        self.mount_auth_routes = false;
        self
    }
}

#[cfg(feature = "orm")]
fn app_root() -> std::path::PathBuf {
    std::env::var("APP_ROOT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."))
}

#[cfg(feature = "orm")]
pub async fn run_auto_migrations(db: &syathir_orm::Db) -> syathir_core::Result<()> {
    let root = app_root();
    if syathir_orm::env_flag("DB_AUTO_MIGRATE") {
        let ran = syathir_orm::default_migrator(&root).up(db).await?;
        tracing::info!(count = ran.len(), "DB_AUTO_MIGRATE: migrations applied");
    }
    if syathir_orm::env_flag("DB_AUTO_SEED") {
        let ran = syathir_orm::default_seeder(&root).run(db, false).await?;
        tracing::info!(count = ran.len(), "DB_AUTO_SEED: seeders applied");
    }
    Ok(())
}

#[cfg(feature = "orm")]
async fn connect_cli_db() -> syathir_core::Result<syathir_orm::Db> {
    let url = syathir_orm::resolve_database_url(&app_root())?;
    syathir_orm::Db::connect(&url).await
}

#[cfg(feature = "orm")]
fn register_database_commands(app: App) -> App {
    let app = if app.has_command("migrate") {
        app
    } else {
        app.command("migrate", "Run pending SQL migrations (--seed to also run seeders)", |_state, args| async move {
            let db = connect_cli_db().await?;
            let root = app_root();
            let ran = syathir_orm::default_migrator(&root).up(&db).await?;
            for name in &ran {
                println!("Migrated: {name}");
            }
            println!("{} migration(s) applied.", ran.len());
            if args.iter().any(|a| a == "--seed") {
                let seeded = syathir_orm::default_seeder(&root).run(&db, false).await?;
                for name in &seeded {
                    println!("Seeded: {name}");
                }
                println!("{} seeder(s) applied.", seeded.len());
            }
            Ok(())
        })
    };
    let app = if app.has_command("migrate:status") {
        app
    } else {
        app.command("migrate:status", "Show migration status", |_state, _args| async move {
            let db = connect_cli_db().await?;
            for s in syathir_orm::default_migrator(app_root()).status(&db).await? {
                let flag = if s.applied { "APPLIED" } else { "PENDING" };
                println!("{flag:<8} {}", s.name);
            }
            Ok(())
        })
    };
    let app = if app.has_command("migrate:rollback") {
        app
    } else {
        app.command("migrate:rollback", "Roll back the last N migration batches (default 1)", |_state, args| async move {
            let steps = args.first().and_then(|s| s.parse::<u32>().ok()).unwrap_or(1);
            let db = connect_cli_db().await?;
            let rolled = syathir_orm::default_migrator(app_root()).down(&db, steps).await?;
            for name in &rolled {
                println!("Rolled back: {name}");
            }
            Ok(())
        })
    };
    if app.has_command("db:seed") {
        app
    } else {
        app.command("db:seed", "Run SQL seeders in database/seeders (--force to rerun all)", |_state, args| async move {
            let db = connect_cli_db().await?;
            let force = args.iter().any(|a| a == "--force");
            let seeded = syathir_orm::default_seeder(app_root()).run(&db, force).await?;
            for name in &seeded {
                println!("Seeded: {name}");
            }
            println!("{} seeder(s) applied.", seeded.len());
            Ok(())
        })
    }
}

pub trait AppBootExt {

    fn boot() -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    fn boot_with_options(
        config: syathir_core::config::AppConfig,
        options: BootOptions,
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
        Self::boot_with_options(config, BootOptions::default())
    }

    fn boot_with_options(
        config: syathir_core::config::AppConfig,
        options: BootOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>> {
        Box::pin(async move {
            let _mount_auth_routes = options.mount_auth_routes;
            let mut app = App::with_app_config(config.clone()).with_health_checks();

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

            #[cfg(feature = "orm")]
            #[allow(unused_variables)]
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
                    let replicated = syathir_orm::ReplicatedDb::connect_with(
                        db_url,
                        config.database.read_replica_url.as_deref(),
                        db_opts,
                    )
                    .await?;
                    let primary = replicated.write().clone();
                    app = app.with_replicated_database(replicated);
                    Some(primary)
                } else {
                    None
                }
            } else {
                None
            };

            #[cfg(feature = "orm")]
            {
                if let Some(ref db) = maybe_db {
                    let is_serve = matches!(std::env::args().nth(1).as_deref(), None | Some("serve"));
                    if is_serve {
                        run_auto_migrations(db).await?;
                    }
                }
                app = register_database_commands(app);
            }

            #[cfg(feature = "orm")]
            if let Some(ch_cfg) = syathir_orm::ClickHouseConfig::optional_from_env() {
                let ch = syathir_orm::ClickHouseClient::new(ch_cfg);
                app = app.with_clickhouse(ch);
            }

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

            #[cfg(feature = "inertia")]
            {
                app = app.with_inertia(syathir_http::inertia::InertiaConfig::default());
            }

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
                    let config_is_prod = config.server.env.is_production();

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
                                        if config_is_prod || syathir_core::is_production() {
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

            #[cfg(feature = "i18n")]
            {
                let translator = syathir_core::i18n::Translator::from_config(&config.i18n);
                app = app.with_i18n(translator);
            }

            #[cfg(feature = "auth")]
            {
                let is_prod =
                    config.server.env.is_production() || syathir_core::is_production();
                let auth_driver = std::env::var("AUTH_DRIVER")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                let mut auth_wired = false;

                if !_mount_auth_routes || auth_driver == "none" || auth_driver == "custom" {
                    auth_wired = true;
                }

                #[cfg(all(feature = "database-auth", feature = "orm"))]
                if !auth_wired && auth_driver != "memory" {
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

            #[cfg(feature = "mail")]
            {
                let mail = syathir_services::mail::Mail::from_config(&config.mail)?;
                #[cfg(feature = "queue")]
                syathir_services::mail::register_mail_jobs(&job_registry, mail.clone());
                app = app.with_mail(mail);
            }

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

            app = app.with_defaults().with_default_maintenance();

            app = app.with_public_dir();

            Ok(app)
        })
    }
}


#[cfg(test)]
mod tests;
