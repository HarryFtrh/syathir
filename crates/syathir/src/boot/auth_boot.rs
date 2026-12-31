#[allow(unused_imports)]
use super::*;

#[cfg(all(feature = "auth", feature = "orm"))]
async fn init_refresh_store(
    db: &syathir_orm::Db,
    #[allow(unused_variables)] redis_url_opt: Option<&str>,
    is_prod: bool,
    auto_ensure_tables: bool,
) -> syathir_core::Result<syathir_auth::RefreshTokenStore> {
    #[cfg(feature = "redis")]
    if let Some(rurl) = redis_url_opt {
        match syathir_auth::RefreshTokenStore::redis(rurl) {
            Ok(rs) => return Ok(rs),
            Err(err) if is_prod => {
                return Err(syathir_core::SyathirError::Config(format!(
                    "Failed to initialize RefreshTokenStore::redis in production: {err}"
                )));
            }
            Err(err) => {
                tracing::warn!(error = %err, "RefreshTokenStore::redis failed; falling back to database store (dev only)");
            }
        }
    }
    match syathir_auth::RefreshTokenStore::database_with_options(
        std::sync::Arc::new(db.conn.clone()),
        auto_ensure_tables,
    )
    .await
    {
        Ok(rs) => Ok(rs),
        Err(err) if is_prod => Err(syathir_core::SyathirError::Config(format!(
            "Failed to initialize RefreshTokenStore::database in production: {err}"
        ))),
        Err(err) => {
            tracing::warn!(error = %err, "RefreshTokenStore::database failed; falling back to in-memory store (dev only)");
            Ok(syathir_auth::RefreshTokenStore::default())
        }
    }
}

#[cfg(all(feature = "auth", feature = "orm"))]
async fn init_oauth_state_store(
    db: &syathir_orm::Db,
    #[allow(unused_variables)] redis_url_opt: Option<&str>,
    is_prod: bool,
    auto_ensure_tables: bool,
) -> syathir_core::Result<syathir_auth::OAuthStateStore> {
    #[cfg(feature = "redis")]
    if let Some(rurl) = redis_url_opt {
        match syathir_auth::OAuthStateStore::redis(rurl) {
            Ok(os) => return Ok(os),
            Err(err) if is_prod => {
                return Err(syathir_core::SyathirError::Config(format!(
                    "Failed to initialize OAuthStateStore::redis in production: {err}"
                )));
            }
            Err(err) => {
                tracing::warn!(error = %err, "OAuthStateStore::redis failed; falling back to database store (dev only)");
            }
        }
    }
    match syathir_auth::OAuthStateStore::database_with_options(
        std::sync::Arc::new(db.conn.clone()),
        auto_ensure_tables,
    )
    .await
    {
        Ok(os) => Ok(os),
        Err(err) if is_prod => Err(syathir_core::SyathirError::Config(format!(
            "Failed to initialize OAuthStateStore::database in production: {err}"
        ))),
        Err(err) => {
            tracing::warn!(error = %err, "OAuthStateStore::database failed; falling back to in-memory store (dev only)");
            Ok(syathir_auth::OAuthStateStore::default())
        }
    }
}

#[cfg(all(feature = "auth", feature = "orm"))]
async fn init_purpose_token_store(
    db: &syathir_orm::Db,
    #[allow(unused_variables)] redis_url_opt: Option<&str>,
    is_prod: bool,
    auto_ensure_tables: bool,
) -> syathir_core::Result<std::sync::Arc<dyn syathir_auth::PurposeTokenStore>> {
    #[cfg(feature = "redis")]
    if let Some(rurl) = redis_url_opt {
        match syathir_auth::RedisPurposeTokenStore::from_url(rurl) {
            Ok(ps) => return Ok(std::sync::Arc::new(ps)),
            Err(err) if is_prod => {
                return Err(syathir_core::SyathirError::Config(format!(
                    "Failed to initialize RedisPurposeTokenStore in production: {err}"
                )));
            }
            Err(err) => {
                tracing::warn!(error = %err, "RedisPurposeTokenStore failed; falling back to database store (dev only)");
            }
        }
    }
    let db_ps = syathir_auth::DatabasePurposeTokenStore::from_db(db);
    if !auto_ensure_tables {
        return Ok(std::sync::Arc::new(db_ps));
    }
    match db_ps.ensure_table().await {
        Ok(()) => Ok(std::sync::Arc::new(db_ps)),
        Err(err) if is_prod => Err(syathir_core::SyathirError::Config(format!(
            "Failed to initialize DatabasePurposeTokenStore in production: {err}"
        ))),
        Err(err) => {
            tracing::warn!(error = %err, "DatabasePurposeTokenStore failed; falling back to in-memory store (dev only)");
            Ok(std::sync::Arc::new(
                syathir_auth::MemoryPurposeTokenStore::new(),
            ))
        }
    }
}

