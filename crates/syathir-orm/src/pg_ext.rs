#[cfg(feature = "postgres")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "postgres")]
use crate::db::Db;

#[cfg(feature = "postgres")]
fn validate_pg_ident(ident: &str) -> Result<&str> {
    if ident.chars().next().is_some_and(|c| c.is_ascii_digit()) {
        return Err(SyathirError::Validation(format!(
            "Invalid PostgreSQL identifier: `{ident}`"
        )));
    }
    crate::validate_sql_ident(ident)
        .map_err(|_| SyathirError::Validation(format!("Invalid PostgreSQL identifier: `{ident}`")))
}

#[cfg(feature = "postgres")]
pub fn build_copy_from_stdin_sql(
    table: &str,
    columns: &[&str],
    has_header: bool,
) -> Result<String> {
    let tbl = validate_pg_ident(table)?;
    if columns.is_empty() {
        return Err(SyathirError::Validation(
            "COPY FROM STDIN requires at least one column".into(),
        ));
    }
    let cols: Vec<&str> = columns
        .iter()
        .map(|c| validate_pg_ident(c))
        .collect::<Result<Vec<_>>>()?;
    let header_opt = if has_header { ", HEADER true" } else { "" };
    Ok(format!(
        "COPY {tbl} ({}) FROM STDIN WITH (FORMAT csv{header_opt})",
        cols.join(", ")
    ))
}

#[cfg(feature = "postgres")]
pub async fn pg_copy_csv_in(
    db: &Db,
    table: &str,
    columns: &[&str],
    csv_bytes: &[u8],
    has_header: bool,
) -> Result<u64> {
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("pg_copy_csv_in requires a PostgreSQL database connection".into())
    })?;
    let sql = build_copy_from_stdin_sql(table, columns, has_header)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    let mut copy = conn
        .copy_in_raw(&sql)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    copy.send(csv_bytes)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    let rows = copy
        .finish()
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(rows)
}

#[cfg(feature = "postgres")]
pub async fn pg_notify(db: &Db, channel: &str, payload: &str) -> Result<()> {
    let _ = validate_pg_ident(channel)?;
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("pg_notify requires a PostgreSQL database connection".into())
    })?;
    sqlx::query("SELECT pg_notify($1, $2)")
        .bind(channel)
        .bind(payload)
        .execute(pool)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(())
}

#[cfg(feature = "postgres")]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PgNotification {
    pub channel: String,
    pub payload: String,
    pub process_id: u32,
}

#[cfg(feature = "postgres")]
pub struct PgEventListener {
    inner: sqlx::postgres::PgListener,
}

#[cfg(feature = "postgres")]
impl PgEventListener {
    pub async fn connect(db: &Db) -> Result<Self> {
        let pool = db.conn.as_pg_pool().ok_or_else(|| {
            SyathirError::Config("PgEventListener requires a PostgreSQL connection".into())
        })?;
        let inner = sqlx::postgres::PgListener::connect_with(pool)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(Self { inner })
    }

    pub async fn listen(&mut self, channel: &str) -> Result<()> {
        let ch = validate_pg_ident(channel)?;
        self.inner
            .listen(ch)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    pub async fn unlisten(&mut self, channel: &str) -> Result<()> {
        let ch = validate_pg_ident(channel)?;
        self.inner
            .unlisten(ch)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    pub async fn recv(&mut self) -> Result<PgNotification> {
        let n = self
            .inner
            .recv()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(PgNotification {
            channel: n.channel().to_string(),
            payload: n.payload().to_string(),
            process_id: n.process_id(),
        })
    }
}

#[cfg(feature = "postgres")]
pub fn build_copy_to_stdout_sql(table: &str, columns: &[&str], has_header: bool) -> Result<String> {
    let tbl = validate_pg_ident(table)?;
    if columns.is_empty() {
        return Err(SyathirError::Validation(
            "COPY TO STDOUT requires at least one column".into(),
        ));
    }
    let cols: Vec<&str> = columns
        .iter()
        .map(|c| validate_pg_ident(c))
        .collect::<Result<Vec<_>>>()?;
    let header_opt = if has_header { ", HEADER true" } else { "" };
    Ok(format!(
        "COPY {tbl} ({}) TO STDOUT WITH (FORMAT csv{header_opt})",
        cols.join(", ")
    ))
}

#[cfg(feature = "postgres")]
pub const DEFAULT_PG_COPY_OUT_MAX_BYTES: usize = 64 * 1024 * 1024;

#[cfg(feature = "postgres")]
pub async fn pg_copy_csv_out(
    db: &Db,
    table: &str,
    columns: &[&str],
    has_header: bool,
) -> Result<Vec<u8>> {
    use futures_util::TryStreamExt;
    let max_bytes: usize =
        syathir_core::env_parse("PG_COPY_OUT_MAX_BYTES", DEFAULT_PG_COPY_OUT_MAX_BYTES)
            .unwrap_or(DEFAULT_PG_COPY_OUT_MAX_BYTES)
            .max(1);
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("pg_copy_csv_out requires a PostgreSQL database connection".into())
    })?;
    let sql = build_copy_to_stdout_sql(table, columns, has_header)?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    let mut stream = conn
        .copy_out_raw(&sql)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    let mut out = Vec::new();
    while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?
    {
        if out.len().saturating_add(chunk.len()) > max_bytes {
            return Err(SyathirError::Validation(format!(
                "COPY TO STDOUT output exceeds PG_COPY_OUT_MAX_BYTES limit ({max_bytes} bytes)"
            )));
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

#[cfg(feature = "postgres")]
pub fn pg_lock_key(name: &str) -> i64 {
    crate::fnv1a_i64(name)
}

#[cfg(feature = "postgres")]
#[deprecated(
    note = "Session advisory locks on a pool can acquire/unlock on different connections; use `with_pg_advisory_lock` or `acquire_pg_advisory_lock` instead."
)]
pub async fn pg_advisory_lock(db: &Db, key: i64) -> Result<()> {
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("pg_advisory_lock requires a PostgreSQL connection".into())
    })?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(key)
        .execute(pool)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(())
}

