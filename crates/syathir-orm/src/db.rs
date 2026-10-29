//! Database drivers via SeaORM / sqlx.
//!
//! Enable backends with Cargo features on `syathir-orm`:
//! - `sqlite` (default)
//! - `postgres` (default)
//! - `mysql` (opt-in: `syathir-orm = { features = ["mysql"] }` or `full`)
//!
//! ```text
//! DATABASE_URL examples
//!   sqlite:database/syathir.sqlite?mode=rwc
//!   sqlite::memory:
//!   postgres://user:pass@localhost:5432/syathir
//!   mysql://user:pass@localhost:3306/syathir
//! ```

use std::time::Duration;

use sea_orm::{ConnectOptions, ConnectionTrait, Database, DatabaseConnection, TransactionTrait};
use syathir_core::{Result, SyathirError};

/// Thin wrapper around [`DatabaseConnection`].
#[derive(Clone)]
pub struct Db {
    pub conn: DatabaseConnection,
}

/// Pool / timeout knobs.
#[derive(Debug, Clone)]
pub struct DbOptions {
    pub max_connections: u32,
    pub min_connections: u32,
    pub connect_timeout: Duration,
    pub idle_timeout: Option<Duration>,
    pub max_lifetime: Option<Duration>,
    pub sqlx_logging: bool,
}

/// Default database connection pool configurations.
/// Values directly alias the central `syathir_core::config::DEFAULT_DB_*` constants.
pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = syathir_core::config::DEFAULT_DB_MAX_CONNECTIONS;
pub const DEFAULT_DB_MIN_CONNECTIONS: u32 = syathir_core::config::DEFAULT_DB_MIN_CONNECTIONS;
/// Default connect timeout — configurable via `DB_CONNECT_TIMEOUT` env.
pub const DEFAULT_CONNECT_TIMEOUT: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_CONNECT_TIMEOUT_SECS);
/// Default idle timeout — configurable via `DB_IDLE_TIMEOUT` env.
pub const DEFAULT_IDLE_TIMEOUT: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_IDLE_TIMEOUT_SECS);
/// Default max connection lifetime — configurable via `DB_MAX_LIFETIME` env.
pub const DEFAULT_MAX_LIFETIME: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_MAX_LIFETIME_SECS);

impl Default for DbOptions {
    fn default() -> Self {
        Self {
            max_connections: DEFAULT_DB_MAX_CONNECTIONS,
            min_connections: DEFAULT_DB_MIN_CONNECTIONS,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            idle_timeout: Some(DEFAULT_IDLE_TIMEOUT),
            max_lifetime: Some(DEFAULT_MAX_LIFETIME),
            sqlx_logging: false,
        }
    }
}

impl DbOptions {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn max_connections(mut self, n: u32) -> Self {
        self.max_connections = n;
        self
    }

    pub fn min_connections(mut self, n: u32) -> Self {
        self.min_connections = n;
        self
    }

    pub fn connect_timeout(mut self, d: Duration) -> Self {
        self.connect_timeout = d;
        self
    }

    pub fn sqlx_logging(mut self, on: bool) -> Self {
        self.sqlx_logging = on;
        self
    }
}

