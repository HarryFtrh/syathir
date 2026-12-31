use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;

use crate::driver::DatabaseTransaction;
use syathir_core::Result;

use crate::db::{Db, DbOptions};

/// `ReplicatedDb` type for db.
pub struct ReplicatedDb {
    pub(crate) primary: Db,
    pub(crate) replicas: Vec<Db>,
    pub(crate) sticky_primary: Arc<AtomicBool>,
    pub(crate) rr_cursor: Arc<AtomicUsize>,
}

impl Clone for ReplicatedDb {
    /// Clones the pool handles sharing the same `sticky_primary` flag so
    /// read-after-write consistency holds across clones. Use [`Self::scoped`]
    /// for a request-isolated handle with a fresh `sticky_primary` flag.
    fn clone(&self) -> Self {
        Self {
            primary: self.primary.clone(),
            replicas: self.replicas.clone(),
            sticky_primary: self.sticky_primary.clone(),
            rr_cursor: self.rr_cursor.clone(),
        }
    }
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ReplicatedDb {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        if let Some(replicated) = parts.extensions.get::<Self>() {
            return Ok(replicated.scoped());
        }
        if let Some(db) = parts.extensions.get::<Db>() {
            return Ok(Self::new(db.clone(), None));
        }
        Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "ReplicatedDb extension missing — call app.with_replicated_database(db) or App::boot()",
        ))
    }
}

impl ReplicatedDb {
    pub fn new(primary: Db, replica: Option<Db>) -> Self {
        Self::with_replicas(primary, replica.into_iter().collect())
    }

    pub fn with_replicas(primary: Db, replicas: Vec<Db>) -> Self {
        Self {
            primary,
            replicas,
            sticky_primary: Arc::new(AtomicBool::new(false)),
            rr_cursor: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub async fn connect(primary_url: &str, replica_url: Option<&str>) -> Result<Self> {
        Self::connect_with(primary_url, replica_url, DbOptions::default()).await
    }

    pub async fn from_env() -> Result<Self> {
        let primary_url = std::env::var("DATABASE_URL")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| syathir_core::SyathirError::Config("DATABASE_URL is not set".into()))?;
        if let Ok(multi) = std::env::var("DATABASE_REPLICA_URLS") {
            let urls: Vec<String> = multi
                .split(',')
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty() && s != &primary_url)
                .collect();
            if !urls.is_empty() {
                let primary = Db::connect_with(&primary_url, DbOptions::default()).await?;
                let mut replicas = Vec::with_capacity(urls.len());
                for u in urls {
                    replicas.push(Db::connect_with(&u, DbOptions::default()).await?);
                }
                return Ok(Self::with_replicas(primary, replicas));
            }
        }
        let replica_url = std::env::var("DATABASE_REPLICA_URL")
            .or_else(|_| std::env::var("DATABASE_READ_URL"))
            .ok()
            .filter(|s| !s.trim().is_empty());
        Self::connect(&primary_url, replica_url.as_deref()).await
    }

    pub async fn connect_with(
        primary_url: &str,
        replica_url: Option<&str>,
        opts: DbOptions,
    ) -> Result<Self> {
        let replicas: Vec<&str> = replica_url.into_iter().collect();
        Self::connect_many_with(primary_url, &replicas, opts).await
    }

    pub async fn connect_many_with(
        primary_url: &str,
        replica_urls: &[&str],
        opts: DbOptions,
    ) -> Result<Self> {
        let primary = Db::connect_with(primary_url, opts.clone()).await?;
        let mut replicas = Vec::new();
        for r_url in replica_urls {
            let trimmed = r_url.trim();
            if !trimmed.is_empty() && trimmed != primary_url {
                replicas.push(Db::connect_with(trimmed, opts.clone()).await?);
            }
        }
        Ok(Self::with_replicas(primary, replicas))
    }

    pub async fn close_all(&self) {
        if let Err(err) = self.primary.conn.clone().close().await {
            tracing::warn!(error = %err, "Failed to close primary database pool on shutdown");
        }
        for (idx, replica) in self.replicas.iter().enumerate() {
            if let Err(err) = replica.conn.clone().close().await {
                tracing::warn!(
                    replica_index = idx,
                    error = %err,
                    "Failed to close read-replica database pool on shutdown"
                );
            }
        }
    }

    pub fn scoped(&self) -> Self {
        Self {
            primary: self.primary.clone(),
            replicas: self.replicas.clone(),
            sticky_primary: Arc::new(AtomicBool::new(false)),
            rr_cursor: self.rr_cursor.clone(),
        }
    }

    /// Non-mutating reference to the primary pool (does NOT set `sticky_primary`).
    pub fn primary(&self) -> &Db {
        &self.primary
    }

