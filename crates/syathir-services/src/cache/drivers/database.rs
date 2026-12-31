use crate::cache::driver::CacheDriver;
use async_trait::async_trait;
use std::time::Duration;
use syathir_core::{current_timestamp_ms, Result, SyathirError};
use syathir_orm::{ConnectionTrait, Statement};

pub const DEFAULT_CACHE_TABLE: &str = "cache";

/// Storage or driver implementation `DatabaseDriver` for database.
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

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let k = backend.quote_ident("key");
        let sql = if backend == syathir_orm::DatabaseBackend::MySql {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {k} VARCHAR(255) PRIMARY KEY,
                    value TEXT NOT NULL,
                    expiration_ms BIGINT NOT NULL,
                    INDEX idx_{table}_exp (expiration_ms)
                )"
            )
        } else {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    {k} VARCHAR(255) PRIMARY KEY,
                    value TEXT NOT NULL,
                    expiration_ms BIGINT NOT NULL
                )"
            )
        };

        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;

        if backend != syathir_orm::DatabaseBackend::MySql {
            let idx_sql =
                format!("CREATE INDEX IF NOT EXISTS idx_{table}_exp ON {table} (expiration_ms)");
            self.db
                .execute(Statement::from_string(backend, idx_sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create index on {table} table: {e}"))
                })?;
        }
        if backend == syathir_orm::DatabaseBackend::Postgres {
            let prefix_idx_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_key_prefix ON {table} ({k} varchar_pattern_ops)"
            );
            self.db
                .execute(Statement::from_string(backend, prefix_idx_sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!(
                        "Failed to create prefix index on {table} table: {e}"
                    ))
                })?;
        }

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
        let k = backend.quote_ident("key");
        let p1 = backend.placeholder(1);
        let sql = format!("SELECT value, expiration_ms FROM {table} WHERE {k} = {p1} LIMIT 1");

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
            // Conditional delete: only delete if still expired so a concurrent live write/lock is never removed.
            let p2 = backend.placeholder(2);
            let del_sql = format!("DELETE FROM {table} WHERE {k} = {p1} AND expiration_ms <= {p2}");
            if let Err(e) = self
                .db
                .execute(Statement::from_sql_and_values(
                    backend,
                    &del_sql,
                    [key.to_string().into(), now.into()],
                ))
                .await
            {
                tracing::warn!(key = %key, error = %e, "Failed to delete expired database cache entry");
            }
            return Ok(None);
        }

        let val: String = row
            .try_get("", "value")
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        Ok(Some(val))
    }

    async fn get_many(&self, keys: &[String]) -> Result<Vec<Option<String>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let k = backend.quote_ident("key");
        let mut found: std::collections::HashMap<String, String> =
            std::collections::HashMap::with_capacity(keys.len());
        for chunk in keys.chunks(250) {
            let ph = backend.placeholders(chunk.len());
            let p_now = backend.placeholder(chunk.len() + 1);
            let sql = format!(
                "SELECT {k}, value FROM {table} WHERE {k} IN ({ph}) AND expiration_ms > {p_now}"
            );
            let mut vals: Vec<syathir_orm::Value> = Vec::with_capacity(chunk.len() + 1);
            for key in chunk {
                vals.push(key.clone().into());
            }
            vals.push(now.into());
            let rows = self
                .db
                .query_all(Statement::from_sql_and_values(backend, &sql, vals))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Database cache get_many error: {e}"))
                })?;
            for row in rows {
                if let (Ok(rk), Ok(rv)) = (
                    row.try_get::<String>("", "key"),
                    row.try_get::<String>("", "value"),
                ) {
                    found.insert(rk, rv);
                }
            }
        }
        Ok(keys.iter().map(|key| found.get(key).cloned()).collect())
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let exp = now.saturating_add(i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX));

        let k = backend.quote_ident("key");
        let ph = backend.placeholders(3);
        let sql = match backend {
            syathir_orm::DatabaseBackend::Postgres | syathir_orm::DatabaseBackend::Sqlite => {
                format!(
                    "INSERT INTO {table} ({k}, value, expiration_ms) VALUES ({ph}) \
                     ON CONFLICT ({k}) DO UPDATE SET value = EXCLUDED.value, expiration_ms = EXCLUDED.expiration_ms"
                )
            }
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT INTO {table} ({k}, value, expiration_ms) VALUES ({ph}) \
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
        let exp = now.saturating_add(i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX));
        let k = backend.quote_ident("key");

        match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                let sql = format!(
                    "INSERT INTO {table} ({k}, value, expiration_ms) VALUES ($1, $2, $3) \
                     ON CONFLICT ({k}) DO UPDATE SET value = EXCLUDED.value, expiration_ms = EXCLUDED.expiration_ms \
                     WHERE {table}.expiration_ms <= $4"
                );
                let res = self
                    .db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &sql,
                        [
                            key.to_string().into(),
                            value.to_string().into(),
                            exp.into(),
                            now.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache add error: {e}"))
                    })?;
                Ok(res.rows_affected() > 0)
            }
            syathir_orm::DatabaseBackend::Sqlite => {
                let sql = format!(
                    "INSERT INTO {table} ({k}, value, expiration_ms) VALUES (?, ?, ?) \
                     ON CONFLICT ({k}) DO UPDATE SET value = excluded.value, expiration_ms = excluded.expiration_ms \
                     WHERE {table}.expiration_ms <= ?"
                );
                let res = self
                    .db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &sql,
                        [
                            key.to_string().into(),
                            value.to_string().into(),
                            exp.into(),
                            now.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache add error: {e}"))
                    })?;
                Ok(res.rows_affected() > 0)
            }
            syathir_orm::DatabaseBackend::MySql => {
                let del_sql = format!("DELETE FROM {table} WHERE {k} = ? AND expiration_ms <= ?");
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &del_sql,
                        [key.to_string().into(), now.into()],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!(
                            "Database cache prune expired before add error: {e}"
                        ))
                    })?;

                let ins_sql = format!(
                    "INSERT IGNORE INTO {table} ({k}, value, expiration_ms) VALUES (?, ?, ?)"
                );
                let res = self
                    .db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &ins_sql,
                        [key.to_string().into(), value.to_string().into(), exp.into()],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache add error: {e}"))
                    })?;
                Ok(res.rows_affected() > 0)
            }
        }
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let k = backend.quote_ident("key");
        let p1 = backend.placeholder(1);
        let sql = format!("DELETE FROM {table} WHERE {k} = {p1}");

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
        let k = backend.quote_ident("key");
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let sql = format!("DELETE FROM {table} WHERE {k} = {p1} AND value = {p2}");

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [key.to_string().into(), token.to_string().into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Database cache release_lock error: {e}"))
            })?;

        Ok(res.rows_affected() > 0)
    }

    async fn extend_lock(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let new_exp = now.saturating_add(i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX));

        let k = backend.quote_ident("key");
        let p1 = backend.placeholder(1);
        let p2 = backend.placeholder(2);
        let p3 = backend.placeholder(3);
        let p4 = backend.placeholder(4);
        let sql = format!(
            "UPDATE {table} SET expiration_ms = {p1} WHERE {k} = {p2} AND value = {p3} AND expiration_ms > {p4}"
        );

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [
                    new_exp.into(),
                    key.to_string().into(),
                    owner.to_string().into(),
                    now.into(),
                ],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Database cache extend_lock error: {e}"))
            })?;

        Ok(res.rows_affected() > 0)
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        use syathir_orm::TransactionTrait;
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();

        let k = backend.quote_ident("key");
        if matches!(
            backend,
            syathir_orm::DatabaseBackend::Postgres | syathir_orm::DatabaseBackend::Sqlite
        ) {
            let p1 = backend.placeholder(1);
            let sql =
                format!("DELETE FROM {table} WHERE {k} = {p1} RETURNING value, expiration_ms");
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

        let tx = self.db.begin().await.map_err(|e| {
            SyathirError::Database(format!("Database cache pull tx begin error: {e}"))
        })?;

        let select_sql =
            format!("SELECT value, expiration_ms FROM {table} WHERE {k} = ? LIMIT 1 FOR UPDATE");
        let row = tx
            .query_one(Statement::from_sql_and_values(
                backend,
                &select_sql,
                [key.to_string().into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Database cache pull select error: {e}"))
            })?;

        let del_sql = format!("DELETE FROM {table} WHERE {k} = ?");
        let result = if let Some(r) = row {
            let del_res = tx
                .execute(Statement::from_sql_and_values(
                    backend,
                    &del_sql,
                    [key.to_string().into()],
                ))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Database cache pull delete error: {e}"))
                })?;
            let exp: i64 = r.try_get("", "expiration_ms").unwrap_or(0);
            if del_res.rows_affected() > 0 && exp > now {
                r.try_get::<String>("", "value").ok()
            } else {
                None
            }
        } else {
            None
        };

        tx.commit().await.map_err(|e| {
            SyathirError::Database(format!("Database cache pull commit error: {e}"))
        })?;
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

        let escaped = prefix
            .replace('!', "!!")
            .replace('%', "!%")
            .replace('_', "!_");
        let pattern = format!("{escaped}%");

        let k = backend.quote_ident("key");
        let p1 = backend.placeholder(1);
        let sql = format!("DELETE FROM {table} WHERE {k} LIKE {p1} ESCAPE '!'");

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [pattern.into()],
            ))
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Database cache flush_prefix error: {e}"))
            })?;

        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        use syathir_orm::{DatabaseBackend, TransactionTrait};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let k = backend.quote_ident("key");
        let now = current_timestamp_ms();
        let exp = now.saturating_add(i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX));

        match backend {
            DatabaseBackend::Postgres => {
                let sql = format!(
                    "INSERT INTO {table} ({k}, value, expiration_ms) VALUES ($1, $2, $3) \
                     ON CONFLICT ({k}) DO UPDATE SET \
                       value = CASE WHEN {table}.expiration_ms <= $4 THEN $2 \
                                    ELSE (CAST(CASE WHEN {table}.value ~ '^-?[0-9]+$' THEN {table}.value ELSE '0' END AS BIGINT) + $5)::TEXT END, \
                       expiration_ms = CASE WHEN {table}.expiration_ms <= $4 THEN $3 \
                                            ELSE {table}.expiration_ms END \
                     RETURNING value"
                );
                let row = self
                    .db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        &sql,
                        [
                            key.to_string().into(),
                            delta.to_string().into(),
                            exp.into(),
                            now.into(),
                            delta.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache increment error: {e}"))
                    })?;
                let val_str: String = row
                    .and_then(|r| r.try_get("", "value").ok())
                    .unwrap_or_else(|| delta.to_string());
                Ok(val_str.parse::<i64>().unwrap_or(delta))
            }
            DatabaseBackend::Sqlite => {
                let sql = format!(
                    "INSERT INTO {table} ({k}, value, expiration_ms) VALUES (?, ?, ?) \
                     ON CONFLICT ({k}) DO UPDATE SET \
                       value = CASE WHEN {table}.expiration_ms <= ? THEN ? \
                                    ELSE CAST(CAST({table}.value AS INTEGER) + ? AS TEXT) END, \
                       expiration_ms = CASE WHEN {table}.expiration_ms <= ? THEN ? \
                                            ELSE {table}.expiration_ms END \
                     RETURNING value"
                );
                let row = self
                    .db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        &sql,
                        [
                            key.to_string().into(),
                            delta.to_string().into(),
                            exp.into(),
                            now.into(),
                            delta.to_string().into(),
                            delta.into(),
                            now.into(),
                            exp.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache increment error: {e}"))
                    })?;
                let val_str: String = row
                    .and_then(|r| r.try_get("", "value").ok())
                    .unwrap_or_else(|| delta.to_string());
                Ok(val_str.parse::<i64>().unwrap_or(delta))
            }
            DatabaseBackend::MySql => {
                // Single-statement atomic upsert avoids InnoDB S-to-X lock-upgrade deadlocks
                // that occur when concurrent transactions execute INSERT IGNORE + SELECT FOR UPDATE.
                let txn = self.db.begin().await.map_err(|e| {
                    SyathirError::Database(format!("Database cache increment tx begin: {e}"))
                })?;
                let sel_sql =
                    format!("SELECT value, expiration_ms FROM {table} WHERE {k} = ? FOR UPDATE");
                let mut row = txn
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        &sel_sql,
                        [key.to_string().into()],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache increment read: {e}"))
                    })?;
                if row.is_none() {
                    let seed_sql = format!(
                        "INSERT IGNORE INTO {table} ({k}, value, expiration_ms) VALUES (?, '0', 0)"
                    );
                    txn.execute(Statement::from_sql_and_values(
                        backend,
                        &seed_sql,
                        [key.to_string().into()],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database cache increment seed: {e}"))
                    })?;
                    row = txn
                        .query_one(Statement::from_sql_and_values(
                            backend,
                            &sel_sql,
                            [key.to_string().into()],
                        ))
                        .await
                        .map_err(|e| {
                            SyathirError::Database(format!("Database cache increment read: {e}"))
                        })?;
                }
                let (cur_val, next_exp): (i64, i64) = row
                    .and_then(|r| {
                        let row_exp: i64 = r.try_get("", "expiration_ms").ok()?;
                        if row_exp <= now {
                            return None;
                        }
                        let val: String = r.try_get("", "value").ok()?;
                        Some((val.parse::<i64>().unwrap_or(0), row_exp))
                    })
                    .unwrap_or((0, exp));
                let new_val = cur_val.saturating_add(delta);
                let upd_sql =
                    format!("UPDATE {table} SET value = ?, expiration_ms = ? WHERE {k} = ?");
                txn.execute(Statement::from_sql_and_values(
                    backend,
                    &upd_sql,
                    [
                        new_val.to_string().into(),
                        next_exp.into(),
                        key.to_string().into(),
                    ],
                ))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Database cache increment write: {e}"))
                })?;
                txn.commit().await.map_err(|e| {
                    SyathirError::Database(format!("Database cache increment commit: {e}"))
                })?;
                Ok(new_val)
            }
        }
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

        assert_eq!(driver.get("foo").await.unwrap(), None);

        driver
            .set("foo", "bar", Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(driver.get("foo").await.unwrap(), Some("bar".to_string()));

        assert!(!driver
            .add("foo", "baz", Duration::from_secs(60))
            .await
            .unwrap());
        assert_eq!(driver.get("foo").await.unwrap(), Some("bar".to_string()));

        let inc = driver
            .increment("counter", 5, Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(inc, 5);
        let inc2 = driver
            .increment("counter", 3, Duration::from_secs(60))
            .await
            .unwrap();
        assert_eq!(inc2, 8);

        assert!(driver.delete("foo").await.unwrap());
        assert_eq!(driver.get("foo").await.unwrap(), None);

        driver.flush().await.unwrap();
        assert_eq!(driver.get("counter").await.unwrap(), None);
    }
}
