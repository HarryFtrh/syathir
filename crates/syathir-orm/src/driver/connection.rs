#![cfg_attr(
    not(any(feature = "sqlite", feature = "postgres", feature = "mysql")),
    allow(unused_imports, unused_variables, unreachable_code, dead_code)
)]
use super::decode::*;
use super::*;

/// Trait defining `ConnectionTrait` behavior for connection.
#[async_trait]
pub trait ConnectionTrait: Send + Sync {
    fn get_database_backend(&self) -> DatabaseBackend;

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr>;

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr>;

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr>;

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr>;
}

/// Trait defining `TransactionTrait` behavior for connection.
#[async_trait]
pub trait TransactionTrait: Send + Sync {
    async fn begin(&self) -> std::result::Result<DatabaseTransaction, DbErr>;
}

#[derive(Clone)]
enum PoolInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::SqlitePool),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::PgPool),
    #[cfg(feature = "mysql")]
    MySql(sqlx::MySqlPool),
    #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
    Unsupported,
}

/// `DatabaseConnection` type for connection.
#[derive(Clone)]
pub struct DatabaseConnection {
    inner: PoolInner,
    log_sql: bool,
}

impl fmt::Debug for DatabaseConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseConnection")
            .field("backend", &self.get_database_backend())
            .finish()
    }
}

macro_rules! connect_backend_pool {
    ($feat:literal, $opts_ty:ty, $variant:ident, $url:expr, $opts:expr) => {{
        #[cfg(feature = $feat)]
        {
            let mut pool_opts = <$opts_ty>::new()
                .max_connections($opts.max_connections)
                .min_connections($opts.min_connections)
                .acquire_timeout($opts.connect_timeout);
            if let Some(idle) = $opts.idle_timeout {
                pool_opts = pool_opts.idle_timeout(idle);
            }
            if let Some(life) = $opts.max_lifetime {
                pool_opts = pool_opts.max_lifetime(life);
            }
            let pool = pool_opts.connect($url).await.map_err(DbErr::from)?;
            return Ok(Self {
                inner: PoolInner::$variant(pool),
                log_sql: $opts.sqlx_logging,
            });
        }
        #[cfg(not(feature = $feat))]
        return Err(DbErr::custom(concat!($feat, " feature is not enabled")));
    }};
}

pub(super) fn redact_url_credentials(url: &str) -> String {
    crate::redact_url_credentials_with(url, "***")
}

#[cfg(any(feature = "postgres", feature = "mysql"))]
fn normalize_url_scheme(trimmed: &str) -> String {
    if let Some(scheme_len) = trimmed.find("://") {
        format!(
            "{}{}",
            trimmed[..scheme_len].to_ascii_lowercase(),
            &trimmed[scheme_len..]
        )
    } else {
        trimmed.to_string()
    }
}

impl DatabaseConnection {
    pub(crate) async fn connect_sqlx(
        url: &str,
        opts: &DbOptions,
    ) -> std::result::Result<Self, DbErr> {
        let trimmed = url.trim();
        let lower = trimmed.to_ascii_lowercase();

        if lower.starts_with("sqlite:") {
            #[cfg(feature = "sqlite")]
            {
                use std::str::FromStr;
                let normalized = format!("sqlite:{}", &trimmed["sqlite:".len()..]);
                let is_memory = lower.starts_with("sqlite::memory:") || lower.contains(":memory:");
                let mut connect_opts = sqlx::sqlite::SqliteConnectOptions::from_str(&normalized)
                    .map_err(DbErr::from)?
                    .foreign_keys(opts.sqlite_foreign_keys)
                    .busy_timeout(opts.sqlite_busy_timeout);
                if !is_memory && opts.sqlite_wal {
                    connect_opts = connect_opts.journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
                }
                let mut pool_opts = sqlx::sqlite::SqlitePoolOptions::new()
                    .max_connections(opts.max_connections)
                    .min_connections(opts.min_connections)
                    .acquire_timeout(opts.connect_timeout);
                if let Some(idle) = opts.idle_timeout {
                    pool_opts = pool_opts.idle_timeout(idle);
                }
                if let Some(life) = opts.max_lifetime {
                    pool_opts = pool_opts.max_lifetime(life);
                }
                let pool = pool_opts
                    .connect_with(connect_opts)
                    .await
                    .map_err(DbErr::from)?;
                return Ok(Self {
                    inner: PoolInner::Sqlite(pool),
                    log_sql: opts.sqlx_logging,
                });
            }
            #[cfg(not(feature = "sqlite"))]
            return Err(DbErr::custom("sqlite feature is not enabled"));
        }
        if lower.starts_with("postgres://") || lower.starts_with("postgresql://") {
            connect_backend_pool!(
                "postgres",
                sqlx::postgres::PgPoolOptions,
                Postgres,
                &normalize_url_scheme(trimmed),
                opts
            );
        }
        if lower.starts_with("mysql://") || lower.starts_with("mariadb://") {
            connect_backend_pool!(
                "mysql",
                sqlx::mysql::MySqlPoolOptions,
                MySql,
                &normalize_url_scheme(trimmed),
                opts
            );
        }

        let redacted = redact_url_credentials(trimmed);
        Err(DbErr::custom(format!(
            "Unsupported DATABASE_URL scheme: {redacted}"
        )))
    }

