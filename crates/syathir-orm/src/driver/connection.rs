use super::decode::*;
use super::*;

#[async_trait]
pub trait ConnectionTrait: Send + Sync {
    fn get_database_backend(&self) -> DatabaseBackend;

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr>;

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr>;

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr>;

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr>;
}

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
}

#[derive(Clone)]
pub struct DatabaseConnection {
    inner: PoolInner,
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
            });
        }
        #[cfg(not(feature = $feat))]
        return Err(DbErr::custom(concat!($feat, " feature is not enabled")));
    }};
}

pub(super) fn redact_url_credentials(url: &str) -> String {
    let trimmed = url.trim();
    if let Some(scheme_end) = trimmed.find("://") {
        let after_scheme = &trimmed[scheme_end + 3..];
        let authority_end = after_scheme
            .find(['/', '?', '#'])
            .unwrap_or(after_scheme.len());
        let authority = &after_scheme[..authority_end];
        if let Some(at_pos) = authority.rfind('@') {
            let prefix = &trimmed[..scheme_end + 3];
            let rest = &after_scheme[at_pos + 1..];
            return format!("{prefix}***@{rest}");
        }
    }
    trimmed.to_string()
}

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
                    .foreign_keys(true)
                    .busy_timeout(std::time::Duration::from_secs(5));
                if !is_memory {
                    connect_opts =
                        connect_opts.journal_mode(sqlx::sqlite::SqliteJournalMode::Wal);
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
}

macro_rules! exec_prepared {
    ($enum_ty:ident, $val:expr, $conn:ident => $exec:expr, $stmt:expr) => {
        match $val {
            #[cfg(feature = "sqlite")]
            $enum_ty::Sqlite($conn) => {
                let res = bind_sqlite(sqlx::query(&$stmt.sql), &$stmt.values)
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
                let res = bind_postgres(sqlx::query(&$stmt.sql), &$stmt.values)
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
                let res = bind_mysql(sqlx::query(&$stmt.sql), &$stmt.values)
                    .execute($exec)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    };
}

macro_rules! fetch_one_prepared {
    ($enum_ty:ident, $val:expr, $conn:ident => $exec:expr, $stmt:expr) => {
        match $val {
            #[cfg(feature = "sqlite")]
            $enum_ty::Sqlite($conn) => Ok(bind_sqlite(sqlx::query(&$stmt.sql), &$stmt.values)
                .fetch_optional($exec)
                .await
                .map_err(DbErr::from)?
                .map(|r| QueryResult { inner: RowInner::Sqlite(r) })),
            #[cfg(feature = "postgres")]
            $enum_ty::Postgres($conn) => Ok(bind_postgres(sqlx::query(&$stmt.sql), &$stmt.values)
                .fetch_optional($exec)
                .await
                .map_err(DbErr::from)?
                .map(|r| QueryResult { inner: RowInner::Postgres(r) })),
            #[cfg(feature = "mysql")]
            $enum_ty::MySql($conn) => Ok(bind_mysql(sqlx::query(&$stmt.sql), &$stmt.values)
                .fetch_optional($exec)
                .await
                .map_err(DbErr::from)?
                .map(|r| QueryResult { inner: RowInner::MySql(r) })),
        }
    };
}

macro_rules! fetch_all_prepared {
    ($enum_ty:ident, $val:expr, $conn:ident => $exec:expr, $stmt:expr) => {
        match $val {
            #[cfg(feature = "sqlite")]
            $enum_ty::Sqlite($conn) => Ok(bind_sqlite(sqlx::query(&$stmt.sql), &$stmt.values)
                .fetch_all($exec)
                .await
                .map_err(DbErr::from)?
                .into_iter()
                .map(|r| QueryResult { inner: RowInner::Sqlite(r) })
                .collect()),
            #[cfg(feature = "postgres")]
            $enum_ty::Postgres($conn) => Ok(bind_postgres(sqlx::query(&$stmt.sql), &$stmt.values)
                .fetch_all($exec)
                .await
                .map_err(DbErr::from)?
                .into_iter()
                .map(|r| QueryResult { inner: RowInner::Postgres(r) })
                .collect()),
            #[cfg(feature = "mysql")]
            $enum_ty::MySql($conn) => Ok(bind_mysql(sqlx::query(&$stmt.sql), &$stmt.values)
                .fetch_all($exec)
                .await
                .map_err(DbErr::from)?
                .into_iter()
                .map(|r| QueryResult { inner: RowInner::MySql(r) })
                .collect()),
        }
    };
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
        }
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        exec_prepared!(PoolInner, &self.inner, p => p, stmt)
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        match &self.inner {
            #[cfg(feature = "sqlite")]
            PoolInner::Sqlite(pool) => {
                let res = sqlx::raw_sql(sql).execute(pool).await.map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            PoolInner::Postgres(pool) => {
                let res = sqlx::raw_sql(sql).execute(pool).await.map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => {
                let res = sqlx::raw_sql(sql).execute(pool).await.map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        fetch_one_prepared!(PoolInner, &self.inner, p => p, stmt)
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        fetch_all_prepared!(PoolInner, &self.inner, p => p, stmt)
    }
}

enum TxInner {
    #[cfg(feature = "sqlite")]
    Sqlite(sqlx::Transaction<'static, sqlx::Sqlite>),
    #[cfg(feature = "postgres")]
    Postgres(sqlx::Transaction<'static, sqlx::Postgres>),
    #[cfg(feature = "mysql")]
    MySql(sqlx::Transaction<'static, sqlx::MySql>),
}

pub struct DatabaseTransaction {
    backend: DatabaseBackend,
    inner: Arc<Mutex<Option<TxInner>>>,
}

impl fmt::Debug for DatabaseTransaction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DatabaseTransaction")
            .field("backend", &self.backend)
            .finish()
    }
}

impl DatabaseTransaction {

    pub async fn commit(self) -> std::result::Result<(), DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .take()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => t.commit().await.map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => t.commit().await.map_err(DbErr::from),
        }
    }

    pub async fn rollback(self) -> std::result::Result<(), DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .take()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => t.rollback().await.map_err(DbErr::from),
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => t.rollback().await.map_err(DbErr::from),
        }
    }

    fn validate_savepoint_name(name: &str) -> std::result::Result<&str, DbErr> {
        if name.is_empty()
            || !name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_')
            || name.chars().next().is_some_and(|c| c.is_ascii_digit())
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

    pub async fn with_savepoint<T, E, Fut>(
        &self,
        name: &str,
        fut: Fut,
    ) -> std::result::Result<T, E>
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
            PoolInner::Postgres(pool) => TxInner::Postgres(pool.begin().await.map_err(DbErr::from)?),
            #[cfg(feature = "mysql")]
            PoolInner::MySql(pool) => TxInner::MySql(pool.begin().await.map_err(DbErr::from)?),
        };
        Ok(DatabaseTransaction {
            backend,
            inner: Arc::new(Mutex::new(Some(tx_inner))),
        })
    }
}