#[cfg(feature = "postgres")]
#[deprecated(
    note = "Session advisory locks on a pool can acquire/unlock on different connections; use `try_acquire_pg_advisory_lock` instead."
)]
pub async fn pg_try_advisory_lock(db: &Db, key: i64) -> Result<bool> {
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("pg_try_advisory_lock requires a PostgreSQL connection".into())
    })?;
    let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(key)
        .fetch_one(pool)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(acquired)
}

#[cfg(feature = "postgres")]
#[deprecated(
    note = "Session advisory locks on a pool can acquire/unlock on different connections; use `with_pg_advisory_lock` or `PgAdvisoryLockGuard::unlock` instead."
)]
pub async fn pg_advisory_unlock(db: &Db, key: i64) -> Result<bool> {
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("pg_advisory_unlock requires a PostgreSQL connection".into())
    })?;
    let released: bool = sqlx::query_scalar("SELECT pg_advisory_unlock($1)")
        .bind(key)
        .fetch_one(pool)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(released)
}

/// Cancel-safe RAII guard for a PostgreSQL session-level advisory lock held on a
/// dedicated pooled connection.
///
/// Call [`Self::unlock`] to release explicitly on the normal path. If the guard is
/// dropped early (due to future cancellation or panic), `Drop` spawns an async
/// `pg_advisory_unlock` on `tokio::runtime::Handle::try_current()` (or detaches
/// the connection if no runtime is active) so the pooled connection is never
/// returned with a leaked advisory lock.
#[cfg(feature = "postgres")]
pub struct PgAdvisoryLockGuard {
    conn: Option<sqlx::pool::PoolConnection<sqlx::Postgres>>,
    key: i64,
}

#[cfg(feature = "postgres")]
async fn handle_advisory_unlock_result<C, E, D, DFut>(
    conn: C,
    res: std::result::Result<bool, E>,
    detach_and_close: D,
) -> Result<bool>
where
    E: std::fmt::Display,
    D: FnOnce(C) -> DFut,
    DFut: std::future::Future<Output = ()>,
{
    match res {
        Ok(released) => Ok(released),
        Err(err) => {
            detach_and_close(conn).await;
            Err(SyathirError::Database(err.to_string()))
        }
    }
}

#[cfg(feature = "postgres")]
impl PgAdvisoryLockGuard {
    /// Explicitly release the advisory lock on the exact connection that acquired it.
    /// If unlocking fails, the connection is detached and closed so it is never returned
    /// to the pool while still holding the session advisory lock.
    pub async fn unlock(mut self) -> Result<bool> {
        let Some(mut conn) = self.conn.take() else {
            return Ok(false);
        };
        let res = sqlx::query_scalar::<_, bool>("SELECT pg_advisory_unlock($1)")
            .bind(self.key)
            .fetch_one(&mut *conn)
            .await;
        handle_advisory_unlock_result(conn, res, |c| async move {
            let pg_conn = c.detach();
            let _ = sqlx::Connection::close(pg_conn).await;
        })
        .await
    }
}

#[cfg(feature = "postgres")]
impl Drop for PgAdvisoryLockGuard {
    fn drop(&mut self) {
        if let Some(mut conn) = self.conn.take() {
            let key = self.key;
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    if let Err(err) = sqlx::query("SELECT pg_advisory_unlock($1)")
                        .bind(key)
                        .execute(&mut *conn)
                        .await
                    {
                        tracing::warn!(
                            key,
                            error = %err,
                            "Failed to release PostgreSQL advisory lock during drop cleanup; closing connection"
                        );
                        let pg_conn = conn.detach();
                        let _ = sqlx::Connection::close(pg_conn).await;
                    }
                });
            } else {
                // No active Tokio runtime; detach and close the connection so Postgres
                // immediately releases the session lock rather than leaking it into the pool.
                let _ = conn.detach();
            }
        }
    }
}

