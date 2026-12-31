use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use syathir_core::{Result, SyathirError};

use super::lock::{acquire_migration_lock, migrator_lock_key_async};
use super::{db_err, exec};
use crate::db::{Backend, Db};
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

/// `Migrator` type for runner.
pub struct Migrator {
    dirs: Vec<PathBuf>,
    embedded: Vec<(String, String)>,
    table_name: String,
}

/// `MigrationFile` type for runner.
#[derive(Debug, Clone)]
pub struct MigrationFile {
    pub name: String,
    pub path: PathBuf,
    pub up: String,
    pub down: String,
}

/// `MigrationStatus` type for runner.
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
            .map_or_else(|| Path::new("."), std::path::PathBuf::as_path)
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
        let table = self.validated_table()?;
        let lock_key = migrator_lock_key_async(&table).await;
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
        let table = self.validated_table()?;
        let lock_key = migrator_lock_key_async(&table).await;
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

        let distinct_batches: std::collections::BTreeSet<i32> =
            applied.iter().map(|(_, b)| *b).collect();
        let target_batches: std::collections::HashSet<i32> = distinct_batches
            .into_iter()
            .rev()
            .take(steps as usize)
            .collect();

        let mut to_rollback: Vec<(usize, (String, i32))> = applied
            .into_iter()
            .enumerate()
            .filter(|(_, (_, b))| target_batches.contains(b))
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

fn is_up_marker(line: &str) -> bool {
    let trimmed = line.trim().to_ascii_lowercase();
    let Some(rest) = trimmed.strip_prefix("--") else {
        return false;
    };
    let comment = rest.trim();
    comment == "migrate:up" || comment.starts_with("migrate:up ") || comment == "+migrate up"
}

fn is_down_marker(line: &str) -> bool {
    let trimmed = line.trim().to_ascii_lowercase();
    let Some(rest) = trimmed.strip_prefix("--") else {
        return false;
    };
    let comment = rest.trim();
    comment == "migrate:down" || comment.starts_with("migrate:down ") || comment == "+migrate down"
}

pub(super) fn split_migration(body: &str) -> (String, String) {
    let body = body.trim_start_matches('\u{feff}');
    let has_up_marker = body.lines().any(is_up_marker);

    let mut up = String::new();
    let mut down = String::new();
    let mut header_no_tx = false;
    let mut section = if has_up_marker {
        Section::None
    } else {
        Section::Up
    };

    for line in body.lines() {
        if is_up_marker(line) {
            section = Section::Up;
            continue;
        }
        if is_down_marker(line) {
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
                if is_no_transaction_line(line) {
                    header_no_tx = true;
                }
            }
        }
    }

    if header_no_tx {
        if !up.trim().is_empty() && !has_no_transaction_directive(&up) {
            up = format!("-- migrate:no-transaction\n{up}");
        }
        if !down.trim().is_empty() && !has_no_transaction_directive(&down) {
            down = format!("-- migrate:no-transaction\n{down}");
        }
    }

    (up, down)
}

#[derive(Clone, Copy)]
enum Section {
    None,
    Up,
    Down,
}

fn is_no_transaction_line(line: &str) -> bool {
    let lower = line.trim().to_ascii_lowercase();
    let Some(rest) = lower.strip_prefix("--") else {
        return false;
    };
    let comment = rest.trim();
    comment == "migrate:no-transaction" || comment == "+migrate no-transaction"
}

fn has_no_transaction_directive(sql: &str) -> bool {
    sql.lines().any(is_no_transaction_line)
}

