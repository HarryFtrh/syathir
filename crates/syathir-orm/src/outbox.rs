use crate::db::{Backend, Db};
use crate::driver::{ConnectionTrait, Statement};
use crate::row_ext::RowExt;
use crate::sql::{IntoParam, Tx};
use chrono::{Duration as ChronoDuration, Utc};
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

/// A single domain/integration event stored atomically in `syathir_outbox`.
#[deprecated(
    since = "3.1.0",
    note = "Use `syathir_services::event::outbox` (`OutboxEvent` / `DatabaseOutbox`) instead."
)]
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutboxMessage {
    pub id: i64,
    pub topic: String,
    pub aggregate_id: String,
    pub payload: serde_json::Value,
    pub attempts: i32,
    pub max_attempts: i32,
    pub last_error: Option<String>,
    pub created_at: String,
}

/// Summary returned by [`Outbox::relay_once`].
#[deprecated(
    since = "3.1.0",
    note = "Use `syathir_services::event::outbox` instead."
)]
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct OutboxRelayReport {
    pub published: u64,
    pub failed: u64,
}

/// Transactional Outbox Pattern helper (`syathir_outbox`).
///
/// Write business rows AND outbox events inside the **same** database transaction (`&Tx`),
/// eliminating dual-write bugs between your database and message brokers / gRPC / webhooks.
#[deprecated(
    since = "3.1.0",
    note = "Use `syathir_services::event::outbox::DatabaseOutbox` instead."
)]
pub struct Outbox;

const DEFAULT_CLAIM_LEASE_SECS: i64 = 30;

