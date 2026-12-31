#[cfg(feature = "orm")]
use super::*;

#[cfg(feature = "orm")]
fn app_root() -> std::path::PathBuf {
    std::env::var("APP_ROOT")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .map_or_else(|| std::path::PathBuf::from("."), std::path::PathBuf::from)
}

#[cfg(feature = "orm")]
async fn connect_cli_db(state: &syathir_core::AppState) -> syathir_core::Result<syathir_orm::Db> {
    if let Some(db) = state.services.get::<syathir_orm::Db>() {
        return Ok((*db).clone());
    }
    if let Some(config_url) = state
        .app_config
        .database
        .url
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        return syathir_orm::Db::connect(config_url).await;
    }
    let url = syathir_orm::resolve_database_url(&app_root())?;
    syathir_orm::Db::connect(&url).await
}

#[cfg(feature = "orm")]
fn build_cli_migrator(
    services: &syathir_core::ServiceContainer,
    root: &std::path::Path,
) -> syathir_orm::Migrator {
    let mut migrator = syathir_orm::default_migrator(root);
    if let Some(mod_migrations) = services.get::<syathir_http::module::ModuleMigrations>() {
        for dir in &mod_migrations.0 {
            if !migrator.dirs().contains(dir) {
                migrator.add_dir(dir.clone());
            }
        }
    }
    migrator
}

#[cfg(feature = "orm")]
pub(super) fn register_database_commands(app: App) -> App {
    let app = if app.has_command("migrate") {
        app
    } else {
        app.command(
            "migrate",
            "Run pending SQL migrations (--seed to also run seeders)",
            |state, args| async move {
                let db = connect_cli_db(&state).await?;
                let root = app_root();
                let ran = build_cli_migrator(&state.services, &root).up(&db).await?;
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
            },
        )
    };
    let app = if app.has_command("migrate-status") {
        app
    } else {
        app.command(
            "migrate-status",
            "Show migration status",
            |state, _args| async move {
                let db = connect_cli_db(&state).await?;
                let root = app_root();
                for s in build_cli_migrator(&state.services, &root)
                    .status(&db)
                    .await?
                {
                    let flag = if s.applied { "APPLIED" } else { "PENDING" };
                    println!("{flag:<8} {}", s.name);
                }
                Ok(())
            },
        )
    };
    let app = if app.has_command("migrate-rollback") {
        app
    } else {
        app.command(
            "migrate-rollback",
            "Roll back the last N migration batches (default 1)",
            |state, args| async move {
                let steps = args
                    .first()
                    .and_then(|s| s.parse::<u32>().ok())
                    .unwrap_or(1);
                let db = connect_cli_db(&state).await?;
                let root = app_root();
                let rolled = build_cli_migrator(&state.services, &root)
                    .down(&db, steps)
                    .await?;
                for name in &rolled {
                    println!("Rolled back: {name}");
                }
                Ok(())
            },
        )
    };
    if app.has_command("seed") {
        app
    } else {
        app.command(
            "seed",
            "Run SQL seeders in db/seeders (--force to rerun all)",
            |state, args| async move {
                let db = connect_cli_db(&state).await?;
                let force = args.iter().any(|a| a == "--force");
                let seeded = syathir_orm::default_seeder(app_root())
                    .run(&db, force)
                    .await?;
                for name in &seeded {
                    println!("Seeded: {name}");
                }
                println!("{} seeder(s) applied.", seeded.len());
                Ok(())
            },
        )
    }
}

#[cfg(feature = "services")]
pub(super) async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };
    #[cfg(unix)]
    let terminate = async {
        if let Ok(mut sig) =
            tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
        {
            sig.recv().await;
        } else {
            std::future::pending::<()>().await;
        }
    };
    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