    pub async fn close(self) -> std::result::Result<(), DbErr> {
        match self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(p) => p.close().await,
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(p) => p.close().await,
            #[cfg(feature = "mysql")]
            PoolInner::MySql(p) => p.close().await,
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            PoolInner::Unsupported => {}
        }
        Ok(())
    }

    #[cfg(feature = "postgres")]
    pub(crate) fn as_pg_pool(&self) -> Option<&sqlx::PgPool> {
        match &self.inner {
            PoolInner::Postgres(p) => Some(p),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    #[cfg(feature = "mysql")]
    pub(crate) fn as_mysql_pool(&self) -> Option<&sqlx::MySqlPool> {
        match &self.inner {
            PoolInner::MySql(p) => Some(p),
            #[allow(unreachable_patterns)]
            _ => None,
        }
    }

    /// Acquire a MySQL session-level named lock (`SELECT GET_LOCK(?, ?)`) on a
    /// dedicated pooled connection and return a cancel-safe [`MySqlNamedLockGuard`].
    ///
    /// Call [`MySqlNamedLockGuard::release`] **after** committing the protected
    /// transaction. If dropped early (future cancellation or panic), `Drop`
    /// spawns `SELECT RELEASE_LOCK(?)` on the same connection (or detaches it
    /// if no Tokio runtime is active) so the lock never leaks into the pool.
    pub async fn acquire_mysql_named_lock(
        &self,
        lock_name: &str,
        timeout_secs: u32,
    ) -> std::result::Result<MySqlNamedLockGuard, DbErr> {
        #[cfg(feature = "mysql")]
        #[allow(irrefutable_let_patterns)]
        if let PoolInner::MySql(pool) = &self.inner {
            let conn = pool.acquire().await.map_err(DbErr::from)?;
            let mut guard = MySqlNamedLockGuard {
                inner: Some((conn, lock_name.to_string())),
            };
            let got: Option<i32> = if let Some((ref mut conn, ref name)) = guard.inner {
                sqlx::query_scalar("SELECT GET_LOCK(?, ?)")
                    .bind(name)
                    .bind(timeout_secs)
                    .fetch_one(&mut **conn)
                    .await
                    .map_err(DbErr::from)?
            } else {
                None
            };
            if got != Some(1) {
                let _ = guard.inner.take();
                return Err(DbErr::custom(format!(
                    "Failed to acquire MySQL named lock `{lock_name}` within {timeout_secs}s"
                )));
            }
            return Ok(guard);
        }
        let _ = (lock_name, timeout_secs);
        Err(DbErr::custom(
            "acquire_mysql_named_lock requires a MySQL connection",
        ))
    }
}

/// Cancel-safe RAII guard for a MySQL session-level named lock (`GET_LOCK`)
/// held on a dedicated pooled connection.
pub struct MySqlNamedLockGuard {
    #[cfg(feature = "mysql")]
    inner: Option<(sqlx::pool::PoolConnection<sqlx::MySql>, String)>,
}

impl MySqlNamedLockGuard {
    /// Explicitly release the MySQL named lock on the exact connection that acquired it.
    pub async fn release(mut self) {
        #[cfg(feature = "mysql")]
        {
            let unlock_res = if let Some((ref mut conn, ref lock_name)) = self.inner {
                Some((
                    lock_name.clone(),
                    sqlx::query("SELECT RELEASE_LOCK(?)")
                        .bind(lock_name)
                        .execute(&mut **conn)
                        .await,
                ))
            } else {
                None
            };
            if let Some((lock_name, res)) = unlock_res {
                if let Some((conn, _)) = self.inner.take() {
                    if let Err(err) = res {
                        tracing::warn!(
                            lock_name = %lock_name,
                            error = %err,
                            "Failed to release MySQL named lock; detaching and closing connection"
                        );
                        let raw = conn.detach();
                        let _ = sqlx::Connection::close(raw).await;
                    }
                }
            }
        }
        #[cfg(not(feature = "mysql"))]
        let _ = &mut self;
    }
}

impl Drop for MySqlNamedLockGuard {
    fn drop(&mut self) {
        #[cfg(feature = "mysql")]
        if let Some((mut conn, lock_name)) = self.inner.take() {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                handle.spawn(async move {
                    if let Err(err) = sqlx::query("SELECT RELEASE_LOCK(?)")
                        .bind(&lock_name)
                        .execute(&mut *conn)
                        .await
                    {
                        tracing::warn!(
                            lock_name = %lock_name,
                            error = %err,
                            "Failed to release MySQL named lock during drop cleanup; detaching and closing connection"
                        );
                        let raw = conn.detach();
                        let _ = sqlx::Connection::close(raw).await;
                    }
                });
            } else {
                let _ = conn.detach();
            }
        }
    }
}

