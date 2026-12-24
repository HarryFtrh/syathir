use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use syathir_core::{Result, SyathirError};

use super::lock::{acquire_migration_lock, migrator_lock_key_async};
use super::{db_err, exec};
use crate::db::{Backend, Db};
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

pub struct Migrator {
    dirs: Vec<PathBuf>,
    embedded: Vec<(String, String)>,
    table_name: String,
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
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dirs: vec![dir.into()],
            embedded: Vec::new(),
            table_name: syathir_core::env_or("MIGRATIONS_TABLE", "syathir_migrations"),
        }
    }

    /// Create a single-binary migrator backed by compile-time embedded `(name, sql)` pairs.
    pub fn from_embedded(entries: &[(&str, &str)]) -> Self {
        Self {
            dirs: Vec::new(),
            embedded: entries
                .iter()
                .map(|(n, sql)| (n.trim_end_matches(".sql").to_string(), (*sql).to_string()))
                .collect(),
            table_name: syathir_core::env_or("MIGRATIONS_TABLE", "syathir_migrations"),
        }
    }

    pub fn with_dirs(dirs: impl IntoIterator<Item = PathBuf>) -> Self {
        Self {
            dirs: dirs.into_iter().collect(),
            embedded: Vec::new(),
            table_name: syathir_core::env_or("MIGRATIONS_TABLE", "syathir_migrations"),
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    fn validated_table(&self) -> Result<String> {
        Ok(crate::validate_sql_ident(&self.table_name)?.to_string())
    }

    pub fn add_dir(&mut self, dir: impl Into<PathBuf>) -> &mut Self {
        self.dirs.push(dir.into());
        self
    }

    pub fn dir(&self) -> &Path {
        self.dirs
            .first()
            .map(|p| p.as_path())
            .unwrap_or_else(|| Path::new("."))
    }

    pub fn dirs(&self) -> &[PathBuf] {
        &self.dirs
    }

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
        for (name, body) in &self.embedded {
            if !seen.insert(name.clone()) {
                continue;
            }
            let clean = body.trim_start_matches('\u{feff}');
            let (up, down) = split_migration(clean);
            files.push(MigrationFile {
                name: name.clone(),
                path: PathBuf::from(format!("<embedded>/{name}.sql")),
                up,
                down,
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        files.dedup_by(|a, b| a.name == b.name);
        Ok(files)
    }

    async fn discover_async(&self) -> Result<Vec<MigrationFile>> {
        let mut files = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for dir in &self.dirs {
            if !tokio::fs::try_exists(dir).await.unwrap_or(false) {
                continue;
            }
            let mut entries = tokio::fs::read_dir(dir).await?;
            while let Some(entry) = entries.next_entry().await? {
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
                let body = tokio::fs::read_to_string(&path)
                    .await?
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
        for (name, body) in &self.embedded {
            if !seen.insert(name.clone()) {
                continue;
            }
            let clean = body.trim_start_matches('\u{feff}');
            let (up, down) = split_migration(clean);
            files.push(MigrationFile {
                name: name.clone(),
                path: PathBuf::from(format!("<embedded>/{name}.sql")),
                up,
                down,
            });
        }
        files.sort_by(|a, b| a.name.cmp(&b.name));
        files.dedup_by(|a, b| a.name == b.name);
        Ok(files)
    }

    async fn ensure_table(&self, db: &Db) -> Result<()> {
        let table = self.validated_table()?;
        let sql = match db.backend() {
            Backend::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    id SERIAL PRIMARY KEY,
                    migration VARCHAR(255) NOT NULL UNIQUE,
                    batch INTEGER NOT NULL,
                    applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW()
                )"
            ),
            Backend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    id INT AUTO_INCREMENT PRIMARY KEY,
                    migration VARCHAR(255) NOT NULL UNIQUE,
                    batch INT NOT NULL,
                    applied_at DATETIME NOT NULL
                )"
            ),
            Backend::Sqlite => format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    migration TEXT NOT NULL UNIQUE,
                    batch INTEGER NOT NULL,
                    applied_at TEXT NOT NULL
                )"
            ),
        };
        exec(db, &sql).await
    }

    async fn applied(&self, db: &Db) -> Result<Vec<(String, i32)>> {
        self.ensure_table(db).await?;
        let table = self.validated_table()?;
        let rows = db
            .conn
            .query_all(Statement::from_string(
                db.conn.get_database_backend(),
                format!("SELECT migration, batch FROM {table} ORDER BY id ASC"),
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
        let files = self.discover_async().await?;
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

    pub async fn up(&self, db: &Db) -> Result<Vec<String>> {
        let lock_key = migrator_lock_key_async(&self.dirs).await;
        let lock = acquire_migration_lock(db, lock_key).await?;
        let res = self.up_unlocked(db).await;
        lock.release().await;
        res
    }

    async fn up_unlocked(&self, db: &Db) -> Result<Vec<String>> {
        let files = self.discover_async().await?;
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
            let table = self.validated_table()?;
            exec_migration_up(db, &table, &file.name, &file.up, batch).await?;
            ran.push(file.name);
        }
        Ok(ran)
    }

    pub async fn down(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        let lock_key = migrator_lock_key_async(&self.dirs).await;
        let lock = acquire_migration_lock(db, lock_key).await?;
        let res = self.down_unlocked(db, steps).await;
        lock.release().await;
        res
    }

    async fn down_unlocked(&self, db: &Db, steps: u32) -> Result<Vec<String>> {
        let steps = steps.max(1);
        let applied = self.applied(db).await?;
        if applied.is_empty() {
            return Ok(Vec::new());
        }
        let files = self.discover_async().await?;
        let by_name: std::collections::HashMap<_, _> =
            files.into_iter().map(|f| (f.name.clone(), f)).collect();

        let max_batch = applied.iter().map(|(_, b)| *b).max().unwrap_or(0);
        let steps_i64 = i64::from(steps);
        let min_batch_i64 = (i64::from(max_batch) - steps_i64 + 1).max(1);
        let min_batch = i32::try_from(min_batch_i64).unwrap_or(i32::MAX);

        let mut to_rollback: Vec<(usize, (String, i32))> = applied
            .into_iter()
            .enumerate()
            .filter(|(_, (_, b))| *b >= min_batch)
            .collect();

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
            let table = self.validated_table()?;
            exec_migration_down(db, &table, &name, &file.down).await?;
            rolled.push(name);
        }
        Ok(rolled)
    }
}

