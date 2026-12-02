//! SQL file migrator — ergonomic DX on SeaORM.
//!
//! Migration files live in `migrations/` and use markers:
//!
//! ```sql
//! -- migrate:up
//! CREATE TABLE users (id INTEGER PRIMARY KEY, email TEXT NOT NULL);
//!
//! -- migrate:down
//! DROP TABLE users;
//! ```

use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use sea_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use syathir_core::{Result, SyathirError};

use crate::db::{Backend, Db};

/// Runs SQL migrations from one or multiple directories.
pub struct Migrator {
    dirs: Vec<PathBuf>,
}

#[derive(Debug, Clone)]
pub struct MigrationFile {
    pub name: String,
    pub path: PathBuf,
    pub up: String,
    pub down: String,
}

#[derive(Debug, Clone)]
pub struct MigrationStatus {
    pub name: String,
    pub batch: Option<i32>,
    pub applied: bool,
}

impl Migrator {
    /// Create a Migrator scanning a single directory.
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dirs: vec![dir.into()],
        }
    }

    /// Create a Migrator scanning multiple directories.
    pub fn with_dirs(dirs: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            dirs: dirs.into_iter().collect(),
        }
    }

    /// Add an additional directory to scan for migrations.
    pub fn add_dir(&mut self, dir: impl Into<PathBuf>) -> &mut Self {
        self.dirs.push(dir.into());
        self
    }

    /// Primary migration directory (first directory registered, or current dir if empty).
    pub fn dir(&self) -> &Path {
        self.dirs
            .first()
            .map(|p| p.as_path())
            .unwrap_or_else(|| Path::new("."))
    }

    /// All registered migration directories.
    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

    /// Discover `*.sql` files from all registered directories sorted by name (timestamp prefix).
    pub fn discover(&self) -> Result<Vec<MigrationFile>> {
        let mut files = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for dir in &self.dirs {
            if !dir.exists() {
                continue;
            }
            for entry in fs::read_dir(dir)? {
                let entry = entry?;
                let path = entry.path();
                if path.extension().and_then(|e| e.to_str()) != Some("sql") {
                    continue;
                }
                let name = path
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .ok_or_else(|| {
                        SyathirError::Config(format!("bad migration name: {}", path.display()))
                    })?
                    .to_string();
                if !seen.insert(name.clone()) {
                    continue;
                }
                let body = fs::read_to_string(&path)?
                    .trim_start_matches('\u{feff}')
                    .to_string();
                let (up, down) = split_migration(&body);
                files.push(MigrationFile {
                    name,
                    path,
                    up,
                    down,
                });
            }
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        files.dedup_by(|a, b| a.name == b.name);
        Ok(files)
    }

    async fn ensure_table(&self, db: &Db) -> Result<()> {
        let sql = match db.backend() {
            Backend::Postgres => {
                r#"CREATE TABLE IF NOT EXISTS syathir_migrations (
                    id SERIAL PRIMARY KEY,
                    migration VARCHAR(255) NOT NULL UNIQUE,
                    batch INTEGER NOT NULL,
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                )"#
            }
            Backend::MySql => {
                r#"CREATE TABLE IF NOT EXISTS syathir_migrations (
                    id INT AUTO_INCREMENT PRIMARY KEY,
                    migration VARCHAR(255) NOT NULL UNIQUE,
                    batch INT NOT NULL,
                    applied_at DATETIME NOT NULL
                )"#
            }
            Backend::Sqlite => {
                r#"CREATE TABLE IF NOT EXISTS syathir_migrations (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    migration TEXT NOT NULL UNIQUE,
                    batch INTEGER NOT NULL,
                    applied_at TEXT NOT NULL
                )"#
            }
        };
        exec(db, sql).await
    }

    async fn applied(&self, db: &Db) -> Result<Vec<(String, i32)>> {
        self.ensure_table(db).await?;
        let rows = db
            .conn
            .query_all(Statement::from_string(
                db.conn.get_database_backend(),
                "SELECT migration, batch FROM syathir_migrations ORDER BY id ASC".to_string(),
            ))
            .await
            .map_err(db_err)?;

        let mut out = Vec::new();
        for row in rows {
            let name: String = row.try_get("", "migration").map_err(db_err)?;
            let batch: i32 = row.try_get("", "batch").map_err(db_err)?;
            out.push((name, batch));
        }
        Ok(out)
    }

    async fn next_batch(&self, db: &Db) -> Result<i32> {
        let applied = self.applied(db).await?;
        Ok(applied.iter().map(|(_, b)| *b).max().unwrap_or(0) + 1)
    }

    pub async fn status(&self, db: &Db) -> Result<Vec<MigrationStatus>> {
        let files = self.discover()?;
        let applied = self.applied(db).await?;
        let map: std::collections::HashMap<_, _> = applied.into_iter().collect();
        Ok(files
            .into_iter()
            .map(|f| {
                let batch = map.get(&f.name).copied();
                MigrationStatus {
                    name: f.name,
                    applied: batch.is_some(),
                    batch,
                }
            })
            .collect())
    }

    /// Run all pending migrations. Returns names that ran.
    pub async fn up(&self, db: &Db) -> Result<Vec<String>> {
        let files = self.discover()?;
        let applied: std::collections::HashSet<_> = self
            .applied(db)
            .await?
            .into_iter()
            .map(|(n, _)| n)
            .collect();
        let batch = self.next_batch(db).await?;
        let mut ran = Vec::new();

        for file in files {
            if applied.contains(&file.name) {
                continue;
            }
            if file.up.trim().is_empty() {
                return Err(SyathirError::Config(format!(
                    "migration `{}` has empty -- migrate:up section",
                    file.name
                )));
            }
            tracing::info!("Migrating: {}", file.name);
            exec_migration_up(db, &file.name, &file.up, batch).await?;
            ran.push(file.name);
        }
        Ok(ran)
    }

    /// Roll back the last `steps` batches (default 1). Returns names rolled back.
    pub async fn down(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        let steps = steps.max(1);
        let applied = self.applied(db).await?;
        if applied.is_empty() {
            return Ok(Vec::new());
        }
        let files = self.discover()?;
        let by_name: std::collections::HashMap<_, _> =
            files.into_iter().map(|f| (f.name.clone(), f)).collect();

        let max_batch = applied.iter().map(|(_, b)| *b).max().unwrap_or(0);
        let min_batch = (max_batch - steps as i32 + 1).max(1);

        let mut to_rollback: Vec<(usize, (String, i32))> = applied
            .into_iter()
            .enumerate()
            .filter(|(_, (_, b))| *b >= min_batch)
            .collect();
        // Sort in reverse application order: batch DESC, then reverse position in `applied` (id DESC)
        to_rollback.sort_by(|(idx_a, (_, batch_a)), (idx_b, (_, batch_b))| {
            batch_b.cmp(batch_a).then_with(|| idx_b.cmp(idx_a))
        });

        let mut rolled = Vec::new();
        for (_, (name, _)) in to_rollback {
            let Some(file) = by_name.get(&name) else {
                return Err(SyathirError::Config(format!(
                    "applied migration `{name}` missing from {}",
                    self.dir().display()
                )));
            };
            if file.down.trim().is_empty() {
                return Err(SyathirError::Config(format!(
                    "migration `{name}` has empty -- migrate:down section"
                )));
            }
            tracing::info!("Rolling back: {name}");
            exec_migration_down(db, &name, &file.down).await?;
            rolled.push(name);
        }
        Ok(rolled)
    }
}

