#[allow(unused_imports)]
use super::*;

#[cfg(all(feature = "services", feature = "redis"))]
pub(super) fn resolve_redis_url(
    config: &syathir_core::AppConfig,
    context: &str,
) -> syathir_core::Result<String> {
    config
        .cache
        .redis_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned)
        .or_else(|| {
            std::env::var("REDIS_URL")
                .ok()
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
        })
        .ok_or_else(|| {
            syathir_core::SyathirError::Config(format!(
                "{context} requires REDIS_URL to be configured"
            ))
        })
}

#[cfg(feature = "orm")]
fn collect_module_migration_dirs(app: &App) -> Vec<std::path::PathBuf> {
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
        .map_or_else(|| std::path::PathBuf::from("."), std::path::PathBuf::from);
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

#[cfg(feature = "services")]
pub(super) fn boot_storage(
    mut app: App,
    config: &syathir_core::config::AppConfig,
) -> syathir_core::Result<App> {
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
                let s3_key = std::env::var("AWS_ACCESS_KEY_ID")
                    .or_else(|_| std::env::var("S3_ACCESS_KEY_ID"));
                let s3_secret = std::env::var("AWS_SECRET_ACCESS_KEY")
                    .or_else(|_| std::env::var("S3_SECRET_ACCESS_KEY"));
                let s3_endpoint = std::env::var("AWS_ENDPOINT")
                    .or_else(|_| std::env::var("S3_ENDPOINT"))
                    .ok();
                let s3_path_style = std::env::var("AWS_USE_PATH_STYLE_ENDPOINT")
                    .or_else(|_| std::env::var("S3_PATH_STYLE"))
                    .is_ok_and(|v| {
                        matches!(v.trim().to_ascii_lowercase().as_str(), "1" | "true" | "yes")
                    });

                if let (Ok(bucket), Ok(key), Ok(secret)) = (s3_bucket, s3_key, s3_secret) {
                    let mut s3_conf =
                        syathir_services::storage::S3Config::new(bucket, s3_region, key, secret);
                    if let Some(endpoint) = s3_endpoint {
                        s3_conf = s3_conf.endpoint(endpoint);
                    }
                    if s3_path_style {
                        s3_conf = s3_conf.path_style(true);
                    }
                    let s3_driver = syathir_services::storage::S3Driver::new(s3_conf)?;
                    storage.register(
                        "s3",
                        syathir_services::storage::Disk::new(std::sync::Arc::new(s3_driver)),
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
                let res = match tokio::fs::metadata(&p).await {
                    Ok(m) if m.is_dir() => Ok(()),
                    Ok(_) => Err(format!("Storage path '{}' is not a directory", p.display())),
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        // Local storage directory may be created lazily; ensure it can be created.
                        tokio::fs::create_dir_all(&p).await.map_err(|ce| {
                            format!("Storage path '{}' not creatable: {ce}", p.display())
                        })
                    }
                    Err(e) => Err(format!("Storage path '{}' inaccessible: {e}", p.display())),
                };
                if let Err(detail) = res {
                    if syathir_core::is_production_like() {
                        tracing::error!(detail = %detail, "Storage readiness probe failed");
                        return Err("storage unavailable".to_string());
                    }
                    return Err(detail);
                }
                Ok(())
            }
        });
    }
    Ok(app.with_storage(storage))
}