impl Db {
    /// Connect with a SeaORM / sqlx URL and default pool options.
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_with(url, DbOptions::default()).await
    }

    /// Connect with explicit pool / timeout options.
    pub async fn connect_with(url: &str, mut opts: DbOptions) -> Result<Self> {
        ensure_driver(url)?;
        if url.starts_with("sqlite::memory:") || url.contains(":memory:") {
            opts.max_connections = 1;
            opts.min_connections = 1;
        }
        let mut connect = ConnectOptions::new(url.to_owned());
        connect
            .max_connections(opts.max_connections)
            .min_connections(opts.min_connections)
            .connect_timeout(opts.connect_timeout)
            .sqlx_logging(opts.sqlx_logging);
        if let Some(idle) = opts.idle_timeout {
            connect.idle_timeout(idle);
        }
        if let Some(life) = opts.max_lifetime {
            connect.max_lifetime(life);
        }

        let conn = Database::connect(connect)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        // On SQLite, enable WAL mode (for file DBs), active foreign key enforcement, and busy_timeout
        if url.starts_with("sqlite:") {
            let is_memory = url.starts_with("sqlite::memory:") || url.contains(":memory:");
            if !is_memory {
                let _ = conn
                    .execute_unprepared("PRAGMA journal_mode = WAL; PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")
                    .await;
            } else {
                let _ = conn
                    .execute_unprepared("PRAGMA foreign_keys = ON; PRAGMA busy_timeout = 5000;")
                    .await;
            }
        }

        tracing::info!(backend = %Backend::from_url(url).as_str(), "database connected");
        Ok(Self { conn })
    }

    /// Connect with explicit pool / timeout options (alias for [`Db::connect_with`]).
    pub async fn connect_with_options(url: &str, opts: DbOptions) -> Result<Self> {
        Self::connect_with(url, opts).await
    }

    /// In-memory SQLite — ideal for tests.
    #[cfg(feature = "sqlite")]
    pub async fn memory() -> Result<Self> {
        Self::connect_with(
            "sqlite::memory:",
            DbOptions::default().max_connections(1).min_connections(1),
        )
        .await
    }

    /// Convenience: SQLite file (creates parent dirs if needed via migrator helpers).
    #[cfg(feature = "sqlite")]
    pub async fn sqlite(path: &str) -> Result<Self> {
        let url = if path.contains("://") || path.starts_with("sqlite:") {
            path.to_string()
        } else {
            format!("sqlite:{path}?mode=rwc")
        };
        Self::connect(&url).await
    }

    #[cfg(feature = "postgres")]
    pub async fn postgres(url: &str) -> Result<Self> {
        let url = if url.starts_with("postgres") {
            url.to_string()
        } else {
            format!("postgres://{url}")
        };
        Self::connect(&url).await
    }

    #[cfg(feature = "mysql")]
    pub async fn mysql(url: &str) -> Result<Self> {
        let url = if url.starts_with("mysql") {
            url.to_string()
        } else {
            format!("mysql://{url}")
        };
        Self::connect(&url).await
    }

    pub fn backend(&self) -> Backend {
        match self.conn.get_database_backend() {
            sea_orm::DatabaseBackend::Sqlite => Backend::Sqlite,
            sea_orm::DatabaseBackend::Postgres => Backend::Postgres,
            sea_orm::DatabaseBackend::MySql => Backend::MySql,
        }
    }

    /// Ping the database (`SELECT 1`).
    pub async fn ping(&self) -> Result<()> {
        self.conn
            .execute_unprepared("SELECT 1")
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    /// Execute closure inside an ACID database transaction.
    /// If the closure returns `Err`, the transaction is automatically rolled back.
    /// If it returns `Ok`, changes are committed.
    pub async fn transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c sea_orm::DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        let txn = self
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        match f(&txn).await {
            Ok(val) => {
                txn.commit()
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                Ok(val)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Execute a transaction, automatically retrying on transient concurrency failures
    /// (deadlocks / serialization failures / SQLite busy locks) with exponential backoff + jitter.
    ///
    /// The closure must be re-runnable (`Fn`) because it may execute multiple times.
    /// Non-transient errors are returned immediately without retrying.
    ///
    /// ```rust,ignore
    /// db.transaction_with_retry(3, Duration::from_millis(50), |txn| Box::pin(async move {
    ///     // ... debit / credit balances ...
    ///     Ok(())
    /// })).await?;
    /// ```
    pub async fn transaction_with_retry<F, T>(
        &self,
        max_attempts: u32,
        base_delay: Duration,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> Fn(
            &'c sea_orm::DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        let attempts = max_attempts.max(1);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            match self.transaction(&f).await {
                Ok(v) => return Ok(v),
                Err(err) if attempt < attempts && is_retryable_tx_error(&err) => {
                    let delay = retry_backoff_delay(base_delay, attempt);
                    tracing::warn!(
                        attempt,
                        max_attempts = attempts,
                        delay_ms = delay.as_millis() as u64,
                        error = %err,
                        "transient transaction failure — retrying"
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Execute closure inside a generic scope-scoped transaction.
    ///
    /// For every `(scope_name, scope_value)` in `scopes`, on PostgreSQL this dynamically executes:
    /// `SELECT set_config($1, $2, true)` with `app.current_<scope_name>_id`,
    /// enforcing fail-closed Row Level Security for any defined scope hierarchy
    /// (e.g. `[("organization", "12"), ("branch", "34")]` or `[("tenant", "1"), ("location", "2")]`).
    pub async fn with_scope_transaction<F, T>(&self, scopes: &[(&str, &str)], f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c sea_orm::DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        for (scope_name, scope_val) in scopes {
            let s_name = scope_name.trim();
            let s_val = scope_val.trim();
            if s_name.is_empty() || s_val.is_empty() {
                return Err(SyathirError::Validation(format!(
                    "Scope key or value cannot be empty (fail-closed scope enforcement): '{s_name}' = '{s_val}'"
                )));
            }
            if !s_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
                return Err(SyathirError::Validation(format!(
                    "Invalid scope identifier name '{s_name}': only ASCII alphanumeric and underscore characters are allowed"
                )));
            }
        }

        use sea_orm::Statement;
        let txn = self
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        if self.backend() == Backend::Postgres {
            for (scope_name, scope_val) in scopes {
                let s_name = scope_name.trim();
                let s_val = scope_val.trim();
                let config_key = format!("app.current_{s_name}_id");
                let stmt = Statement::from_sql_and_values(
                    sea_orm::DatabaseBackend::Postgres,
                    "SELECT set_config($1, $2, true)",
                    [config_key.into(), (*s_val).into()],
                );
                txn.execute(stmt)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
            }
        }

        match f(&txn).await {
            Ok(val) => {
                txn.commit()
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                Ok(val)
            }
            Err(err) => {
                let _ = txn.rollback().await;
                Err(err)
            }
        }
    }

    /// Execute closure inside an isolation-scoped transaction.
    ///
    /// Directly applies all scope pairs from [`syathir_core::scope::IsolationScopes`]
    /// into PostgreSQL Fail-Closed RLS settings (`app.current_<scope>_id`).
    pub async fn with_isolation_transaction<F, T>(
        &self,
        isolation: &syathir_core::scope::IsolationScopes,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c sea_orm::DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.with_scope_transaction(&isolation.as_slice(), f).await
    }

    /// Execute closure inside a tenant-scoped transaction.
    /// Sets `set_config('app.current_tenant_id', $1, true)` on PostgreSQL to enforce Fail-Closed RLS.
    pub async fn with_tenant_transaction<F, T>(&self, tenant_id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c sea_orm::DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.with_scope_transaction(&[("tenant", tenant_id)], f)
            .await
    }

    /// Execute closure inside a tenant- and location-scoped transaction.
    /// Sets `set_config('app.current_tenant_id', $1, true)` and optionally `set_config('app.current_location_id', $1, true)`
    /// on PostgreSQL to enforce Fail-Closed RLS across tenant and branch boundaries.
    pub async fn with_tenant_location_transaction<F, T>(
        &self,
        tenant_id: &str,
        location_id: Option<&str>,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c sea_orm::DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        let mut scopes = vec![("tenant", tenant_id)];
        if let Some(loc) = location_id {
            let loc_trimmed = loc.trim();
            if loc_trimmed.is_empty() {
                return Err(SyathirError::Validation(
                    "Empty location_id passed to with_tenant_location_transaction".into(),
                ));
            }
            scopes.push(("location", loc_trimmed));
        }
        self.with_scope_transaction(&scopes, f).await
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
    MySql,
}

impl Backend {
    pub fn from_url(url: &str) -> Self {
        let lower = url.to_ascii_lowercase();
        if lower.starts_with("postgres") {
            Self::Postgres
        } else if lower.starts_with("mysql") {
            Self::MySql
        } else {
            Self::Sqlite
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
        }
    }

    /// Whether this workspace build compiled the driver feature.
    pub fn is_enabled(self) -> bool {
        match self {
            Self::Sqlite => cfg!(feature = "sqlite"),
            Self::Postgres => cfg!(feature = "postgres"),
            Self::MySql => cfg!(feature = "mysql"),
        }
    }
}

fn ensure_driver(url: &str) -> Result<()> {
    let backend = Backend::from_url(url);
    if backend.is_enabled() {
        return Ok(());
    }
    Err(SyathirError::Config(format!(
        "DATABASE_URL uses `{backend}` but this build of syathir-orm was compiled without that driver. \
         Enable Cargo feature `{feat}` (or `full`). URL prefix hint: {hint}",
        backend = backend.as_str(),
        feat = backend.as_str(),
        hint = match backend {
            Backend::Sqlite => "sqlite:… / sqlite::memory:",
            Backend::Postgres => "postgres://…",
            Backend::MySql => "mysql://…",
        }
    )))
}

/// Whether a database error represents a transient concurrency failure that is safe to retry.
///
/// Recognises PostgreSQL `40P01` (deadlock) / `40001` (serialization failure),
/// MySQL `1213` (deadlock) / `1205` (lock wait timeout), and SQLite `SQLITE_BUSY` / locked.
pub fn is_retryable_tx_error(err: &SyathirError) -> bool {
    let msg = match err {
        SyathirError::Database(m) => m.to_ascii_lowercase(),
        other => other.to_string().to_ascii_lowercase(),
    };
    const MARKERS: &[&str] = &[
        "40p01",
        "40001",
        "deadlock",
        "could not serialize access",
        "serialization failure",
        "1213",
        "1205",
        "lock wait timeout",
        "database is locked",
        "database table is locked",
        "sqlite_busy",
    ];
    MARKERS.iter().any(|m| msg.contains(m))
}

/// Exponential backoff (`base * 2^(attempt-1)`, capped at 5s) plus up to 50% pseudo-random jitter.
fn retry_backoff_delay(base: Duration, attempt: u32) -> Duration {
    let exp = base.saturating_mul(1u32 << attempt.saturating_sub(1).min(10));
    let capped = exp.min(Duration::from_secs(5));
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.subsec_nanos())
        .unwrap_or(0);
    let jitter_ms = (capped.as_millis() as u64 / 2).max(1);
    capped + Duration::from_millis(nanos as u64 % jitter_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_retryable_transaction_errors() {
        assert!(is_retryable_tx_error(&SyathirError::Database(
            "error returned from database: deadlock detected (SQLSTATE 40P01)".into()
        )));
        assert!(is_retryable_tx_error(&SyathirError::Database(
            "Deadlock found when trying to get lock; try restarting transaction (1213)".into()
        )));
        assert!(is_retryable_tx_error(&SyathirError::Database(
            "database is locked".into()
        )));
        assert!(!is_retryable_tx_error(&SyathirError::Database(
            "duplicate key value violates unique constraint".into()
        )));
        assert!(!is_retryable_tx_error(&SyathirError::Validation("bad".into())));
    }

    #[test]
    fn backoff_grows_and_is_capped() {
        let base = Duration::from_millis(10);
        let d1 = retry_backoff_delay(base, 1);
        let d3 = retry_backoff_delay(base, 3);
        assert!(d1 >= Duration::from_millis(10) && d1 < Duration::from_millis(16));
        assert!(d3 >= Duration::from_millis(40) && d3 < Duration::from_millis(61));
        assert!(retry_backoff_delay(Duration::from_secs(2), 20) <= Duration::from_millis(7500));
    }

    #[tokio::test]
    async fn transaction_with_retry_recovers_from_transient_failure() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        let db = Db::memory().await.unwrap();
        let calls = Arc::new(AtomicU32::new(0));
        let c = calls.clone();
        let out = db
            .transaction_with_retry(4, Duration::from_millis(1), move |_txn| {
                let c = c.clone();
                Box::pin(async move {
                    let n = c.fetch_add(1, Ordering::SeqCst) + 1;
                    if n < 3 {
                        Err(SyathirError::Database("deadlock detected (40P01)".into()))
                    } else {
                        Ok(n)
                    }
                })
            })
            .await
            .unwrap();
        assert_eq!(out, 3);
        assert_eq!(calls.load(Ordering::SeqCst), 3);

        // Non-retryable errors fail immediately.
        let calls2 = Arc::new(AtomicU32::new(0));
        let c2 = calls2.clone();
        let res: Result<()> = db
            .transaction_with_retry(5, Duration::from_millis(1), move |_txn| {
                let c2 = c2.clone();
                Box::pin(async move {
                    c2.fetch_add(1, Ordering::SeqCst);
                    Err(SyathirError::Database("unique constraint failed".into()))
                })
            })
            .await;
        assert!(res.is_err());
        assert_eq!(calls2.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn detects_backends() {
        assert_eq!(Backend::from_url("sqlite::memory:"), Backend::Sqlite);
        assert_eq!(
            Backend::from_url("postgres://localhost/db"),
            Backend::Postgres
        );
        assert_eq!(Backend::from_url("mysql://localhost/db"), Backend::MySql);
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_memory_ping() {
        let db = Db::memory().await.unwrap();
        assert_eq!(db.backend(), Backend::Sqlite);
        db.ping().await.unwrap();
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn connect_with_pool_opts() {
        let db = Db::connect_with(
            "sqlite::memory:",
            DbOptions::default().max_connections(2).sqlx_logging(false),
        )
        .await
        .unwrap();
        db.ping().await.unwrap();
    }

    #[cfg(not(feature = "mysql"))]
    #[test]
    fn mysql_feature_gate_errors() {
        let err = ensure_driver("mysql://u:p@localhost/db").unwrap_err();
        let msg = err.to_string();
        assert!(msg.contains("mysql"), "{msg}");
        assert!(msg.contains("feature"), "{msg}");
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn scope_transaction_fail_closed_empty_key_or_value() {
        let db = Db::memory().await.unwrap();
        let err1 = db
            .with_scope_transaction(&[("", "100")], |_txn| Box::pin(async { Ok(()) }))
            .await
            .unwrap_err();
        assert!(err1.to_string().contains("fail-closed"));

        let err2 = db
            .with_scope_transaction(&[("organization", "   ")], |_txn| {
                Box::pin(async { Ok(()) })
            })
            .await
            .unwrap_err();
        assert!(err2.to_string().contains("fail-closed"));

        let err3 = db
            .with_scope_transaction(&[("tenant; DROP TABLE users; --", "100")], |_txn| {
                Box::pin(async { Ok(()) })
            })
            .await
            .unwrap_err();
        assert!(err3.to_string().contains("only ASCII alphanumeric and underscore"));
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn scope_transaction_executes_and_rolls_back() {
        let db = Db::memory().await.unwrap();
        let res = db
            .with_scope_transaction(&[("organization", "1"), ("branch", "2")], |_txn| {
                Box::pin(async { Ok(42) })
            })
            .await
            .unwrap();
        assert_eq!(res, 42);

        let err = db
            .with_scope_transaction(&[("tenant", "10")], |_txn| {
                Box::pin(async { Err::<(), _>(SyathirError::Database("simulated failure".into())) })
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("simulated failure"));
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn tenant_location_transaction_fails_closed_on_empty_location() {
        let db = Db::memory().await.unwrap();
        let err = db
            .with_tenant_location_transaction("tenant_1", Some("   "), |_txn| {
                Box::pin(async { Ok(()) })
            })
            .await
            .unwrap_err();
        assert!(
            err.to_string()
                .contains("Empty location_id passed to with_tenant_location_transaction")
        );

        let ok = db
            .with_tenant_location_transaction("tenant_1", None, |_txn| Box::pin(async { Ok(7) }))
            .await
            .unwrap();
        assert_eq!(ok, 7);
    }
}