#[allow(deprecated)]
impl Outbox {
    /// Ensure the `syathir_outbox` table and pending index exist (idempotent).
    pub async fn ensure_table(db: &Db) -> Result<()> {
        let ddl = match db.backend() {
            Backend::Postgres => {
                "CREATE TABLE IF NOT EXISTS syathir_outbox (
                    id BIGSERIAL PRIMARY KEY,
                    topic TEXT NOT NULL,
                    aggregate_id TEXT NOT NULL,
                    payload TEXT NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    max_attempts INTEGER NOT NULL DEFAULT 10,
                    available_at TEXT NOT NULL,
                    published_at TEXT,
                    last_error TEXT,
                    created_at TEXT NOT NULL
                )"
            }
            Backend::Sqlite => {
                "CREATE TABLE IF NOT EXISTS syathir_outbox (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    topic TEXT NOT NULL,
                    aggregate_id TEXT NOT NULL,
                    payload TEXT NOT NULL,
                    attempts INTEGER NOT NULL DEFAULT 0,
                    max_attempts INTEGER NOT NULL DEFAULT 10,
                    available_at TEXT NOT NULL,
                    published_at TEXT,
                    last_error TEXT,
                    created_at TEXT NOT NULL
                )"
            }
            Backend::MySql => {
                "CREATE TABLE IF NOT EXISTS syathir_outbox (
                    id BIGINT AUTO_INCREMENT PRIMARY KEY,
                    topic VARCHAR(255) NOT NULL,
                    aggregate_id VARCHAR(255) NOT NULL,
                    payload LONGTEXT NOT NULL,
                    attempts INT NOT NULL DEFAULT 0,
                    max_attempts INT NOT NULL DEFAULT 10,
                    available_at VARCHAR(64) NOT NULL,
                    published_at VARCHAR(64) NULL,
                    last_error TEXT NULL,
                    created_at VARCHAR(64) NOT NULL
                )"
            }
        };
        db.conn
            .execute_unprepared(ddl)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let idx = match db.backend() {
            Backend::Postgres => {
                "CREATE INDEX IF NOT EXISTS idx_syathir_outbox_pending ON syathir_outbox (available_at, id) WHERE published_at IS NULL"
            }
            Backend::Sqlite => {
                "CREATE INDEX IF NOT EXISTS idx_syathir_outbox_pending ON syathir_outbox (published_at, available_at, id)"
            }
            Backend::MySql => {
                "CREATE INDEX idx_syathir_outbox_pending ON syathir_outbox (published_at, available_at, id)"
            }
        };
        let _ = db.conn.execute_unprepared(idx).await;
        Ok(())
    }

    /// Atomically enqueue an event inside an active database transaction (`&Tx`).
    ///
    /// If the surrounding transaction rolls back, the outbox event is rolled back too.
    pub async fn enqueue<T: Serialize>(
        tx: &Tx,
        topic: &str,
        aggregate_id: &str,
        payload: &T,
    ) -> Result<i64> {
        Self::enqueue_with_max_attempts(tx, topic, aggregate_id, payload, 10).await
    }

    /// Atomically enqueue an event inside `&Tx` with a custom `max_attempts` retry limit.
    pub async fn enqueue_with_max_attempts<T: Serialize>(
        tx: &Tx,
        topic: &str,
        aggregate_id: &str,
        payload: &T,
        max_attempts: i32,
    ) -> Result<i64> {
        if topic.trim().is_empty() {
            return Err(SyathirError::Validation(
                "Outbox topic cannot be empty".into(),
            ));
        }
        let payload_str = serde_json::to_string(payload)
            .map_err(|e| SyathirError::Validation(format!("Invalid outbox payload: {e}")))?;
        let now = Utc::now().to_rfc3339();
        tx.table("syathir_outbox")
            .insert_returning_id(
                &[
                    ("topic", topic.into_param()),
                    ("aggregate_id", aggregate_id.into_param()),
                    ("payload", payload_str.into_param()),
                    ("attempts", 0i32.into_param()),
                    ("max_attempts", max_attempts.max(1).into_param()),
                    ("available_at", now.clone().into_param()),
                    ("created_at", now.into_param()),
                ],
                "id",
            )
            .await
    }

    /// Claim up to `limit` due, unpublished outbox rows inside a transaction.
    ///
    /// Uses `FOR UPDATE SKIP LOCKED` on PostgreSQL/MySQL so concurrent relay workers never double-claim.
    pub async fn claim_batch(tx: &Tx, limit: u64) -> Result<Vec<OutboxMessage>> {
        let now = Utc::now().to_rfc3339();
        let rows = tx
            .table("syathir_outbox")
            .where_null("published_at")
            .where_lte("available_at", now)
            .where_column("attempts", "<", "max_attempts")
            .order_asc("id")
            .limit(limit.max(1))
            .for_update_skip_locked()
            .rows()
            .await?;

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let payload_raw = r.str("payload").unwrap_or_else(|| "null".to_string());
            let payload: serde_json::Value = serde_json::from_str(&payload_raw)
                .unwrap_or(serde_json::Value::String(payload_raw));
            out.push(OutboxMessage {
                id: r.i64("id").unwrap_or(0),
                topic: r.str("topic").unwrap_or_default(),
                aggregate_id: r.str("aggregate_id").unwrap_or_default(),
                payload,
                attempts: r.i32("attempts").unwrap_or(0),
                max_attempts: r.i32("max_attempts").unwrap_or(10),
                last_error: r.str("last_error"),
                created_at: r.str("created_at").unwrap_or_default(),
            });
        }
        Ok(out)
    }

    /// Mark an outbox message as successfully published.
    pub async fn mark_published(tx: &Tx, id: i64) -> Result<()> {
        let now = Utc::now().to_rfc3339();
        tx.table("syathir_outbox")
            .where_eq("id", id)
            .update(&[("published_at", now.into_param())])
            .await?;
        Ok(())
    }

    /// Record a failed delivery attempt and schedule the next retry after `retry_after_secs`.
    pub async fn mark_failed(tx: &Tx, id: i64, error: &str, retry_after_secs: i64) -> Result<()> {
        let next = (Utc::now() + ChronoDuration::seconds(retry_after_secs.max(1))).to_rfc3339();
        let backend = tx.0.get_database_backend();
        let p1 = crate::sql_placeholder(backend, 1);
        let p2 = crate::sql_placeholder(backend, 2);
        let p3 = crate::sql_placeholder(backend, 3);
        let sql = format!(
            "UPDATE syathir_outbox SET attempts = attempts + 1, last_error = {p1}, available_at = {p2} WHERE id = {p3}"
        );
        tx.0.execute(Statement::from_sql_and_values(
            backend,
            sql,
            vec![error.into_param(), next.into_param(), id.into_param()],
        ))
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    async fn claim_and_lease_batch(
        tx: &Tx,
        limit: u64,
        lease_secs: i64,
    ) -> Result<Vec<(OutboxMessage, String)>> {
        let now_dt = Utc::now();
        let now = now_dt.to_rfc3339();
        let lease_until = (now_dt + ChronoDuration::seconds(lease_secs.max(1))).to_rfc3339();
        let rows = tx
            .table("syathir_outbox")
            .where_null("published_at")
            .where_lte("available_at", now.clone())
            .where_column("attempts", "<", "max_attempts")
            .order_asc("id")
            .limit(limit.max(1))
            .for_update_skip_locked()
            .rows()
            .await?;

        let backend = tx.0.get_database_backend();
        let p1 = crate::sql_placeholder(backend, 1);
        let p2 = crate::sql_placeholder(backend, 2);
        let p3 = crate::sql_placeholder(backend, 3);
        let lease_sql = format!(
            "UPDATE syathir_outbox SET available_at = {p1} WHERE id = {p2} AND published_at IS NULL AND available_at <= {p3}"
        );

        let mut out = Vec::with_capacity(rows.len());
        for r in rows {
            let id = r.i64("id").unwrap_or(0);
            let res =
                tx.0.execute(Statement::from_sql_and_values(
                    backend,
                    lease_sql.clone(),
                    vec![
                        lease_until.clone().into_param(),
                        id.into_param(),
                        now.clone().into_param(),
                    ],
                ))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            if res.rows_affected() == 0 {
                continue;
            }
            let payload_raw = r.str("payload").unwrap_or_else(|| "null".to_string());
            let payload: serde_json::Value = serde_json::from_str(&payload_raw)
                .unwrap_or(serde_json::Value::String(payload_raw));
            out.push((
                OutboxMessage {
                    id,
                    topic: r.str("topic").unwrap_or_default(),
                    aggregate_id: r.str("aggregate_id").unwrap_or_default(),
                    payload,
                    attempts: r.i32("attempts").unwrap_or(0),
                    max_attempts: r.i32("max_attempts").unwrap_or(10),
                    last_error: r.str("last_error"),
                    created_at: r.str("created_at").unwrap_or_default(),
                },
                lease_until.clone(),
            ));
        }
        Ok(out)
    }

    /// Run one relay cycle without holding a database transaction across handler calls:
    /// 1. Claim and lease due messages in a short transaction and commit.
    /// 2. Pass each claimed message to `handler` with no DB transaction held.
    /// 3. Mark published or failed (with exponential backoff) in a short lease-guarded transaction.
    pub async fn relay_once<F, Fut>(
        db: &Db,
        batch_size: u64,
        mut handler: F,
    ) -> Result<OutboxRelayReport>
    where
        F: FnMut(OutboxMessage) -> Fut,
        Fut: std::future::Future<Output = Result<()>>,
    {
        let claim_tx = db.begin().await?;
        let batch = match Self::claim_and_lease_batch(
            &claim_tx,
            batch_size,
            DEFAULT_CLAIM_LEASE_SECS,
        )
        .await
        {
            Ok(b) => b,
            Err(err) => {
                let _ = claim_tx.rollback().await;
                return Err(err);
            }
        };
        claim_tx.commit().await?;

        let mut report = OutboxRelayReport::default();
        for (msg, lease_until) in batch {
            let id = msg.id;
            let next_backoff_secs = 2i64.saturating_pow((msg.attempts.max(0) as u32).min(8)) * 5;
            let dispatch_res = handler(msg).await;

            let mark_tx = db.begin().await?;
            let backend = mark_tx.0.get_database_backend();
            let mark_res = match dispatch_res {
                Ok(()) => {
                    let now = Utc::now().to_rfc3339();
                    let p1 = crate::sql_placeholder(backend, 1);
                    let p2 = crate::sql_placeholder(backend, 2);
                    let p3 = crate::sql_placeholder(backend, 3);
                    let sql = format!(
                        "UPDATE syathir_outbox SET published_at = {p1} WHERE id = {p2} AND published_at IS NULL AND available_at = {p3}"
                    );
                    mark_tx
                        .0
                        .execute(Statement::from_sql_and_values(
                            backend,
                            sql,
                            vec![now.into_param(), id.into_param(), lease_until.into_param()],
                        ))
                        .await
                        .map(|r| (true, r.rows_affected()))
                        .map_err(|e| SyathirError::Database(e.to_string()))
                }
                Err(err) => {
                    let next = (Utc::now() + ChronoDuration::seconds(next_backoff_secs.max(1)))
                        .to_rfc3339();
                    let p1 = crate::sql_placeholder(backend, 1);
                    let p2 = crate::sql_placeholder(backend, 2);
                    let p3 = crate::sql_placeholder(backend, 3);
                    let p4 = crate::sql_placeholder(backend, 4);
                    let sql = format!(
                        "UPDATE syathir_outbox SET attempts = attempts + 1, last_error = {p1}, available_at = {p2} WHERE id = {p3} AND published_at IS NULL AND available_at = {p4}"
                    );
                    mark_tx
                        .0
                        .execute(Statement::from_sql_and_values(
                            backend,
                            sql,
                            vec![
                                err.to_string().into_param(),
                                next.into_param(),
                                id.into_param(),
                                lease_until.into_param(),
                            ],
                        ))
                        .await
                        .map(|r| (false, r.rows_affected()))
                        .map_err(|e| SyathirError::Database(e.to_string()))
                }
            };
            match mark_res {
                Ok((is_published, affected)) => {
                    mark_tx.commit().await?;
                    if affected == 0 {
                        tracing::warn!(
                            id,
                            "Outbox lease expired or row already updated before mark"
                        );
                    } else if is_published {
                        report.published += 1;
                    } else {
                        report.failed += 1;
                    }
                }
                Err(err) => {
                    let _ = mark_tx.rollback().await;
                    return Err(err);
                }
            }
        }
        Ok(report)
    }
}

