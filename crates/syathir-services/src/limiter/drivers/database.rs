//! Database rate limiter driver backed by Syathir ORM.

use std::time::Duration;
use async_trait::async_trait;
use syathir_orm::{ConnectionTrait, Statement};
use syathir_core::{current_timestamp_ms, Result, SyathirError};
use crate::limiter::driver::{LimiterDriver, RateLimitStatus};

pub const DEFAULT_LIMITER_TABLE: &str = "rate_limits";

/// SQL database sliding window rate limiter driver via Syathir ORM.
#[derive(Clone)]
pub struct DatabaseLimiter {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
}

impl DatabaseLimiter {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_LIMITER_TABLE.to_string(),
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

    /// Ensure the rate_limits table and index exist in the database.
    pub async fn ensure_table(&self) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let create_table_sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                key VARCHAR(255) NOT NULL,
                timestamp_ms BIGINT NOT NULL
            )"
        );
        let create_idx_sql = format!(
            "CREATE INDEX IF NOT EXISTS idx_{table}_key_ts ON {table} (key, timestamp_ms)"
        );

        self.db
            .execute(Statement::from_string(backend, create_table_sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;

        let _ = self
            .db
            .execute(Statement::from_string(backend, create_idx_sql))
            .await;

        Ok(())
    }
}

#[async_trait]
impl LimiterDriver for DatabaseLimiter {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now = current_timestamp_ms();
        let window_ms = window.as_millis() as i64;
        let window_start = now.saturating_sub(window_ms);
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        // 1. Purge expired entries for this key
        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE key = $1 AND timestamp_ms < $2")
        } else {
            format!("DELETE FROM {table} WHERE key = ? AND timestamp_ms < ?")
        };
        let _ = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), window_start.into()],
            ))
            .await;

        // 2. Count active hits within the sliding window
        let count_sql = if pg {
            format!("SELECT COUNT(*) AS cnt, MIN(timestamp_ms) AS oldest_ts FROM {table} WHERE key = $1 AND timestamp_ms >= $2")
        } else {
            format!("SELECT COUNT(*) AS cnt, MIN(timestamp_ms) AS oldest_ts FROM {table} WHERE key = ? AND timestamp_ms >= ?")
        };

        let opt_row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                &count_sql,
                [key.to_string().into(), window_start.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Database limiter count error: {e}")))?;

        let (current_count, oldest_ts) = match opt_row {
            Some(row) => {
                let cnt: i64 = row.try_get::<i64>("", "cnt").unwrap_or(0);
                let oldest: Option<i64> = row.try_get::<Option<i64>>("", "oldest_ts").ok().flatten();
                (cnt.max(0) as u64, oldest.unwrap_or(now))
            }
            None => (0, now),
        };

        let time_until_oldest_expires_ms = oldest_ts.saturating_add(window_ms).saturating_sub(now).max(0) as u64;
        let reset_after_secs = time_until_oldest_expires_ms.div_ceil(1000).max(1);

        if current_count >= limit {
            Ok(RateLimitStatus {
                allowed: false,
                limit,
                remaining: 0,
                reset_after_secs,
            })
        } else {
            // 3. Record new hit
            let ins_sql = if pg {
                format!("INSERT INTO {table} (key, timestamp_ms) VALUES ($1, $2)")
            } else {
                format!("INSERT INTO {table} (key, timestamp_ms) VALUES (?, ?)")
            };

            self.db
                .execute(Statement::from_sql_and_values(
                    backend,
                    &ins_sql,
                    [key.to_string().into(), now.into()],
                ))
                .await
                .map_err(|e| SyathirError::Database(format!("Database limiter insert error: {e}")))?;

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

        let sql = if pg {
            format!("DELETE FROM {table} WHERE key = $1")
        } else {
            format!("DELETE FROM {table} WHERE key = ?")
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
        let key = "ip:192.168.1.1";

        // Hit 1: allowed
        let res1 = limiter.hit(key, 2, window).await.unwrap();
        assert!(res1.allowed);
        assert_eq!(res1.remaining, 1);

        // Hit 2: allowed
        let res2 = limiter.hit(key, 2, window).await.unwrap();
        assert!(res2.allowed);
        assert_eq!(res2.remaining, 0);

        // Hit 3: throttled
        let res3 = limiter.hit(key, 2, window).await.unwrap();
        assert!(!res3.allowed);
        assert_eq!(res3.remaining, 0);

        // Reset
        limiter.reset(key).await.unwrap();
        let res_after = limiter.hit(key, 2, window).await.unwrap();
        assert!(res_after.allowed);
        assert_eq!(res_after.remaining, 1);
    }
}