pub(super) async fn boot_auth(
    mut app: App,
    ctx: &BootCtx<'_>,
    mount_auth_routes: bool,
) -> syathir_core::Result<App> {
    let config = ctx.config;
    let is_prod = ctx.is_prod;
    #[allow(unused_variables)]
    let auto_ensure_tables = ctx.auto_ensure_tables;

    let auth_driver = std::env::var("AUTH_DRIVER")
        .ok()
        .map(|s| s.trim().to_ascii_lowercase())
        .unwrap_or_default();

    match auth_driver.as_str() {
        "" | "auto" | "memory" | "database" | "db" | "none" | "off" | "disabled" | "custom" => {}
        _ => {
            return Err(syathir_core::SyathirError::Config(format!(
                "Unsupported AUTH_DRIVER '{auth_driver}'. Supported: auto, memory, database, none, custom"
            )));
        }
    }

    let mut auth_wired = matches!(auth_driver.as_str(), "none" | "off" | "disabled" | "custom");

    let redis_url_opt = config
        .cache
        .redis_url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    #[cfg(all(feature = "auth", feature = "orm"))]
    if let Some(ref db) = ctx.maybe_db {
        let rbac_tables = syathir_auth::RbacTables::default();
        let rbac_store = syathir_auth::DatabaseRbacStore::from_db(db).with_tables(rbac_tables);
        if auto_ensure_tables {
            rbac_store.ensure_tables().await?;
        }
        #[cfg(feature = "redis")]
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

    #[cfg(all(feature = "auth", feature = "orm"))]
    if !auth_wired && auth_driver != "memory" {
        if let Some(ref db) = ctx.maybe_db {
            let auth = syathir_auth::Auth::from_database_with_options(
                std::sync::Arc::new(db.conn.clone()),
                config.auth.clone(),
                auto_ensure_tables,
            )
            .await?;

            #[cfg(feature = "redis")]
            let auth = if let Some(ref rurl) = redis_url_opt {
                let auth = match syathir_auth::LoginThrottler::redis(
                    rurl,
                    syathir_auth::ThrottleConfig::default(),
                ) {
                    Ok(throttler) => auth.with_throttler(std::sync::Arc::new(throttler)),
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
                    Ok(tok_store) => auth.with_token_store(std::sync::Arc::new(tok_store)),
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

            let refresh_store =
                init_refresh_store(db, redis_url_opt.as_deref(), is_prod, auto_ensure_tables)
                    .await?;
            let oauth_state_store =
                init_oauth_state_store(db, redis_url_opt.as_deref(), is_prod, auto_ensure_tables)
                    .await?;
            let purpose_token_store =
                init_purpose_token_store(db, redis_url_opt.as_deref(), is_prod, auto_ensure_tables)
                    .await?;

            app = app
                .with_extension(refresh_store)
                .with_extension(oauth_state_store)
                .with_extension(purpose_token_store);
            app = if mount_auth_routes {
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

    #[cfg(not(all(feature = "auth", feature = "orm")))]
    if auth_driver == "database" || auth_driver == "db" {
        return Err(syathir_core::SyathirError::Config(
            "AUTH_DRIVER=database requires the `auth` and `orm` features to be enabled".into(),
        ));
    }

    #[cfg(not(feature = "redis"))]
    let _ = redis_url_opt;

    if !auth_wired {
        if !is_prod {
            tracing::info!(
                "No DATABASE_URL configured (or AUTH_DRIVER=memory): booting dev Auth::memory_user(dev@localhost). Set DATABASE_URL for persistent DB-backed auth."
            );
            let auth = syathir_auth::Auth::memory_user("dev@localhost", "Dev", "password")
                .with_config(config.auth.clone());
            app = if mount_auth_routes {
                app.with_auth(auth)
            } else {
                app.with_auth_without_routes(auth)
            };
        } else {
            tracing::warn!("Production environment detected without DATABASE_URL: skipping ephemeral dev memory_user in boot(). Configure DATABASE_URL or wire a production UserProvider via with_auth().");
        }
    }

    Ok(app)
}