/// Acquire a PostgreSQL session-level advisory lock on a dedicated pooled connection
/// and return a cancel-safe [`PgAdvisoryLockGuard`].
#[cfg(feature = "postgres")]
pub async fn acquire_pg_advisory_lock(db: &Db, key: i64) -> Result<PgAdvisoryLockGuard> {
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("acquire_pg_advisory_lock requires a PostgreSQL connection".into())
    })?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    sqlx::query("SELECT pg_advisory_lock($1)")
        .bind(key)
        .execute(&mut *conn)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    Ok(PgAdvisoryLockGuard {
        conn: Some(conn),
        key,
    })
}

/// Non-blocking variant of [`acquire_pg_advisory_lock`] using `pg_try_advisory_lock`.
/// Returns `Ok(Some(guard))` if acquired, or `Ok(None)` if already held.
#[cfg(feature = "postgres")]
pub async fn try_acquire_pg_advisory_lock(
    db: &Db,
    key: i64,
) -> Result<Option<PgAdvisoryLockGuard>> {
    let pool = db.conn.as_pg_pool().ok_or_else(|| {
        SyathirError::Config("try_acquire_pg_advisory_lock requires a PostgreSQL connection".into())
    })?;
    let mut conn = pool
        .acquire()
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    let acquired: bool = sqlx::query_scalar("SELECT pg_try_advisory_lock($1)")
        .bind(key)
        .fetch_one(&mut *conn)
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
    if acquired {
        Ok(Some(PgAdvisoryLockGuard {
            conn: Some(conn),
            key,
        }))
    } else {
        Ok(None)
    }
}

/// Acquires a PostgreSQL session-level advisory lock on a single dedicated pooled
/// connection, executes `fut`, and unconditionally unlocks on that exact same
/// connection before returning it to the pool (cancel-safe via [`PgAdvisoryLockGuard`]).
#[cfg(feature = "postgres")]
pub async fn with_pg_advisory_lock<T, Fut>(db: &Db, key: i64, fut: Fut) -> Result<T>
where
    Fut: std::future::Future<Output = Result<T>>,
{
    let guard = acquire_pg_advisory_lock(db, key).await?;
    let res = fut.await;
    let _ = guard.unlock().await;
    res
}

#[cfg(feature = "postgres")]
pub async fn pg_advisory_xact_lock(tx: &crate::Tx, key: i64) -> Result<()> {
    crate::SqlExt::exec(tx, "SELECT pg_advisory_xact_lock($1)", crate::params![key]).await?;
    Ok(())
}

#[cfg(feature = "postgres")]
pub async fn pg_try_advisory_xact_lock(tx: &crate::Tx, key: i64) -> Result<bool> {
    let row = crate::SqlExt::query_one(
        tx,
        "SELECT pg_try_advisory_xact_lock($1) AS locked",
        crate::params![key],
    )
    .await?;
    Ok(row
        .and_then(|r| crate::RowExt::bool(&r, "locked"))
        .unwrap_or(false))
}

#[cfg(all(test, feature = "postgres"))]
mod tests {
    use super::*;

    #[test]
    fn copy_from_stdin_sql_builder_validates_identifiers() {
        let sql = build_copy_from_stdin_sql("products", &["sku", "name", "price"], true).unwrap();
        assert_eq!(
            sql,
            "COPY products (sku, name, price) FROM STDIN WITH (FORMAT csv, HEADER true)"
        );
        let out_sql = build_copy_to_stdout_sql("products", &["sku", "name"], true).unwrap();
        assert_eq!(
            out_sql,
            "COPY products (sku, name) TO STDOUT WITH (FORMAT csv, HEADER true)"
        );
        assert!(build_copy_from_stdin_sql("products; DROP TABLE users", &["sku"], false).is_err());
        assert!(build_copy_from_stdin_sql("products", &[], false).is_err());
        assert_eq!(
            pg_lock_key("payroll:2026-12"),
            pg_lock_key("payroll:2026-12")
        );
        assert_ne!(
            pg_lock_key("payroll:2026-12"),
            pg_lock_key("payroll:2026-11")
        );
    }

    #[tokio::test]
    async fn advisory_unlock_detaches_connection_only_on_error() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let detached_ok = Arc::new(AtomicBool::new(false));
        let flag = detached_ok.clone();
        let ok_res =
            handle_advisory_unlock_result((), Ok::<bool, &str>(true), move |()| async move {
                flag.store(true, Ordering::SeqCst);
            })
            .await
            .unwrap();
        assert!(ok_res);
        assert!(!detached_ok.load(Ordering::SeqCst));

        let detached_err = Arc::new(AtomicBool::new(false));
        let flag = detached_err.clone();
        let err_res = handle_advisory_unlock_result(
            (),
            Err::<bool, &str>("broken pipe"),
            move |()| async move {
                flag.store(true, Ordering::SeqCst);
            },
        )
        .await;
        assert!(err_res.is_err());
        assert!(detached_err.load(Ordering::SeqCst));
    }
}