pub(super) fn split_migration(body: &str) -> (String, String) {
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
                up.push_str(line);
                up.push('\n');
            }
        }
    }

    if body.to_ascii_lowercase().contains("migrate:up")
        || body.to_ascii_lowercase().contains("+migrate up")
    {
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

fn has_no_transaction_directive(sql: &str) -> bool {
    sql.lines().any(|line| {
        let lower = line.trim().to_ascii_lowercase();
        lower == "-- migrate:no-transaction" || lower == "-- +migrate no-transaction"
    })
}

async fn exec_migration_up(
    db: &Db,
    table: &str,
    name: &str,
    up_sql: &str,
    batch: i32,
) -> Result<()> {
    let script = up_sql.trim();
    if has_no_transaction_directive(script) {
        if !script.is_empty() {
            db.conn.execute_unprepared(script).await.map_err(db_err)?;
        }
        let backend = db.conn.get_database_backend();
        let now = match backend {
            DatabaseBackend::MySql => Utc::now().format("%Y-%m-%d %H:%M:%S").to_string(),
            _ => Utc::now().to_rfc3339(),
        };
        let stmt = match backend {
            DatabaseBackend::Postgres => Statement::from_sql_and_values(
                backend,
                format!("INSERT INTO {table} (migration, batch, applied_at) VALUES ($1, $2, $3::timestamptz)"),
                [name.into(), batch.into(), now.into()],
            ),
            _ => Statement::from_sql_and_values(
                backend,
                format!("INSERT INTO {table} (migration, batch, applied_at) VALUES (?, ?, ?)"),
                [name.into(), batch.into(), now.into()],
            ),
        };
        db.conn.execute(stmt).await.map_err(db_err)?;
        return Ok(());
    }
    let txn = db.conn.begin().await.map_err(db_err)?;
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
            format!("INSERT INTO {table} (migration, batch, applied_at) VALUES ($1, $2, $3::timestamptz)"),
            [name.into(), batch.into(), now.into()],
        ),
        _ => Statement::from_sql_and_values(
            backend,
            format!("INSERT INTO {table} (migration, batch, applied_at) VALUES (?, ?, ?)"),
            [name.into(), batch.into(), now.into()],
        ),
    };
    txn.execute(stmt).await.map_err(db_err)?;
    txn.commit().await.map_err(db_err)?;
    Ok(())
}

async fn exec_migration_down(db: &Db, table: &str, name: &str, down_sql: &str) -> Result<()> {
    let script = down_sql.trim();
    let backend = db.conn.get_database_backend();
    let delete_stmt = match backend {
        DatabaseBackend::Postgres => Statement::from_sql_and_values(
            backend,
            format!("DELETE FROM {table} WHERE migration = $1"),
            [name.into()],
        ),
        _ => Statement::from_sql_and_values(
            backend,
            format!("DELETE FROM {table} WHERE migration = ?"),
            [name.into()],
        ),
    };

    if has_no_transaction_directive(script) {
        if !script.is_empty() {
            db.conn.execute_unprepared(script).await.map_err(db_err)?;
        }
        db.conn.execute(delete_stmt).await.map_err(db_err)?;
        return Ok(());
    }

    let txn = db.conn.begin().await.map_err(db_err)?;
    if !script.is_empty() {
        txn.execute_unprepared(script).await.map_err(db_err)?;
    }
    txn.execute(delete_stmt).await.map_err(db_err)?;
    txn.commit().await.map_err(db_err)?;
    Ok(())
}
