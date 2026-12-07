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
