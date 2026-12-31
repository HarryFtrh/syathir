use serde::{Deserialize, Serialize};
#[cfg(feature = "database-queue")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "database-queue")]
pub const DEFAULT_OUTBOX_TABLE: &str = "_syathir_event_outbox";

/// `OutboxMessage` type for outbox.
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

/// Response or result type `OutboxDispatchReport` for outbox.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutboxDispatchReport {
    pub dispatched: usize,
    pub retried: usize,
    pub failed_permanently: usize,
}

/// Configuration options for `OutboxRelayConfig` in outbox.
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

/// `OutboxRelay` type for outbox.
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

/// `DatabaseOutbox` type for outbox.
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
        let raw_sql = format!(
            "INSERT INTO {table} (id, topic, payload_json, attempts, max_attempts, available_at_ms) \
             VALUES (?, ?, ?, 0, ?, ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(b, &raw_sql);
        tx.exec(
            &sql,
            syathir_orm::params![
                id.clone(),
                topic.to_string(),
                json,
                self.max_attempts,
                now_ms
            ],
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
        let raw_sql = format!(
            "INSERT INTO {table} (id, topic, payload_json, attempts, max_attempts, available_at_ms) \
             VALUES (?, ?, ?, 0, ?, ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(b, &raw_sql);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    id.clone(),
                    topic.to_string(),
                    json,
                    self.max_attempts,
                    now_ms
                ],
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

    async fn claim_pending_rows(
        &self,
        table: &str,
        backend: syathir_orm::DatabaseBackend,
        now_ms: i64,
        lease_until_ms: i64,
        limit: u32,
    ) -> Result<Vec<syathir_orm::QueryResult>> {
        use syathir_orm::{RowExt, SqlExt};
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let lock_clause = match backend {
            syathir_orm::DatabaseBackend::Postgres | syathir_orm::DatabaseBackend::MySql => {
                " FOR UPDATE SKIP LOCKED"
            }
            _ => "",
        };
        let raw_fetch = format!(
            "SELECT id, topic, payload_json, attempts, max_attempts, available_at_ms, dispatched_at_ms, last_error \
             FROM {table} \
             WHERE dispatched_at_ms IS NULL AND attempts < max_attempts AND available_at_ms <= ? \
             ORDER BY available_at_ms ASC LIMIT ?{lock_clause}"
        );
        let fetch_sql = syathir_orm::rewrite_placeholders(backend, &raw_fetch);
        let rows = tx
            .query_all(
                &fetch_sql,
                syathir_orm::params![now_ms, i64::from(limit.max(1))],
            )
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let mut keyed_rows: std::collections::VecDeque<(String, syathir_orm::QueryResult)> =
            std::collections::VecDeque::with_capacity(rows.len());
        for row in rows {
            if let Some(id) = row.str("id") {
                keyed_rows.push_back((id, row));
            }
        }
        let mut claimed_rows = Vec::with_capacity(keyed_rows.len());
        while !keyed_rows.is_empty() {
            let take_n = keyed_rows.len().min(250);
            let chunk: Vec<(String, syathir_orm::QueryResult)> =
                keyed_rows.drain(..take_n).collect();
            let in_ph = vec!["?"; chunk.len()].join(", ");
            let raw_claim = format!(
                "UPDATE {table} SET available_at_ms = ? \
                 WHERE id IN ({in_ph}) AND dispatched_at_ms IS NULL AND attempts < max_attempts AND available_at_ms <= ?"
            );
            let claim_sql = syathir_orm::rewrite_placeholders(backend, &raw_claim);
            let mut vals = Vec::with_capacity(chunk.len() + 2);
            vals.push(syathir_orm::Value::from(lease_until_ms));
            for (id, _) in &chunk {
                vals.push(syathir_orm::Value::from(id.clone()));
            }
            vals.push(syathir_orm::Value::from(now_ms));
            let affected = tx
                .exec(&claim_sql, vals)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            if affected as usize == chunk.len() {
                for (_, row) in chunk {
                    claimed_rows.push(row);
                }
            } else if affected > 0 {
                // Partial claim (e.g. without FOR UPDATE SKIP LOCKED): select exact rows whose lease matches.
                let raw_check =
                    format!("SELECT id FROM {table} WHERE id IN ({in_ph}) AND available_at_ms = ?");
                let check_sql = syathir_orm::rewrite_placeholders(backend, &raw_check);
                let mut cvals = Vec::with_capacity(chunk.len() + 1);
                for (id, _) in &chunk {
                    cvals.push(syathir_orm::Value::from(id.clone()));
                }
                cvals.push(syathir_orm::Value::from(lease_until_ms));
                let ok_rows = tx
                    .query_all(&check_sql, cvals)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                let ok_ids: std::collections::HashSet<String> =
                    ok_rows.into_iter().filter_map(|r| r.str("id")).collect();
                for (id, row) in chunk {
                    if ok_ids.contains(&id) {
                        claimed_rows.push(row);
                    }
                }
            }
        }
        tx.commit()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(claimed_rows)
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
        let claimed_rows = self
            .claim_pending_rows(table, b, now_ms, lease_until_ms, limit)
            .await?;

        let base = base_backoff_ms.max(10);
        let cap = max_backoff_ms.max(base);
        let renew_threshold_ms = self.lease_ms / 2;
        let raw_renew = format!(
            "UPDATE {table} SET available_at_ms = ? WHERE id = ? AND dispatched_at_ms IS NULL AND available_at_ms = ?"
        );
        let renew_sql = syathir_orm::rewrite_placeholders(b, &raw_renew).into_owned();
        let raw_bump_attempt = format!(
            "UPDATE {table} SET attempts = attempts + 1 WHERE id = ? AND dispatched_at_ms IS NULL AND available_at_ms = ?"
        );
        let bump_attempt_sql = syathir_orm::rewrite_placeholders(b, &raw_bump_attempt).into_owned();
        let mut report = OutboxDispatchReport::default();
        for row in claimed_rows {
            let mut msg = OutboxMessage {
                id: row.str("id").unwrap_or_default(),
                topic: row.str("topic").unwrap_or_default(),
                payload_json: row.str("payload_json").unwrap_or_default(),
                attempts: row.i64("attempts").unwrap_or(0) as i32,
                max_attempts: row.i64("max_attempts").unwrap_or(5) as i32,
                available_at_ms: row.i64("available_at_ms").unwrap_or(0),
                dispatched_at_ms: row.i64("dispatched_at_ms"),
                last_error: row.str("last_error"),
            };

            let row_now_ms = syathir_core::current_timestamp_ms();
            let remaining_ms = lease_until_ms.saturating_sub(row_now_ms);
            let row_lease_until_ms = if remaining_ms <= 0 {
                tracing::warn!(
                    id = %msg.id,
                    topic = %msg.topic,
                    lease_until_ms,
                    "Outbox batch lease budget exhausted; stopping remaining rows for next poll"
                );
                break;
            } else if remaining_ms <= renew_threshold_ms {
                let renewed_until_ms = row_now_ms.saturating_add(self.lease_ms);
                let affected = self
                    .db
                    .exec(
                        &renew_sql,
                        syathir_orm::params![renewed_until_ms, msg.id.clone(), lease_until_ms],
                    )
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                if affected == 0 {
                    tracing::warn!(
                        id = %msg.id,
                        topic = %msg.topic,
                        lease_until_ms,
                        "Outbox lease expired or reclaimed before row renewal"
                    );
                    continue;
                }
                renewed_until_ms
            } else {
                lease_until_ms
            };

            let bumped = self
                .db
                .exec(
                    &bump_attempt_sql,
                    syathir_orm::params![msg.id.clone(), row_lease_until_ms],
                )
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            if bumped == 0 {
                tracing::warn!(
                    id = %msg.id,
                    topic = %msg.topic,
                    lease_until_ms = row_lease_until_ms,
                    "Outbox lease expired or reclaimed before attempt increment"
                );
                continue;
            }
            msg.attempts = msg.attempts.saturating_add(1);
            msg.available_at_ms = row_lease_until_ms;

            let (hb_stop_tx, mut hb_stop_rx) = tokio::sync::oneshot::channel::<()>();
            let (lease_lost_tx, lease_lost_rx) = tokio::sync::oneshot::channel::<()>();
            let hb_db = self.db.clone();
            let hb_renew_sql = renew_sql.clone();
            let hb_id = msg.id.clone();
            let hb_lease_ms = self.lease_ms;
            let hb_interval = std::time::Duration::from_millis((self.lease_ms / 2).max(100) as u64);
            let hb_handle = tokio::spawn(async move {
                let mut cur_lease = row_lease_until_ms;
                loop {
                    tokio::select! {
                        biased;
                        _ = &mut hb_stop_rx => break,
                        _ = tokio::time::sleep(hb_interval) => {
                            let next = syathir_core::current_timestamp_ms().saturating_add(hb_lease_ms);
                            if next <= cur_lease {
                                continue;
                            }
                            match hb_db
                                .exec(
                                    &hb_renew_sql,
                                    syathir_orm::params![next, hb_id.clone(), cur_lease],
                                )
                                .await
                            {
                                Ok(affected) if affected > 0 => {
                                    cur_lease = next;
                                }
                                Ok(_) => {
                                    tracing::warn!(
                                        id = %hb_id,
                                        lease_until_ms = cur_lease,
                                        "Outbox mid-handler lease lost; aborting in-flight handler"
                                    );
                                    let _ = lease_lost_tx.send(());
                                    break;
                                }
                                Err(e) => {
                                    tracing::warn!(
                                        id = %hb_id,
                                        error = %e,
                                        "Outbox mid-handler lease renewal failed"
                                    );
                                }
                            }
                        }
                    }
                }
                cur_lease
            });

            let handler_fut = crate::retry::CatchUnwindFuture(std::pin::pin!(async {
                handler(msg.clone()).await
            }));
            let maybe_outcome: Option<Result<()>> = tokio::select! {
                biased;
                Ok(()) = lease_lost_rx => None,
                res = handler_fut => Some(match res {
                    Ok(r) => r,
                    Err(panic_payload) => Err(SyathirError::Internal(
                        crate::retry::format_panic_payload(
                            &*panic_payload,
                            &format!("Outbox handler for topic '{}'", msg.topic),
                        ),
                    )),
                }),
            };

            let _ = hb_stop_tx.send(());
            let active_lease_until_ms = hb_handle.await.unwrap_or(row_lease_until_ms);

            let Some(outcome) = maybe_outcome else {
                continue;
            };

            match outcome {
                Ok(()) => {
                    let raw_done = format!(
                        "UPDATE {table} SET dispatched_at_ms = ? WHERE id = ? AND available_at_ms = ?"
                    );
                    let done_sql = syathir_orm::rewrite_placeholders(b, &raw_done);
                    let affected = self
                        .db
                        .exec(
                            &done_sql,
                            syathir_orm::params![
                                syathir_core::current_timestamp_ms(),
                                msg.id.clone(),
                                active_lease_until_ms
                            ],
                        )
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    if affected == 0 {
                        tracing::warn!(
                            id = %msg.id,
                            topic = %msg.topic,
                            lease_until_ms = active_lease_until_ms,
                            "Outbox lease expired or reclaimed before status update"
                        );
                    } else {
                        report.dispatched += 1;
                    }
                }
                Err(err) => {
                    let current_attempts = msg.attempts;
                    let exp = 1i64 << (current_attempts.max(0) as u32).min(10);
                    let backoff_ms = base.saturating_mul(exp).min(cap);
                    let next_avail =
                        syathir_core::current_timestamp_ms().saturating_add(backoff_ms);
                    let raw_fail = format!(
                        "UPDATE {table} SET available_at_ms = ?, last_error = ? WHERE id = ? AND available_at_ms = ?"
                    );
                    let fail_sql = syathir_orm::rewrite_placeholders(b, &raw_fail);
                    let affected = self
                        .db
                        .exec(
                            &fail_sql,
                            syathir_orm::params![
                                next_avail,
                                err.to_string(),
                                msg.id.clone(),
                                active_lease_until_ms
                            ],
                        )
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    if affected == 0 {
                        tracing::warn!(
                            id = %msg.id,
                            topic = %msg.topic,
                            lease_until_ms = active_lease_until_ms,
                            "Outbox lease expired or reclaimed before status update"
                        );
                    } else if current_attempts >= msg.max_attempts {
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
        let raw_sql = format!(
            "SELECT id, topic, payload_json, attempts, max_attempts, available_at_ms, dispatched_at_ms, last_error \
             FROM {table} \
             WHERE dispatched_at_ms IS NULL AND attempts >= max_attempts \
             ORDER BY available_at_ms DESC LIMIT ?"
        );
        let sql = syathir_orm::rewrite_placeholders(b, &raw_sql);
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
        let raw_sql = format!(
            "UPDATE {table} SET attempts = 0, available_at_ms = ?, last_error = NULL \
             WHERE id = ? AND dispatched_at_ms IS NULL AND attempts >= max_attempts"
        );
        let sql = syathir_orm::rewrite_placeholders(b, &raw_sql);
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
        let raw_sql = format!(
            "DELETE FROM {table} WHERE dispatched_at_ms IS NOT NULL AND dispatched_at_ms <= ?"
        );
        let sql = syathir_orm::rewrite_placeholders(b, &raw_sql);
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

    #[tokio::test]
    async fn outbox_relay_catches_handler_panic_and_marks_row_for_retry() {
        use syathir_orm::{RowExt, SqlExt};

        let db = syathir_orm::Db::memory().await.unwrap();
        let outbox = DatabaseOutbox::from_db(&db).max_attempts(3);
        outbox.ensure_table().await.unwrap();

        let boom_id = outbox
            .record("order.boom", &json!({ "id": 1 }))
            .await
            .unwrap();
        let _ok_id = outbox
            .record("order.ok", &json!({ "id": 2 }))
            .await
            .unwrap();

        let seen_boom = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let seen_ok = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (tx, rx) = tokio::sync::oneshot::channel::<()>();
        let tx_cell = std::sync::Arc::new(tokio::sync::Mutex::new(Some(tx)));
        let sb = seen_boom.clone();
        let so = seen_ok.clone();
        let total = outbox
            .relay()
            .poll_interval(std::time::Duration::from_millis(15))
            .run_until(
                move |msg| {
                    let tx_cell = tx_cell.clone();
                    let sb = sb.clone();
                    let so = so.clone();
                    async move {
                        if msg.topic == "order.boom" {
                            sb.store(true, std::sync::atomic::Ordering::SeqCst);
                            if so.load(std::sync::atomic::Ordering::SeqCst) {
                                if let Some(done) = tx_cell.lock().await.take() {
                                    let _ = done.send(());
                                }
                            }
                            panic!("handler exploded");
                        }
                        so.store(true, std::sync::atomic::Ordering::SeqCst);
                        if sb.load(std::sync::atomic::Ordering::SeqCst) {
                            if let Some(done) = tx_cell.lock().await.take() {
                                let _ = done.send(());
                            }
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
        assert_eq!(total.retried, 1);
        assert_eq!(total.failed_permanently, 0);

        let row = db
            .query_one(
                &format!(
                    "SELECT attempts, last_error, dispatched_at_ms FROM {DEFAULT_OUTBOX_TABLE} WHERE id = $1"
                ),
                syathir_orm::params![boom_id],
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(row.i64("attempts"), Some(1));
        assert!(row.i64("dispatched_at_ms").is_none());
        let err = row.str("last_error").unwrap_or_default();
        assert!(err.contains("panicked"), "unexpected last_error: {err}");
    }

    #[tokio::test]
    async fn outbox_renews_row_lease_and_stops_when_budget_exhausted() {
        use syathir_orm::{RowExt, SqlExt};

        // Part 1: row 1 consumes > half the 1000ms lease, so row 2 renews its lease before running.
        let db = syathir_orm::Db::memory().await.unwrap();
        let outbox = DatabaseOutbox::from_db(&db).with_lease_ms(1_000);
        outbox.ensure_table().await.unwrap();
        let id1 = outbox.record("t.one", &json!({ "n": 1 })).await.unwrap();
        let id2 = outbox.record("t.two", &json!({ "n": 2 })).await.unwrap();

        let first = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
        let first_c = first.clone();
        let leases = std::sync::Arc::new(tokio::sync::Mutex::new(Vec::<(String, i64)>::new()));
        let leases_c = leases.clone();
        let db_c = db.clone();
        let report = outbox
            .poll_and_dispatch(10, move |msg| {
                let leases = leases_c.clone();
                let db = db_c.clone();
                let first = first_c.clone();
                async move {
                    let row = db
                        .query_one(
                            &format!(
                                "SELECT available_at_ms FROM {DEFAULT_OUTBOX_TABLE} WHERE id = $1"
                            ),
                            syathir_orm::params![msg.id.clone()],
                        )
                        .await
                        .unwrap()
                        .unwrap();
                    leases
                        .lock()
                        .await
                        .push((msg.id.clone(), row.i64("available_at_ms").unwrap()));
                    if first.swap(false, std::sync::atomic::Ordering::SeqCst) {
                        tokio::time::sleep(std::time::Duration::from_millis(650)).await;
                    } else {
                        tokio::time::sleep(std::time::Duration::from_millis(500)).await;
                    }
                    Ok(())
                }
            })
            .await
            .unwrap();
        assert_eq!(report.dispatched, 2);
        let captured = leases.lock().await;
        assert_eq!(captured.len(), 2);
        assert!(captured.iter().any(|(id, _)| id == &id1));
        assert!(captured.iter().any(|(id, _)| id == &id2));
        assert!(
            captured[1].1 > captured[0].1,
            "expected row 2 lease {} to be renewed past initial batch lease {}",
            captured[1].1,
            captured[0].1
        );

        // Part 2: row 1 exhausts the full 1000ms lease, so row 2 is left for the next poll.
        let db2 = syathir_orm::Db::memory().await.unwrap();
        let outbox2 = DatabaseOutbox::from_db(&db2).with_lease_ms(1_000);
        outbox2.ensure_table().await.unwrap();
        outbox2.record("t.slow", &json!({ "n": 1 })).await.unwrap();
        outbox2.record("t.next", &json!({ "n": 2 })).await.unwrap();

        let handled = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let handled_c = handled.clone();
        let rep2 = outbox2
            .poll_and_dispatch(10, move |_msg| {
                let handled = handled_c.clone();
                async move {
                    handled.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;
                    Ok(())
                }
            })
            .await
            .unwrap();
        assert_eq!(handled.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(rep2.dispatched, 1);
        assert_eq!(outbox2.pending_count().await.unwrap(), 1);
    }
}
