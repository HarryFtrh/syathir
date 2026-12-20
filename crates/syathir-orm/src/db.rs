use std::time::Duration;

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, Statement,
    TransactionTrait,
};
use syathir_core::{Result, SyathirError};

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
        parts.extensions.get::<Db>().cloned().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Db extension missing — call app.with_database(db)",
        ))
    }
}

#[derive(Debug, Clone)]
pub struct DbOptions {
    pub max_connections: u32,
    pub min_connections: u32,
    pub connect_timeout: Duration,
    pub idle_timeout: Option<Duration>,
    pub max_lifetime: Option<Duration>,
    pub sqlx_logging: bool,
    pub sqlite_foreign_keys: bool,
    pub sqlite_busy_timeout: Duration,
    pub sqlite_wal: bool,
}

pub const DEFAULT_DB_MAX_CONNECTIONS: u32 = syathir_core::config::DEFAULT_DB_MAX_CONNECTIONS;
pub const DEFAULT_DB_MIN_CONNECTIONS: u32 = syathir_core::config::DEFAULT_DB_MIN_CONNECTIONS;

pub const DEFAULT_CONNECT_TIMEOUT: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_CONNECT_TIMEOUT_SECS);

pub const DEFAULT_IDLE_TIMEOUT: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_DB_IDLE_TIMEOUT_SECS);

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
            sqlx_logging: syathir_core::env_bool("DB_LOGGING", false),
            sqlite_foreign_keys: syathir_core::env_bool("DB_SQLITE_FOREIGN_KEYS", true),
            sqlite_busy_timeout: Duration::from_secs(
                syathir_core::env_parse(
                    "DB_SQLITE_BUSY_TIMEOUT_SECS",
                    syathir_core::config::DEFAULT_SQLITE_BUSY_TIMEOUT_SECS,
                )
                .unwrap_or(syathir_core::config::DEFAULT_SQLITE_BUSY_TIMEOUT_SECS),
            ),
            sqlite_wal: !syathir_core::env_or(
                "DB_SQLITE_JOURNAL_MODE",
                syathir_core::config::DEFAULT_SQLITE_JOURNAL_MODE,
            )
            .eq_ignore_ascii_case("delete"),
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

    pub fn idle_timeout(mut self, d: Option<Duration>) -> Self {
        self.idle_timeout = d;
        self
    }

    pub fn max_lifetime(mut self, d: Option<Duration>) -> Self {
        self.max_lifetime = d;
        self
    }

    pub fn sqlite_foreign_keys(mut self, on: bool) -> Self {
        self.sqlite_foreign_keys = on;
        self
    }

    pub fn sqlite_busy_timeout(mut self, d: Duration) -> Self {
        self.sqlite_busy_timeout = d;
        self
    }

    pub fn sqlite_wal(mut self, on: bool) -> Self {
        self.sqlite_wal = on;
        self
    }

    pub fn sqlx_logging(mut self, on: bool) -> Self {
        self.sqlx_logging = on;
        self
    }
}

/// SQL transaction isolation levels (PostgreSQL / MySQL / SQLite).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IsolationLevel {
    /// Default PostgreSQL level (`READ COMMITTED`): good for standard OLTP / POS writes with `for_update()`.
    ReadCommitted,
    /// Snapshot Isolation (`REPEATABLE READ`): consistent point-in-time reads across multiple tables (POS shift closing / EOD / financial reports).
    RepeatableRead,
    /// Strictest isolation (`SERIALIZABLE`): prevents write skew across multi-table invariants (use with `transaction_with_options_retry`).
    Serializable,
}

impl IsolationLevel {
    pub fn as_sql(self) -> &'static str {
        match self {
            Self::ReadCommitted => "READ COMMITTED",
            Self::RepeatableRead => "REPEATABLE READ",
            Self::Serializable => "SERIALIZABLE",
        }
    }
}

/// Configuration for starting an isolated or read-only snapshot transaction.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TxOptions {
    pub isolation: IsolationLevel,
    pub read_only: bool,
    /// PostgreSQL `DEFERRABLE` hint (only valid with `SERIALIZABLE READ ONLY`; guarantees zero serialization aborts).
    pub deferrable: bool,
    /// Optional PostgreSQL `SET LOCAL lock_timeout` guard (prevents stuck `FOR UPDATE` locks from exhausting the pool).
    pub lock_timeout: Option<Duration>,
    /// Optional PostgreSQL `SET LOCAL statement_timeout` guard (aborts runaway queries inside the transaction).
    pub statement_timeout: Option<Duration>,
}

