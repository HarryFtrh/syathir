//! PostgreSQL-specific enterprise primitives:
//! - Bulk ingest via `COPY <table> (<cols>) FROM STDIN` (10–50x faster than batch `INSERT`)
//! - Real-time `LISTEN` / `NOTIFY` (`PgEventListener` & `pg_notify`) without requiring Redis

#[cfg(feature = "postgres")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "postgres")]
use crate::db::Db;

#[cfg(feature = "postgres")]
fn validate_pg_ident(ident: &str) -> Result<&str> {
    if ident.is_empty()
        || !ident
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        || ident.chars().next().is_some_and(|c| c.is_ascii_digit())
    {
        return Err(SyathirError::Validation(format!(
            "Invalid PostgreSQL identifier: `{ident}`"
        )));
    }
    Ok(ident)
}

/// Build a safe `COPY table (col1, col2) FROM STDIN WITH (FORMAT csv)` SQL statement.
#[cfg(feature = "postgres")]
pub fn build_copy_from_stdin_sql(table: &str, columns: &[&str], has_header: bool) -> Result<String> {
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

/// Stream CSV bytes directly into PostgreSQL via `COPY ... FROM STDIN` (10–50x faster than `INSERT`).
/// Returns the number of rows ingested.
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

/// Emit a PostgreSQL `NOTIFY <channel>, <payload>` signal (parameterized via `pg_notify`).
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

/// Received PostgreSQL `LISTEN`/`NOTIFY` message.
#[cfg(feature = "postgres")]
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct PgNotification {
    pub channel: String,
    pub payload: String,
    pub process_id: u32,
}

/// Real-time PostgreSQL `LISTEN`/`NOTIFY` subscriber backed directly by `sqlx::postgres::PgListener`.
#[cfg(feature = "postgres")]
pub struct PgEventListener {
    inner: sqlx::postgres::PgListener,
}

#[cfg(feature = "postgres")]
impl PgEventListener {
    /// Connect a dedicated listener to the PostgreSQL pool on `db`.
    pub async fn connect(db: &Db) -> Result<Self> {
        let pool = db.conn.as_pg_pool().ok_or_else(|| {
            SyathirError::Config("PgEventListener requires a PostgreSQL connection".into())
        })?;
        let inner = sqlx::postgres::PgListener::connect_with(pool)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(Self { inner })
    }

    /// Subscribe to notifications on `channel`.
    pub async fn listen(&mut self, channel: &str) -> Result<()> {
        let ch = validate_pg_ident(channel)?;
        self.inner
            .listen(ch)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    /// Unsubscribe from `channel`.
    pub async fn unlisten(&mut self, channel: &str) -> Result<()> {
        let ch = validate_pg_ident(channel)?;
        self.inner
            .unlisten(ch)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))
    }

    /// Wait for the next notification on any listened channel.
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
        assert!(build_copy_from_stdin_sql("products; DROP TABLE users", &["sku"], false).is_err());
        assert!(build_copy_from_stdin_sql("products", &[], false).is_err());
    }
}
