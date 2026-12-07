//! Database cache driver backed by Syathir ORM.

use std::time::Duration;
use async_trait::async_trait;
use syathir_orm::{ConnectionTrait, Statement};
use syathir_core::{current_timestamp_ms, Result, SyathirError};
use crate::cache::driver::CacheDriver;

pub const DEFAULT_CACHE_TABLE: &str = "cache";

/// Persistent SQL database cache driver via Syathir ORM.
#[derive(Clone)]
pub struct DatabaseDriver {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
}

impl DatabaseDriver {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_CACHE_TABLE.to_string(),
        }
    }

    /// Construct directly from a [`syathir_orm::Db`] handle.
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    /// Ensure the cache table and expiration index exist in the database.
    pub async fn ensure_table(&self) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                key VARCHAR(255) PRIMARY KEY,
                value TEXT NOT NULL,
                expiration_ms BIGINT NOT NULL
            )"
        );

        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;

        let idx_sql = format!(
            "CREATE INDEX IF NOT EXISTS idx_{table}_exp ON {table} (expiration_ms)"
        );
        let _ = self
            .db
            .execute(Statement::from_string(backend, idx_sql))
            .await;

        Ok(())
    }
}

#[async_trait]
impl CacheDriver for DatabaseDriver {
    fn name(&self) -> &'static str {
        "database"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!("SELECT value, expiration_ms FROM {table} WHERE key = $1 LIMIT 1")
        } else {
            format!("SELECT value, expiration_ms FROM {table} WHERE key = ? LIMIT 1")
        };

        let opt_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &sql,
                [key.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache get error: {e}")))?;

        let Some(row) = opt_row else {
            return Ok(None);
        };

        let exp: i64 = row
            .try_get("", "expiration_ms")
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        if exp <= now {
            // Expired -> clean up asynchronously
            let _ = self.delete(key).await;
            return Ok(None);
        }

        let val: String = row
            .try_get("", "value")
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        Ok(Some(val))
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let exp = now.saturating_add(ttl.as_millis() as i64);

        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (key, value, expiration_ms) VALUES ($1, $2, $3) \
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, expiration_ms = EXCLUDED.expiration_ms"
            ),
            syathir_orm::DatabaseBackend::Sqlite => format!(
                "INSERT INTO {table} (key, value, expiration_ms) VALUES (?, ?, ?) \
                 ON CONFLICT (key) DO UPDATE SET value = EXCLUDED.value, expiration_ms = EXCLUDED.expiration_ms"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT INTO {table} (key, value, expiration_ms) VALUES (?, ?, ?) \
                 ON DUPLICATE KEY UPDATE value = VALUES(value), expiration_ms = VALUES(expiration_ms)"
            ),
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [key.to_string().into(), value.to_string().into(), exp.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache set error: {e}")))?;

        Ok(())
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let exp = now.saturating_add(ttl.as_millis() as i64);
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        // Clean expired entry for this key before attempting atomic insert
        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE key = $1 AND expiration_ms <= $2")
        } else {
            format!("DELETE FROM {table} WHERE key = ? AND expiration_ms <= ?")
        };
        let _ = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), now.into()],
            ))
            .await;

        let ins_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (key, value, expiration_ms) VALUES ($1, $2, $3) ON CONFLICT (key) DO NOTHING"
            ),
            syathir_orm::DatabaseBackend::Sqlite => format!(
                "INSERT INTO {table} (key, value, expiration_ms) VALUES (?, ?, ?) ON CONFLICT (key) DO NOTHING"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT IGNORE INTO {table} (key, value, expiration_ms) VALUES (?, ?, ?)"
            ),
        };

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &ins_sql,
                [key.to_string().into(), value.to_string().into(), exp.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache add error: {e}")))?;

        Ok(res.rows_affected() > 0)
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!("DELETE FROM {table} WHERE key = $1")
        } else {
            format!("DELETE FROM {table} WHERE key = ?")
        };

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [key.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache delete error: {e}")))?;

        Ok(res.rows_affected() > 0)
    }

    async fn release_lock(&self, key: &str, token: &str) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let sql = if pg {
            format!("DELETE FROM {table} WHERE key = $1 AND value = $2")
        } else {
            format!("DELETE FROM {table} WHERE key = ? AND value = ?")
        };

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [key.to_string().into(), token.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache release_lock error: {e}")))?;

        Ok(res.rows_affected() > 0)
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        use syathir_orm::TransactionTrait;
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();

        // Postgres & SQLite support atomic single-statement `DELETE ... RETURNING` (zero race window).
        if matches!(
            backend,
            syathir_orm::DatabaseBackend::Postgres | syathir_orm::DatabaseBackend::Sqlite
        ) {
            let sql = if backend == syathir_orm::DatabaseBackend::Postgres {
                format!("DELETE FROM {table} WHERE key = $1 RETURNING value, expiration_ms")
            } else {
                format!("DELETE FROM {table} WHERE key = ? RETURNING value, expiration_ms")
            };
            let row = self
                .db
                .query_one(Statement::from_sql_and_values(
                    backend,
                    &sql,
                    [key.to_string().into()],
                ))
                .await
                .map_err(|e| SyathirError::Database(format!("Database cache pull error: {e}")))?;

            if let Some(r) = row {
                let exp: i64 = r.try_get("", "expiration_ms").unwrap_or(0);
                if exp > now {
                    return Ok(r.try_get::<String>("", "value").ok());
                }
            }
            return Ok(None);
        }

        // MySQL: lock row with `SELECT ... FOR UPDATE` inside a transaction and verify `rows_affected() > 0`.
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache pull tx begin error: {e}")))?;

        let select_sql = format!(
            "SELECT value, expiration_ms FROM {table} WHERE key = ? LIMIT 1 FOR UPDATE"
        );
        let row = tx
            .query_one(Statement::from_sql_and_values(
                backend,
                &select_sql,
                [key.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache pull select error: {e}")))?;

        let del_sql = format!("DELETE FROM {table} WHERE key = ?");
        let result = if let Some(r) = row {
            let del_res = tx
                .execute(Statement::from_sql_and_values(
                    backend,
                    &del_sql,
                    [key.to_string().into()],
                ))
                .await
                .map_err(|e| SyathirError::Database(format!("Database cache pull delete error: {e}")))?;
            let exp: i64 = r.try_get("", "expiration_ms").unwrap_or(0);
            if del_res.rows_affected() > 0 && exp > now {
                r.try_get::<String>("", "value").ok()
            } else {
                None
            }
        } else {
            None
        };

        tx.commit()
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache pull commit error: {e}")))?;
        Ok(result)
    }

    async fn flush(&self) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = format!("DELETE FROM {table}");

        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache flush error: {e}")))?;

        Ok(())
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;
        // Use `!` as ESCAPE character so SQLite, Postgres, and MySQL default mode all parse identically.
        let escaped = prefix
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_");
        let pattern = format!("{escaped}%");

        let sql = if pg {
            format!("DELETE FROM {table} WHERE key LIKE $1 ESCAPE '!'")
        } else {
            format!("DELETE FROM {table} WHERE key LIKE ? ESCAPE '!'")
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [pattern.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database cache flush_prefix error: {e}")))?;

        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let current = self.get(key).await?;
        let cur_val: i64 = current
            .and_then(|s| s.parse::<i64>().ok())
            .unwrap_or(0);
        let new_val = cur_val.saturating_add(delta);
        self.set(key, &new_val.to_string(), ttl).await?;
        Ok(new_val)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_database_cache_lifecycle() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let driver = DatabaseDriver::new(db);
        driver.ensure_table().await.unwrap();

        // Initially empty
        assert_eq!(driver.get("foo").await.unwrap(), None);

        // Set & Get
        driver.set("foo", "bar", Duration::from_secs(60)).await.unwrap();
        assert_eq!(driver.get("foo").await.unwrap(), Some("bar".to_string()));

        // Add: already exists -> false
        assert!(!driver.add("foo", "baz", Duration::from_secs(60)).await.unwrap());
        assert_eq!(driver.get("foo").await.unwrap(), Some("bar".to_string()));

        // Increment
        let inc = driver.increment("counter", 5, Duration::from_secs(60)).await.unwrap();
        assert_eq!(inc, 5);
        let inc2 = driver.increment("counter", 3, Duration::from_secs(60)).await.unwrap();
        assert_eq!(inc2, 8);

        // Delete
        assert!(driver.delete("foo").await.unwrap());
        assert_eq!(driver.get("foo").await.unwrap(), None);

        // Flush
        driver.flush().await.unwrap();
        assert_eq!(driver.get("counter").await.unwrap(), None);
    }
}
