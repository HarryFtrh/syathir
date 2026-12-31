mod lock;
mod runner;
mod seeder;

#[cfg(all(test, feature = "sqlite"))]
mod tests;

pub(crate) use lock::acquire_migration_lock;
pub use runner::{MigrationFile, MigrationStatus, Migrator};
pub use seeder::{default_seeder, SqlSeeder};

use std::fs;
use std::path::Path;

use crate::db::Db;
use crate::driver::ConnectionTrait;
use syathir_core::{Result, SyathirError};

pub(super) async fn exec(db: &Db, sql: &str) -> Result<()> {
    db.conn.execute_unprepared(sql).await.map_err(db_err)?;
    Ok(())
}

pub(super) fn db_err(e: impl ToString) -> SyathirError {
    SyathirError::Database(e.to_string())
}

pub fn env_flag(name: &str) -> bool {
    syathir_core::env_bool(name, false)
}

pub async fn boot_sqlite(app_root: impl AsRef<Path>) -> Result<crate::Db> {
    let root = app_root.as_ref();
    let url = if let Ok(existing) = std::env::var("DATABASE_URL") {
        if !existing.trim().is_empty() {
            existing
        } else {
            let sqlite_name =
                syathir_core::env_or("SQLITE_FILENAME", syathir_core::DEFAULT_SQLITE_FILENAME);
            let db_file = root
                .join(syathir_core::DEFAULT_DATABASE_DIR)
                .join(sqlite_name);
            if let Some(parent) = db_file.parent() {
                tokio::fs::create_dir_all(parent).await?;
            }
            build_sqlite_url(&db_file)
        }
    } else {
        let sqlite_name =
            syathir_core::env_or("SQLITE_FILENAME", syathir_core::DEFAULT_SQLITE_FILENAME);
        let db_file = root
            .join(syathir_core::DEFAULT_DATABASE_DIR)
            .join(sqlite_name);
        if let Some(parent) = db_file.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        build_sqlite_url(&db_file)
    };

    boot_database_url(root, &url).await
}

pub fn default_migrator(app_root: impl AsRef<Path>) -> Migrator {
    let root = app_root.as_ref();
    let db_mig = root.join("db/migrations");
    let mut migrator = if db_mig.exists() || !root.join("database/migrations").exists() {
        Migrator::new(db_mig)
    } else {
        Migrator::new(root.join("database/migrations"))
    };
    let legacy = root.join("migrations");
    if legacy.is_dir() {
        migrator.add_dir(legacy);
    }
    let modules_dir = root.join("src/modules");
    if modules_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&modules_dir) {
            for entry in entries.flatten() {
                let mod_mig = entry.path().join("migrations");
                if mod_mig.is_dir() {
                    migrator.add_dir(mod_mig);
                }
            }
        }
    }
    migrator
}

pub async fn boot_database_url(app_root: impl AsRef<Path>, url: &str) -> Result<crate::Db> {
    let root = app_root.as_ref().to_path_buf();
    let db = Db::connect(url).await?;
    let migrator = tokio::task::spawn_blocking(move || default_migrator(&root))
        .await
        .map_err(|e| SyathirError::Internal(format!("migrator discovery task failed: {e}")))?;
    let ran = migrator.up(&db).await?;
    if ran.is_empty() {
        tracing::info!("migrations: up to date");
    } else {
        tracing::info!(?ran, "migrations applied");
    }
    Ok(db)
}

pub async fn boot_database(app_root: impl AsRef<Path>) -> Result<crate::Db> {
    use crate::Db;

    let root = app_root.as_ref().to_path_buf();
    let root_for_url = root.clone();
    let url = tokio::task::spawn_blocking(move || resolve_database_url(&root_for_url))
        .await
        .map_err(|e| {
            SyathirError::Internal(format!("database url resolution task failed: {e}"))
        })??;
    let db = Db::connect(&url).await?;
    tracing::info!(backend = ?db.backend(), "connected to database");
    let migrator = tokio::task::spawn_blocking(move || default_migrator(&root))
        .await
        .map_err(|e| SyathirError::Internal(format!("migrator discovery task failed: {e}")))?;
    let ran = migrator.up(&db).await?;
    if ran.is_empty() {
        tracing::info!("migrations: up to date");
    } else {
        tracing::info!(?ran, "migrations applied");
    }
    Ok(db)
}

pub fn resolve_database_url(app_root: &Path) -> Result<String> {
    // Parse `.env` into a local map without mutating process-wide environment variables
    // (this function may be called from `spawn_blocking` concurrently with other threads).
    let mut dotenv_vars = std::collections::HashMap::new();
    if let Ok(iter) = dotenvy::from_path_iter(app_root.join(".env")) {
        for item in iter.flatten() {
            dotenv_vars.entry(item.0).or_insert(item.1);
        }
    }
    let get_var = |key: &str| -> Option<String> {
        std::env::var(key)
            .ok()
            .filter(|v| !v.is_empty())
            .or_else(|| dotenv_vars.get(key).filter(|v| !v.is_empty()).cloned())
    };
    if let Some(url) = get_var("DATABASE_URL") {
        return Ok(url);
    }
    let filename = get_var("SQLITE_FILENAME")
        .unwrap_or_else(|| syathir_core::DEFAULT_SQLITE_FILENAME.to_string());
    let db_path = app_root
        .join(syathir_core::DEFAULT_DATABASE_DIR)
        .join(filename);
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let flags = get_var("SQLITE_FLAGS").unwrap_or_else(|| DEFAULT_SQLITE_MODE.to_string());
    Ok(build_sqlite_url_with_flags(&db_path, &flags))
}

pub const DEFAULT_SQLITE_MODE: &str = "mode=rwc";

pub fn build_sqlite_url_with_flags(path: impl AsRef<Path>, flags: &str) -> String {
    let mut s = path.as_ref().to_string_lossy().replace('\\', "/");
    if let Some(stripped) = s.strip_prefix("//?/") {
        s = stripped.to_string();
    }
    let trimmed = flags.trim().trim_start_matches('?');
    if trimmed.is_empty() {
        format!("sqlite:{s}")
    } else {
        format!("sqlite:{s}?{trimmed}")
    }
}

pub fn build_sqlite_url(path: impl AsRef<Path>) -> String {
    let flags = syathir_core::env_or("SQLITE_FLAGS", DEFAULT_SQLITE_MODE);
    build_sqlite_url_with_flags(path, &flags)
}