fn split_migration(body: &str) -> (String, String) {
    let body = body.trim_start_matches('\u{feff}');
    let mut up = String::new();
    let mut down = String::new();
    let mut section = Section::None;

    for line in body.lines() {
        let trimmed = line.trim().to_ascii_lowercase();
        if trimmed.starts_with("-- migrate:up") || trimmed == "-- +migrate up" {
            section = Section::Up;
            continue;
        }
        if trimmed.starts_with("-- migrate:down") || trimmed == "-- +migrate down" {
            section = Section::Down;
            continue;
        }
        match section {
            Section::Up => {
                up.push_str(line);
                up.push('\n');
            }
            Section::Down => {
                down.push_str(line);
                down.push('\n');
            }
            Section::None => {
                // Legacy: whole file is up if no markers
                up.push_str(line);
                up.push('\n');
            }
        }
    }

    // If markers were used, strip the legacy accumulation from before first marker
    if body.to_ascii_lowercase().contains("migrate:up")
        || body.to_ascii_lowercase().contains("+migrate up")
    {
        // re-parse more carefully — if we started in None, wipe that prefix
        let mut up2 = String::new();
        let mut down2 = String::new();
        let mut section = Section::None;
        for line in body.lines() {
            let trimmed = line.trim().to_ascii_lowercase();
            if trimmed.starts_with("-- migrate:up") || trimmed == "-- +migrate up" {
                section = Section::Up;
                continue;
            }
            if trimmed.starts_with("-- migrate:down") || trimmed == "-- +migrate down" {
                section = Section::Down;
                continue;
            }
            match section {
                Section::Up => {
                    up2.push_str(line);
                    up2.push('\n');
                }
                Section::Down => {
                    down2.push_str(line);
                    down2.push('\n');
                }
                Section::None => {}
            }
        }
        return (up2, down2);
    }

    (up, down)
}

