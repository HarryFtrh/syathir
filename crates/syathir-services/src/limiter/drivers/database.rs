use crate::limiter::driver::{LimiterDriver, RateLimitStatus};
use async_trait::async_trait;
use std::time::Duration;
use syathir_core::{current_timestamp_ms, Result, SyathirError};
use syathir_orm::{ConnectionTrait, Statement};

pub const DEFAULT_LIMITER_TABLE: &str = "rate_limits";

/// `DatabaseLimiter` type for database.
#[derive(Clone)]
pub struct DatabaseLimiter {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
    local_lock: std::sync::Arc<tokio::sync::Mutex<()>>,
}

impl DatabaseLimiter {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_LIMITER_TABLE.to_string(),
            local_lock: std::sync::Arc::new(tokio::sync::Mutex::new(())),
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
        let create_table_sql = if backend == syathir_orm::DatabaseBackend::MySql {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    `key` VARCHAR(255) NOT NULL,
                    timestamp_ms BIGINT NOT NULL,
                    INDEX idx_{table}_key_ts (`key`, timestamp_ms)
                )"
            )
        } else {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                    key VARCHAR(255) NOT NULL,
                    timestamp_ms BIGINT NOT NULL
                )"
            )
        };

        self.db
            .execute(Statement::from_string(backend, create_table_sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;

        if backend != syathir_orm::DatabaseBackend::MySql {
            let create_idx_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_key_ts ON {table} (key, timestamp_ms)"
            );
            self.db
                .execute(Statement::from_string(backend, create_idx_sql))
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create index on {table} table: {e}"))
                })?;
        }

        Ok(())
    }
}

