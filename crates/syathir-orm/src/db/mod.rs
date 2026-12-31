mod manager;
mod options;

use manager::ensure_driver;
pub(crate) use manager::retry_backoff_delay;
pub use manager::{
    is_retryable_tx_error, rewrite_placeholders, sql_placeholder, Backend, DbManager,
};
pub use options::{DbOptions, IsolationLevel, TxOptions};

use std::time::Duration;

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use syathir_core::{Result, SyathirError};

/// `Db` type for db.
#[derive(Clone)]
pub struct Db {
    pub conn: DatabaseConnection,
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for Db {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Db extension missing — call app.with_database(db)",
        ))
    }
}

impl Db {
    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_with(url, DbOptions::default()).await
    }

    pub async fn connect_with(url: &str, mut opts: DbOptions) -> Result<Self> {
        ensure_driver(url)?;
        if is_sqlite_memory_url(url) {
            opts.max_connections = 1;
            opts.min_connections = 1;
        }

        let conn = DatabaseConnection::connect_sqlx(url, &opts)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        tracing::info!(backend = %Backend::from_url(url).as_str(), "database connected");
        Ok(Self { conn })
    }

    #[cfg(feature = "sqlite")]
    pub async fn memory() -> Result<Self> {
        Self::connect_with(
            "sqlite::memory:",
            DbOptions::default().max_connections(1).min_connections(1),
        )
        .await
    }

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
            DatabaseBackend::Sqlite => Backend::Sqlite,
            DatabaseBackend::Postgres => Backend::Postgres,
            DatabaseBackend::MySql => Backend::MySql,
        }
    }

    pub async fn ping(&self) -> Result<()> {
        self.conn
            .execute_unprepared("SELECT 1")
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn begin(&self) -> Result<crate::Tx> {
        let txn = self
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(crate::Tx(txn))
    }

    /// Begin a transaction with explicit [`TxOptions`] (isolation level, read-only, deferrable, timeouts).
    pub async fn begin_with_options(&self, opts: TxOptions) -> Result<crate::Tx> {
        let tx = self.begin().await?;
        apply_tx_options(&tx.0, self.backend(), &opts).await?;
        Ok(tx)
    }

    /// Begin a transaction with an explicit [`IsolationLevel`] and `read_only` mode.
    pub async fn begin_with_isolation(
        &self,
        isolation: IsolationLevel,
        read_only: bool,
    ) -> Result<crate::Tx> {
        self.begin_with_options(TxOptions::new(isolation).read_only(read_only))
            .await
    }

    /// Begin a consistent point-in-time snapshot transaction (`REPEATABLE READ READ ONLY` on PostgreSQL).
    pub async fn begin_snapshot(&self) -> Result<crate::Tx> {
        self.begin_with_options(TxOptions::snapshot()).await
    }

    /// Begin a strict `SERIALIZABLE` transaction (pair with `transaction_with_options_retry` on high contention).
    pub async fn begin_serializable(&self) -> Result<crate::Tx> {
        self.begin_with_options(TxOptions::serializable()).await
    }

    /// Run a closure inside a transaction configured with [`TxOptions`], auto-committing on `Ok` and rolling back on `Err`.
    pub async fn transaction_with_options<F, T>(&self, opts: TxOptions, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c crate::Tx,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        let tx = self.begin_with_options(opts).await?;
        match f(&tx).await {
            Ok(val) => {
                tx.commit().await?;
                Ok(val)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    /// Run a [`TxOptions`] transaction (e.g. `TxOptions::serializable()`) with automatic retry on transient `40001` / deadlock conflicts.
    pub async fn transaction_with_options_retry<F, T>(
        &self,
        opts: TxOptions,
        max_attempts: u32,
        base_delay: Duration,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> Fn(
            &'c crate::Tx,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        let attempts = max_attempts.max(1);
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            match self.transaction_with_options(opts, &f).await {
                Ok(v) => return Ok(v),
                Err(err) if attempt < attempts && is_retryable_tx_error(&err) => {
                    let delay = retry_backoff_delay(base_delay, attempt);
                    tracing::warn!(
                        attempt,
                        max_attempts = attempts,
                        delay_ms = delay.as_millis() as u64,
                        isolation = opts.isolation.as_sql(),
                        error = %err,
                        "transient isolated transaction conflict — retrying"
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(err) => return Err(err),
            }
        }
    }

    pub fn table(&self, table: impl Into<String>) -> crate::QueryBuilder<'_> {
        crate::QueryBuilder::new(&self.conn, table)
    }

    pub async fn fetch_all_as<T: crate::driver::FromQueryResult + Send>(
        &self,
        sql: &str,
        params: Vec<crate::Value>,
    ) -> Result<Vec<T>> {
        crate::SqlExt::fetch_all(self, sql, params).await
    }

    pub async fn fetch_one_as<T: crate::driver::FromQueryResult + Send>(
        &self,
        sql: &str,
        params: Vec<crate::Value>,
    ) -> Result<T> {
        crate::SqlExt::fetch_one(self, sql, params).await
    }

    pub async fn fetch_opt_as<T: crate::driver::FromQueryResult + Send>(
        &self,
        sql: &str,
        params: Vec<crate::Value>,
    ) -> Result<Option<T>> {
        crate::SqlExt::fetch_optional(self, sql, params).await
    }

    pub async fn run_tx<T, E, F>(&self, f: F) -> std::result::Result<T, E>
    where
        E: From<SyathirError>,
        F: for<'c> FnOnce(
            &'c crate::Tx,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = std::result::Result<T, E>> + Send + 'c>,
        >,
    {
        let tx = self.begin().await.map_err(E::from)?;
        match f(&tx).await {
            Ok(val) => {
                tx.commit().await.map_err(E::from)?;
                Ok(val)
            }
            Err(err) => {
                let _ = tx.rollback().await;
                Err(err)
            }
        }
    }

    pub async fn transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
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

    pub async fn transaction_with_retry<F, T>(
        &self,
        max_attempts: u32,
        base_delay: Duration,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> Fn(
            &'c DatabaseTransaction,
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

    pub async fn with_scope_transaction<F, T>(&self, scopes: &[(&str, &str)], f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        if scopes.is_empty() {
            return Err(SyathirError::Validation(
                "with_scope_transaction requires at least one non-empty scope".into(),
            ));
        }
        let validated = validate_scope_pairs(scopes)?;

        if self.backend() != Backend::Postgres {
            return Err(SyathirError::Config(
                "Db::with_scope_transaction requires PostgreSQL RLS; use ScopedDb::transaction for cross-backend tenant isolation".into(),
            ));
        }

        let txn = self
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        apply_postgres_rls_scopes(&txn, &validated).await?;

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

    pub async fn with_isolation_transaction<F, T>(
        &self,
        isolation: &syathir_core::scope::IsolationScopes,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.with_scope_transaction(&isolation.as_slice(), f).await
    }

    pub async fn with_tenant_transaction<F, T>(&self, tenant_id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.with_scope_transaction(&[("tenant", tenant_id)], f)
            .await
    }
}

pub(crate) fn is_sqlite_memory_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower == ":memory:" || (lower.starts_with("sqlite:") && lower.contains(":memory:"))
}

fn should_warn_rls(backend: Backend, warned: &std::sync::atomic::AtomicBool) -> bool {
    backend != Backend::Postgres && !warned.swap(true, std::sync::atomic::Ordering::Relaxed)
}

pub(crate) fn warn_rls_unsupported_once(backend: Backend) {
    static WARNED_SQLITE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    static WARNED_MYSQL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    match backend {
        Backend::Sqlite if should_warn_rls(backend, &WARNED_SQLITE) => {
            tracing::warn!(
                backend = "sqlite",
                "Row-level security (RLS) session scopes are only enforced on PostgreSQL; \
                 SQLite will not apply database-level RLS policies"
            );
        }
        Backend::MySql if should_warn_rls(backend, &WARNED_MYSQL) => {
            tracing::warn!(
                backend = "mysql",
                "Row-level security (RLS) session scopes are only enforced on PostgreSQL; \
                 MySQL will not apply database-level RLS policies"
            );
        }
        _ => {}
    }
}

pub(crate) fn validate_scope_pairs(scopes: &[(&str, &str)]) -> Result<Vec<(String, String)>> {
    let mut validated = Vec::with_capacity(scopes.len());
    for (scope_name, scope_val) in scopes {
        let s_name = scope_name.trim();
        let s_val = scope_val.trim();
        if s_name.is_empty() || s_val.is_empty() {
            return Err(SyathirError::Validation(format!(
                "Scope key or value cannot be empty (fail-closed scope enforcement): '{s_name}' = '{s_val}'"
            )));
        }
        if !s_name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_')
        {
            return Err(SyathirError::Validation(format!(
                "Invalid scope identifier name '{s_name}': only ASCII alphanumeric and underscore characters are allowed"
            )));
        }
        validated.push((s_name.to_string(), s_val.to_string()));
    }
    Ok(validated)
}

pub(crate) fn format_rls_guc_key(prefix: &str, scope_name: &str) -> String {
    let s_name = scope_name.trim();
    if s_name.ends_with("_id") {
        format!("{prefix}{s_name}")
    } else {
        format!("{prefix}{s_name}_id")
    }
}

pub(crate) async fn apply_tx_options(
    txn: &crate::driver::DatabaseTransaction,
    backend: Backend,
    opts: &TxOptions,
) -> Result<()> {
    match backend {
        Backend::Postgres => {
            let sql = opts.postgres_set_transaction_sql();
            txn.execute_unprepared(&sql)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            for timeout_sql in opts.postgres_timeout_sqls() {
                txn.execute_unprepared(&timeout_sql)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
            }
        }
        Backend::MySql => {
            // MySQL requires SET TRANSACTION before START TRANSACTION; restart the
            // empty initial transaction on this same connection so the requested
            // isolation level and read-only mode always apply (MySQL/InnoDB defaults
            // to REPEATABLE READ, not READ COMMITTED) without mutating session defaults.
            txn.execute_unprepared("ROLLBACK")
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            txn.execute_unprepared(&opts.mysql_set_transaction_sql())
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            txn.execute_unprepared("START TRANSACTION")
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            let timeout_sqls = opts.mysql_timeout_sqls();
            if !timeout_sqls.is_empty() {
                txn.add_cleanup_sqls(opts.mysql_reset_timeout_sqls()).await;
                for timeout_sql in timeout_sqls {
                    txn.execute_unprepared(&timeout_sql)
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                }
            }
        }
        Backend::Sqlite => {
            if opts.read_only
                || opts.isolation != IsolationLevel::ReadCommitted
                || opts.lock_timeout.is_some()
                || opts.statement_timeout.is_some()
            {
                tracing::warn!(
                    backend = backend.as_str(),
                    isolation = ?opts.isolation,
                    read_only = opts.read_only,
                    "TxOptions isolation/read_only/timeout settings are only enforced on PostgreSQL/MySQL"
                );
            }
        }
    }
    Ok(())
}

pub(crate) async fn apply_postgres_rls_scopes(
    txn: &DatabaseTransaction,
    scopes: &[(String, String)],
) -> Result<()> {
    let prefix = syathir_core::env_or("RLS_SCOPE_GUC_PREFIX", "app.current_");
    for (scope_name, scope_val) in scopes {
        let s_val = scope_val.trim();
        let config_key = format_rls_guc_key(&prefix, scope_name);
        let stmt = Statement::from_sql_and_values(
            DatabaseBackend::Postgres,
            "SELECT set_config($1, $2, true)",
            [config_key.into(), s_val.to_string().into()],
        );
        txn.execute(stmt)
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_rls_guc_key_avoids_double_id_suffix() {
        assert_eq!(
            format_rls_guc_key("app.current_", "tenant"),
            "app.current_tenant_id"
        );
        assert_eq!(
            format_rls_guc_key("app.current_", "tenant_id"),
            "app.current_tenant_id"
        );
        assert_eq!(
            format_rls_guc_key("app.current_", " location_id "),
            "app.current_location_id"
        );
    }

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
        assert!(!is_retryable_tx_error(&SyathirError::Validation(
            "bad".into()
        )));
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

    #[cfg(feature = "sqlite")]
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
        assert!(err3
            .to_string()
            .contains("only ASCII alphanumeric and underscore"));
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn scope_transaction_fails_closed_on_sqlite_while_scoped_db_tx_works() {
        let db = Db::memory().await.unwrap();
        let err1 = db
            .with_scope_transaction(&[("organization", "1"), ("branch", "2")], |_txn| {
                Box::pin(async { Ok(42) })
            })
            .await
            .unwrap_err();
        assert!(matches!(err1, SyathirError::Config(_)));
        assert!(err1.to_string().contains("PostgreSQL RLS"));

        let err2 = db
            .with_scope_transaction(&[("tenant", "10")], |_txn| Box::pin(async { Ok(()) }))
            .await
            .unwrap_err();
        assert!(matches!(err2, SyathirError::Config(_)));

        // ScopedDb::transaction continues to work on SQLite for cross-backend tenant isolation.
        let scoped = db.for_tenant("10").unwrap();
        let res = scoped
            .transaction(|_tx| Box::pin(async { Ok(42) }))
            .await
            .unwrap();
        assert_eq!(res, 42);
    }

    #[test]
    fn tx_options_renders_postgres_isolation_and_snapshot_sql() {
        assert_eq!(
            TxOptions::default().postgres_set_transaction_sql(),
            "SET TRANSACTION ISOLATION LEVEL READ COMMITTED READ WRITE"
        );
        assert_eq!(
            TxOptions::snapshot().postgres_set_transaction_sql(),
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY"
        );
        assert_eq!(
            TxOptions::serializable().postgres_set_transaction_sql(),
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE READ WRITE"
        );
        assert_eq!(
            TxOptions::serializable_read_only().postgres_set_transaction_sql(),
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE READ ONLY DEFERRABLE"
        );
        let with_timeouts = TxOptions::default()
            .lock_timeout(Duration::from_secs(3))
            .statement_timeout(Duration::from_secs(10));
        assert_eq!(
            with_timeouts.postgres_timeout_sqls(),
            vec![
                "SET LOCAL lock_timeout = '3000ms'".to_string(),
                "SET LOCAL statement_timeout = '10000ms'".to_string(),
            ]
        );
        assert_eq!(
            TxOptions::serializable().mysql_set_transaction_sql(),
            "SET TRANSACTION ISOLATION LEVEL SERIALIZABLE, READ WRITE"
        );
        assert_eq!(
            TxOptions::snapshot().mysql_set_transaction_sql(),
            "SET TRANSACTION ISOLATION LEVEL REPEATABLE READ, READ ONLY"
        );
        assert_eq!(
            with_timeouts.mysql_timeout_sqls(),
            vec![
                "SET SESSION innodb_lock_wait_timeout = 3".to_string(),
                "SET SESSION max_execution_time = 10000".to_string(),
            ]
        );
        let disabled_timeouts = TxOptions::default()
            .lock_timeout(Duration::ZERO)
            .statement_timeout(Duration::ZERO);
        assert_eq!(
            disabled_timeouts.postgres_timeout_sqls(),
            vec![
                "SET LOCAL lock_timeout = '0ms'".to_string(),
                "SET LOCAL statement_timeout = '0ms'".to_string(),
            ]
        );
        let sub_ms = TxOptions::default().lock_timeout(Duration::from_nanos(500));
        assert_eq!(
            sub_ms.postgres_timeout_sqls(),
            vec!["SET LOCAL lock_timeout = '1ms'".to_string()]
        );
    }

    #[test]
    fn sqlite_memory_url_detection_only_matches_sqlite() {
        assert!(is_sqlite_memory_url("sqlite::memory:"));
        assert!(is_sqlite_memory_url("sqlite:file::memory:?cache=shared"));
        assert!(is_sqlite_memory_url(":memory:"));
        assert!(!is_sqlite_memory_url(
            "postgres://user:pass@localhost/db?app=:memory:"
        ));
        assert!(!is_sqlite_memory_url(
            "mysql://user:pass@localhost/:memory:"
        ));
        assert!(!is_sqlite_memory_url("sqlite:./data.db"));
    }

    #[test]
    fn rls_unsupported_warning_fires_once_per_backend_flag() {
        let warned_sqlite = std::sync::atomic::AtomicBool::new(false);
        assert!(should_warn_rls(Backend::Sqlite, &warned_sqlite));
        assert!(!should_warn_rls(Backend::Sqlite, &warned_sqlite));

        let warned_pg = std::sync::atomic::AtomicBool::new(false);
        assert!(!should_warn_rls(Backend::Postgres, &warned_pg));
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn snapshot_and_serializable_retry_transactions_work_on_sqlite() {
        let db = Db::memory().await.unwrap();
        let snap = db.begin_snapshot().await.unwrap();
        snap.commit().await.unwrap();

        let attempts = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let attempts_c = attempts.clone();
        let val = db
            .transaction_with_options_retry(
                TxOptions::serializable(),
                3,
                Duration::from_millis(1),
                move |_tx| {
                    let a = attempts_c.clone();
                    Box::pin(async move {
                        let n = a.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                        if n == 1 {
                            Err(SyathirError::Database(
                                "SQLSTATE 40001: could not serialize access due to concurrent update".into(),
                            ))
                        } else {
                            Ok(99)
                        }
                    })
                },
            )
            .await
            .unwrap();
        assert_eq!(val, 99);
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 2);
    }
}
