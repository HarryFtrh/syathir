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

#[derive(Debug, Clone)]
pub struct OutboxRelayConfig {
    pub poll_interval: std::time::Duration,
    pub batch_size: u32,
    pub base_backoff_ms: i64,
    pub max_backoff_ms: i64,
}

impl Default for OutboxRelayConfig {
    fn default() -> Self {
        Self {
            poll_interval: std::time::Duration::from_millis(500),
            batch_size: 50,
            base_backoff_ms: 1_000,
            max_backoff_ms: 60_000,
        }
    }
}

#[cfg(feature = "database-queue")]
#[derive(Clone)]
pub struct OutboxRelay {
    outbox: DatabaseOutbox,
    config: OutboxRelayConfig,
}

#[cfg(feature = "database-queue")]
impl OutboxRelay {
    pub fn new(outbox: DatabaseOutbox) -> Self {
        Self {
            outbox,
            config: OutboxRelayConfig::default(),
        }
    }

    pub fn with_config(mut self, config: OutboxRelayConfig) -> Self {
        self.config = config;
        self
    }

    pub fn poll_interval(mut self, interval: std::time::Duration) -> Self {
        self.config.poll_interval = interval.max(std::time::Duration::from_millis(10));
        self
    }

    pub fn batch_size(mut self, batch_size: u32) -> Self {
        self.config.batch_size = batch_size.max(1);
        self
    }

    /// Runs the outbox relay worker loop until `shutdown` resolves, returning
    /// cumulative dispatch/retry/dead-letter statistics.
    pub async fn run_until<F, Fut, S>(
        self,
        mut handler: F,
        shutdown: S,
    ) -> Result<OutboxDispatchReport>
    where
        F: FnMut(OutboxMessage) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
        S: std::future::Future<Output = ()>,
    {
        let mut total = OutboxDispatchReport::default();
        tokio::pin!(shutdown);
        loop {
            match self
                .outbox
                .poll_and_dispatch_with_backoff(
                    self.config.batch_size,
                    self.config.base_backoff_ms,
                    self.config.max_backoff_ms,
                    &mut handler,
                )
                .await
            {
                Ok(rep) => {
                    total.dispatched += rep.dispatched;
                    total.retried += rep.retried;
                    total.failed_permanently += rep.failed_permanently;
                    if rep.dispatched > 0 || rep.retried > 0 || rep.failed_permanently > 0 {
                        // Drain immediately if batch was active, checking shutdown non-blockingly.
                        tokio::select! {
                            biased;
                            _ = &mut shutdown => break,
                            _ = tokio::task::yield_now() => continue,
                        }
                    }
                }
                Err(err) => {
                    tracing::error!(error = %err, "OutboxRelay poll cycle failed");
                }
            }
            tokio::select! {
                biased;
                _ = &mut shutdown => break,
                _ = tokio::time::sleep(self.config.poll_interval) => {}
            }
        }
        Ok(total)
    }
}

#[cfg(feature = "database-queue")]
pub const DEFAULT_OUTBOX_LEASE_MS: i64 = 30_000;

#[cfg(feature = "database-queue")]
#[derive(Clone)]
pub struct DatabaseOutbox {
    db: syathir_orm::Db,
    table: String,
    max_attempts: i32,
    lease_ms: i64,
}

