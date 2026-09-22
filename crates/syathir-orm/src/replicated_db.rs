//! Read/Write replica splitting connection manager (Zino-inspired architecture).
//!
//! Directs read-only queries (SELECT) to read replicas while routing mutations
//! (INSERT/UPDATE/DELETE/BEGIN) and fail-closed transactions to the primary database.

use sea_orm::DatabaseTransaction;
use syathir_core::Result;

use crate::db::{Db, DbOptions};

/// Dual-pool database connection managing primary (Read/Write) and replica (Read-Only) pools.
#[derive(Clone)]
pub struct ReplicatedDb {
    primary: Db,
    replica: Option<Db>,
}

impl ReplicatedDb {
    /// Create a replicated DB instance from a primary connection and optional replica.
    pub fn new(primary: Db, replica: Option<Db>) -> Self {
        Self { primary, replica }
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
        Ok(Self { primary, replica })
    }

    /// Return handle to primary database connection (for write queries and transactions).
    pub fn write(&self) -> &Db {
        &self.primary
    }

    /// Return handle to read replica database connection, or fallback to primary if no replica is configured.
    pub fn read(&self) -> &Db {
        self.replica.as_ref().unwrap_or(&self.primary)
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
        self.primary
            .with_tenant_location_transaction(tenant_id, location_id, f)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_replicated_db_fallback_to_primary() {
        let primary = Db::memory().await.unwrap();
        let replicated = ReplicatedDb::new(primary.clone(), None);

        assert!(!replicated.has_replica());
        assert_eq!(replicated.read().backend(), replicated.write().backend());
        replicated.ping().await.unwrap();
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn test_replicated_db_with_separate_replica() {
        let primary = Db::memory().await.unwrap();
        let replica = Db::memory().await.unwrap();
        let replicated = ReplicatedDb::new(primary, Some(replica));

        assert!(replicated.has_replica());
        replicated.ping().await.unwrap();
    }
}
