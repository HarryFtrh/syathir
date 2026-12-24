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
    pub(crate) conn: DatabaseConnection,
    scopes: Vec<(String, String)>,
    string_scopes: Vec<String>,
}

/// Active database transaction bound to validated tenant/isolation scopes.
pub struct ScopedTx {
    pub(crate) tx: DatabaseTransaction,
    scopes: Vec<(String, String)>,
    string_scopes: Vec<String>,
}

fn scope_key_matches(stored: &str, candidate: &str) -> bool {
    stored.eq_ignore_ascii_case(candidate)
        || candidate
            .strip_suffix("_id")
            .is_some_and(|base| stored.eq_ignore_ascii_case(base))
        || stored
            .strip_suffix("_id")
            .is_some_and(|base| candidate.eq_ignore_ascii_case(base))
}

impl DbExec for ScopedDb {
    fn as_query_conn(&self) -> QueryConn<'_> {
        QueryConn::Db(&self.conn)
    }

    fn active_scopes(&self) -> &[(String, String)] {
        &self.scopes
    }

    fn is_string_scope(&self, scope_key: &str) -> bool {
        self.string_scopes
            .iter()
            .any(|k| scope_key_matches(k, scope_key))
    }
}

impl DbExec for ScopedTx {
    fn as_query_conn(&self) -> QueryConn<'_> {
        QueryConn::Tx(&self.tx)
    }

    fn active_scopes(&self) -> &[(String, String)] {
        &self.scopes
    }

    fn is_string_scope(&self, scope_key: &str) -> bool {
        self.string_scopes
            .iter()
            .any(|k| scope_key_matches(k, scope_key))
    }
}

impl Db {
    /// Wrap this `Db` handle in a fail-closed [`ScopedDb`] bound to `scopes`.
    pub fn scoped(&self, scopes: &[(&str, &str)]) -> Result<ScopedDb> {
        let validated = validate_and_collect_scopes(scopes)?;
        Ok(ScopedDb {
            conn: self.conn.clone(),
            scopes: validated,
            string_scopes: Vec::new(),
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

/// Converts a scope string into a SQL parameter value, preserving leading-zero
/// identifiers (e.g. `"00123"`) as strings instead of coercing them to integers.
pub(crate) fn parse_scope_value(v: &str) -> crate::Value {
    let v = v.trim();
    let is_canonical_int =
        v == "0" || (!v.starts_with('0') && !v.starts_with("-0") && !v.starts_with('+'));
    if is_canonical_int {
        if let Ok(n) = v.parse::<i64>() {
            return n.into();
        }
    }
    v.to_string().into()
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

    /// Add or override a scope whose database column is `TEXT`/`VARCHAR`, ensuring the
    /// bound SQL parameter is always sent as a string even when `val` is all digits
    /// (preventing PostgreSQL `operator does not exist: text = bigint` errors).
    pub fn with_string_scope(
        mut self,
        col: impl Into<String>,
        val: impl Into<String>,
    ) -> Result<Self> {
        let key = col.into();
        let value = val.into();
        let validated = validate_and_collect_scopes(&[(key.as_str(), value.as_str())])?;
        let (clean_k, clean_v) = validated
            .into_iter()
            .next()
            .ok_or(SyathirError::Forbidden)?;
        if let Some(existing) = self
            .scopes
            .iter_mut()
            .find(|(k, _)| scope_key_matches(k, &clean_k))
        {
            existing.0 = clean_k.clone();
            existing.1 = clean_v;
        } else {
            self.scopes.push((clean_k.clone(), clean_v));
        }
        if !self
            .string_scopes
            .iter()
            .any(|k| scope_key_matches(k, &clean_k))
        {
            self.string_scopes.push(clean_k);
        }
        Ok(self)
    }

    /// Start a scoped [`crate::QueryBuilder`] on `table` with all active isolation scopes
    /// automatically enforced as locked [`crate::GlobalScope`] predicates (immune to OR-precedence
    /// leaks, `without_global_scope`, and enforced on writes/upserts/updates).
    ///
    /// # PostgreSQL Row-Level Security (RLS)
    /// This method runs queries on the connection pool with application-level locked
    /// `GlobalScope` predicates and does **not** execute `SET LOCAL app.current_<scope>_id`.
    /// When PostgreSQL RLS policies are enabled, use [`Self::transaction`] (which binds
    /// `SET LOCAL` on the transaction connection and yields a [`ScopedTx`]) so both RLS
    /// and application-level predicates are enforced.
    pub fn table(&self, table: impl Into<String>) -> crate::QueryBuilder<'_> {
        let mut qb = crate::QueryBuilder::new_conn(QueryConn::Db(&self.conn), table);
        for (k, v) in &self.scopes {
            let col = if k.ends_with("_id") {
                k.clone()
            } else {
                format!("{k}_id")
            };
            let val = if self.is_string_scope(k) {
                crate::Value::from(v.trim().to_string())
            } else {
                parse_scope_value(v)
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
        } else {
            crate::db::warn_rls_unsupported_once(self.backend());
        }

        let scoped_tx = ScopedTx {
            tx: txn,
            scopes: self.scopes.clone(),
            string_scopes: self.string_scopes.clone(),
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
            let val = if self.is_string_scope(k) {
                crate::Value::from(v.trim().to_string())
            } else {
                parse_scope_value(v)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_scope_value_preserves_leading_zeros() {
        assert_eq!(
            parse_scope_value("00123"),
            crate::Value::String(Some(Box::new("00123".to_string())))
        );
        assert_eq!(
            parse_scope_value(" 00123 "),
            crate::Value::String(Some(Box::new("00123".to_string())))
        );
        assert_eq!(
            parse_scope_value("+123"),
            crate::Value::String(Some(Box::new("+123".to_string())))
        );
        assert_eq!(
            parse_scope_value("-0"),
            crate::Value::String(Some(Box::new("-0".to_string())))
        );
        assert_eq!(parse_scope_value("0"), crate::Value::BigInt(Some(0)));
        assert_eq!(parse_scope_value("123"), crate::Value::BigInt(Some(123)));
        assert_eq!(parse_scope_value("-42"), crate::Value::BigInt(Some(-42)));
        assert_eq!(
            parse_scope_value("tenant-abc"),
            crate::Value::String(Some(Box::new("tenant-abc".to_string())))
        );
    }
}