#[async_trait]
impl ConnectionTrait for DatabaseTransaction {
    fn get_database_backend(&self) -> DatabaseBackend {
        self.backend
    }

    async fn execute(&self, stmt: Statement) -> std::result::Result<ExecResult, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        exec_prepared!(TxInner, tx, t => &mut **t, stmt)
    }

    async fn execute_unprepared(&self, sql: &str) -> std::result::Result<ExecResult, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        match tx {
            #[cfg(feature = "sqlite")]
            TxInner::Sqlite(t) => {
                let res = sqlx::Executor::execute(&mut **t, sql)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_rowid().max(0) as u64,
                })
            }
            #[cfg(feature = "postgres")]
            TxInner::Postgres(t) => {
                let res = sqlx::Executor::execute(&mut **t, sql)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: 0,
                })
            }
            #[cfg(feature = "mysql")]
            TxInner::MySql(t) => {
                let res = sqlx::Executor::execute(&mut **t, sql)
                    .await
                    .map_err(DbErr::from)?;
                Ok(ExecResult {
                    rows_affected: res.rows_affected(),
                    last_insert_id: res.last_insert_id(),
                })
            }
        }
    }

    async fn query_one(&self, stmt: Statement) -> std::result::Result<Option<QueryResult>, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        fetch_one_prepared!(TxInner, tx, t => &mut **t, stmt)
    }

    async fn query_all(&self, stmt: Statement) -> std::result::Result<Vec<QueryResult>, DbErr> {
        let mut guard = self.inner.lock().await;
        let tx = guard
            .as_mut()
            .ok_or_else(|| DbErr::custom("Transaction already completed"))?;
        fetch_all_prepared!(TxInner, tx, t => &mut **t, stmt)
    }
}

