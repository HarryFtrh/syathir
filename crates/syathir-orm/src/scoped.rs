use crate::db::{
    apply_postgres_rls_scopes, apply_tx_options, is_retryable_tx_error, validate_scope_pairs,
    Backend, Db, TxOptions,
};
use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, TransactionTrait,
};
use crate::query_builder::{DbExec, QueryConn};
use std::time::Duration;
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

/// Optional Axum extension listing scope keys/columns whose database columns are `TEXT`/`VARCHAR`
/// (e.g. `StringScopeColumns::new(["tenant_id", "branch_id"])`).
///
/// When installed as a router `Extension(StringScopeColumns)` (or configured via the
/// `SYATHIR_STRING_SCOPES` comma-separated environment variable), the [`ScopedDb`] extractor
/// marks matching scopes as string scopes so all-digit values stay bound as SQL `TEXT`.
#[derive(Debug, Clone, Default)]
pub struct StringScopeColumns(pub Vec<String>);

impl StringScopeColumns {
    pub fn new<I, S>(cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self(
            cols.into_iter()
                .map(Into::into)
                .map(|s| s.trim().to_string())
                .filter(|s| !s.is_empty())
                .collect(),
        )
    }
}

pub(crate) fn scope_key_matches(stored: &str, candidate: &str) -> bool {
    stored.eq_ignore_ascii_case(candidate)
        || candidate
            .strip_suffix("_id")
            .is_some_and(|base| stored.eq_ignore_ascii_case(base))
        || stored
            .strip_suffix("_id")
            .is_some_and(|base| candidate.eq_ignore_ascii_case(base))
}

fn value_as_i64(v: &crate::Value) -> Option<i64> {
    match v {
        crate::Value::TinyInt(Some(n)) => Some(i64::from(*n)),
        crate::Value::SmallInt(Some(n)) => Some(i64::from(*n)),
        crate::Value::Int(Some(n)) => Some(i64::from(*n)),
        crate::Value::BigInt(Some(n)) => Some(*n),
        _ => None,
    }
}