    pub fn write(&self) -> &Db {
        self.mark_written();
        &self.primary
    }

    pub fn read(&self) -> &Db {
        if self.is_sticky() || self.replicas.is_empty() {
            &self.primary
        } else {
            let idx = self.rr_cursor.fetch_add(1, Ordering::Relaxed) % self.replicas.len();
            &self.replicas[idx]
        }
    }

    /// Executes a read operation against a replica (round-robin) and automatically
    /// fails over to remaining replicas and finally the primary only on transient/connection errors.
    pub async fn query_with_fallback<F, Fut, T>(&self, mut op: F) -> Result<T>
    where
        F: FnMut(Db) -> Fut,
        Fut: std::future::Future<Output = Result<T>>,
    {
        if self.is_sticky() || self.replicas.is_empty() {
            return op(self.primary.clone()).await;
        }
        let n = self.replicas.len();
        let start = self.rr_cursor.fetch_add(1, Ordering::Relaxed) % n;
        for offset in 0..n {
            let idx = (start + offset) % n;
            match op(self.replicas[idx].clone()).await {
                Ok(val) => return Ok(val),
                Err(err) if is_transient_replica_error(&err) => {
                    tracing::warn!(
                        replica_index = idx,
                        error = %err,
                        "Read replica transient/connection error; failing over"
                    );
                }
                Err(err) => return Err(err),
            }
        }
        op(self.primary.clone()).await
    }

    pub fn is_sticky(&self) -> bool {
        self.sticky_primary.load(Ordering::Acquire)
    }

    pub fn mark_written(&self) {
        self.sticky_primary.store(true, Ordering::Release);
    }

    pub fn reset_sticky(&self) {
        self.sticky_primary.store(false, Ordering::Release);
    }

    pub fn has_replica(&self) -> bool {
        !self.replicas.is_empty()
    }

    pub fn replica_count(&self) -> usize {
        self.replicas.len()
    }

    pub async fn ping(&self) -> Result<()> {
        self.primary.ping().await?;
        for r in &self.replicas {
            r.ping().await?;
        }
        Ok(())
    }

    pub async fn transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.mark_written();
        self.primary.transaction(f).await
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
        if self.primary.backend() != crate::db::Backend::Postgres {
            return Err(syathir_core::SyathirError::Config(
                "Db::with_scope_transaction requires PostgreSQL RLS; use ScopedDb::transaction for cross-backend tenant isolation".into(),
            ));
        }
        self.mark_written();
        self.primary.with_isolation_transaction(isolation, f).await
    }

    pub async fn begin(&self) -> Result<crate::Tx> {
        self.mark_written();
        self.primary.begin().await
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
        E: From<syathir_core::SyathirError>,
        F: for<'c> FnOnce(
            &'c crate::Tx,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = std::result::Result<T, E>> + Send + 'c>,
        >,
    {
        self.mark_written();
        self.primary.run_tx(f).await
    }

    pub async fn with_scope_transaction<F, T>(&self, scopes: &[(&str, &str)], f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        if self.primary.backend() != crate::db::Backend::Postgres {
            return Err(syathir_core::SyathirError::Config(
                "Db::with_scope_transaction requires PostgreSQL RLS; use ScopedDb::transaction for cross-backend tenant isolation".into(),
            ));
        }
        self.mark_written();
        self.primary.with_scope_transaction(scopes, f).await
    }
}

pub(crate) fn is_transient_replica_error_msg(msg: &str) -> bool {
    let lower = msg.to_ascii_lowercase();
    lower.contains("connection")
        || lower.contains("broken pipe")
        || lower.contains("eof")
        || lower.contains("refused")
        || lower.contains("reset by peer")
        || lower.contains("pool")
        || lower.contains("closed")
        || lower.contains("unreachable")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("temporarily unavailable")
        || lower.contains("conflict with recovery")
        || lower.contains("terminating connection")
        || lower.contains("admin shutdown")
        || lower.contains("network")
        || lower.contains("failed to connect")
        || lower.contains("57p01")
        || lower.contains("57p02")
        || lower.contains("57p03")
        || lower.contains("08000")
        || lower.contains("08003")
        || lower.contains("08006")
        || lower.contains("40001")
}

pub(crate) fn is_transient_replica_error(err: &syathir_core::SyathirError) -> bool {
    match err {
        syathir_core::SyathirError::Timeout(_) | syathir_core::SyathirError::Io(_) => true,
        syathir_core::SyathirError::Database(msg) => is_transient_replica_error_msg(msg),
        _ => false,
    }
}

impl crate::query_builder::DbExec for ReplicatedDb {
    fn as_query_conn(&self) -> crate::query_builder::QueryConn<'_> {
        crate::query_builder::QueryConn::Replicated(self)
    }
}