macro_rules! exec_prepared {
    ($enum_ty:ident, $val:expr, $conn:ident => $exec:expr, $stmt:expr) => {
        match $val {
            #[cfg(feature = "sqlite")]
            $enum_ty::Sqlite($conn) => {
                let res = bind_sqlite(
                    sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                    &$stmt.values,
                )
                .execute($exec)
                .await
                .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            $enum_ty::Postgres($conn) => {
                let res = bind_postgres(
                    sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                    &$stmt.values,
                )
                .execute($exec)
                .await
                .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            $enum_ty::MySql($conn) => {
                let res = bind_mysql(
                    sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                    &$stmt.values,
                )
                .execute($exec)
                .await
                .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            $enum_ty::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    };
}

macro_rules! fetch_one_prepared {
    ($enum_ty:ident, $val:expr, $conn:ident => $exec:expr, $stmt:expr) => {
        match $val {
            #[cfg(feature = "sqlite")]
            $enum_ty::Sqlite($conn) => Ok(bind_sqlite(
                sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                &$stmt.values,
            )
            .fetch_optional($exec)
            .await
            .map_err(DbErr::from)?
            .map(|r| QueryResult {
                inner: RowInner::Sqlite(r),
            })),
            #[cfg(feature = "postgres")]
            $enum_ty::Postgres($conn) => Ok(bind_postgres(
                sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                &$stmt.values,
            )
            .fetch_optional($exec)
            .await
            .map_err(DbErr::from)?
            .map(|r| QueryResult {
                inner: RowInner::Postgres(r),
            })),
            #[cfg(feature = "mysql")]
            $enum_ty::MySql($conn) => Ok(bind_mysql(
                sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                &$stmt.values,
            )
            .fetch_optional($exec)
            .await
            .map_err(DbErr::from)?
            .map(|r| QueryResult {
                inner: RowInner::MySql(r),
            })),
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            $enum_ty::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    };
}

macro_rules! fetch_all_prepared {
    ($enum_ty:ident, $val:expr, $conn:ident => $exec:expr, $stmt:expr) => {
        match $val {
            #[cfg(feature = "sqlite")]
            $enum_ty::Sqlite($conn) => Ok(bind_sqlite(
                sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                &$stmt.values,
            )
            .fetch_all($exec)
            .await
            .map_err(DbErr::from)?
            .into_iter()
            .map(|r| QueryResult {
                inner: RowInner::Sqlite(r),
            })
            .collect()),
            #[cfg(feature = "postgres")]
            $enum_ty::Postgres($conn) => Ok(bind_postgres(
                sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                &$stmt.values,
            )
            .fetch_all($exec)
            .await
            .map_err(DbErr::from)?
            .into_iter()
            .map(|r| QueryResult {
                inner: RowInner::Postgres(r),
            })
            .collect()),
            #[cfg(feature = "mysql")]
            $enum_ty::MySql($conn) => Ok(bind_mysql(
                sqlx::query(sqlx::AssertSqlSafe($stmt.sql.as_str())),
                &$stmt.values,
            )
            .fetch_all($exec)
            .await
            .map_err(DbErr::from)?
            .into_iter()
            .map(|r| QueryResult {
                inner: RowInner::MySql(r),
            })
            .collect()),
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            $enum_ty::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    };
}

fn record_sql_execution(
    backend: DatabaseBackend,
    log_sql: bool,
    sql: &str,
    elapsed: std::time::Duration,
    ok: bool,
) {
    let correlation = syathir_core::current_request_correlation();
    let duration_ms = elapsed.as_secs_f64() * 1000.0;
    let backend_name = match backend {
        DatabaseBackend::Postgres => "postgres",
        DatabaseBackend::Sqlite => "sqlite",
        DatabaseBackend::MySql => "mysql",
    };

    if log_sql {
        tracing::info!(
            db.system = backend_name,
            duration_ms = duration_ms,
            ok = ok,
            trace_id = ?correlation.trace_id,
            request_id = ?correlation.request_id,
            user_id = ?correlation.user_id,
            tenant_scope = ?correlation.tenant_scope,
            sql = %crate::profiler::normalize_sql_shape(sql),
            "SQL query executed"
        );
    }

    if let Some(profiler) = crate::profiler::global_query_profiler() {
        profiler.record_with_correlation(sql, elapsed, correlation.clone());
    }

    let shape = crate::profiler::normalize_sql_shape(sql);
    syathir_core::record_request_sql_trace(format!("[{duration_ms:.2}ms] {shape}"));

    syathir_core::notify_sql_observers(&syathir_core::SqlObservation {
        sql: sql.to_string(),
        duration_ms,
        backend: backend_name.to_string(),
        ok,
        correlation,
    });
}

#[async_trait]
impl ConnectionTrait for DatabaseConnection {
    fn get_database_backend(&self) -> DatabaseBackend {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(_) => DatabaseBackend::Sqlite,
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(_) => DatabaseBackend::Postgres,
            #[cfg(feature = "mysql")]
            PoolInner::MySql(_) => DatabaseBackend::MySql,
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            PoolInner::Unsupported => DatabaseBackend::Sqlite,
        }
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        let start = std::time::Instant::now();
        let res = exec_prepared!(PoolInner, &self.inner, p => p, stmt);
        record_sql_execution(
            self.get_database_backend(),
            self.log_sql,
            &stmt.sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        let start = std::time::Instant::now();
        let res = match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => {
                let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: r.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => {
                let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(pool)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: r.last_insert_id(),
                })
            }
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            PoolInner::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        };
        record_sql_execution(
            self.get_database_backend(),
            self.log_sql,
            sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        let start = std::time::Instant::now();
        let res = fetch_one_prepared!(PoolInner, &self.inner, p => p, stmt);
        record_sql_execution(
            self.get_database_backend(),
            self.log_sql,
            &stmt.sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        let start = std::time::Instant::now();
        let res = fetch_all_prepared!(PoolInner, &self.inner, p => p, stmt);
        record_sql_execution(
            self.get_database_backend(),
            self.log_sql,
            &stmt.sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }
}

enum TxInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::Transaction<'static, sqlx::Sqlite>),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::Transaction<'static, sqlx::Postgres>),
    #[cfg(feature = "mysql")]
    MySql(sqlx::Transaction<'static, sqlx::MySql>),
    #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
    Unsupported,
}

/// `DatabaseTransaction` type for connection.
pub struct DatabaseTransaction {
    backend: DatabaseBackend,
    log_sql: bool,
    inner: Arc<Mutex<Option<TxInner>>>,
    cleanup_sqls: Arc<Mutex<Vec<String>>>,
}

impl fmt::Debug for DatabaseTransaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseTransaction")
            .field("backend", &self.backend)
            .finish()
    }
}

impl Drop for DatabaseTransaction {
    fn drop(&mut self) {
        // Fast-path: no cleanup statements queued or transaction already completed.
        if self.cleanup_sqls.try_lock().is_ok_and(|g| g.is_empty()) {
            return;
        }
        if self.inner.try_lock().is_ok_and(|g| g.is_none()) {
            return;
        }

        let inner = Arc::clone(&self.inner);
        let cleanup_sqls = Arc::clone(&self.cleanup_sqls);
        if let Ok(handle) = tokio::runtime::Handle::try_current() {
            handle.spawn(async move {
                let cleanup = std::mem::take(&mut *cleanup_sqls.lock().await);
                if cleanup.is_empty() {
                    return;
                }
                let mut guard = inner.lock().await;
                if let Some(mut tx) = guard.take() {
                    Self::run_cleanup_on_tx(&mut tx, cleanup).await;
                    match tx {
                        #[cfg(feature = "sqlite")]
                        TxInner::Sqlite(t) => {
                            let _ = t.rollback().await;
                        }
                        #[cfg(feature = "postgres")]
                        TxInner::Postgres(t) => {
                            let _ = t.rollback().await;
                        }
                        #[cfg(feature = "mysql")]
                        TxInner::MySql(t) => {
                            let _ = t.rollback().await;
                        }
                        #[cfg(not(any(
                            feature = "sqlite",
                            feature = "postgres",
                            feature = "mysql"
                        )))]
                        TxInner::Unsupported => {}
                    }
                }
            });
        } else {
            tracing::warn!(
                backend = ?self.backend,
                "DatabaseTransaction dropped with pending session cleanup SQL outside a Tokio runtime"
            );
        }
    }
}