#[derive(Clone, Copy)]
enum Section {
    None,
    Up,
    Down,
}

async fn exec(db: &Db, sql: &str) -> Result<()> {
    db.conn.execute_unprepared(sql).await.map_err(db_err)?;
    Ok(())
}

async fn exec_migration_up(db: &Db, name: &str, up_sql: &str, batch: i32) -> Result<()> {
    let txn = db.conn.begin().await.map_err(db_err)?;
    let script = up_sql.trim();
    if !script.is_empty() {
        txn.execute_unprepared(script).await.map_err(db_err)?;
    }

    let backend = txn.get_database_backend();
    let now = match backend {
        DatabaseBackend::MySql => Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
        _ => Utc::now().to_rfc3339(),
    };
    let stmt = match backend {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            backend,
            "INSERT INTO syathir_migrations (migration, batch, applied_at) VALUES ($1, $2, $3::timestamptz)",
            [name.into(), batch.into(), now.into()],
        ),
        _ => Statement::from_sql_and_values(
            backend,
            "INSERT INTO syathir_migrations (migration, batch, applied_at) VALUES (?, ?, ?)",
            [name.into(), batch.into(), now.into()],
        ),
    };
    txn.execute(stmt).await.map_err(db_err)?;
    txn.commit().await.map_err(db_err)?;
    Ok(())
}

async fn exec_migration_down(db: &Db, name: &str, down_sql: &str) -> Result<()> {
    let txn = db.conn.begin().await.map_err(db_err)?;
    let script = down_sql.trim();
    if !script.is_empty() {
        txn.execute_unprepared(script).await.map_err(db_err)?;
    }

    let backend = txn.get_database_backend();
    let stmt = match backend {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            backend,
            "DELETE FROM syathir_migrations WHERE migration = $1",
            [name.into()],
        ),
        _ => Statement::from_sql_and_values(
            backend,
            "DELETE FROM syathir_migrations WHERE migration = ?",
            [name.into()],
        ),
    };
    txn.execute(stmt).await.map_err(db_err)?;
    txn.commit().await.map_err(db_err)?;
    Ok(())
}

fn db_err(e: impl ToString) -> SyathirError {
    SyathirError::Database(e.to_string())
}

