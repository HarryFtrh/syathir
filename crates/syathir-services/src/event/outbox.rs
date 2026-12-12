use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

#[cfg(feature = "database-queue")]
pub const DEFAULT_OUTBOX_TABLE: &str = "_syathir_event_outbox";

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxMessage {
    pub id: String,
    pub topic: String,
    pub payload_json: String,
    pub attempts: i32,
    pub max_attempts: i32,
    pub available_at_ms: i64,
    pub dispatched_at_ms: Option<i64>,
    pub last_error: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutboxDispatchReport {
    pub dispatched: usize,
    pub retried: usize,
    pub failed_permanently: usize,
}

#[cfg(feature = "database-queue")]
#[derive(Clone)]
pub struct DatabaseOutbox {
    db: syathir_orm::Db,
    table: String,
    max_attempts: i32,
}

#[cfg(feature = "database-queue")]
impl DatabaseOutbox {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            table: DEFAULT_OUTBOX_TABLE.to_string(),
            max_attempts: 5,
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Result<Self> {
        let t = table.into();
        syathir_orm::validate_sql_ident(&t)?;
        self.table = t;
        Ok(self)
    }

    pub fn max_attempts(mut self, max_attempts: i32) -> Self {
        self.max_attempts = max_attempts.max(1);
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::SqlExt;
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let ddl = format!(
            "CREATE TABLE IF NOT EXISTS {table} (\
                id VARCHAR(64) PRIMARY KEY, \
                topic VARCHAR(191) NOT NULL, \
                payload_json TEXT NOT NULL, \
                attempts INTEGER NOT NULL DEFAULT 0, \
                max_attempts INTEGER NOT NULL DEFAULT 5, \
                available_at_ms BIGINT NOT NULL, \
                dispatched_at_ms BIGINT, \
                last_error TEXT\
            )"
        );
        self.db
            .exec(&ddl, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let idx = format!(
            "CREATE INDEX IF NOT EXISTS idx_{table}_pending ON {table} (dispatched_at_ms, available_at_ms)"
        );
        self.db
            .exec(&idx, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn record_in_tx<P: Serialize>(
        &self,
        tx: &syathir_orm::Tx,
        topic: &str,
        payload: &P,
    ) -> Result<String> {
        use syathir_orm::SqlExt;
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let id = syathir_core::UuidV7::new().to_string();
        let json = serde_json::to_string(payload)
            .map_err(|e| SyathirError::Validation(format!("Outbox serialize failed: {e}")))?;
        let now_ms = syathir_core::current_timestamp_ms();
        let sql = format!(
            "INSERT INTO {table} (id, topic, payload_json, attempts, max_attempts, available_at_ms) \
             VALUES ($1, $2, $3, 0, $4, $5)"
        );
        tx.exec(
            &sql,
            syathir_orm::params![id.clone(), topic.to_string(), json, self.max_attempts, now_ms],
        )
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(id)
    }

    pub async fn record<P: Serialize>(&self, topic: &str, payload: &P) -> Result<String> {
        use syathir_orm::SqlExt;
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let id = syathir_core::UuidV7::new().to_string();
        let json = serde_json::to_string(payload)
            .map_err(|e| SyathirError::Validation(format!("Outbox serialize failed: {e}")))?;
        let now_ms = syathir_core::current_timestamp_ms();
        let sql = format!(
            "INSERT INTO {table} (id, topic, payload_json, attempts, max_attempts, available_at_ms) \
             VALUES ($1, $2, $3, 0, $4, $5)"
        );
        self.db
            .exec(
                &sql,
                syathir_orm::params![id.clone(), topic.to_string(), json, self.max_attempts, now_ms],
            )
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(id)
    }

    pub async fn pending_count(&self) -> Result<i64> {
        use syathir_orm::{RowExt, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let sql = format!(
            "SELECT COUNT(*) AS cnt FROM {table} WHERE dispatched_at_ms IS NULL AND attempts < max_attempts"
        );
        let row = self
            .db
            .query_one(&sql, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(row.and_then(|r| r.i64("cnt")).unwrap_or(0))
    }

    pub async fn poll_and_dispatch<F, Fut>(
        &self,
        limit: u32,
        mut handler: F,
    ) -> Result<OutboxDispatchReport>
    where
        F: FnMut(OutboxMessage) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        use syathir_orm::{RowExt, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let now_ms = syathir_core::current_timestamp_ms();
        let fetch_sql = format!(
            "SELECT id, topic, payload_json, attempts, max_attempts, available_at_ms, dispatched_at_ms, last_error \
             FROM {table} \
             WHERE dispatched_at_ms IS NULL AND attempts < max_attempts AND available_at_ms <= $1 \
             ORDER BY available_at_ms ASC LIMIT $2"
        );
        let rows = self
            .db
            .query_all(&fetch_sql, syathir_orm::params![now_ms, i64::from(limit.max(1))])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let mut report = OutboxDispatchReport::default();
        for row in rows {
            let msg = OutboxMessage {
                id: row.str("id").unwrap_or_default(),
                topic: row.str("topic").unwrap_or_default(),
                payload_json: row.str("payload_json").unwrap_or_default(),
                attempts: row.i64("attempts").unwrap_or(0) as i32,
                max_attempts: row.i64("max_attempts").unwrap_or(5) as i32,
                available_at_ms: row.i64("available_at_ms").unwrap_or(0),
                dispatched_at_ms: row.i64("dispatched_at_ms"),
                last_error: row.str("last_error"),
            };

            match handler(msg.clone()).await {
                Ok(()) => {
                    let done_sql = format!(
                        "UPDATE {table} SET dispatched_at_ms = $1 WHERE id = $2"
                    );
                    self.db
                        .exec(&done_sql, syathir_orm::params![syathir_core::current_timestamp_ms(), msg.id])
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    report.dispatched += 1;
                }
                Err(err) => {
                    let next_attempts = msg.attempts + 1;
                    let backoff_ms = 1_000i64.saturating_mul(1i64 << (next_attempts as u32).min(6));
                    let next_avail = syathir_core::current_timestamp_ms().saturating_add(backoff_ms);
                    let fail_sql = format!(
                        "UPDATE {table} SET attempts = $1, available_at_ms = $2, last_error = $3 WHERE id = $4"
                    );
                    self.db
                        .exec(
                            &fail_sql,
                            syathir_orm::params![
                                next_attempts,
                                next_avail,
                                err.to_string(),
                                msg.id
                            ],
                        )
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    if next_attempts >= msg.max_attempts {
                        report.failed_permanently += 1;
                    } else {
                        report.retried += 1;
                    }
                }
            }
        }
        Ok(report)
    }
}

#[cfg(all(test, feature = "database-queue"))]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn transactional_outbox_records_on_commit_and_rolls_back_on_abort() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let outbox = DatabaseOutbox::from_db(&db);
        outbox.ensure_table().await.unwrap();

        let _ = db
            .run_tx::<(), SyathirError, _>(|tx| {
                let outbox = outbox.clone();
                Box::pin(async move {
                    outbox
                        .record_in_tx(tx, "order.failed", &json!({ "id": 99 }))
                        .await?;
                    Err(SyathirError::Validation("simulated abort".into()))
                })
            })
            .await;
        assert_eq!(outbox.pending_count().await.unwrap(), 0);

        db.run_tx::<(), SyathirError, _>(|tx| {
            let outbox = outbox.clone();
            Box::pin(async move {
                outbox
                    .record_in_tx(tx, "order.paid", &json!({ "id": 100 }))
                    .await?;
                Ok(())
            })
        })
        .await
        .unwrap();
        assert_eq!(outbox.pending_count().await.unwrap(), 1);

        let mut seen = Vec::new();
        let report = outbox
            .poll_and_dispatch(10, |msg| {
                seen.push((msg.topic, msg.payload_json));
                async { Ok(()) }
            })
            .await
            .unwrap();
        assert_eq!(report.dispatched, 1);
        assert_eq!(outbox.pending_count().await.unwrap(), 0);
        assert_eq!(seen[0].0, "order.paid");
    }
}
