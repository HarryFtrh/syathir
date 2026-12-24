use std::fs;
use std::path::{Path, PathBuf};

use crate::driver::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
use chrono::Utc;
use syathir_core::{Result, SyathirError};

use crate::db::{Backend, Db};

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

async fn migrator_lock_key_async(dirs: &[PathBuf]) -> i64 {
    let mut key = String::from("syathir_migrate:");
    if let Some(first) = dirs.first() {
        let canonical = tokio::fs::canonicalize(first)
            .await
            .unwrap_or_else(|_| first.clone());
        key.push_str(&canonical.to_string_lossy());
    }
    crate::fnv1a_i64(&key)
}

enum MigrationLockInner {
    #[cfg(feature = "postgres")]
    Postgres(sqlx::pool::PoolConnection<sqlx::Postgres>, i64),
    #[cfg(feature = "mysql")]
    MySql(sqlx::pool::PoolConnection<sqlx::MySql>, String),
    None,
}

/// Cancel-safe RAII guard for a database migration advisory lock.
///
/// On normal completion, call [`Self::release`] to unlock explicitly before
/// returning the connection to the pool. If dropped early (future cancellation
/// or panic), `Drop` spawns an async unlock task on the current Tokio runtime
/// (or detaches the connection if no runtime is active) so the session lock is
/// never leaked back into the connection pool.
pub(crate) struct MigrationLock {
    inner: Option<MigrationLockInner>,
}

impl MigrationLock {
    pub(crate) async fn release(mut self) {
        match self.inner.as_mut() {
            #[cfg(feature = "postgres")]
            Some(MigrationLockInner::Postgres(c, key)) => {
                let key = *key;
                let res = sqlx::query("SELECT pg_advisory_unlock($1)")
                    .bind(key)
                    .execute(&mut **c)
                    .await;
                if let Some(MigrationLockInner::Postgres(c, _)) = self.inner.take() {
                    if let Err(err) = res {
                        tracing::warn!(
                            key,
                            error = %err,
                            "Failed to release PostgreSQL migration advisory lock; detaching and closing connection"
                        );
                        let raw = c.detach();
                        let _ = sqlx::Connection::close(raw).await;
                    }
                }
            }
            #[cfg(feature = "mysql")]
            Some(MigrationLockInner::MySql(c, lock_name)) => {
                let lock_name = lock_name.clone();
                let res = sqlx::query("SELECT RELEASE_LOCK(?)")
                    .bind(&lock_name)
                    .execute(&mut **c)
                    .await;
                if let Some(MigrationLockInner::MySql(c, _)) = self.inner.take() {
                    if let Err(err) = res {
                        tracing::warn!(
                            error = %err,
                            lock_name = %lock_name,
                            "Failed to release MySQL migration advisory lock; detaching and closing connection"
                        );
                        let raw = c.detach();
                        let _ = sqlx::Connection::close(raw).await;
                    }
                }
            }
            Some(MigrationLockInner::None) | None => {
                let _ = self.inner.take();
            }
        }
    }
}

impl Drop for MigrationLock {
    fn drop(&mut self) {
        let Some(inner) = self.inner.take() else {
            return;
        };
        match inner {
            #[cfg(feature = "postgres")]
            MigrationLockInner::Postgres(mut c, key) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        if let Err(err) = sqlx::query("SELECT pg_advisory_unlock($1)")
                            .bind(key)
                            .execute(&mut *c)
                            .await
                        {
                            tracing::warn!(
                                key,
                                error = %err,
                                "Failed to release PostgreSQL migration advisory lock during drop cleanup; detaching and closing connection"
                            );
                            let raw = c.detach();
                            let _ = sqlx::Connection::close(raw).await;
                        }
                    });
                } else {
                    let _ = c.detach();
                }
            }
            #[cfg(feature = "mysql")]
            MigrationLockInner::MySql(mut c, lock_name) => {
                if let Ok(handle) = tokio::runtime::Handle::try_current() {
                    handle.spawn(async move {
                        if let Err(err) = sqlx::query("SELECT RELEASE_LOCK(?)")
                            .bind(&lock_name)
                            .execute(&mut *c)
                            .await
                        {
                            tracing::warn!(
                                error = %err,
                                lock_name = %lock_name,
                                "Failed to release MySQL migration advisory lock during drop cleanup; detaching and closing connection"
                            );
                            let raw = c.detach();
                            let _ = sqlx::Connection::close(raw).await;
                        }
                    });
                } else {
                    let _ = c.detach();
                }
            }
            MigrationLockInner::None => {}
        }
    }
}