/// Connect SQLite (or `DATABASE_URL`) and run pending migrations — one-call boot.
pub async fn boot_sqlite(app_root: impl AsRef<Path>) -> Result<crate::Db> {
    let root = app_root.as_ref();
    if std::env::var("DATABASE_URL").is_err() {
        let db_file = root.join("database").join("app.sqlite");
        if let Some(parent) = db_file.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::env::set_var("DATABASE_URL", build_sqlite_url(&db_file));
    }

    let url = resolve_database_url(root)?;
    boot_database_url(root, &url).await
}

/// Build the standard Syathir [`Migrator`] for `app_root`.
///
/// Primary convention: `database/migrations/` (Laravel-style).
/// Backward-compatible fallbacks: legacy root `migrations/` and optional `src/modules/*/migrations/`.
pub fn default_migrator(app_root: impl AsRef<Path>) -> Migrator {
    let root = app_root.as_ref();
    let mut migrator = Migrator::new(root.join("database/migrations"));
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

/// Connect database using an explicit URL and run pending migrations — ideal for isolated test databases and explicit config.
pub async fn boot_database_url(app_root: impl AsRef<Path>, url: &str) -> Result<crate::Db> {
    let root = app_root.as_ref();
    let db = Db::connect(url).await?;
    let ran = default_migrator(root).up(&db).await?;
    if ran.is_empty() {
        tracing::info!("migrations: up to date");
    } else {
        tracing::info!(?ran, "migrations applied");
    }
    Ok(db)
}

/// Connect database (PostgreSQL, SQLite, etc. from `DATABASE_URL`) and run pending migrations.
pub async fn boot_database(app_root: impl AsRef<Path>) -> Result<crate::Db> {
    use crate::Db;

    let root = app_root.as_ref();
    let url = resolve_database_url(root)?;
    let db = Db::connect(&url).await?;
    tracing::info!(backend = ?db.backend(), "connected to database");
    let ran = default_migrator(root).up(&db).await?;
    if ran.is_empty() {
        tracing::info!("migrations: up to date");
    } else {
        tracing::info!(?ran, "migrations applied");
    }
    Ok(db)
}

/// Resolve DATABASE_URL from env / .env, defaulting to local sqlite file.
pub fn resolve_database_url(app_root: &Path) -> Result<String> {
    let _ = dotenvy::from_path(app_root.join(".env"));
    if let Ok(url) = std::env::var("DATABASE_URL") {
        if !url.is_empty() {
            return Ok(url);
        }
    }
    let db_path = app_root
        .join(syathir_core::DEFAULT_DATABASE_DIR)
        .join(syathir_core::DEFAULT_SQLITE_FILENAME);
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let flags = syathir_core::env_or("SQLITE_FLAGS", DEFAULT_SQLITE_MODE);
    Ok(build_sqlite_url_with_flags(&db_path, &flags))
}

/// Default SQLite mode and pragma flags for local SQLite connections.
pub const DEFAULT_SQLITE_MODE: &str = "mode=rwc";

/// Builds a normalized SQLite connection URL with custom query flags, handling Windows verbatim path prefixes.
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

/// Builds a normalized SQLite connection URL (`sqlite:<path>?mode=rwc`), handling Windows verbatim path prefixes.
pub fn build_sqlite_url(path: impl AsRef<Path>) -> String {
    let flags = syathir_core::env_or("SQLITE_FLAGS", DEFAULT_SQLITE_MODE);
    build_sqlite_url_with_flags(path, &flags)
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn migrate_up_and_down() {
        let dir = tempdir().unwrap();
        let mig_dir = dir.path().join("migrations");
        fs::create_dir_all(&mig_dir).unwrap();
        fs::write(
            mig_dir.join("20260101000000_create_users.sql"),
            r#"-- migrate:up
CREATE TABLE users (
  id INTEGER PRIMARY KEY,
  email TEXT NOT NULL
);

-- migrate:down
DROP TABLE users;
"#,
        )
        .unwrap();

        let db = Db::memory().await.unwrap();
        let migrator = Migrator::new(&mig_dir);

        let ran = migrator.up(&db).await.unwrap();
        assert_eq!(ran.len(), 1);

        let status = migrator.status(&db).await.unwrap();
        assert!(status[0].applied);

        // table exists
        exec(&db, "INSERT INTO users (id, email) VALUES (1, 'a@b.c')")
            .await
            .unwrap();

        let rolled = migrator.down(&db, 1).await.unwrap();
        assert_eq!(rolled.len(), 1);

        let status = migrator.status(&db).await.unwrap();
        assert!(!status[0].applied);
    }

    #[test]
    fn split_markers() {
        let (up, down) = split_migration(
            "-- migrate:up\nCREATE TABLE t (id INT);\n-- migrate:down\nDROP TABLE t;\n",
        );
        assert!(up.contains("CREATE TABLE"));
        assert!(down.contains("DROP TABLE"));
    }

    #[tokio::test]
    async fn multi_directory_migration_discovery() {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();

        fs::write(
            dir1.path().join("20260101_core.sql"),
            "-- migrate:up\nCREATE TABLE core (id INT);\n-- migrate:down\nDROP TABLE core;\n",
        )
        .unwrap();

        fs::write(
            dir2.path().join("20260102_billing.sql"),
            "-- migrate:up\nCREATE TABLE billing (id INT);\n-- migrate:down\nDROP TABLE billing;\n",
        )
        .unwrap();

        let mut migrator = Migrator::new(dir1.path());
        migrator.add_dir(dir2.path());

        let files = migrator.discover().unwrap();
        assert_eq!(files.len(), 2);
        assert_eq!(files[0].name, "20260101_core");
        assert_eq!(files[1].name, "20260102_billing");
    }

    #[tokio::test]
    async fn discover_deduplicates_duplicate_stems_and_down_orders_by_batch_desc() {
        let dir1 = tempfile::tempdir().unwrap();
        let dir2 = tempfile::tempdir().unwrap();

        fs::write(
            dir1.path().join("02_late_name_applied_first.sql"),
            "-- migrate:up\nCREATE TABLE first_tbl (id INT);\n-- migrate:down\nDROP TABLE first_tbl;\n",
        )
        .unwrap();
        // Duplicate stem in second dir should be deduplicated
        fs::write(
            dir2.path().join("02_late_name_applied_first.sql"),
            "-- migrate:up\nCREATE TABLE duplicate_tbl (id INT);\n-- migrate:down\nDROP TABLE duplicate_tbl;\n",
        )
        .unwrap();

        let mut migrator = Migrator::new(dir1.path());
        migrator.add_dir(dir2.path());

        let discovered = migrator.discover().unwrap();
        assert_eq!(discovered.len(), 1);

        let db = Db::memory().await.unwrap();
        // Batch 1 applies 02_late_name_applied_first
        let ran1 = migrator.up(&db).await.unwrap();
        assert_eq!(ran1, vec!["02_late_name_applied_first"]);

        // Now add an alphabetically earlier migration that gets applied in Batch 2
        fs::write(
            dir1.path().join("01_early_name_applied_second.sql"),
            "-- migrate:up\nCREATE TABLE second_tbl (id INT);\n-- migrate:down\nDROP TABLE second_tbl;\n",
        )
        .unwrap();
        let ran2 = migrator.up(&db).await.unwrap();
        assert_eq!(ran2, vec!["01_early_name_applied_second"]);

        // Rolling back 2 batches must roll back Batch 2 (`01_early_name_applied_second`) BEFORE Batch 1 (`02_late_name_applied_first`)
        let rolled = migrator.down(&db, 2).await.unwrap();
        assert_eq!(
            rolled,
            vec![
                "01_early_name_applied_second",
                "02_late_name_applied_first"
            ]
        );
    }
}
