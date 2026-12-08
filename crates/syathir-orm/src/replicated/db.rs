use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use crate::driver::DatabaseTransaction;
use syathir_core::Result;

use crate::db::{Db, DbOptions};

#[derive(Clone)]
pub struct ReplicatedDb {
    pub(crate) primary: Db,
    pub(crate) replica: Option<Db>,
    pub(crate) sticky_primary: Arc<AtomicBool>,
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ReplicatedDb {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        if let Some(replicated) = parts.extensions.get::<ReplicatedDb>() {
            return Ok(replicated.scoped());
        }
        if let Some(db) = parts.extensions.get::<Db>() {
            return Ok(ReplicatedDb::new(db.clone(), None));
        }
        Err((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "ReplicatedDb extension missing — call app.with_replicated_database(db) or App::boot()",
        ))
    }
}

impl ReplicatedDb {

    pub fn new(primary: Db, replica: Option<Db>) -> Self {
        Self {
            primary,
            replica,
            sticky_primary: Arc::new(AtomicBool::new(false)),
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
        let primary = Db::connect_with(primary_url, opts.clone()).await?;
        let replica = if let Some(r_url) = replica_url {
            let trimmed = r_url.trim();
            if !trimmed.is_empty() && trimmed != primary_url {
                Some(Db::connect_with(trimmed, opts).await?)
            } else {
                None
            }
        } else {
            None
        };
        Ok(Self::new(primary, replica))
    }

    pub fn scoped(&self) -> Self {
        Self {
            primary: self.primary.clone(),
            replica: self.replica.clone(),
            sticky_primary: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn write(&self) -> &Db {
        &self.primary
    }

    pub fn read(&self) -> &Db {
        self.replica.as_ref().unwrap_or(&self.primary)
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
        self.replica.is_some()
    }

    pub async fn ping(&self) -> Result<()> {
        self.primary.ping().await?;
        if let Some(ref r) = self.replica {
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
        self.mark_written();
        self.primary.with_isolation_transaction(isolation, f).await
    }

    pub async fn with_tenant_transaction<F, T>(&self, tenant_id: &str, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.mark_written();
        self.primary.with_tenant_transaction(tenant_id, f).await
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

    pub async fn with_scope_transaction<F, T>(
        &self,
        scopes: &[(&str, &str)],
        f: F,
    ) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c DatabaseTransaction,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.mark_written();
        self.primary.with_scope_transaction(scopes, f).await
    }
}