pub(crate) async fn acquire_migration_lock(db: &Db, key: i64) -> Result<MigrationLock> {
    #[cfg(feature = "postgres")]
    if let Some(pool) = db.conn.as_pg_pool() {
        let conn = pool.acquire().await.map_err(db_err)?;
        let mut guard = MigrationLock {
            inner: Some(MigrationLockInner::Postgres(conn, key)),
        };
        if let Some(MigrationLockInner::Postgres(ref mut conn, key)) = guard.inner {
            sqlx::query("SELECT pg_advisory_lock($1)")
                .bind(key)
                .execute(&mut **conn)
                .await
                .map_err(db_err)?;
        }
        return Ok(guard);
    }

    #[cfg(feature = "mysql")]
    if let Some(pool) = db.conn.as_mysql_pool() {
        let conn = pool.acquire().await.map_err(db_err)?;
        let lock_name = format!("syathir_migrate_{:016x}", key as u64);
        let mut guard = MigrationLock {
            inner: Some(MigrationLockInner::MySql(conn, lock_name.clone())),
        };
        let acquired: Option<i32> =
            if let Some(MigrationLockInner::MySql(ref mut conn, ref name)) = guard.inner {
                sqlx::query_scalar("SELECT GET_LOCK(?, 30)")
                    .bind(name)
                    .fetch_one(&mut **conn)
                    .await
                    .map_err(db_err)?
            } else {
                None
            };
        if acquired != Some(1) {
            let _ = guard.inner.take();
            return Err(SyathirError::Database(format!(
                "Failed to acquire MySQL migration advisory lock `{lock_name}` within timeout"
            )));
        }
        return Ok(guard);
    }

    let _ = (db, key);
    Ok(MigrationLock {
        inner: Some(MigrationLockInner::None),
    })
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

async fn exec(db: &Db, sql: &str) -> Result<()> {
    db.conn.execute_unprepared(sql).await.map_err(db_err)?;
    Ok(())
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

fn db_err(e: impl ToString) -> SyathirError {
    SyathirError::Database(e.to_string())
}

#[derive(Debug, Clone)]
pub struct SqlSeeder {
    dir: PathBuf,
    embedded: Vec<(String, String)>,
    table_name: String,
}

impl SqlSeeder {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self {
            dir: dir.into(),
            embedded: Vec::new(),
            table_name: syathir_core::env_or("SEEDERS_TABLE", "syathir_seeders"),
        }
    }

    /// Create a single-binary SQL seeder backed by compile-time embedded `(name, sql)` pairs.
    pub fn from_embedded(entries: &[(&str, &str)]) -> Self {
        Self {
            dir: PathBuf::new(),
            embedded: entries
                .iter()
                .map(|(n, sql)| (n.trim_end_matches(".sql").to_string(), (*sql).to_string()))
                .collect(),
            table_name: syathir_core::env_or("SEEDERS_TABLE", "syathir_seeders"),
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    fn validated_table(&self) -> Result<String> {
        Ok(crate::validate_sql_ident(&self.table_name)?.to_string())
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn discover(&self) -> Result<Vec<(String, PathBuf)>> {
        if !self.dir.is_dir() {
            return Ok(Vec::new());
        }
        let mut files: Vec<(String, PathBuf)> = fs::read_dir(&self.dir)?
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("sql"))
            .filter_map(|p| {
                let name = p.file_stem()?.to_string_lossy().to_string();
                Some((name, p))
            })
            .collect();
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }

    async fn ensure_table(&self, db: &Db) -> Result<()> {
        let table = self.validated_table()?;
        let sql = match db.backend() {
            Backend::Postgres => format!(
                "CREATE TABLE IF NOT EXISTS {table} (seeder VARCHAR(255) PRIMARY KEY, applied_at TIMESTAMPTZ NOT NULL DEFAULT NOW())"
            ),
            Backend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {table} (seeder VARCHAR(255) PRIMARY KEY, applied_at DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP)"
            ),
            Backend::Sqlite => format!(
                "CREATE TABLE IF NOT EXISTS {table} (seeder TEXT PRIMARY KEY, applied_at TEXT NOT NULL DEFAULT CURRENT_TIMESTAMP)"
            ),
        };
        exec(db, &sql).await
    }

    pub async fn applied(&self, db: &Db) -> Result<std::collections::HashSet<String>> {
        self.ensure_table(db).await?;
        let table = self.validated_table()?;
        let rows = db
            .conn
            .query_all(Statement::from_string(
                db.conn.get_database_backend(),
                format!("SELECT seeder FROM {table}"),
            ))
            .await
            .map_err(db_err)?;
        let mut out = std::collections::HashSet::new();
        for row in rows {
            out.insert(row.try_get::<String>("", "seeder").map_err(db_err)?);
        }
        Ok(out)
    }

    async fn discover_async(&self) -> Result<Vec<(String, PathBuf)>> {
        let is_dir = tokio::fs::metadata(&self.dir)
            .await
            .map(|m| m.is_dir())
            .unwrap_or(false);
        if !is_dir {
            return Ok(Vec::new());
        }
        let mut entries = tokio::fs::read_dir(&self.dir).await?;
        let mut files: Vec<(String, PathBuf)> = Vec::new();
        while let Some(entry) = entries.next_entry().await? {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("sql") {
                continue;
            }
            if let Some(stem) = path.file_stem() {
                files.push((stem.to_string_lossy().to_string(), path));
            }
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }

    pub async fn run(&self, db: &Db, force: bool) -> Result<Vec<String>> {
        let lock_key = migrator_lock_key_async(&[self.dir.join("__syathir_seed__")]).await;
        let lock = acquire_migration_lock(db, lock_key).await?;
        let res = self.run_unlocked(db, force).await;
        lock.release().await;
        res
    }

    async fn run_unlocked(&self, db: &Db, force: bool) -> Result<Vec<String>> {
        let applied = self.applied(db).await?;
        let mut items: Vec<(String, String)> = Vec::new();
        for (name, path) in self.discover_async().await? {
            let body = tokio::fs::read_to_string(&path).await?;
            items.push((name, body));
        }
        for (name, body) in &self.embedded {
            items.push((name.clone(), body.clone()));
        }
        items.sort_by(|a, b| a.0.cmp(&b.0));

        let mut ran = Vec::new();
        for (name, body) in items {
            if !force && applied.contains(&name) {
                continue;
            }
            let script = body.trim_start_matches('\u{feff}').trim();
            tracing::info!("Seeding: {name}");
            let txn = db.conn.begin().await.map_err(db_err)?;
            if !script.is_empty() {
                txn.execute_unprepared(script).await.map_err(db_err)?;
            }
            let table = self.validated_table()?;
            let backend = txn.get_database_backend();
            let (del, ins) = match backend {
                DatabaseBackend::Postgres => (
                    format!("DELETE FROM {table} WHERE seeder = $1"),
                    format!("INSERT INTO {table} (seeder) VALUES ($1)"),
                ),
                _ => (
                    format!("DELETE FROM {table} WHERE seeder = ?"),
                    format!("INSERT INTO {table} (seeder) VALUES (?)"),
                ),
            };
            txn.execute(Statement::from_sql_and_values(
                backend,
                &del,
                [name.clone().into()],
            ))
            .await
            .map_err(db_err)?;
            txn.execute(Statement::from_sql_and_values(
                backend,
                &ins,
                [name.clone().into()],
            ))
            .await
            .map_err(db_err)?;
            txn.commit().await.map_err(db_err)?;
            ran.push(name);
        }
        Ok(ran)
    }
}

pub fn default_seeder(app_root: impl AsRef<Path>) -> SqlSeeder {
    let db_seeders = app_root.as_ref().join("db/seeders");
    if db_seeders.exists() || !app_root.as_ref().join("database/seeders").exists() {
        SqlSeeder::new(db_seeders)
    } else {
        SqlSeeder::new(app_root.as_ref().join("database/seeders"))
    }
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
    let _ = dotenvy::from_path(app_root.join(".env"));
    if let Ok(url) = std::env::var("DATABASE_URL") {
        if !url.is_empty() {
            return Ok(url);
        }
    }
    let filename = syathir_core::env_or("SQLITE_FILENAME", syathir_core::DEFAULT_SQLITE_FILENAME);
    let db_path = app_root
        .join(syathir_core::DEFAULT_DATABASE_DIR)
        .join(filename);
    if let Some(parent) = db_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let flags = syathir_core::env_or("SQLITE_FLAGS", DEFAULT_SQLITE_MODE);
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

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::tempdir;

    #[tokio::test]
    async fn sql_seeder_runs_once_and_force_reruns() {
        let dir = tempdir().unwrap();
        let seed_dir = dir.path().join("seeders");
        fs::create_dir_all(&seed_dir).unwrap();
        fs::write(
            seed_dir.join("002_more.sql"),
            "INSERT INTO tags (label) VALUES ('b');",
        )
        .unwrap();
        fs::write(
            seed_dir.join("001_base.sql"),
            "CREATE TABLE IF NOT EXISTS tags (label TEXT NOT NULL);\nINSERT INTO tags (label) VALUES ('a');",
        )
        .unwrap();
        fs::write(seed_dir.join("notes.txt"), "ignored").unwrap();

        let db = Db::memory().await.unwrap();
        let seeder = SqlSeeder::new(&seed_dir);
        assert_eq!(
            seeder.run(&db, false).await.unwrap(),
            vec!["001_base", "002_more"]
        );
        assert!(seeder.run(&db, false).await.unwrap().is_empty());
        assert_eq!(seeder.run(&db, true).await.unwrap().len(), 2);
        let rows = db
            .conn
            .query_all(Statement::from_string(
                db.conn.get_database_backend(),
                "SELECT label FROM tags".to_string(),
            ))
            .await
            .unwrap();
        assert_eq!(rows.len(), 4);
        assert!(SqlSeeder::new(dir.path().join("missing"))
            .run(&db, false)
            .await
            .unwrap()
            .is_empty());
    }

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

        let ran1 = migrator.up(&db).await.unwrap();
        assert_eq!(ran1, vec!["02_late_name_applied_first"]);

        fs::write(
            dir1.path().join("01_early_name_applied_second.sql"),
            "-- migrate:up\nCREATE TABLE second_tbl (id INT);\n-- migrate:down\nDROP TABLE second_tbl;\n",
        )
        .unwrap();
        let ran2 = migrator.up(&db).await.unwrap();
        assert_eq!(ran2, vec!["01_early_name_applied_second"]);

        let rolled = migrator.down(&db, 2).await.unwrap();
        assert_eq!(
            rolled,
            vec!["01_early_name_applied_second", "02_late_name_applied_first"]
        );
    }
}