#[cfg(all(test, feature = "sqlite"))]
#[allow(deprecated)]
mod tests {
    use super::*;
    use serde_json::json;

    #[tokio::test]
    async fn outbox_is_atomic_with_tx_and_relays_with_retry() {
        let db = Db::memory().await.unwrap();
        Outbox::ensure_table(&db).await.unwrap();

        // Rolled-back transaction must NOT leave an outbox row.
        let rolled = db.begin().await.unwrap();
        Outbox::enqueue(
            &rolled,
            "orders.paid",
            "ord_rollback",
            &json!({"total": 100}),
        )
        .await
        .unwrap();
        rolled.rollback().await.unwrap();

        let empty = Outbox::relay_once(&db, 10, |_m| async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(
            empty,
            OutboxRelayReport {
                published: 0,
                failed: 0
            }
        );

        // Committed transaction enqueues 2 messages.
        let tx = db.begin().await.unwrap();
        let id1 = Outbox::enqueue(&tx, "orders.paid", "ord_1", &json!({"total": 50000}))
            .await
            .unwrap();
        let id2 = Outbox::enqueue(&tx, "orders.paid", "ord_2", &json!({"total": 75000}))
            .await
            .unwrap();
        tx.commit().await.unwrap();
        assert!(id1 > 0 && id2 > id1);

        // First relay: ord_1 succeeds, ord_2 fails (scheduled for retry).
        let report = Outbox::relay_once(&db, 10, |msg| async move {
            if msg.aggregate_id == "ord_1" {
                Ok(())
            } else {
                Err(SyathirError::Internal("broker offline".into()))
            }
        })
        .await
        .unwrap();
        assert_eq!(
            report,
            OutboxRelayReport {
                published: 1,
                failed: 1
            }
        );

        // Immediate second relay claims 0 rows because ord_2 is in backoff window.
        let second = Outbox::relay_once(&db, 10, |_m| async { Ok(()) })
            .await
            .unwrap();
        assert_eq!(
            second,
            OutboxRelayReport {
                published: 0,
                failed: 0
            }
        );
    }

    #[tokio::test]
    async fn relay_once_does_not_hold_tx_across_handler() {
        let db = Db::memory().await.unwrap();
        Outbox::ensure_table(&db).await.unwrap();

        let tx = db.begin().await.unwrap();
        Outbox::enqueue(
            &tx,
            "orders.created",
            "ord_nonblocking",
            &json!({"ok": true}),
        )
        .await
        .unwrap();
        tx.commit().await.unwrap();

        // SQLite :memory: has pool size 1; if relay_once held a tx across handler(),
        // acquiring a new tx inside handler() would deadlock and time out.
        let db_for_handler = db.clone();
        let report = tokio::time::timeout(
            std::time::Duration::from_secs(5),
            Outbox::relay_once(&db, 10, move |_msg| {
                let db_c = db_for_handler.clone();
                async move {
                    let inner_tx = db_c.begin().await?;
                    // While leased, another relay worker must not double-claim the row.
                    let pending = Outbox::claim_batch(&inner_tx, 10).await?;
                    assert!(pending.is_empty(), "leased message must not be re-claimed");
                    inner_tx.commit().await?;
                    Ok(())
                }
            }),
        )
        .await
        .expect("relay_once must not hold a transaction across handler calls")
        .unwrap();

        assert_eq!(
            report,
            OutboxRelayReport {
                published: 1,
                failed: 0
            }
        );
    }
}