#[async_trait]
impl LimiterDriver for DatabaseLimiter {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let window_ms = i64::try_from(window.as_millis()).unwrap_or(i64::MAX);
        let window_start = now.saturating_sub(window_ms);
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let key_col = if matches!(backend, syathir_orm::DatabaseBackend::MySql) {
            "`key`"
        } else {
            "\"key\""
        };

        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE {key_col} = $1 AND timestamp_ms < $2")
        } else {
            format!("DELETE FROM {table} WHERE {key_col} = ? AND timestamp_ms < ?")
        };
        if let Err(e) = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), window_start.into()],
            ))
            .await
        {
            tracing::warn!(key = %key, error = %e, "Failed to prune expired database rate-limit records");
        }
        let count_sql = if pg {
            format!("SELECT COUNT(*) AS cnt, MIN(timestamp_ms) AS oldest_ts FROM {table} WHERE {key_col} = $1 AND timestamp_ms >= $2")
        } else {
            format!("SELECT COUNT(*) AS cnt, MIN(timestamp_ms) AS oldest_ts FROM {table} WHERE {key_col} = ? AND timestamp_ms >= ?")
        };

        // Serialize check+insert+commit per key to prevent Read-Committed TOCTOU bypasses:
        // - PostgreSQL: transaction-scoped advisory lock across all nodes
        // - MySQL: session-scoped named lock (`GET_LOCK`/`RELEASE_LOCK`) on a dedicated
        //   pooled connection wrapped in a cancel-safe `MySqlNamedLockGuard`, released
        //   strictly AFTER `txn.commit().await` so committed rows are visible to the next waiter.
        // - SQLite: in-process mutex guard
        let is_mysql = backend == syathir_orm::DatabaseBackend::MySql;
        let _local_guard = if !pg && !is_mysql {
            Some(self.local_lock.lock().await)
        } else {
            None
        };

        let mysql_lock = if is_mysql {
            use sha2::{Digest, Sha256};
            let digest = Sha256::digest(format!("syathir_rl:{table}:{key}").as_bytes());
            let mut hex = String::with_capacity(43);
            hex.push_str("syathir_rl_");
            for b in &digest[..16] {
                hex.push_str(&format!("{b:02x}"));
            }
            Some(
                self.db
                    .acquire_mysql_named_lock(&hex, 5)
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Database limiter MySQL lock error: {e}"))
                    })?,
            )
        } else {
            None
        };

        use syathir_orm::TransactionTrait;
        let txn =
            self.db.begin().await.map_err(|e| {
                SyathirError::Database(format!("Database limiter tx begin error: {e}"))
            })?;

        if pg {
            txn.execute(Statement::from_sql_and_values(
                backend,
                "SELECT pg_advisory_xact_lock(hashtext($1))",
                [key.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database limiter lock error: {e}")))?;
        }

        let opt_row = txn
            .query_one(Statement::from_sql_and_values(
                backend,
                &count_sql,
                [key.to_string().into(), window_start.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database limiter count error: {e}")))?;

        let (current_count, oldest_ts) = match opt_row {
            Some(row) => {
                let cnt: i64 = row
                    .try_get::<i64>("", "cnt")
                    .or_else(|_| row.try_get::<i32>("", "cnt").map(i64::from))
                    .map_err(|e| {
                        SyathirError::Database(format!("Database limiter count decode error: {e}"))
                    })?;
                let oldest: Option<i64> =
                    row.try_get::<Option<i64>>("", "oldest_ts").ok().flatten();
                (u64::try_from(cnt).unwrap_or(0), oldest.unwrap_or(now))
            }
            None => (0, now),
        };

        let time_until_oldest_expires_ms =
            u64::try_from(oldest_ts.saturating_add(window_ms).saturating_sub(now)).unwrap_or(0);
        let reset_after_secs = time_until_oldest_expires_ms.div_ceil(1000).max(1);

        if current_count >= limit {
            let _ = txn.commit().await;
            if let Some(lock) = mysql_lock {
                lock.release().await;
            }
            Ok(RateLimitStatus {
                allowed: false,
                limit,
                remaining: 0,
                reset_after_secs,
            })
        } else {
            let ins_sql = if pg {
                format!("INSERT INTO {table} ({key_col}, timestamp_ms) VALUES ($1, $2)")
            } else {
                format!("INSERT INTO {table} ({key_col}, timestamp_ms) VALUES (?, ?)")
            };

            txn.execute(Statement::from_sql_and_values(
                backend,
                &ins_sql,
                [key.to_string().into(), now.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database limiter insert error: {e}")))?;

            txn.commit().await.map_err(|e| {
                SyathirError::Database(format!("Database limiter tx commit error: {e}"))
            })?;

            if let Some(lock) = mysql_lock {
                lock.release().await;
            }

            let remaining = limit.saturating_sub(current_count + 1);

            Ok(RateLimitStatus {
                allowed: true,
                limit,
                remaining,
                reset_after_secs,
            })
        }
    }

    async fn reset(&self, key: &str) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let key_col = if matches!(backend, syathir_orm::DatabaseBackend::MySql) {
            "`key`"
        } else {
            "\"key\""
        };
        let sql = if pg {
            format!("DELETE FROM {table} WHERE {key_col} = $1")
        } else {
            format!("DELETE FROM {table} WHERE {key_col} = ?")
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [key.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database limiter reset error: {e}")))?;

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_database_limiter_lifecycle() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let limiter = DatabaseLimiter::new(db);
        limiter.ensure_table().await.unwrap();

        let window = Duration::from_secs(60);
        let key = "ip:192.0.2.1";

        let res1 = limiter.hit(key, 2, window).await.unwrap();
        assert!(res1.allowed);
        assert_eq!(res1.remaining, 1);

        let res2 = limiter.hit(key, 2, window).await.unwrap();
        assert!(res2.allowed);
        assert_eq!(res2.remaining, 0);

        let res3 = limiter.hit(key, 2, window).await.unwrap();
        assert!(!res3.allowed);
        assert_eq!(res3.remaining, 0);

        limiter.reset(key).await.unwrap();
        let res_after = limiter.hit(key, 2, window).await.unwrap();
        assert!(res_after.allowed);
        assert_eq!(res_after.remaining, 1);
    }

    #[tokio::test]
    async fn test_database_limiter_sequential_hits_blocked_after_limit_and_key_isolation() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let limiter = DatabaseLimiter::new(db);
        limiter.ensure_table().await.unwrap();

        let window = Duration::from_secs(60);
        let key_a = "user:alpha";
        let key_b = "user:beta";

        for expected_remaining in [2u64, 1, 0] {
            let status = limiter.hit(key_a, 3, window).await.unwrap();
            assert!(status.allowed);
            assert_eq!(status.limit, 3);
            assert_eq!(status.remaining, expected_remaining);
            assert!(status.reset_after_secs >= 1);
        }

        // Subsequent hits beyond limit are blocked (429).
        for _ in 0..2 {
            let blocked = limiter.hit(key_a, 3, window).await.unwrap();
            assert!(!blocked.allowed);
            assert_eq!(blocked.limit, 3);
            assert_eq!(blocked.remaining, 0);
            assert!(blocked.reset_after_secs >= 1);
        }

        // Separate key maintains independent quota.
        let other = limiter.hit(key_b, 3, window).await.unwrap();
        assert!(other.allowed);
        assert_eq!(other.remaining, 2);
    }

    #[tokio::test]
    async fn test_database_limiter_window_expiry_resets_quota() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let limiter = DatabaseLimiter::new(db);
        limiter.ensure_table().await.unwrap();

        let short_window = Duration::from_millis(60);
        let key = "ip:203.0.113.9";

        assert!(limiter.hit(key, 1, short_window).await.unwrap().allowed);
        assert!(!limiter.hit(key, 1, short_window).await.unwrap().allowed);

        tokio::time::sleep(Duration::from_millis(90)).await;

        let after_window = limiter.hit(key, 1, short_window).await.unwrap();
        assert!(after_window.allowed);
        assert_eq!(after_window.remaining, 0);
    }

    #[tokio::test]
    async fn test_database_limiter_prunes_expired_records_on_hit() {
        let db = syathir_orm::Db::memory().await.unwrap().conn;
        let limiter = DatabaseLimiter::new(db.clone()).with_table("custom_rate_limits");
        limiter.ensure_table().await.unwrap();

        let key = "api:prune-test";
        let backend = db.get_database_backend();
        let expired_ts = current_timestamp_ms() - 120_000;

        // Seed 3 expired rows well outside the 60s window.
        for offset in 0..3 {
            db.execute(Statement::from_sql_and_values(
                backend,
                "INSERT INTO custom_rate_limits (\"key\", timestamp_ms) VALUES (?, ?)",
                [key.to_string().into(), (expired_ts - offset * 1000).into()],
            ))
            .await
            .unwrap();
        }

        // Hitting with limit=2 must prune the 3 expired rows and allow this fresh hit.
        let status = limiter.hit(key, 2, Duration::from_secs(60)).await.unwrap();
        assert!(status.allowed);
        assert_eq!(status.remaining, 1);

        // Verify expired rows were actually deleted from SQLite (only the 1 fresh row remains).
        let row = db
            .query_one(Statement::from_sql_and_values(
                backend,
                "SELECT COUNT(*) AS cnt FROM custom_rate_limits WHERE \"key\" = ?",
                [key.to_string().into()],
            ))
            .await
            .unwrap()
            .unwrap();
        let remaining_rows: i64 = row.try_get("", "cnt").unwrap();
        assert_eq!(remaining_rows, 1);
    }
}