impl Default for TxOptions {
    fn default() -> Self {
        Self {
            isolation: IsolationLevel::ReadCommitted,
            read_only: false,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }
}

impl TxOptions {
    pub fn new(isolation: IsolationLevel) -> Self {
        Self {
            isolation,
            read_only: false,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    /// Consistent point-in-time snapshot (`REPEATABLE READ READ ONLY`) for reports, shift closing, and audits.
    pub fn snapshot() -> Self {
        Self {
            isolation: IsolationLevel::RepeatableRead,
            read_only: true,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    /// Strict `SERIALIZABLE READ WRITE` transaction for complex financial/inventory invariants.
    pub fn serializable() -> Self {
        Self {
            isolation: IsolationLevel::Serializable,
            read_only: false,
            deferrable: false,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    /// PostgreSQL `SERIALIZABLE READ ONLY DEFERRABLE` snapshot for zero-abort analytical/EOD closing queries.
    pub fn serializable_read_only() -> Self {
        Self {
            isolation: IsolationLevel::Serializable,
            read_only: true,
            deferrable: true,
            lock_timeout: None,
            statement_timeout: None,
        }
    }

    pub fn read_only(mut self, read_only: bool) -> Self {
        self.read_only = read_only;
        self
    }

    pub fn deferrable(mut self, deferrable: bool) -> Self {
        self.deferrable = deferrable;
        self
    }

    /// Set PostgreSQL `SET LOCAL lock_timeout` for this transaction.
    pub fn lock_timeout(mut self, timeout: Duration) -> Self {
        self.lock_timeout = Some(timeout);
        self
    }

    /// Set PostgreSQL `SET LOCAL statement_timeout` for this transaction.
    pub fn statement_timeout(mut self, timeout: Duration) -> Self {
        self.statement_timeout = Some(timeout);
        self
    }

    /// Render the PostgreSQL `SET TRANSACTION ...` statement for these options.
    pub fn postgres_set_transaction_sql(self) -> String {
        let access = if self.read_only { "READ ONLY" } else { "READ WRITE" };
        if self.deferrable && self.read_only && self.isolation == IsolationLevel::Serializable {
            format!("SET TRANSACTION ISOLATION LEVEL {} {access} DEFERRABLE", self.isolation.as_sql())
        } else {
            format!("SET TRANSACTION ISOLATION LEVEL {} {access}", self.isolation.as_sql())
        }
    }

    /// Render optional PostgreSQL `SET LOCAL lock_timeout` / `statement_timeout` statements.
    pub fn postgres_timeout_sqls(self) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(d) = self.lock_timeout {
            let ms = d.as_millis().max(1);
            out.push(format!("SET LOCAL lock_timeout = '{ms}ms'"));
        }
        if let Some(d) = self.statement_timeout {
            let ms = d.as_millis().max(1);
            out.push(format!("SET LOCAL statement_timeout = '{ms}ms'"));
        }
        out
    }
}

impl Db {

    pub async fn connect(url: &str) -> Result<Self> {
        Self::connect_with(url, DbOptions::default()).await
    }

    pub async fn connect_with(url: &str, mut opts: DbOptions) -> Result<Self> {
        ensure_driver(url)?;
        let lower = url.trim().to_ascii_lowercase();
        if lower.starts_with("sqlite::memory:") || lower.contains(":memory:") {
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
        if self.backend() == Backend::Postgres {
            let sql = opts.postgres_set_transaction_sql();
            tx.0.execute_unprepared(&sql)
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            for timeout_sql in opts.postgres_timeout_sqls() {
                tx.0.execute_unprepared(&timeout_sql)
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
            }
        } else if opts.read_only
            || opts.isolation != IsolationLevel::ReadCommitted
            || opts.lock_timeout.is_some()
            || opts.statement_timeout.is_some()
        {
            tracing::warn!(
                backend = self.backend().as_str(),
                isolation = ?opts.isolation,
                read_only = opts.read_only,
                "TxOptions isolation/read_only/timeout settings are only enforced on PostgreSQL"
            );
        }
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

        let txn = self
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        if self.backend() == Backend::Postgres {
            apply_postgres_rls_scopes(&txn, &validated).await?;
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
        if !s_name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
            return Err(SyathirError::Validation(format!(
                "Invalid scope identifier name '{s_name}': only ASCII alphanumeric and underscore characters are allowed"
            )));
        }
        validated.push((s_name.to_string(), s_val.to_string()));
    }
    Ok(validated)
}

pub(crate) async fn apply_postgres_rls_scopes(
    txn: &DatabaseTransaction,
    scopes: &[(String, String)],
) -> Result<()> {
    let prefix = syathir_core::env_or("RLS_SCOPE_GUC_PREFIX", "app.current_");
    for (scope_name, scope_val) in scopes {
        let s_name = scope_name.trim();
        let s_val = scope_val.trim();
        let config_key = format!("{prefix}{s_name}_id");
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

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Backend {
    Sqlite,
    Postgres,
    MySql,
}

impl Backend {
    pub fn try_from_url(url: &str) -> Result<Self> {
        let lower = url.trim().to_ascii_lowercase();
        if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
            Ok(Self::Postgres)
        } else if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
            Ok(Self::MySql)
        } else if lower.starts_with("sqlite:") || lower == ":memory:" {
            Ok(Self::Sqlite)
        } else {
            let scheme = lower.split("://").next().unwrap_or("<missing>");
            Err(SyathirError::Config(format!(
                "Unsupported database URL scheme '{scheme}'. Expected postgres://, mysql://, or sqlite:"
            )))
        }
    }

    pub fn from_url(url: &str) -> Self {
        Self::try_from_url(url).unwrap_or_else(|_| {
            let lower = url.trim().to_ascii_lowercase();
            if lower.starts_with("postgres") {
                Self::Postgres
            } else if lower.starts_with("mysql") {
                Self::MySql
            } else {
                Self::Sqlite
            }
        })
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Sqlite => "sqlite",
            Self::Postgres => "postgres",
            Self::MySql => "mysql",
        }
    }

    pub fn is_enabled(self) -> bool {
        match self {
            Self::Sqlite => cfg!(feature = "sqlite"),
            Self::Postgres => cfg!(feature = "postgres"),
            Self::MySql => cfg!(feature = "mysql"),
        }
    }
}

impl From<DatabaseBackend> for Backend {
    fn from(value: DatabaseBackend) -> Self {
        match value {
            DatabaseBackend::Postgres => Self::Postgres,
            DatabaseBackend::MySql => Self::MySql,
            DatabaseBackend::Sqlite => Self::Sqlite,
        }
    }
}

/// Format a 1-based positional SQL parameter placeholder for the target backend.
pub fn sql_placeholder(backend: impl Into<Backend>, idx: usize) -> String {
    match backend.into() {
        Backend::Postgres => format!("${idx}"),
        Backend::MySql | Backend::Sqlite => "?".to_string(),
    }
}

/// Named multi-database connection pool registry (e.g. `"default"`, `"reporting"`, `"billing"`).
#[derive(Clone)]
pub struct DbManager {
    connections: std::sync::Arc<std::collections::HashMap<String, Db>>,
    default_name: String,
}

impl Default for DbManager {
    fn default() -> Self {
        Self::new()
    }
}

impl DbManager {
    pub fn new() -> Self {
        Self {
            connections: std::sync::Arc::new(std::collections::HashMap::new()),
            default_name: "default".to_string(),
        }
    }

    pub fn with_default(mut self, name: impl Into<String>, db: Db) -> Self {
        let name = name.into();
        self.default_name = name.clone();
        self.register(name, db)
    }

    pub fn register(mut self, name: impl Into<String>, db: Db) -> Self {
        let mut map = (*self.connections).clone();
        map.insert(name.into(), db);
        self.connections = std::sync::Arc::new(map);
        self
    }

    pub fn connection(&self, name: &str) -> Result<&Db> {
        self.connections.get(name).ok_or_else(|| {
            SyathirError::Config(format!(
                "Database connection `{name}` is not registered in DbManager"
            ))
        })
    }

    pub fn default_connection(&self) -> Result<&Db> {
        self.connection(&self.default_name)
    }

    pub fn names(&self) -> Vec<&str> {
        self.connections.keys().map(String::as_str).collect()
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
