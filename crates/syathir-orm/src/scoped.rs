use crate::db::{apply_postgres_rls_scopes, validate_scope_pairs, Backend, Db};
use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, TransactionTrait,
};
use crate::query_builder::{DbExec, QueryConn};
use syathir_core::scope::IsolationScopes;
use syathir_core::{Result, SyathirError};

fn validate_and_collect_scopes(scopes: &[(&str, &str)]) -> Result<Vec<(String, String)>> {
    if scopes.is_empty() {
        return Err(SyathirError::Forbidden);
    }
    validate_scope_pairs(scopes).map_err(|_| SyathirError::Forbidden)
}

/// Fail-closed database handle bound to one or more tenant/isolation scopes.
///
/// Works identically across Postgres (RLS via `ScopedTx`), SQLite, and MySQL by
/// enforcing active scopes inside `Record` / `ModelQuery` operations.
#[derive(Clone)]
pub struct ScopedDb {
    pub conn: DatabaseConnection,
    scopes: Vec<(String, String)>,
}

/// Active database transaction bound to validated tenant/isolation scopes.
pub struct ScopedTx {
    pub tx: DatabaseTransaction,
    scopes: Vec<(String, String)>,
}

impl DbExec for ScopedDb {
    fn as_query_conn(&self) -> QueryConn<'_> {
        QueryConn::Db(&self.conn)
    }

    fn active_scopes(&self) -> &[(String, String)] {
        &self.scopes
    }
}

impl DbExec for ScopedTx {
    fn as_query_conn(&self) -> QueryConn<'_> {
        QueryConn::Tx(&self.tx)
    }

    fn active_scopes(&self) -> &[(String, String)] {
        &self.scopes
    }
}

impl Db {
    /// Wrap this `Db` handle in a fail-closed [`ScopedDb`] bound to `scopes`.
    pub fn scoped(&self, scopes: &[(&str, &str)]) -> Result<ScopedDb> {
        let validated = validate_and_collect_scopes(scopes)?;
        Ok(ScopedDb {
            conn: self.conn.clone(),
            scopes: validated,
        })
    }

    /// Wrap this `Db` handle in a fail-closed [`ScopedDb`] bound to [`IsolationScopes`].
    pub fn scoped_isolation(&self, isolation: &IsolationScopes) -> Result<ScopedDb> {
        self.scoped(&isolation.as_slice())
    }

    /// Convenience helper for `db.scoped(&[("tenant", tenant_id)])`.
    pub fn for_tenant(&self, tenant_id: &str) -> Result<ScopedDb> {
        self.scoped(&[("tenant", tenant_id)])
    }
}

impl ScopedDb {
    pub fn backend(&self) -> Backend {
        match self.conn.get_database_backend() {
            DatabaseBackend::Sqlite => Backend::Sqlite,
            DatabaseBackend::Postgres => Backend::Postgres,
            DatabaseBackend::MySql => Backend::MySql,
        }
    }

    pub fn scopes(&self) -> &[(String, String)] {
        &self.scopes
    }

    /// Start a scoped [`crate::QueryBuilder`] on `table` with all active isolation scopes
    /// automatically enforced as locked [`crate::GlobalScope`] predicates (immune to OR-precedence
    /// leaks, `without_global_scope`, and enforced on writes/upserts/updates).
    pub fn table(&self, table: impl Into<String>) -> crate::QueryBuilder<'_> {
        let mut qb = crate::QueryBuilder::new_conn(QueryConn::Db(&self.conn), table);
        for (k, v) in &self.scopes {
            let col = if k.ends_with("_id") {
                k.clone()
            } else {
                format!("{k}_id")
            };
            let val: crate::Value = if let Ok(n) = v.parse::<i64>() {
                n.into()
            } else {
                v.clone().into()
            };
            qb = qb.with_global_scope(crate::GlobalScope::eq_locked(col, val));
        }
        qb
    }

    /// Run a scoped transaction carrying active scopes on [`ScopedTx`] (all backends)
    /// and binding `app.current_<scope>_id` session settings on Postgres for RLS.
    pub async fn transaction<F, T>(&self, f: F) -> Result<T>
    where
        F: for<'c> FnOnce(
            &'c ScopedTx,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        let txn = self
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        if self.backend() == Backend::Postgres {
            apply_postgres_rls_scopes(&txn, &self.scopes).await?;
        }

        let scoped_tx = ScopedTx {
            tx: txn,
            scopes: self.scopes.clone(),
        };

        match f(&scoped_tx).await {
            Ok(val) => {
                scoped_tx
                    .tx
                    .commit()
                    .await
                    .map_err(|e| SyathirError::Database(e.to_string()))?;
                Ok(val)
            }
            Err(err) => {
                let _ = scoped_tx.tx.rollback().await;
                Err(err)
            }
        }
    }
}

impl ScopedTx {
    pub fn scopes(&self) -> &[(String, String)] {
        &self.scopes
    }

    /// Start a scoped [`crate::QueryBuilder`] inside this transaction with all active
    /// isolation scopes automatically enforced as locked [`crate::GlobalScope`] predicates.
    pub fn table(&self, table: impl Into<String>) -> crate::QueryBuilder<'_> {
        let mut qb = crate::QueryBuilder::new_conn(QueryConn::Tx(&self.tx), table);
        for (k, v) in &self.scopes {
            let col = if k.ends_with("_id") {
                k.clone()
            } else {
                format!("{k}_id")
            };
            let val: crate::Value = if let Ok(n) = v.parse::<i64>() {
                n.into()
            } else {
                v.clone().into()
            };
            qb = qb.with_global_scope(crate::GlobalScope::eq_locked(col, val));
        }
        qb
    }
}

#[cfg(feature = "http")]
impl<S: Send + Sync> axum::extract::FromRequestParts<S> for ScopedDb {
    type Rejection = (axum::http::StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        let db = parts.extensions.get::<Db>().ok_or((
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "Db extension missing — call app.with_database(db)",
        ))?;
        let iso = parts.extensions.get::<IsolationScopes>().ok_or((
            axum::http::StatusCode::FORBIDDEN,
            "Missing required tenant/isolation scope for ScopedDb",
        ))?;
        db.scoped_isolation(iso).map_err(|_| {
            (
                axum::http::StatusCode::FORBIDDEN,
                "Invalid or empty tenant/isolation scope for ScopedDb",
            )
        })
    }
}
