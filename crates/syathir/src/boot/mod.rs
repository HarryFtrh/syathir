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
use syathir_http::i18n::Translator;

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
    pub auto_migrate: bool,
    pub skip_auto_migrate_for_cli_subcommand: bool,
}

impl Default for BootOptions {
    fn default() -> Self {
        Self {
            mount_auth_routes: true,
            auto_migrate: true,
            skip_auto_migrate_for_cli_subcommand: true,
        }
    }
}

impl BootOptions {
    pub fn without_auth_routes(mut self) -> Self {
        self.mount_auth_routes = false;
        self
    }

    pub fn with_auto_migrate(mut self, enabled: bool) -> Self {
        self.auto_migrate = enabled;
        self
    }

    pub fn skip_auto_migrate_for_cli_subcommand(mut self, skip: bool) -> Self {
        self.skip_auto_migrate_for_cli_subcommand = skip;
        self
    }
}

#[cfg(feature = "orm")]
fn collect_module_migration_dirs(app: &App) -> Vec<std::path::PathBuf> {
    let _ = app;
    #[cfg(feature = "module")]
    if let Some(mod_migrations) = app
        .services()
        .get::<syathir_http::module::ModuleMigrations>()
    {
        return mod_migrations.0.clone();
    }
    Vec::new()
}

#[cfg(feature = "orm")]
async fn run_auto_migrations_with_dirs(
    extra_dirs: &[std::path::PathBuf],
    db: &syathir_orm::Db,
) -> syathir_core::Result<()> {
    let root = std::env::var("APP_ROOT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    if syathir_orm::env_flag("DB_AUTO_MIGRATE") {
        let mut dirs: Vec<std::path::PathBuf> =
            syathir_orm::default_migrator(&root).dirs().to_vec();
        for dir in extra_dirs {
            if !dirs.contains(dir) {
                dirs.push(dir.clone());
            }
        }
        let ran = syathir_orm::Migrator::with_dirs(dirs).up(db).await?;
        tracing::info!(count = ran.len(), "DB_AUTO_MIGRATE: migrations applied");
    }
    if syathir_orm::env_flag("DB_AUTO_SEED") {
        let ran = syathir_orm::default_seeder(&root).run(db, false).await?;
        tracing::info!(count = ran.len(), "DB_AUTO_SEED: seeders applied");
    }
    Ok(())
}

mod cli_cmds;
use cli_cmds::*;

