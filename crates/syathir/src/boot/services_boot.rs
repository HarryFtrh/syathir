#[allow(unused_imports)]
use super::*;

#[cfg(feature = "mail")]
pub(super) fn boot_mail(app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    let mail = syathir_services::mail::Mail::from_config(&ctx.config.mail)?;
    #[cfg(feature = "queue")]
    syathir_services::mail::register_mail_jobs(&ctx.job_registry, mail.clone());
    Ok(app.with_mail(mail))
}

#[cfg(feature = "notify")]
pub(super) async fn boot_notify(mut app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    #[allow(unused_mut)]
    let mut notifier = syathir_services::notify::Notifier::new();
    #[cfg(feature = "mail")]
    if let Some(mail) = app.services().get::<syathir_services::mail::Mail>() {
        notifier = notifier.with_mail((*mail).clone());
    }
    #[cfg(all(feature = "database-notification", feature = "orm"))]
    if let Some(ref db) = ctx.maybe_db {
        let channel = syathir_services::notify::SqlDatabaseChannel::new(db.conn.clone())
            .with_table(&ctx.config.notifications.table_name);
        if ctx.auto_ensure_tables {
            channel.ensure_table().await?;
        }
        let channel = std::sync::Arc::new(channel);
        notifier = notifier.with_database(channel.clone());
        app = app.with_extension(channel);
    }
    #[cfg(not(all(feature = "database-notification", feature = "orm")))]
    let _ = ctx;
    Ok(app.with_notifier(notifier))
}

#[cfg(feature = "feature")]
pub(super) async fn boot_feature_flags(app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    #[allow(unused_variables)]
    let config = ctx.config;
    let feature_driver = syathir_core::env_or("FEATURE_DRIVER", "")
        .trim()
        .to_ascii_lowercase();
    let features = match feature_driver.as_str() {
        "redis" => {
            #[cfg(feature = "redis-feature")]
            {
                let redis_url = config.cache.redis_url.as_deref().ok_or_else(|| {
                    syathir_core::SyathirError::Config(
                        "FEATURE_DRIVER=redis requires REDIS_URL to be configured".into(),
                    )
                })?;
                let drv = syathir_services::feature::RedisFeatureDriver::connect(redis_url)
                    .map_err(syathir_core::SyathirError::Config)?;
                syathir_services::feature::FeatureManager::with_driver(std::sync::Arc::new(drv))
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
                let Some(ref db) = ctx.maybe_db else {
                    return Err(syathir_core::SyathirError::Config(
                        "FEATURE_DRIVER=database requires DATABASE_URL to be configured".into(),
                    ));
                };
                let drv = syathir_services::feature::DatabaseFeatureDriver::new(db.conn.clone());
                if ctx.auto_ensure_tables {
                    drv.ensure_table()
                        .await
                        .map_err(syathir_core::SyathirError::Database)?;
                }
                syathir_services::feature::FeatureManager::with_driver(std::sync::Arc::new(drv))
            }
            #[cfg(not(all(feature = "database-feature", feature = "orm")))]
            {
                return Err(syathir_core::SyathirError::Config(
                    "FEATURE_DRIVER=database requires `database-feature` and `orm` features".into(),
                ));
            }
        }
        "memory" => syathir_services::feature::FeatureManager::new(),
        "" => {
            #[cfg(all(feature = "database-feature", feature = "orm"))]
            {
                if let Some(ref db) = ctx.maybe_db {
                    let drv =
                        syathir_services::feature::DatabaseFeatureDriver::new(db.conn.clone());
                    if ctx.auto_ensure_tables {
                        drv.ensure_table()
                            .await
                            .map_err(syathir_core::SyathirError::Database)?;
                    }
                    syathir_services::feature::FeatureManager::with_driver(std::sync::Arc::new(drv))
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
    Ok(app.with_feature_flags(features))
}

#[cfg(feature = "schedule")]
pub(super) async fn boot_schedule(app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    #[allow(unused_variables)]
    let config = ctx.config;
    let lock_driver = std::env::var("SCHEDULE_LOCK_DRIVER")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    #[allow(unused_mut)]
    let mut scheduler = syathir_services::schedule::Schedule::new().with_alert_sink(
        std::sync::Arc::new(syathir_services::schedule::TracingAlertSink),
    );
    match lock_driver.as_str() {
        "memory" => {}
        "redis" => {
            #[cfg(feature = "redis-schedule")]
            {
                let redis_url = config.cache.redis_url.as_deref().ok_or_else(|| {
                    syathir_core::SyathirError::Config(
                        "SCHEDULE_LOCK_DRIVER=redis requires REDIS_URL to be configured".into(),
                    )
                })?;
                let driver =
                    syathir_services::schedule::RedisScheduleLockDriver::from_url(redis_url)?;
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
                let Some(ref db) = ctx.maybe_db else {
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
                    syathir_services::schedule::DatabaseScheduleLockDriver::new(db.conn.clone())
                        .with_table(locks_table);
                if ctx.auto_ensure_tables {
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
            if let Some(ref db) = ctx.maybe_db {
                let locks_table = syathir_core::env_or(
                    "SCHEDULE_LOCKS_TABLE",
                    syathir_services::schedule::DEFAULT_SCHEDULE_LOCKS_TABLE,
                );
                let driver =
                    syathir_services::schedule::DatabaseScheduleLockDriver::new(db.conn.clone())
                        .with_table(locks_table);
                if ctx.auto_ensure_tables {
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
    if let Some(ref db) = ctx.maybe_db {
        let runs_table = syathir_core::env_or(
            "SCHEDULE_RUNS_TABLE",
            syathir_services::schedule::DEFAULT_SCHEDULE_RUNS_TABLE,
        );
        let dlq_table = syathir_core::env_or(
            "SCHEDULE_DEAD_LETTERS_TABLE",
            syathir_services::schedule::DEFAULT_SCHEDULE_DEAD_LETTERS_TABLE,
        );
        let store = syathir_services::schedule::DatabaseScheduleStore::new(db.conn.clone())
            .with_tables(runs_table, dlq_table);
        if ctx.auto_ensure_tables {
            store.ensure_tables().await?;
        }
        scheduler = scheduler.with_store(std::sync::Arc::new(store));
    }
    Ok(app.with_scheduler(scheduler).command(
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
                    sched.run_until(shutdown_signal()).await?;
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
    ))
}

#[cfg(feature = "search")]
pub(super) async fn boot_search(app: App, ctx: &BootCtx<'_>) -> syathir_core::Result<App> {
    let config = ctx.config;
    #[cfg(feature = "orm")]
    let search = if config.search.driver.eq_ignore_ascii_case("database") {
        if let Some(ref db) = ctx.maybe_db {
            let engine = syathir_services::search::DatabaseEngine::new(db.conn.clone());
            if ctx.auto_ensure_tables {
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
        &ctx.job_registry,
        std::sync::Arc::new(search.clone()),
    );

    Ok(app.with_search(search))
}