impl DatabaseTransaction {
    /// Register session-reset SQL statements (e.g. MySQL `SET SESSION ... = DEFAULT`)
    /// to run on this transaction's connection right before `commit()` or `rollback()`,
    /// preventing pooled connection state poisoning.
    pub(crate) async fn add_cleanup_sqls(&self, sqls: Vec<String>) {
        if !sqls.is_empty() {
            self.cleanup_sqls.lock().await.extend(sqls);
        }
    }

    async fn run_cleanup_on_tx(tx: &mut TxInner, sqls: Vec<String>) {
        #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
        let _ = (tx, sqls);
        #[cfg(any(feature = "sqlite", feature = "postgres", feature = "mysql"))]
        for sql in sqls {
            let res = match tx {
                #[cfg(feature = "sqlite")]
                TxInner::Sqlite(t) => sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
                    .execute(&mut **t)
                    .await
                    .map(|_| ()),
                #[cfg(feature = "postgres")]
                TxInner::Postgres(t) => sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
                    .execute(&mut **t)
                    .await
                    .map(|_| ()),
                #[cfg(feature = "mysql")]
                TxInner::MySql(t) => sqlx::raw_sql(sqlx::AssertSqlSafe(sql.clone()))
                    .execute(&mut **t)
                    .await
                    .map(|_| ()),
            };
            if let Err(err) = res {
                tracing::warn!(sql = %sql, error = %err, "Failed to run transaction session cleanup SQL");
            }
        }
    }