pub trait AppBootExt {
    fn boot(
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;

    fn boot_with_options(
        config: syathir_core::config::AppConfig,
        options: BootOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>;
}

impl AppBootExt for App {
    fn boot(
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>
    {
        Box::pin(async {
            let config = syathir_core::config::AppConfig::from_env()?;
            Self::boot_with_config(config).await
        })
    }

    fn boot_with_config(
        config: syathir_core::config::AppConfig,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>
    {
        Self::boot_with_options(config, BootOptions::default())
    }

    fn boot_with_options(
        config: syathir_core::config::AppConfig,
        options: BootOptions,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = syathir_core::Result<App>> + Send>>
    {
        Box::pin(async move {
            #[cfg(feature = "telemetry")]
            if !syathir_http::telemetry::init_subscriber(
                syathir_http::telemetry::TelemetryConfig::from_app_config(&config),
            ) {
                tracing::debug!(
                    "Tracing subscriber already initialized prior to boot_with_options"
                );
            }

            let _mount_auth_routes = options.mount_auth_routes;
            let _auto_migrate = options.auto_migrate;
            let _skip_auto_migrate_for_cli_subcommand =
                options.skip_auto_migrate_for_cli_subcommand;
            let mut app = App::with_app_config(config.clone()).with_health_checks();

            let is_prod =
                config.server.env.is_production_like() || syathir_core::is_production_like();

            #[allow(unused_variables)]
            let auto_ensure_tables = syathir_core::env_bool("DB_AUTO_ENSURE_TABLES", !is_prod);

            #[cfg(feature = "storage")]
            {
                let mut storage =
                    syathir_services::storage::Storage::with_local(&config.storage.local_root);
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
                            let s3_bucket =
                                std::env::var("AWS_BUCKET").or_else(|_| std::env::var("S3_BUCKET"));
                            let s3_region = std::env::var("AWS_DEFAULT_REGION")
                                .or_else(|_| std::env::var("S3_REGION"))
                                .unwrap_or_else(|_| "us-east-1".to_string());
                            let s3_key = std::env::var("AWS_ACCESS_KEY_ID")
                                .or_else(|_| std::env::var("S3_ACCESS_KEY_ID"));
                            let s3_secret = std::env::var("AWS_SECRET_ACCESS_KEY")
                                .or_else(|_| std::env::var("S3_SECRET_ACCESS_KEY"));
                            let s3_endpoint = std::env::var("AWS_ENDPOINT")
                                .or_else(|_| std::env::var("S3_ENDPOINT"))
                                .ok();
                            let s3_path_style = std::env::var("AWS_USE_PATH_STYLE_ENDPOINT")
                                .or_else(|_| std::env::var("S3_PATH_STYLE"))
                                .map(|v| {
                                    matches!(
                                        v.trim().to_ascii_lowercase().as_str(),
                                        "1" | "true" | "yes"
                                    )
                                })
                                .unwrap_or(false);

                            if let (Ok(bucket), Ok(key), Ok(secret)) =
                                (s3_bucket, s3_key, s3_secret)
                            {
                                let mut s3_conf = syathir_services::storage::S3Config::new(
                                    bucket, s3_region, key, secret,
                                );
                                if let Some(endpoint) = s3_endpoint {
                                    s3_conf = s3_conf.endpoint(endpoint);
                                }
                                if s3_path_style {
                                    s3_conf = s3_conf.path_style(true);
                                }
                                let s3_driver = syathir_services::storage::S3Driver::new(s3_conf)?;
                                storage.register(
                                    "s3",
                                    syathir_services::storage::Disk::new(std::sync::Arc::new(
                                        s3_driver,
                                    )),
                                );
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
                let local_root = std::path::PathBuf::from(&config.storage.local_root);
                if default_disk.is_empty() || default_disk == "local" {
                    let root_check = local_root.clone();
                    app = app.with_named_readiness_probe("storage", move || {
                        let p = root_check.clone();
                        async move {
                            match tokio::fs::metadata(&p).await {
                                Ok(m) if m.is_dir() => Ok(()),
                                Ok(_) => Err(format!(
                                    "Storage path '{}' is not a directory",
                                    p.display()
                                )),
                                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                                    // Local storage directory may be created lazily; ensure it can be created.
                                    tokio::fs::create_dir_all(&p).await.map_err(|ce| {
                                        format!(
                                            "Storage path '{}' not creatable: {ce}",
                                            p.display()
                                        )
                                    })
                                }
                                Err(e) => {
                                    Err(format!("Storage path '{}' inaccessible: {e}", p.display()))
                                }
                            }
                        }
                    });
                }
                app = app.with_storage(storage);
            }

            #[cfg(feature = "orm")]
            let maybe_db: Option<syathir_orm::Db> = if let Some(ref db_url) = config.database.url {
                if !db_url.trim().is_empty() {
                    let db_opts = syathir_orm::DbOptions {
                        max_connections: config.database.max_connections,
                        min_connections: config.database.min_connections,
                        connect_timeout: std::time::Duration::from_secs(
                            config.database.connect_timeout_secs,
                        ),
                        idle_timeout: Some(std::time::Duration::from_secs(
                            config.database.idle_timeout_secs,
                        )),
                        max_lifetime: Some(std::time::Duration::from_secs(
                            config.database.max_lifetime_secs,
                        )),
                        sqlx_logging: config.database.sqlx_logging,
                        sqlite_foreign_keys: config.database.sqlite_foreign_keys,
                        sqlite_busy_timeout: std::time::Duration::from_secs(
                            config.database.sqlite_busy_timeout_secs,
                        ),
                        sqlite_wal: !config
                            .database
                            .sqlite_journal_mode
                            .eq_ignore_ascii_case("delete"),
                    };
                    let multi_replicas: Vec<String> = std::env::var("DATABASE_REPLICA_URLS")
                        .ok()
                        .map(|raw| {
                            raw.split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty() && s != db_url)
                                .collect()
                        })
                        .unwrap_or_default();
                    let replicated = if !multi_replicas.is_empty() {
                        let refs: Vec<&str> = multi_replicas.iter().map(String::as_str).collect();
                        syathir_orm::ReplicatedDb::connect_many_with(db_url, &refs, db_opts).await?
                    } else {
                        syathir_orm::ReplicatedDb::connect_with(
                            db_url,
                            config.database.read_replica_url.as_deref(),
                            db_opts,
                        )
                        .await?
                    };
                    let primary = replicated.primary().clone();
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
                let slow_ms = syathir_core::env_parse("DB_SLOW_QUERY_MS", 100.0).unwrap_or(100.0);
                let n_plus_one =
                    syathir_core::env_parse("DB_PROFILER_N_PLUS_ONE", 5usize).unwrap_or(5);
                let max_entries =
                    syathir_core::env_parse("DB_PROFILER_MAX_ENTRIES", 1000usize).unwrap_or(1000);
                let sample_rate =
                    syathir_core::env_parse("DB_PROFILER_SAMPLE_RATE", 1.0).unwrap_or(1.0);
                let profiler = syathir_orm::QueryProfiler::new(slow_ms, n_plus_one)
                    .with_max_entries(max_entries)
                    .with_sample_rate(sample_rate);
                syathir_orm::set_global_query_profiler(profiler.clone());
                app = app.with_extension(profiler);

                if let Some(ref db) = maybe_db {
                    let is_serve =
                        matches!(std::env::args().nth(1).as_deref(), None | Some("serve"));
                    if _auto_migrate && (!_skip_auto_migrate_for_cli_subcommand || is_serve) {
                        let extra_dirs = collect_module_migration_dirs(&app);
                        run_auto_migrations_with_dirs(&extra_dirs, db).await?;
                    }
                }
                app = register_database_commands(app);
            }

            #[cfg(all(feature = "orm", feature = "clickhouse"))]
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
                            let cache_table = syathir_core::env_or(
                                "CACHE_TABLE",
                                syathir_services::cache::DEFAULT_CACHE_TABLE,
                            );
                            let driver =
                                syathir_services::cache::DatabaseDriver::new(db.conn.clone())
                                    .with_table(cache_table);
                            if auto_ensure_tables {
                                driver.ensure_table().await?;
                            }
                            syathir_services::cache::Cache::new(std::sync::Arc::new(driver))
                                .with_prefix(&config.cache.prefix)
                                .with_default_ttl(std::time::Duration::from_secs(
                                    config.cache.default_ttl_secs.max(1),
                                ))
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
                #[cfg(feature = "redis-cache")]
                let cache_for_probe = cache.clone();
                app = app.with_cache(cache);

                #[cfg(feature = "redis-cache")]
                if let Some(ref redis_url) = config.cache.redis_url {
                    if !redis_url.trim().is_empty()
                        && config.cache.driver.eq_ignore_ascii_case("redis")
                    {
                        app = app.with_named_readiness_probe("redis", move || {
                            let cache_probe = cache_for_probe.clone();
                            async move {
                                cache_probe
                                    .get::<String>("__syathir_ready_ping")
                                    .await
                                    .map(|_| ())
                                    .map_err(|e| format!("redis ping failed: {e}"))?;
                                Ok(())
                            }
                        });
                    }
                }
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
                                .with_queue(&config.queue.default_queue)
                                .with_prefix(&config.queue.prefix)
                                .with_registry(std::sync::Arc::new(job_registry.clone()));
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
                            let queue = syathir_services::queue::DatabaseQueue::try_from_env(
                                db.conn.clone(),
                            )?
                            .with_queue(&config.queue.default_queue)
                            .with_table(&config.queue.table_name)
                            .with_registry(std::sync::Arc::new(job_registry.clone()));
                            if auto_ensure_tables {
                                queue.ensure_table().await?;
                            }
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

                if !app.has_command("work") {
                    app = app.command(
                        "work",
                        "Run background queue worker pool (--concurrency N --drain-timeout SECS)",
                        |state, args| async move {
                            let Some(dyn_queue) = state
                                .services
                                .get::<std::sync::Arc<dyn syathir_services::queue::Queue>>()
                            else {
                                return Err(syathir_core::SyathirError::Config(
                                    "No queue driver registered for `work` command.".into(),
                                ));
                            };
                            let mut concurrency = 4usize;
                            let mut drain_timeout_secs = 30u64;
                            let mut i = 0usize;
                            while i < args.len() {
                                match args[i].as_str() {
                                    "--concurrency" | "-c" => {
                                        if let Some(val) =
                                            args.get(i + 1).and_then(|v| v.parse::<usize>().ok())
                                        {
                                            concurrency = val.max(1);
                                            i += 2;
                                            continue;
                                        }
                                    }
                                    "--drain-timeout" => {
                                        if let Some(val) =
                                            args.get(i + 1).and_then(|v| v.parse::<u64>().ok())
                                        {
                                            drain_timeout_secs = val.max(1);
                                            i += 2;
                                            continue;
                                        }
                                    }
                                    _ => {}
                                }
                                i += 1;
                            }
                            let worker = syathir_services::queue::Worker::new((*dyn_queue).clone())
                                .with_drain_timeout(std::time::Duration::from_secs(
                                    drain_timeout_secs,
                                ));
                            syathir_services::queue::WorkerSupervisor::new()
                                .add_pool("default", worker, concurrency)
                                .run_until(shutdown_signal())
                                .await
                        },
                    );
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
                    let bus_for_queue = bus.clone();
                    syathir_services::event::set_queued_event_dispatcher(
                        move |event_name: &str, payload: &str| {
                            let bus = bus_for_queue.clone();
                            let name = event_name.to_string();
                            let data = payload.to_string();
                            async move { bus.dispatch_by_name(&name, &data).await }
                        },
                    );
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
                    let config_is_prod = config.server.env.is_production_like();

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
                                        if config_is_prod || syathir_core::is_production_like() {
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
                let translator = syathir_http::i18n::Translator::from_config(&config.i18n);
                app = app.with_i18n(translator);
            }

            #[cfg(feature = "limiter")]
            {
                let limiter_driver = std::env::var("LIMITER_DRIVER")
                    .or_else(|_| std::env::var("RATE_LIMIT_DRIVER"))
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                #[allow(unused_mut)]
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
                            let limiter_table = syathir_core::env_or(
                                "LIMITER_TABLE",
                                syathir_services::limiter::DEFAULT_LIMITER_TABLE,
                            );
                            let driver =
                                syathir_services::limiter::DatabaseLimiter::new(db.conn.clone())
                                    .with_table(limiter_table);
                            if auto_ensure_tables {
                                driver.ensure_table().await?;
                            }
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
                            let redis_url = config.cache.redis_url.as_deref().ok_or_else(|| {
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
                // Wired BEFORE `with_auth` so `bearer_auth` (outer layer) verifies tokens/sessions
                // first and sets `VerifiedIdentity` before `rate_limit_middleware` runs.
                app = app.with_limiter(limiter);
            }

            #[cfg(feature = "auth")]
            {
                let auth_driver = std::env::var("AUTH_DRIVER")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                let mut auth_wired = false;

                if auth_driver == "none" || auth_driver == "custom" {
                    auth_wired = true;
                }

                let redis_url_opt = config
                    .cache
                    .redis_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(ToString::to_string);

                #[cfg(all(feature = "database-auth", feature = "orm"))]
                if let Some(ref db) = maybe_db {
                    let rbac_tables = syathir_auth::RbacTables::default();
                    let rbac_store =
                        syathir_auth::DatabaseRbacStore::from_db(db).with_tables(rbac_tables);
                    if auto_ensure_tables {
                        rbac_store.ensure_tables().await?;
                    }
                    #[cfg(feature = "redis-auth")]
                    let rbac_store = if let Some(ref rurl) = redis_url_opt {
                        match rbac_store.clone().with_redis_url(rurl) {
                            Ok(store) => store,
                            Err(err) if is_prod => {
                                return Err(syathir_core::SyathirError::Config(format!(
                                    "Failed to connect DatabaseRbacStore to Redis in production: {err}"
                                )));
                            }
                            Err(err) => {
                                tracing::warn!(error = %err, "DatabaseRbacStore Redis wiring failed; falling back to local cache (dev only)");
                                rbac_store
                            }
                        }
                    } else {
                        rbac_store
                    };
                    app = app.with_extension(rbac_store);
                }

                #[cfg(all(feature = "database-auth", feature = "orm"))]
                if !auth_wired && auth_driver != "memory" {
                    if let Some(ref db) = maybe_db {
                        let auth = syathir_auth::Auth::from_database_with_options(
                            std::sync::Arc::new(db.conn.clone()),
                            config.auth.clone(),
                            auto_ensure_tables,
                        )
                        .await?;

                        #[cfg(feature = "redis-auth")]
                        let auth = if let Some(ref rurl) = redis_url_opt {
                            let auth = match syathir_auth::LoginThrottler::redis(
                                rurl,
                                syathir_auth::ThrottleConfig::default(),
                            ) {
                                Ok(throttler) => {
                                    auth.with_throttler(std::sync::Arc::new(throttler))
                                }
                                Err(err) if is_prod => {
                                    return Err(syathir_core::SyathirError::Config(format!(
                                        "Failed to initialize LoginThrottler::redis in production: {err}"
                                    )));
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "LoginThrottler::redis failed; falling back to database throttler (dev only)");
                                    auth
                                }
                            };
                            let auth = match syathir_auth::SessionRegistry::redis(rurl) {
                                Ok(sess_reg) => auth.with_session_registry(sess_reg),
                                Err(err) if is_prod => {
                                    return Err(syathir_core::SyathirError::Config(format!(
                                        "Failed to initialize SessionRegistry::redis in production: {err}"
                                    )));
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "SessionRegistry::redis failed; falling back to database session registry (dev only)");
                                    auth
                                }
                            };
                            match syathir_auth::RedisTokenStore::new(rurl) {
                                Ok(tok_store) => {
                                    auth.with_token_store(std::sync::Arc::new(tok_store))
                                }
                                Err(err) if is_prod => {
                                    return Err(syathir_core::SyathirError::Config(format!(
                                        "Failed to initialize RedisTokenStore in production: {err}"
                                    )));
                                }
                                Err(err) => {
                                    tracing::warn!(error = %err, "RedisTokenStore failed; falling back to database token store (dev only)");
                                    auth
                                }
                            }
                        } else {
                            auth
                        };

                        let refresh_store = {
                            #[cfg(feature = "redis-auth")]
                            let from_redis = if let Some(rurl) = redis_url_opt.as_deref() {
                                match syathir_auth::RefreshTokenStore::redis(rurl) {
                                    Ok(rs) => Some(rs),
                                    Err(err) if is_prod => {
                                        return Err(syathir_core::SyathirError::Config(format!(
                                            "Failed to initialize RefreshTokenStore::redis in production: {err}"
                                        )));
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "RefreshTokenStore::redis failed; falling back to database store (dev only)");
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            #[cfg(not(feature = "redis-auth"))]
                            let from_redis: Option<
                                syathir_auth::RefreshTokenStore,
                            > = None;
                            if let Some(rs) = from_redis {
                                rs
                            } else {
                                match syathir_auth::RefreshTokenStore::database_with_options(
                                    std::sync::Arc::new(db.conn.clone()),
                                    auto_ensure_tables,
                                )
                                .await
                                {
                                    Ok(rs) => rs,
                                    Err(err) if is_prod => {
                                        return Err(syathir_core::SyathirError::Config(format!(
                                            "Failed to initialize RefreshTokenStore::database in production: {err}"
                                        )));
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "RefreshTokenStore::database failed; falling back to in-memory store (dev only)");
                                        syathir_auth::RefreshTokenStore::default()
                                    }
                                }
                            }
                        };
                        let oauth_state_store = {
                            #[cfg(feature = "redis-auth")]
                            let from_redis = if let Some(rurl) = redis_url_opt.as_deref() {
                                match syathir_auth::OAuthStateStore::redis(rurl) {
                                    Ok(os) => Some(os),
                                    Err(err) if is_prod => {
                                        return Err(syathir_core::SyathirError::Config(format!(
                                            "Failed to initialize OAuthStateStore::redis in production: {err}"
                                        )));
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "OAuthStateStore::redis failed; falling back to database store (dev only)");
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            #[cfg(not(feature = "redis-auth"))]
                            let from_redis: Option<
                                syathir_auth::OAuthStateStore,
                            > = None;
                            if let Some(os) = from_redis {
                                os
                            } else {
                                match syathir_auth::OAuthStateStore::database_with_options(
                                    std::sync::Arc::new(db.conn.clone()),
                                    auto_ensure_tables,
                                )
                                .await
                                {
                                    Ok(os) => os,
                                    Err(err) if is_prod => {
                                        return Err(syathir_core::SyathirError::Config(format!(
                                            "Failed to initialize OAuthStateStore::database in production: {err}"
                                        )));
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "OAuthStateStore::database failed; falling back to in-memory store (dev only)");
                                        syathir_auth::OAuthStateStore::default()
                                    }
                                }
                            }
                        };
                        let purpose_token_store: std::sync::Arc<
                            dyn syathir_auth::PurposeTokenStore,
                        > = {
                            #[cfg(feature = "redis-auth")]
                            let from_redis: Option<
                                std::sync::Arc<dyn syathir_auth::PurposeTokenStore>,
                            > = if let Some(rurl) = redis_url_opt.as_deref() {
                                match syathir_auth::RedisPurposeTokenStore::from_url(rurl) {
                                    Ok(ps) => Some(std::sync::Arc::new(ps)),
                                    Err(err) if is_prod => {
                                        return Err(syathir_core::SyathirError::Config(format!(
                                            "Failed to initialize RedisPurposeTokenStore in production: {err}"
                                        )));
                                    }
                                    Err(err) => {
                                        tracing::warn!(error = %err, "RedisPurposeTokenStore failed; falling back to database store (dev only)");
                                        None
                                    }
                                }
                            } else {
                                None
                            };
                            #[cfg(not(feature = "redis-auth"))]
                            let from_redis: Option<
                                std::sync::Arc<dyn syathir_auth::PurposeTokenStore>,
                            > = None;
                            if let Some(ps) = from_redis {
                                ps
                            } else {
                                let db_ps = syathir_auth::DatabasePurposeTokenStore::from_db(db);
                                if auto_ensure_tables {
                                    match db_ps.ensure_table().await {
                                        Ok(()) => std::sync::Arc::new(db_ps),
                                        Err(err) if is_prod => {
                                            return Err(syathir_core::SyathirError::Config(format!(
                                                "Failed to initialize DatabasePurposeTokenStore in production: {err}"
                                            )));
                                        }
                                        Err(err) => {
                                            tracing::warn!(error = %err, "DatabasePurposeTokenStore failed; falling back to in-memory store (dev only)");
                                            std::sync::Arc::new(
                                                syathir_auth::MemoryPurposeTokenStore::new(),
                                            )
                                        }
                                    }
                                } else {
                                    std::sync::Arc::new(db_ps)
                                }
                            }
                        };
                        app = app
                            .with_extension(refresh_store)
                            .with_extension(oauth_state_store)
                            .with_extension(purpose_token_store);
                        app = if _mount_auth_routes {
                            app.with_auth(auth)
                        } else {
                            app.with_auth_without_routes(auth)
                        };
                        auth_wired = true;
                    } else if auth_driver == "database" || auth_driver == "db" {
                        return Err(syathir_core::SyathirError::Config(
                            "AUTH_DRIVER=database requires DATABASE_URL to be configured".into(),
                        ));
                    }
                }

                #[cfg(not(feature = "redis-auth"))]
                let _ = redis_url_opt;

                if !auth_wired {
                    if !is_prod {
                        tracing::info!(
                            "No DATABASE_URL configured (or AUTH_DRIVER=memory): booting dev Auth::memory_user(dev@localhost). Set DATABASE_URL for persistent DB-backed auth."
                        );
                        let auth =
                            syathir_auth::Auth::memory_user("dev@localhost", "Dev", "password")
                                .with_config(config.auth.clone());
                        app = if _mount_auth_routes {
                            app.with_auth(auth)
                        } else {
                            app.with_auth_without_routes(auth)
                        };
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

            #[cfg(feature = "notify")]
            {
                let mut notifier = syathir_services::notify::Notifier::new();
                #[cfg(feature = "mail")]
                if let Some(mail) = app.services().get::<syathir_services::mail::Mail>() {
                    notifier = notifier.with_mail((*mail).clone());
                }
                #[cfg(all(feature = "database-notification", feature = "orm"))]
                if let Some(ref db) = maybe_db {
                    let channel =
                        syathir_services::notify::SqlDatabaseChannel::new(db.conn.clone())
                            .with_table(&config.notifications.table_name);
                    if auto_ensure_tables {
                        channel.ensure_table().await?;
                    }
                    let channel = std::sync::Arc::new(channel);
                    notifier = notifier.with_database(channel.clone());
                    app = app.with_extension(channel);
                }
                app = app.with_notifier(notifier);
            }

            #[cfg(feature = "feature")]
            {
                let feature_driver = syathir_core::env_or("FEATURE_DRIVER", "")
                    .trim()
                    .to_ascii_lowercase();
                let features = match feature_driver.as_str() {
                    "redis" => {
                        #[cfg(feature = "redis-feature")]
                        {
                            let redis_url = config.cache.redis_url.as_deref().ok_or_else(|| {
                                syathir_core::SyathirError::Config(
                                    "FEATURE_DRIVER=redis requires REDIS_URL to be configured"
                                        .into(),
                                )
                            })?;
                            let drv =
                                syathir_services::feature::RedisFeatureDriver::connect(redis_url)
                                    .map_err(syathir_core::SyathirError::Config)?;
                            syathir_services::feature::FeatureManager::with_driver(
                                std::sync::Arc::new(drv),
                            )
                        }
                        #[cfg(not(feature = "redis-feature"))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "FEATURE_DRIVER=redis requires the `redis-feature` feature to be enabled"
                                    .into(),
                            ));
                        }
                    }
                    "database" | "db" => {
                        #[cfg(all(feature = "database-feature", feature = "orm"))]
                        {
                            let Some(ref db) = maybe_db else {
                                return Err(syathir_core::SyathirError::Config(
                                    "FEATURE_DRIVER=database requires DATABASE_URL to be configured".into(),
                                ));
                            };
                            let drv = syathir_services::feature::DatabaseFeatureDriver::new(
                                db.conn.clone(),
                            );
                            if auto_ensure_tables {
                                drv.ensure_table()
                                    .await
                                    .map_err(syathir_core::SyathirError::Database)?;
                            }
                            syathir_services::feature::FeatureManager::with_driver(
                                std::sync::Arc::new(drv),
                            )
                        }
                        #[cfg(not(all(feature = "database-feature", feature = "orm")))]
                        {
                            return Err(syathir_core::SyathirError::Config(
                                "FEATURE_DRIVER=database requires `database-feature` and `orm` features"
                                    .into(),
                            ));
                        }
                    }
                    "memory" => syathir_services::feature::FeatureManager::new(),
                    "" => {
                        #[cfg(all(feature = "database-feature", feature = "orm"))]
                        {
                            if let Some(ref db) = maybe_db {
                                let drv = syathir_services::feature::DatabaseFeatureDriver::new(
                                    db.conn.clone(),
                                );
                                if auto_ensure_tables {
                                    drv.ensure_table()
                                        .await
                                        .map_err(syathir_core::SyathirError::Database)?;
                                }
                                syathir_services::feature::FeatureManager::with_driver(
                                    std::sync::Arc::new(drv),
                                )
                            } else {
                                syathir_services::feature::FeatureManager::new()
                            }
                        }
                        #[cfg(not(all(feature = "database-feature", feature = "orm")))]
                        {
                            syathir_services::feature::FeatureManager::new()
                        }
                    }
                    other => {
                        return Err(syathir_core::SyathirError::Config(format!(
                            "Unsupported feature driver '{other}'. Valid values are 'memory', 'database', or 'redis'."
                        )));
                    }
                };
                app = app.with_feature_flags(features);
            }

            #[cfg(feature = "telemetry")]
            {
                let registry = std::sync::Arc::new(syathir_http::telemetry::MetricsRegistry::new());
                registry.install_sql_metrics_observer();
                app = app.with_telemetry(registry);

                if !is_prod || syathir_core::env_bool("INSPECTOR_ENABLED", false) {
                    let inspector =
                        std::sync::Arc::new(syathir_http::telemetry::Inspector::default());
                    app = app.with_inspector(inspector);
                }
            }

            #[cfg(feature = "schedule")]
            {
                let lock_driver = std::env::var("SCHEDULE_LOCK_DRIVER")
                    .ok()
                    .map(|s| s.trim().to_ascii_lowercase())
                    .unwrap_or_default();

                let mut scheduler = syathir_services::schedule::Schedule::new().with_alert_sink(
                    std::sync::Arc::new(syathir_services::schedule::TracingAlertSink),
                );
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
                            let driver =
                                syathir_services::schedule::RedisScheduleLockDriver::from_url(
                                    redis_url,
                                )?;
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
                            let locks_table = syathir_core::env_or(
                                "SCHEDULE_LOCKS_TABLE",
                                syathir_services::schedule::DEFAULT_SCHEDULE_LOCKS_TABLE,
                            );
                            let driver =
                                syathir_services::schedule::DatabaseScheduleLockDriver::new(
                                    db.conn.clone(),
                                )
                                .with_table(locks_table);
                            if auto_ensure_tables {
                                driver.ensure_table().await?;
                            }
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
                    "" =>
                    {
                        #[cfg(all(feature = "database-schedule", feature = "orm"))]
                        if let Some(ref db) = maybe_db {
                            let locks_table = syathir_core::env_or(
                                "SCHEDULE_LOCKS_TABLE",
                                syathir_services::schedule::DEFAULT_SCHEDULE_LOCKS_TABLE,
                            );
                            let driver =
                                syathir_services::schedule::DatabaseScheduleLockDriver::new(
                                    db.conn.clone(),
                                )
                                .with_table(locks_table);
                            if auto_ensure_tables {
                                driver.ensure_table().await?;
                            }
                            scheduler = scheduler.with_lock_driver(std::sync::Arc::new(driver));
                        }
                    }
                    other => {
                        return Err(syathir_core::SyathirError::Config(format!(
                            "Unsupported schedule lock driver '{other}'. Valid values are 'memory', 'database', or 'redis'."
                        )));
                    }
                }
                #[cfg(all(feature = "database-schedule", feature = "orm"))]
                if let Some(ref db) = maybe_db {
                    let runs_table = syathir_core::env_or(
                        "SCHEDULE_RUNS_TABLE",
                        syathir_services::schedule::DEFAULT_SCHEDULE_RUNS_TABLE,
                    );
                    let dlq_table = syathir_core::env_or(
                        "SCHEDULE_DEAD_LETTERS_TABLE",
                        syathir_services::schedule::DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE,
                    );
                    let store =
                        syathir_services::schedule::DatabaseScheduleStore::new(db.conn.clone())
                            .with_tables(runs_table, dlq_table);
                    if auto_ensure_tables {
                        store.ensure_tables().await?;
                    }
                    scheduler = scheduler.with_store(std::sync::Arc::new(store));
                }
                app = app.with_scheduler(scheduler).command(
                    "schedule",
                    "List, run, or spin registered scheduled tasks",
                    |state, args| async move {
                        let Some(sched) = state.services.get::<syathir_services::schedule::Schedule>() else {
                            println!("No scheduled tasks configured.");
                            return Ok(());
                        };
                        let sub = args.first().map(String::as_str).unwrap_or("run");
                        match sub {
                            "list" => {
                                for (name, trigger) in sched.describe() {
                                    println!("  {name:<32} {trigger}");
                                }
                            }
                            "work" => {
                                sched
                                    .run_until(shutdown_signal())
                                    .await?;
                            }
                            "run" => {
                                let force = args.iter().any(|a| a == "--force");
                                let ran = if force {
                                    sched.run_all().await?
                                } else {
                                    sched.run_due().await?
                                };
                                println!("Executed {} scheduled task(s).", ran.len());
                            }
                            "retry" => {
                                let Some(id) = args.get(1) else {
                                    return Err(syathir_core::SyathirError::Validation(
                                        "Missing dead-letter ID for `schedule retry <id>`".into(),
                                    ));
                                };
                                if sched.replay_dead_letter(id).await? {
                                    println!("Replayed dead-letter task '{id}'.");
                                } else {
                                    println!("Dead-letter entry '{id}' not found.");
                                }
                            }
                            other => {
                                return Err(syathir_core::SyathirError::Config(format!(
                                    "Unknown schedule action '{other}'. Expected: list, run [--force], work, retry <id>."
                                )));
                            }
                        }
                        Ok(())
                    },
                );
            }

            #[cfg(feature = "search")]
            {
                #[cfg(feature = "orm")]
                let search = if config.search.driver.eq_ignore_ascii_case("database") {
                    if let Some(ref db) = maybe_db {
                        let engine = syathir_services::search::DatabaseEngine::new(db.conn.clone());
                        if auto_ensure_tables {
                            engine.ensure_table().await?;
                        }
                        syathir_services::search::Search::new(std::sync::Arc::new(engine))
                    } else {
                        return Err(syathir_core::SyathirError::Config(
                            "SEARCH_DRIVER=database requires DATABASE_URL to be configured".into(),
                        ));
                    }
                } else {
                    syathir_services::search::Search::try_from_config(&config.search)?
                };

                #[cfg(not(feature = "orm"))]
                let search = syathir_services::search::Search::try_from_config(&config.search)?;

                #[cfg(feature = "queue")]
                syathir_services::search::jobs::register_search_jobs(
                    &job_registry,
                    std::sync::Arc::new(search.clone()),
                );

                app = app.with_search(search);
            }

            if syathir_core::env_bool("OPENAPI_ENABLED", !is_prod) {
                let docs_path = syathir_core::env_or("OPENAPI_DOCS_PATH", "/docs");
                let spec_path = syathir_core::env_or("OPENAPI_SPEC_PATH", "/openapi.json");
                app = app.with_deferred_openapi(&docs_path, &spec_path);
            }

            app = app.with_defaults().with_default_maintenance();

            app = app.with_public_dir();

            Ok(app)
        })
    }
}

#[cfg(any(feature = "queue", feature = "schedule"))]
#[cfg(test)]
mod tests;
