//! Dual-pool database connection manager with sticky read-after-write protection.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use sea_orm::DatabaseTransaction;
use syathir_core::Result;

use crate::db::{Db, DbOptions};

/// Dual-pool database connection managing primary (Read/Write) and replica (Read-Only) pools
/// with automatic query routing and sticky read-after-write replication lag prevention.
#[derive(Clone)]
pub struct ReplicatedDb {
    pub(crate) primary: Db,
    pub(crate) replica: Option<Db>,
    pub(crate) sticky_primary: Arc<AtomicBool>,
}

impl ReplicatedDb {
    /// Create a replicated DB instance from a primary connection and optional replica.
    pub fn new(primary: Db, replica: Option<Db>) -> Self {
        Self {
            primary,
            replica,
            sticky_primary: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Connect with primary and optional replica URLs using default pool options.
    pub async fn connect(primary_url: &str, replica_url: Option<&str>) -> Result<Self> {
        Self::connect_with(primary_url, replica_url, DbOptions::default()).await
    }

    /// Connect with primary and optional replica URLs using explicit options.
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

    /// Create a request-scoped handle with an independent sticky read-after-write flag.
    ///
    /// Prevents writes in one concurrent HTTP request from inadvertently sticking reads
    /// to the primary database in unrelated parallel requests.
    pub fn scoped(&self) -> Self {
        Self {
            primary: self.primary.clone(),
            replica: self.replica.clone(),
            sticky_primary: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Explicit handle to primary database connection (escape hatch for manual writes).
    pub fn write(&self) -> &Db {
        &self.primary
    }

    /// Explicit handle to read replica database connection (escape hatch for manual reads).
    /// Falls back to primary if no replica is configured.
    pub fn read(&self) -> &Db {
        self.replica.as_ref().unwrap_or(&self.primary)
    }

    /// Returns whether this connection is pinned to the primary database
    /// due to a previous write in this request lifecycle (Sticky Read-After-Write).
    pub fn is_sticky(&self) -> bool {
        self.sticky_primary.load(Ordering::Acquire)
    }

    /// Mark that a write has occurred, pinning subsequent reads to the primary database.
    pub fn mark_written(&self) {
        self.sticky_primary.store(true, Ordering::Release);
    }

    /// Reset sticky flag, allowing read queries to return to replica pool.
    pub fn reset_sticky(&self) {
        self.sticky_primary.store(false, Ordering::Release);
    }

    /// Whether this setup has an active, separate read replica pool.
    pub fn has_replica(&self) -> bool {
        self.replica.is_some()
    }

    /// Ping both primary and replica databases.
    pub async fn ping(&self) -> Result<()> {
        self.primary.ping().await?;
        if let Some(ref r) = self.replica {
            r.ping().await?;
        }
        Ok(())
    }

    /// Execute closure inside an ACID transaction on the primary connection.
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

    /// Execute closure inside an isolation-scoped transaction on the primary connection (Fail-Closed RLS).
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

    /// Execute closure inside a tenant-scoped transaction on the primary connection.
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

    /// Execute closure inside a tenant- and location-scoped transaction on primary (Fail-Closed RLS).
    pub async fn with_tenant_location_transaction<F, T>(
        &self,
        tenant_id: &str,
        location_id: Option<&str>,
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
        self.primary
            .with_tenant_location_transaction(tenant_id, location_id, f)
            .await
    }

    /// Execute closure inside an N-scope isolated transaction on primary (Fail-Closed RLS).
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