    pub async fn commit(self) -> std::result::Result<(), DbErr> {
        let mut guard = self.inner.lock().await;
        let mut tx = guard
            .take()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        let cleanup = std::mem::take(&mut *self.cleanup_sqls.lock().await);
        if !cleanup.is_empty() {
            Self::run_cleanup_on_tx(&mut tx, cleanup).await;
        }
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            TxInner::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    pub async fn rollback(self) -> std::result::Result<(), DbErr> {
        let mut guard = self.inner.lock().await;
        let mut tx = guard
            .take()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        let cleanup = std::mem::take(&mut *self.cleanup_sqls.lock().await);
        if !cleanup.is_empty() {
            Self::run_cleanup_on_tx(&mut tx, cleanup).await;
        }
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            TxInner::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        }
    }

    fn validate_savepoint_name(name: &str) -> std::result::Result<&str, DbErr> {
        if name.chars().next().is_some_and(|c| c.is_ascii_digit())
            || crate::validate_sql_ident(name).is_err()
        {
            return Err(DbErr::custom(format!("Invalid savepoint name: `{name}`")));
        }
        Ok(name)
    }

    pub async fn savepoint(&self, name: &str) -> std::result::Result<(), DbErr> {
        let sp = Self::validate_savepoint_name(name)?;
        self.execute_unprepared(&format!("SAVEPOINT {sp}")).await?;
        Ok(())
    }

