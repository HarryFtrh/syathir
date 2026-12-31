use std::fs;
use std::path::{Path, PathBuf};

use syathir_core::Result;

use super::lock::{acquire_migration_lock, migrator_lock_key_async};
use super::{db_err, exec};
use crate::db::{Backend, Db};
use crate::driver::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};

/// `SqlSeeder` type for seeder.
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
            .is_ok_and(|m| m.is_dir());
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
        let table = self.validated_table()?;
        let lock_key = migrator_lock_key_async(&format!("{table}:__syathir_seed__")).await;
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