#[cfg(feature = "database-queue")]
impl DatabaseOutbox {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        let lease_ms = syathir_core::env_parse("OUTBOX_LEASE_MS", DEFAULT_OUTBOX_LEASE_MS)
            .unwrap_or(DEFAULT_OUTBOX_LEASE_MS)
            .max(1_000);
        Self {
            db: db.clone(),
            table: DEFAULT_OUTBOX_TABLE.to_string(),
            max_attempts: 5,
            lease_ms,
        }
    }

    pub fn with_lease_ms(mut self, lease_ms: i64) -> Self {
        self.lease_ms = lease_ms.max(1_000);
        self
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Result<Self> {
        let t = table.into();
        syathir_orm::validate_sql_ident(&t)?;
        self.table = t;
        Ok(self)
    }

    fn ph(backend: syathir_orm::DatabaseBackend, idx: usize) -> String {
        match backend {
            syathir_orm::DatabaseBackend::Postgres | syathir_orm::DatabaseBackend::Sqlite => {
                format!("${idx}")
            }
            syathir_orm::DatabaseBackend::MySql => "?".to_string(),
        }
    }

    pub fn max_attempts(mut self, max_attempts: i32) -> Self {
        self.max_attempts = max_attempts.max(1);
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{Backend, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let backend = self.db.backend();
        let ddl = if backend == Backend::MySql {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (\
                    id VARCHAR(64) PRIMARY KEY, \
                    topic VARCHAR(191) NOT NULL, \
                    payload_json TEXT NOT NULL, \
                    attempts INTEGER NOT NULL DEFAULT 0, \
                    max_attempts INTEGER NOT NULL DEFAULT 5, \
                    available_at_ms BIGINT NOT NULL, \
                    dispatched_at_ms BIGINT, \
                    last_error TEXT, \
                    INDEX idx_{table}_pending (dispatched_at_ms, available_at_ms)\
                )"
            )
        } else {
            format!(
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
            )
        };
        self.db
            .exec(&ddl, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        if backend != Backend::MySql {
            let idx = format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_pending ON {table} (dispatched_at_ms, available_at_ms)"
            );
            self.db
                .exec(&idx, syathir_orm::params![])
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }

    pub async fn record_in_tx<P: Serialize>(
        &self,
        tx: &syathir_orm::Tx,
        topic: &str,
        payload: &P,
    ) -> Result<String> {
        use syathir_orm::{ConnectionTrait, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let id = syathir_core::UuidV7::new().to_string();
        let json = serde_json::to_string(payload)
            .map_err(|e| SyathirError::Validation(format!("Outbox serialize failed: {e}")))?;
        let now_ms = syathir_core::current_timestamp_ms();
        let b = self.db.conn.get_database_backend();
        let insert_sql = |b| {
            format!(
                "INSERT INTO {table} (id, topic, payload_json, attempts, max_attempts, available_at_ms) \
                 VALUES ({}, {}, {}, 0, {}, {})",
                Self::ph(b, 1),
                Self::ph(b, 2),
                Self::ph(b, 3),
                Self::ph(b, 4),
                Self::ph(b, 5),
            )
        };
        let sql = insert_sql(b);
        tx.exec(
            &sql,
            syathir_orm::params![id.clone(), topic.to_string(), json, self.max_attempts, now_ms],
        )
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(id)
    }

    pub async fn record<P: Serialize>(&self, topic: &str, payload: &P) -> Result<String> {
        use syathir_orm::{ConnectionTrait, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let id = syathir_core::UuidV7::new().to_string();
        let json = serde_json::to_string(payload)
            .map_err(|e| SyathirError::Validation(format!("Outbox serialize failed: {e}")))?;
        let now_ms = syathir_core::current_timestamp_ms();
        let b = self.db.conn.get_database_backend();
        let sql = format!(
            "INSERT INTO {table} (id, topic, payload_json, attempts, max_attempts, available_at_ms) \
             VALUES ({}, {}, {}, 0, {}, {})",
            Self::ph(b, 1),
            Self::ph(b, 2),
            Self::ph(b, 3),
            Self::ph(b, 4),
            Self::ph(b, 5),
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
        handler: F,
    ) -> Result<OutboxDispatchReport>
    where
        F: FnMut(OutboxMessage) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        self.poll_and_dispatch_with_backoff(limit, 1_000, 64_000, handler)
            .await
    }

    pub async fn poll_and_dispatch_with_backoff<F, Fut>(
        &self,
        limit: u32,
        base_backoff_ms: i64,
        max_backoff_ms: i64,
        mut handler: F,
    ) -> Result<OutboxDispatchReport>
    where
        F: FnMut(OutboxMessage) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        use syathir_orm::{ConnectionTrait, RowExt, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let b = self.db.conn.get_database_backend();
        let now_ms = syathir_core::current_timestamp_ms();
        let lease_until_ms = now_ms.saturating_add(self.lease_ms);
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let lock_clause = match b {
            syathir_orm::DatabaseBackend::Postgres | syathir_orm::DatabaseBackend::MySql => {
                " FOR UPDATE SKIP LOCKED"
            }
            _ => "",
        };
        let fetch_sql = format!(
            "SELECT id, topic, payload_json, attempts, max_attempts, available_at_ms, dispatched_at_ms, last_error \
             FROM {table} \
             WHERE dispatched_at_ms IS NULL AND attempts < max_attempts AND available_at_ms <= {} \
             ORDER BY available_at_ms ASC LIMIT {}{lock_clause}",
            Self::ph(b, 1),
            Self::ph(b, 2),
        );
        let rows = tx
            .query_all(&fetch_sql, syathir_orm::params![now_ms, i64::from(limit.max(1))])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let claim_sql = format!(
            "UPDATE {table} SET available_at_ms = {} WHERE id = {} AND dispatched_at_ms IS NULL AND available_at_ms <= {}",
            Self::ph(b, 1),
            Self::ph(b, 2),
            Self::ph(b, 3),
        );
        let mut claimed_rows = Vec::with_capacity(rows.len());
        for row in rows {
            if let Some(id) = row.str("id") {
                let affected = tx
                    .exec(&claim_sql, syathir_orm::params![lease_until_ms, id, now_ms])
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                if affected > 0 {
                    claimed_rows.push(row);
                }
            }
        }
        tx.commit()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let base = base_backoff_ms.max(10);
        let cap = max_backoff_ms.max(base);
        let mut report = OutboxDispatchReport::default();
        for row in claimed_rows {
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
                        "UPDATE {table} SET dispatched_at_ms = {} WHERE id = {} AND available_at_ms = {}",
                        Self::ph(b, 1),
                        Self::ph(b, 2),
                        Self::ph(b, 3),
                    );
                    self.db
                        .exec(
                            &done_sql,
                            syathir_orm::params![
                                syathir_core::current_timestamp_ms(),
                                msg.id,
                                lease_until_ms
                            ],
                        )
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    report.dispatched += 1;
                }
                Err(err) => {
                    let next_attempts = msg.attempts + 1;
                    let exp = 1i64 << (next_attempts as u32).min(10);
                    let backoff_ms = base.saturating_mul(exp).min(cap);
                    let next_avail = syathir_core::current_timestamp_ms().saturating_add(backoff_ms);
                    let fail_sql = format!(
                        "UPDATE {table} SET attempts = {}, available_at_ms = {}, last_error = {} WHERE id = {} AND available_at_ms = {}",
                        Self::ph(b, 1),
                        Self::ph(b, 2),
                        Self::ph(b, 3),
                        Self::ph(b, 4),
                        Self::ph(b, 5),
                    );
                    self.db
                        .exec(
                            &fail_sql,
                            syathir_orm::params![
                                next_attempts,
                                next_avail,
                                err.to_string(),
                                msg.id,
                                lease_until_ms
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

    /// Lists dead-lettered outbox messages (`attempts >= max_attempts` and never dispatched).
    pub async fn dead_letter_messages(&self, limit: u32) -> Result<Vec<OutboxMessage>> {
        use syathir_orm::{ConnectionTrait, RowExt, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let b = self.db.conn.get_database_backend();
        let sql = format!(
            "SELECT id, topic, payload_json, attempts, max_attempts, available_at_ms, dispatched_at_ms, last_error \
             FROM {table} \
             WHERE dispatched_at_ms IS NULL AND attempts >= max_attempts \
             ORDER BY available_at_ms DESC LIMIT {}",
            Self::ph(b, 1),
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![i64::from(limit.max(1))])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .map(|row| OutboxMessage {
                id: row.str("id").unwrap_or_default(),
                topic: row.str("topic").unwrap_or_default(),
                payload_json: row.str("payload_json").unwrap_or_default(),
                attempts: row.i64("attempts").unwrap_or(0) as i32,
                max_attempts: row.i64("max_attempts").unwrap_or(5) as i32,
                available_at_ms: row.i64("available_at_ms").unwrap_or(0),
                dispatched_at_ms: row.i64("dispatched_at_ms"),
                last_error: row.str("last_error"),
            })
            .collect())
    }

    /// Requeues a dead-lettered outbox message for immediate retry.
    pub async fn retry_dead_letter(&self, id: &str) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let b = self.db.conn.get_database_backend();
        let now_ms = syathir_core::current_timestamp_ms();
        let sql = format!(
            "UPDATE {table} SET attempts = 0, available_at_ms = {}, last_error = NULL \
             WHERE id = {} AND dispatched_at_ms IS NULL AND attempts >= max_attempts",
            Self::ph(b, 1),
            Self::ph(b, 2),
        );
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, id.to_string()])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    /// Deletes dispatched outbox records older than `older_than_ms`.
    pub async fn purge_dispatched(&self, older_than_ms: i64) -> Result<u64> {
        use syathir_orm::{ConnectionTrait, SqlExt};
        let table = syathir_orm::validate_sql_ident(&self.table)?;
        let b = self.db.conn.get_database_backend();
        let sql = format!(
            "DELETE FROM {table} WHERE dispatched_at_ms IS NOT NULL AND dispatched_at_ms <= {}",
            Self::ph(b, 1),
        );
        self.db
            .exec(&sql, syathir_orm::params![older_than_ms])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    /// Creates a background [`OutboxRelay`] daemon bound to this outbox.
    pub fn relay(&self) -> OutboxRelay {
        OutboxRelay::new(self.clone())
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

    #[tokio::test]
    async fn outbox_relay_daemon_handles_dlq_retry_and_graceful_shutdown() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let outbox = DatabaseOutbox::from_db(&db).max_attempts(1);
        outbox.ensure_table().await.unwrap();

        let id = outbox
            .record("invoice.sync", &json!({ "inv": 7 }))
            .await
            .unwrap();

        // Fail once -> moves straight to dead-letter since max_attempts = 1
        let rep = outbox
            .poll_and_dispatch(10, |_msg| async {
                Err(SyathirError::Internal("downstream down".into()))
            })
            .await
            .unwrap();
        assert_eq!(rep.failed_permanently, 1);
        let dlq = outbox.dead_letter_messages(10).await.unwrap();
        assert_eq!(dlq.len(), 1);
        assert_eq!(dlq[0].id, id);

        // Retry dead-letter and let OutboxRelay daemon process it then shut down
        assert!(outbox.retry_dead_letter(&id).await.unwrap());
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let tx_cell = std::sync::Arc::new(tokio::sync::Mutex::new(Some(tx)));
        let total = outbox
            .relay()
            .poll_interval(std::time::Duration::from_millis(15))
            .run_until(
                move |_msg| {
                    let tx_cell = tx_cell.clone();
                    async move {
                        if let Some(done) = tx_cell.lock().await.take() {
                            let _ = done.send(());
                        }
                        Ok(())
                    }
                },
                async {
                    let _ = rx.await;
                },
            )
            .await
            .unwrap();
        assert_eq!(total.dispatched, 1);
        assert!(outbox.dead_letter_messages(10).await.unwrap().is_empty());
    }
}