#[cfg(feature = "orm")]
pub(super) async fn boot_database(
    mut app: App,
    config: &syathir_core::config::AppConfig,
    options: &BootOptions,
) -> syathir_core::Result<(App, Option<syathir_orm::Db>)> {
    let maybe_db: Option<syathir_orm::Db> = if let Some(ref db_url) = config.database.url {
        if !db_url.trim().is_empty() {
            let db_opts = syathir_orm::DbOptions {
                max_connections: config.database.max_connections,
                min_connections: config.database.min_connections,
                connect_timeout: std::time::Duration::from_secs(
                    config.database.connect_timeout_secs,
                ),
                idle_timeout: (config.database.idle_timeout_secs > 0)
                    .then(|| std::time::Duration::from_secs(config.database.idle_timeout_secs)),
                max_lifetime: (config.database.max_lifetime_secs > 0)
                    .then(|| std::time::Duration::from_secs(config.database.max_lifetime_secs)),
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

    let slow_ms = syathir_core::env_parse("DB_SLOW_QUERY_MS", 100.0).unwrap_or(100.0);
    let n_plus_one = syathir_core::env_parse("DB_PROFILER_N_PLUS_ONE", 5usize).unwrap_or(5);
    let max_entries = syathir_core::env_parse("DB_PROFILER_MAX_ENTRIES", 1000usize).unwrap_or(1000);
    let sample_rate = syathir_core::env_parse("DB_PROFILER_SAMPLE_RATE", 1.0).unwrap_or(1.0);
    let profiler = syathir_orm::QueryProfiler::new(slow_ms, n_plus_one)
        .with_max_entries(max_entries)
        .with_sample_rate(sample_rate);
    syathir_orm::set_global_query_profiler(profiler.clone());
    app = app.with_extension(profiler);

    if let Some(ref db) = maybe_db {
        let is_serve = matches!(std::env::args().nth(1).as_deref(), None | Some("serve"));
        if options.auto_migrate && (!options.skip_auto_migrate_for_cli_subcommand || is_serve) {
            let extra_dirs = collect_module_migration_dirs(&app);
            run_auto_migrations_with_dirs(&extra_dirs, db).await?;
        }
    }
    app = register_database_commands(app);

    Ok((app, maybe_db))
}

#[cfg(feature = "services")]
pub(super) async fn boot_cache(mut app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    let config = ctx.config;
    let cache_driver = config.cache.driver.trim().to_ascii_lowercase();
    let cache = match cache_driver.as_str() {
        "database" | "db" => {
            #[cfg(feature = "orm")]
            {
                let Some(ref db) = ctx.maybe_db else {
                    return Err(syathir_core::SyathirError::Config(
                        "CACHE_DRIVER=database requires DATABASE_URL to be configured".into(),
                    ));
                };
                let cache_table = syathir_core::env_or(
                    "CACHE_TABLE",
                    syathir_services::cache::DEFAULT_CACHE_TABLE,
                );
                let driver = syathir_services::cache::DatabaseDriver::new(db.conn.clone())
                    .with_table(cache_table);
                if ctx.auto_ensure_tables {
                    driver.ensure_table().await?;
                }
                syathir_services::cache::Cache::new(std::sync::Arc::new(driver))
                    .with_prefix(&config.cache.prefix)
                    .with_default_ttl(std::time::Duration::from_secs(
                        config.cache.default_ttl_secs.max(1),
                    ))
            }
            #[cfg(not(feature = "orm"))]
            {
                return Err(syathir_core::SyathirError::Config(
                    "CACHE_DRIVER=database requires the `cache` and `orm` features to be enabled"
                        .into(),
                ));
            }
        }
        _ => syathir_services::cache::Cache::from_config(&config.cache)?,
    };
    #[cfg(feature = "redis")]
    let cache_for_probe = cache.clone();
    app = app.with_cache(cache);

    #[cfg(feature = "redis")]
    if let Some(ref redis_url) = config.cache.redis_url {
        if !redis_url.trim().is_empty() && config.cache.driver.trim().eq_ignore_ascii_case("redis")
        {
            app = app.with_named_readiness_probe("redis", move || {
                let cache_probe = cache_for_probe.clone();
                async move {
                    if let Err(e) = cache_probe.get::<String>("__syathir_ready_ping").await {
                        if syathir_core::is_production_like() {
                            tracing::error!(error = %e, "Redis readiness probe failed");
                            return Err("redis unavailable".to_string());
                        }
                        return Err(format!("redis ping failed: {e}"));
                    }
                    Ok(())
                }
            });
        }
    }
    Ok(app)
}

#[cfg(feature = "services")]
pub(super) async fn boot_queue(mut app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    let config = ctx.config;
    syathir_services::event::register_event_jobs(&ctx.job_registry);
    app = app.with_extension(ctx.job_registry.clone());

    let driver = config.queue.driver.trim().to_ascii_lowercase();
    match driver.as_str() {
        "memory" | "sync" | "" => {
            let queue = syathir_services::queue::MemoryQueue::new();
            app = app.with_memory_queue(queue);
        }
        "redis" => {
            #[cfg(feature = "redis")]
            {
                let redis_url = resolve_redis_url(config, "QUEUE_DRIVER=redis")?;
                let vis_timeout = syathir_core::env_parse(
                    "QUEUE_VISIBILITY_TIMEOUT_SECS",
                    syathir_services::queue::DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS,
                )
                .unwrap_or(syathir_services::queue::DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS);
                let queue = syathir_services::queue::RedisQueue::connect(&redis_url)?
                    .with_queue(&config.queue.default_queue)
                    .with_prefix(&config.queue.prefix)
                    .with_visibility_timeout_secs(vis_timeout)
                    .with_registry(std::sync::Arc::new(ctx.job_registry.clone()));
                app = app.with_redis_queue(queue);
            }
            #[cfg(not(feature = "redis"))]
            {
                return Err(syathir_core::SyathirError::Config(
                    "QUEUE_DRIVER=redis requires the `redis` feature to be enabled".into(),
                ));
            }
        }
        "database" | "db" => {
            #[cfg(feature = "orm")]
            {
                let Some(ref db) = ctx.maybe_db else {
                    return Err(syathir_core::SyathirError::Config(
                        "QUEUE_DRIVER=database requires DATABASE_URL to be configured".into(),
                    ));
                };
                let queue = syathir_services::queue::DatabaseQueue::try_from_env(db.conn.clone())?
                    .with_queue(&config.queue.default_queue)
                    .with_table(&config.queue.table_name)
                    .with_registry(std::sync::Arc::new(ctx.job_registry.clone()));
                if ctx.auto_ensure_tables {
                    queue.ensure_table().await?;
                }
                app = app.with_database_queue(queue);
            }
            #[cfg(not(feature = "orm"))]
            {
                return Err(syathir_core::SyathirError::Config(
                    "QUEUE_DRIVER=database requires the `queue` and `orm` features to be enabled"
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
                            if let Some(val) = args.get(i + 1).and_then(|v| v.parse::<usize>().ok())
                            {
                                concurrency = val.max(1);
                                i += 2;
                                continue;
                            }
                        }
                        "--drain-timeout" => {
                            if let Some(val) = args.get(i + 1).and_then(|v| v.parse::<u64>().ok()) {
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
                    .with_drain_timeout(std::time::Duration::from_secs(drain_timeout_secs));
                syathir_services::queue::WorkerSupervisor::new()
                    .add_pool("default", worker, concurrency)
                    .run_until(shutdown_signal())
                    .await
            },
        );
    }
    Ok(app)
}

#[cfg(feature = "services")]
pub(super) fn boot_event(app: App) -> App {
    let mut bus = syathir_services::event::EventBus::new();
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
    app.with_event_bus(bus)
}

#[cfg(feature = "inertia")]
pub(super) fn boot_view(mut app: App, config: &syathir_core::config::AppConfig) -> App {
    let engine = syathir_http::view::ViewEngine::default();
    app = app.with_view_engine(engine.clone());

    let show_welcome =
        std::env::var("APP_WELCOME_PAGE").is_ok_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));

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
                        .is_some_and(|s| {
                            s.contains("application/json") && !s.contains("text/html")
                        });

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
    app
}

#[cfg(feature = "services")]
pub(super) async fn boot_limiter(app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    let config = ctx.config;
    let limiter_driver = std::env::var("LIMITER_DRIVER")
        .or_else(|_| std::env::var("RATE_LIMIT_DRIVER"))
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    #[allow(unused_mut)]
    let mut limiter = syathir_services::limiter::Limiter::from_config(&config.limiter)
        .with_trusted_proxies(config.server.trusted_proxies.clone());
    match limiter_driver.as_str() {
        "" | "memory" => {}
        "database" | "db" => {
            #[cfg(feature = "orm")]
            {
                let Some(ref db) = ctx.maybe_db else {
                    return Err(syathir_core::SyathirError::Config(
                        "LIMITER_DRIVER=database requires DATABASE_URL to be configured".into(),
                    ));
                };
                let limiter_table = syathir_core::env_or(
                    "LIMITER_TABLE",
                    syathir_services::limiter::DEFAULT_LIMITER_TABLE,
                );
                let driver = syathir_services::limiter::DatabaseLimiter::new(db.conn.clone())
                    .with_table(limiter_table);
                if ctx.auto_ensure_tables {
                    driver.ensure_table().await?;
                }
                limiter = limiter.with_driver(std::sync::Arc::new(driver));
            }
            #[cfg(not(feature = "orm"))]
            {
                return Err(syathir_core::SyathirError::Config(
                    "LIMITER_DRIVER=database requires the `limiter` and `orm` features to be enabled"
                        .into(),
                ));
            }
        }
        "redis" => {
            #[cfg(feature = "redis")]
            {
                let redis_url = resolve_redis_url(config, "LIMITER_DRIVER=redis")?;
                let driver = syathir_services::limiter::RedisLimiter::new(&redis_url)?;
                limiter = limiter.with_driver(std::sync::Arc::new(driver));
            }
            #[cfg(not(feature = "redis"))]
            {
                return Err(syathir_core::SyathirError::Config(
                    "LIMITER_DRIVER=redis requires the `redis` feature to be enabled".into(),
                ));
            }
        }
        other => {
            return Err(syathir_core::SyathirError::Config(format!(
                "Unsupported limiter driver '{other}'. Valid values are 'memory', 'database', or 'redis'."
            )));
        }
    }
    Ok(app.with_limiter(limiter))
}