/// Compare two scope [`crate::Value`]s with integer widening so `Value::Int(Some(42))`
/// matches `Value::BigInt(Some(42))` while still rejecting type mismatches like
/// `Value::String("42")` vs `Value::BigInt(42)`.
pub(crate) fn values_scope_equal(a: &crate::Value, b: &crate::Value) -> bool {
    if a == b {
        return true;
    }
    if let (Some(ia), Some(ib)) = (value_as_i64(a), value_as_i64(b)) {
        return ia == ib;
    }
    false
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
            existing.0.clone_from(&clean_k);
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

    /// Mark one or more scope keys/columns as SQL string scopes (`TEXT`/`VARCHAR`) without
    /// changing their values.
    pub fn with_string_scope_columns<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        for raw in cols {
            let clean = raw.into().trim().to_string();
            if !clean.is_empty()
                && !self
                    .string_scopes
                    .iter()
                    .any(|k| scope_key_matches(k, &clean))
            {
                self.string_scopes.push(clean);
            }
        }
        self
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
        self.transaction_with_options(TxOptions::default(), f).await
    }

    /// Run a scoped transaction configured with [`TxOptions`] (isolation level, read-only,
    /// deferrable, lock/statement timeouts on PostgreSQL) while enforcing active scopes on
    /// [`ScopedTx`] and PostgreSQL `SET LOCAL` RLS.
    pub async fn transaction_with_options<F, T>(&self, opts: TxOptions, f: F) -> Result<T>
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

        let backend = self.backend();
        apply_tx_options(&txn, backend, &opts).await?;
        if backend == Backend::Postgres {
            apply_postgres_rls_scopes(&txn, &self.scopes).await?;
        } else {
            crate::db::warn_rls_unsupported_once(backend);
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

    /// Run a scoped [`TxOptions`] transaction with automatic retry on transient `40001` /
    /// serialization or deadlock conflicts.
    pub async fn transaction_with_options_retry<F, T>(
        &self,
        opts: TxOptions,
        max_attempts: u32,
        base_delay: Duration,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> Fn(
            &'c ScopedTx,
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
                    let delay = crate::db::retry_backoff_delay(base_delay, attempt);
                    tracing::warn!(
                        attempt,
                        max_attempts = attempts,
                        delay_ms = delay.as_millis() as u64,
                        isolation = opts.isolation.as_sql(),
                        error = %err,
                        "transient scoped transaction conflict — retrying"
                    );
                    tokio::time::sleep(delay).await;
                }
                Err(err) => return Err(err),
            }
        }
    }

    /// Convenience wrapper for running a `SERIALIZABLE` scoped transaction with retry on `40001` / deadlock.
    pub async fn transaction_serializable_retry<F, T>(
        &self,
        max_attempts: u32,
        base_delay: Duration,
        f: F,
    ) -> Result<T>
    where
        F: for<'c> Fn(
            &'c ScopedTx,
        ) -> std::pin::Pin<
            Box<dyn std::future::Future<Output = Result<T>> + Send + 'c>,
        >,
    {
        self.transaction_with_options_retry(TxOptions::serializable(), max_attempts, base_delay, f)
            .await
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
        let mut scoped = db.scoped_isolation(iso).map_err(|_| {
            (
                axum::http::StatusCode::FORBIDDEN,
                "Invalid or empty tenant/isolation scope for ScopedDb",
            )
        })?;
        if let Some(cols) = parts.extensions.get::<StringScopeColumns>() {
            scoped = scoped.with_string_scope_columns(cols.0.iter().cloned());
        }
        if let Ok(env_cols) = std::env::var("SYATHIR_STRING_SCOPES") {
            let parsed = env_cols
                .split(',')
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            scoped = scoped.with_string_scope_columns(parsed);
        }
        Ok(scoped)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(feature = "sqlite")]
    use crate::sql::SqlExt;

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

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn scoped_db_transaction_with_options_enforces_scope_and_rollback() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE invoices (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id INTEGER NOT NULL, status TEXT NOT NULL, amount INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap();
        db.table("invoices")
            .insert_many(
                &["tenant_id", "status", "amount"],
                &[
                    vec![1i64.into(), "open".into(), 100i64.into()],
                    vec![2i64.into(), "open".into(), 999i64.into()],
                ],
            )
            .await
            .unwrap();

        let t1 = db.for_tenant("1").unwrap();

        // ScopedTx must reject cross-tenant / missing-tenant inserts (fail-closed),
        // enforce tenant_id = 1 even when caller adds an OR predicate, and commit cleanly.
        let count_seen = t1
            .transaction_with_options(TxOptions::default(), |tx| {
                Box::pin(async move {
                    // Attempting to insert for tenant 2 inside tenant 1's ScopedTx must fail closed.
                    let spoof = tx
                        .table("invoices")
                        .insert(&[
                            ("tenant_id", 2i64.into()),
                            ("status", "spoof".into()),
                            ("amount", 1i64.into()),
                        ])
                        .await;
                    assert!(
                        matches!(spoof, Err(SyathirError::Forbidden)),
                        "cross-tenant insert inside ScopedTx must fail closed with Forbidden"
                    );

                    tx.table("invoices")
                        .insert(&[
                            ("tenant_id", 1i64.into()),
                            ("status", "draft".into()),
                            ("amount", 250i64.into()),
                        ])
                        .await?;
                    // Attempt OR-precedence bypass inside ScopedTx — locked GlobalScope must block tenant 2.
                    let rows = tx
                        .table("invoices")
                        .where_eq("status", "open")
                        .or_where_eq("status", "draft")
                        .rows()
                        .await?;
                    Ok(rows.len())
                })
            })
            .await
            .unwrap();
        assert_eq!(
            count_seen, 2,
            "tenant 1 must see only its own 2 rows, never tenant 2"
        );

        // Returning Err from transaction_with_options must roll back all writes.
        let rollback_res: Result<()> = t1
            .transaction_with_options(TxOptions::default(), |tx| {
                Box::pin(async move {
                    tx.table("invoices")
                        .insert(&[
                            ("tenant_id", 1i64.into()),
                            ("status", "should_rollback".into()),
                            ("amount", 500i64.into()),
                        ])
                        .await?;
                    Err(SyathirError::Validation("forced rollback".into()))
                })
            })
            .await;
        assert!(rollback_res.is_err());

        let rolled_back = t1
            .table("invoices")
            .where_eq("status", "should_rollback")
            .count()
            .await
            .unwrap();
        assert_eq!(rolled_back, 0, "failed ScopedTx must roll back writes");

        // Tenant 2's row must remain completely untouched.
        let t2_rows = db
            .for_tenant("2")
            .unwrap()
            .table("invoices")
            .count()
            .await
            .unwrap();
        assert_eq!(t2_rows, 1);
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn scoped_db_transaction_serializable_retry_retries_transient_and_aborts_non_retryable() {
        use std::sync::atomic::{AtomicU32, Ordering};
        use std::sync::Arc;

        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE ledger_entries (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id INTEGER NOT NULL, memo TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();

        let scoped = db.for_tenant("7").unwrap();
        let attempts = Arc::new(AtomicU32::new(0));
        let attempts_c = attempts.clone();

        let inserted_id = scoped
            .transaction_serializable_retry(4, Duration::from_millis(1), move |tx| {
                let attempts_c = attempts_c.clone();
                Box::pin(async move {
                    let n = attempts_c.fetch_add(1, Ordering::SeqCst) + 1;
                    tx.table("ledger_entries")
                        .insert(&[
                            ("tenant_id", 7i64.into()),
                            ("memo", format!("attempt-{n}").into()),
                        ])
                        .await?;
                    if n < 3 {
                        return Err(SyathirError::Database(
                            "ERROR 40001: could not serialize access due to concurrent update"
                                .into(),
                        ));
                    }
                    Ok(n)
                })
            })
            .await
            .unwrap();
        assert_eq!(inserted_id, 3);
        assert_eq!(attempts.load(Ordering::SeqCst), 3);

        // Only the final winning attempt's row should be committed (prior 2 rolled back).
        let rows = scoped.table("ledger_entries").rows().await.unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].try_get::<String>("", "memo").unwrap(), "attempt-3");

        // Non-retryable error must NOT retry (executes exactly once).
        let non_retry_attempts = Arc::new(AtomicU32::new(0));
        let non_retry_c = non_retry_attempts.clone();
        let err = scoped
            .transaction_serializable_retry(4, Duration::from_millis(1), move |_tx| {
                let non_retry_c = non_retry_c.clone();
                Box::pin(async move {
                    non_retry_c.fetch_add(1, Ordering::SeqCst);
                    Err::<(), _>(SyathirError::Validation("bad journal balance".into()))
                })
            })
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
        assert_eq!(
            non_retry_attempts.load(Ordering::SeqCst),
            1,
            "non-retryable error must abort immediately on first attempt"
        );
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn scoped_db_with_string_scope_binds_numeric_string_and_overrides_existing() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE docs (id INTEGER PRIMARY KEY AUTOINCREMENT, tenant_id TEXT NOT NULL, title TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        let scoped = db
            .for_tenant("12345")
            .unwrap()
            .with_string_scope("tenant_id", "12345")
            .unwrap();

        assert!(scoped.is_string_scope("tenant"));
        assert!(scoped.is_string_scope("tenant_id"));
        assert_eq!(scoped.scopes().len(), 1);
        assert_eq!(
            scoped.scopes()[0],
            ("tenant_id".to_string(), "12345".to_string())
        );

        // Numeric BigInt insert must fail closed because with_string_scope locked tenant_id as String.
        let wrong_type = scoped
            .table("docs")
            .insert(&[("tenant_id", 12345i64.into()), ("title", "bad".into())])
            .await;
        assert!(
            matches!(wrong_type, Err(SyathirError::Forbidden)),
            "with_string_scope must reject BigInt scope value on insert"
        );

        scoped
            .table("docs")
            .insert(&[("tenant_id", "12345".into()), ("title", "hello".into())])
            .await
            .unwrap();
        // Verify stored SQLite column type is TEXT (not INTEGER) and scoped lookup succeeds.
        let rows = db
            .table("docs")
            .select_raw("typeof(tenant_id) AS ty")
            .rows()
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(
            rows[0].try_get::<String>("", "ty").unwrap(),
            "text",
            "with_string_scope must bind all-digit tenant values as SQL String, not BigInt"
        );
        assert_eq!(scoped.table("docs").count().await.unwrap(), 1);
    }
}