/// Split a SQL script into individual non-empty executable statements, respecting
/// single/double-quoted literals, `--` line comments, nested `/* */` block comments,
/// and PostgreSQL `$tag$...$tag$` dollar-quoted blocks.
pub(super) fn split_sql_statements(sql: &str) -> Vec<String> {
    let bytes = sql.as_bytes();
    let len = bytes.len();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    let mut has_code = false;

    while i < len {
        let b = bytes[i];
        // Line comment: -- ... \n
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            i += 2;
            while i < len && bytes[i] != b'\n' {
                i += 1;
            }
            continue;
        }
        // Block comment: /* ... */ (supports nesting)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            i += 2;
            let mut depth = 1usize;
            while i < len && depth > 0 {
                if bytes[i] == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                    depth += 1;
                    i += 2;
                } else if bytes[i] == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                    depth -= 1;
                    i += 2;
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Single-quoted string literal ('...')
        if b == b'\'' {
            has_code = true;
            i += 1;
            while i < len {
                if bytes[i] == b'\'' {
                    if i + 1 < len && bytes[i + 1] == b'\'' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Double-quoted identifier ("...")
        if b == b'"' {
            has_code = true;
            i += 1;
            while i < len {
                if bytes[i] == b'"' {
                    if i + 1 < len && bytes[i + 1] == b'"' {
                        i += 2;
                    } else {
                        i += 1;
                        break;
                    }
                } else {
                    i += 1;
                }
            }
            continue;
        }
        // Dollar-quoted string ($tag$...$tag$ or $$...$$)
        if b == b'$' {
            if let Some(tag_end) = find_dollar_quote_tag_end(bytes, i) {
                has_code = true;
                let tag = &bytes[i..=tag_end];
                i = tag_end + 1;
                while i + tag.len() <= len {
                    if &bytes[i..i + tag.len()] == tag {
                        i += tag.len();
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        }
        if b == b';' {
            if has_code {
                let stmt = sql[start..i].trim();
                if !stmt.is_empty() {
                    out.push(stmt.to_string());
                }
            }
            i += 1;
            start = i;
            has_code = false;
            continue;
        }
        if !b.is_ascii_whitespace() {
            has_code = true;
        }
        i += 1;
    }

    if has_code {
        let tail = sql[start..].trim();
        if !tail.is_empty() {
            out.push(tail.to_string());
        }
    }
    out
}

fn find_dollar_quote_tag_end(bytes: &[u8], start: usize) -> Option<usize> {
    let mut j = start + 1;
    if j >= bytes.len() {
        return None;
    }
    if bytes[j] == b'$' {
        return Some(j);
    }
    if !(bytes[j].is_ascii_alphabetic() || bytes[j] == b'_') {
        return None;
    }
    j += 1;
    while j < bytes.len() {
        let c = bytes[j];
        if c == b'$' {
            return Some(j);
        }
        if !(c.is_ascii_alphanumeric() || c == b'_') {
            return None;
        }
        j += 1;
    }
    None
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
        for stmt_sql in split_sql_statements(script) {
            db.conn
                .execute_unprepared(&stmt_sql)
                .await
                .map_err(db_err)?;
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
        for stmt_sql in split_sql_statements(script) {
            db.conn
                .execute_unprepared(&stmt_sql)
                .await
                .map_err(db_err)?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn embedded_migrator_runs_tracks_status_and_rolls_back() {
        let db = Db::memory().await.unwrap();
        let migrator = Migrator::from_embedded(&[
            (
                "0001_create_items.sql",
                "-- migrate:up\nCREATE TABLE mig_items (id INTEGER PRIMARY KEY, name TEXT NOT NULL);\n-- migrate:down\nDROP TABLE mig_items;",
            ),
            (
                "0002_no_tx_index.sql",
                "-- migrate:up\n-- migrate:no-transaction\nCREATE INDEX idx_mig_items_name ON mig_items(name);\n-- migrate:down\n-- migrate:no-transaction\nDROP INDEX idx_mig_items_name;",
            ),
        ]);

        let applied = migrator.up(&db).await.unwrap();
        assert_eq!(applied, vec!["0001_create_items", "0002_no_tx_index"]);

        // Second run must be idempotent.
        let again = migrator.up(&db).await.unwrap();
        assert!(again.is_empty());

        let statuses = migrator.status(&db).await.unwrap();
        assert_eq!(statuses.len(), 2);
        assert!(statuses.iter().all(|s| s.applied && s.batch == Some(1)));

        let rolled = migrator.down(&db, 1).await.unwrap();
        assert_eq!(rolled, vec!["0002_no_tx_index", "0001_create_items"]);

        let statuses_after = migrator.status(&db).await.unwrap();
        assert!(statuses_after.iter().all(|s| !s.applied));
    }

    #[tokio::test]
    async fn migrator_rejects_invalid_table_identifier() {
        let db = Db::memory().await.unwrap();
        let migrator = Migrator::from_embedded(&[]).with_table("bad; DROP TABLE users");
        assert!(migrator.up(&db).await.is_err());
    }
}