    pub async fn release_savepoint(&self, name: &str) -> std::result::Result<(), DbErr> {
        let sp = Self::validate_savepoint_name(name)?;
        self.execute_unprepared(&format!("RELEASE SAVEPOINT {sp}"))
            .await?;
        Ok(())
    }

    pub async fn rollback_to_savepoint(&self, name: &str) -> std::result::Result<(), DbErr> {
        let sp = Self::validate_savepoint_name(name)?;
        self.execute_unprepared(&format!("ROLLBACK TO SAVEPOINT {sp}"))
            .await?;
        Ok(())
    }

    pub async fn with_savepoint<T, E, Fut>(&self, name: &str, fut: Fut) -> std::result::Result<T, E>
    where
        Fut: std::future::Future<Output = std::result::Result<T, E>>,
        E: From<DbErr>,
    {
        self.savepoint(name).await?;
        match fut.await {
            Ok(val) => {
                self.release_savepoint(name).await?;
                Ok(val)
            }
            Err(err) => {
                let _ = self.rollback_to_savepoint(name).await;
                Err(err)
            }
        }
    }
}

#[async_trait]
impl TransactionTrait for DatabaseConnection {
    async fn begin(&self) -> std::result::Result<DatabaseTransaction, DbErr> {
        let backend = self.get_database_backend();
        let tx_inner = match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => TxInner::Sqlite(pool.begin().await.map_err(DbErr::from)?),
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                TxInner::Postgres(pool.begin().await.map_err(DbErr::from)?)
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => TxInner::MySql(pool.begin().await.map_err(DbErr::from)?),
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            PoolInner::Unsupported => return Err(DbErr::custom("No SQL backend feature enabled")),
        };
        Ok(DatabaseTransaction {
            backend,
            log_sql: self.log_sql,
            inner: Arc::new(Mutex::new(Some(tx_inner))),
            cleanup_sqls: Arc::new(Mutex::new(Vec::new())),
        })
    }
}

#[async_trait]
impl ConnectionTrait for DatabaseTransaction {
    fn get_database_backend(&self) -> DatabaseBackend {
        self.backend
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        let start = std::time::Instant::now();
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        let res = exec_prepared!(TxInner, tx, t => &mut **t, stmt);
        record_sql_execution(
            self.backend,
            self.log_sql,
            &stmt.sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        let start = std::time::Instant::now();
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        let res = match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => {
                let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: r.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => {
                let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => {
                let r = sqlx::raw_sql(sqlx::AssertSqlSafe(sql.to_string()))
                    .execute(&mut **t)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: r.rows_affected(),
                    last_insert_id: r.last_insert_id(),
                })
            }
            #[cfg(not(any(feature = "sqlite", feature = "postgres", feature = "mysql")))]
            TxInner::Unsupported => Err(DbErr::custom("No SQL backend feature enabled")),
        };
        record_sql_execution(
            self.backend,
            self.log_sql,
            sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        let start = std::time::Instant::now();
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        let res = fetch_one_prepared!(TxInner, tx, t => &mut **t, stmt);
        record_sql_execution(
            self.backend,
            self.log_sql,
            &stmt.sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        let start = std::time::Instant::now();
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        let res = fetch_all_prepared!(TxInner, tx, t => &mut **t, stmt);
        record_sql_execution(
            self.backend,
            self.log_sql,
            &stmt.sql,
            start.elapsed(),
            res.is_ok(),
        );
        res
    }
}
