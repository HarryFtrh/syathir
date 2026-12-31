mod clauses;
mod exec;
mod exec_insert;
mod exec_update;
mod sql_gen;
pub(crate) mod types;
mod where_group;
mod where_ops;

#[cfg(all(test, feature = "sqlite"))]
mod tests;

pub use types::{
    max_per_page_limit, max_search_chars, max_search_tokens, KeysetPage, Page, SimplePage,
    MAX_PER_PAGE, MAX_SEARCH_CHARS, MAX_SEARCH_TOKENS,
};
pub use where_group::WhereGroup;

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, ExecResult,
    QueryResult, Statement, Value,
};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use types::{
    escape_like_literal, rewrite_raw_placeholders, validate_col_op, validate_ident_for_backend,
    CteClause, HavingClause, JoinClause, LateralJoinClause, LockMode, UnionClause, WhereClause,
    WindowClause,
};

#[derive(Clone, Copy)]
pub enum QueryConn<'a> {
    Db(&'a DatabaseConnection),
    Tx(&'a DatabaseTransaction),
    Replicated(&'a crate::replicated::ReplicatedDb),
}

impl QueryConn<'_> {
    pub(crate) fn backend(&self) -> DatabaseBackend {
        match self {
            Self::Db(c) => c.get_database_backend(),
            Self::Tx(t) => t.get_database_backend(),
            Self::Replicated(r) => r.primary().conn.get_database_backend(),
        }
    }

    async fn query_all(&self, stmt: Statement) -> Result<Vec<QueryResult>> {
        match self {
            Self::Db(c) => c.query_all(stmt).await,
            Self::Tx(t) => t.query_all(stmt).await,
            Self::Replicated(r) => {
                if crate::replicated::classify_statement(&stmt.sql)
                    == crate::replicated::QueryIntent::Read
                {
                    r.read().conn.query_all(stmt).await
                } else {
                    r.mark_written();
                    r.write().conn.query_all(stmt).await
                }
            }
        }
        .map_err(|e| SyathirError::Database(e.to_string()))
    }

    async fn query_one(&self, stmt: Statement) -> Result<Option<QueryResult>> {
        match self {
            Self::Db(c) => c.query_one(stmt).await,
            Self::Tx(t) => t.query_one(stmt).await,
            Self::Replicated(r) => {
                if crate::replicated::classify_statement(&stmt.sql)
                    == crate::replicated::QueryIntent::Read
                {
                    r.read().conn.query_one(stmt).await
                } else {
                    r.mark_written();
                    r.write().conn.query_one(stmt).await
                }
            }
        }
        .map_err(|e| SyathirError::Database(e.to_string()))
    }

    async fn execute(&self, stmt: Statement) -> Result<ExecResult> {
        match self {
            Self::Db(c) => c.execute(stmt).await,
            Self::Tx(t) => t.execute(stmt).await,
            Self::Replicated(r) => {
                r.mark_written();
                r.write().conn.execute(stmt).await
            }
        }
        .map_err(|e| SyathirError::Database(e.to_string()))
    }
}

pub trait DbExec: Sync {
    fn as_query_conn(&self) -> QueryConn<'_>;

    /// Active validated isolation/tenant scopes (`(scope_name, scope_value)`).
    fn active_scopes(&self) -> &[(String, String)] {
        &[]
    }

    /// Returns `true` when `scope_key` (or its `<name>_id` column equivalent) is explicitly
    /// bound as a SQL string (`TEXT`/`VARCHAR`) rather than auto-coerced to `BigInt`.
    fn is_string_scope(&self, _scope_key: &str) -> bool {
        false
    }
}

impl DbExec for crate::db::Db {
    fn as_query_conn(&self) -> QueryConn<'_> {
        QueryConn::Db(&self.conn)
    }
}

impl DbExec for crate::sql::Tx {
    fn as_query_conn(&self) -> QueryConn<'_> {
        QueryConn::Tx(&self.0)
    }
}

#[derive(Debug, Clone)]
pub(crate) enum GlobalScopeKind {
    Eq(Value),
    IsNull,
    IsNotNull,
}

#[derive(Debug, Clone)]
pub struct GlobalScope {
    pub column: String,
    pub value: Value,
    pub(crate) kind: GlobalScopeKind,
    /// Mandatory isolation/tenant scopes bound by `ScopedDb`/`ScopedTx` cannot be stripped
    /// via `without_global_scope` / `without_global_scopes`.
    pub(crate) locked: bool,
}

impl GlobalScope {
    pub fn eq(column: impl Into<String>, value: impl IntoParam) -> Self {
        let val = value.into_param();
        Self {
            column: column.into(),
            value: val.clone(),
            kind: GlobalScopeKind::Eq(val),
            locked: false,
        }
    }

    /// Create an equality global scope that always binds `value` as a SQL string (`TEXT`/`VARCHAR`),
    /// avoiding integer coercion even when `value` consists solely of ASCII digits.
    pub fn new_string(column: impl Into<String>, value: impl Into<String>) -> Self {
        Self::eq(column, value.into())
    }

    pub(crate) fn eq_locked(column: impl Into<String>, value: impl IntoParam) -> Self {
        let val = value.into_param();
        Self {
            column: column.into(),
            value: val.clone(),
            kind: GlobalScopeKind::Eq(val),
            locked: true,
        }
    }

    pub fn is_null(column: impl Into<String>) -> Self {
        Self {
            column: column.into(),
            value: Value::String(None),
            kind: GlobalScopeKind::IsNull,
            locked: false,
        }
    }

    pub fn is_not_null(column: impl Into<String>) -> Self {
        Self {
            column: column.into(),
            value: Value::String(None),
            kind: GlobalScopeKind::IsNotNull,
            locked: false,
        }
    }
}

#[derive(Clone)]
pub struct QueryBuilder<'a> {
    conn: QueryConn<'a>,
    table: String,
    ctes: Vec<CteClause>,
    distinct_flag: bool,
    columns: Vec<String>,
    raw_selects: Vec<String>,
    window_selects: Vec<WindowClause>,
    joins: Vec<JoinClause>,
    lateral_joins: Vec<LateralJoinClause>,
    wheres: Vec<WhereClause>,
    global_scopes: Vec<GlobalScope>,
    group_bys: Vec<String>,
    havings: Vec<HavingClause>,
    unions: Vec<UnionClause>,
    orders: Vec<(String, &'static str)>,
    raw_orders: Vec<String>,
    limit_val: Option<u64>,
    offset_val: Option<u64>,
    lock_mode: Option<LockMode>,
    pub(crate) scope_error: Option<String>,
    pub(crate) validation_error: Option<String>,
}

impl<'a> QueryBuilder<'a> {
    pub(crate) fn new(conn: &'a DatabaseConnection, table: impl Into<String>) -> Self {
        Self::new_conn(QueryConn::Db(conn), table)
    }

    pub(crate) fn backend(&self) -> DatabaseBackend {
        self.conn.backend()
    }

    pub(crate) fn new_conn(conn: QueryConn<'a>, table: impl Into<String>) -> Self {
        Self {
            conn,
            table: table.into(),
            ctes: Vec::new(),
            distinct_flag: false,
            columns: Vec::new(),
            raw_selects: Vec::new(),
            window_selects: Vec::new(),
            joins: Vec::new(),
            lateral_joins: Vec::new(),
            wheres: Vec::new(),
            global_scopes: Vec::new(),
            group_bys: Vec::new(),
            havings: Vec::new(),
            unions: Vec::new(),
            orders: Vec::new(),
            raw_orders: Vec::new(),
            limit_val: None,
            offset_val: None,
            lock_mode: None,
            scope_error: None,
            validation_error: None,
        }
    }

    pub(super) fn clone_with_conn<'b>(&self, conn: QueryConn<'b>) -> QueryBuilder<'b> {
        QueryBuilder {
            conn,
            table: self.table.clone(),
            ctes: self.ctes.clone(),
            distinct_flag: self.distinct_flag,
            columns: self.columns.clone(),
            raw_selects: self.raw_selects.clone(),
            window_selects: self.window_selects.clone(),
            joins: self.joins.clone(),
            lateral_joins: self.lateral_joins.clone(),
            wheres: self.wheres.clone(),
            global_scopes: self.global_scopes.clone(),
            group_bys: self.group_bys.clone(),
            havings: self.havings.clone(),
            unions: self.unions.clone(),
            orders: self.orders.clone(),
            raw_orders: self.raw_orders.clone(),
            limit_val: self.limit_val,
            offset_val: self.offset_val,
            lock_mode: self.lock_mode,
            scope_error: self.scope_error.clone(),
            validation_error: self.validation_error.clone(),
        }
    }

    pub(crate) fn record_validation_error(&mut self, err: SyathirError) {
        if self.validation_error.is_none() {
            self.validation_error = Some(err.to_string());
        }
    }

    pub(crate) fn check_validation_error(&self) -> Result<()> {
        if let Some(ref msg) = self.validation_error {
            return Err(SyathirError::Validation(msg.clone()));
        }
        Ok(())
    }

    /// Wrap any existing `WHERE` predicates in a single parenthesized group so that
    /// subsequent `AND` predicates (such as optimistic-lock version checks or keyset
    /// cursor bounds) cannot be bypassed by earlier top-level `OR` clauses.
    pub(crate) fn group_existing_wheres(mut self) -> Self {
        if !self.wheres.is_empty() {
            let existing = std::mem::take(&mut self.wheres);
            self.wheres.push(WhereClause::Group {
                or: false,
                clauses: existing,
            });
        }
        self
    }

    pub(crate) fn with_scope_error(mut self, message: impl Into<String>) -> Self {
        self.scope_error = Some(message.into());
        self
    }

    pub(crate) fn check_scope_error(&self) -> Result<()> {
        if let Some(ref msg) = self.scope_error {
            tracing::warn!(reason = %msg, "Fail-closed ORM scope check rejected query");
            return Err(SyathirError::Forbidden);
        }
        Ok(())
    }

    /// Return `(unqualified_col_name, expected_value)` for all mandatory locked equality scopes.
    pub(crate) fn locked_eq_scopes(&self) -> Vec<(&str, &Value)> {
        self.global_scopes
            .iter()
            .filter_map(|s| {
                if !s.locked {
                    return None;
                }
                match &s.kind {
                    GlobalScopeKind::Eq(v) => {
                        let col = s.column.rsplit('.').next().unwrap_or(&s.column).trim();
                        Some((col, v))
                    }
                    _ => None,
                }
            })
            .collect()
    }

    /// Reject any `UPDATE` attempting to mutate a mandatory locked scope column to another value.
    pub(crate) fn enforce_locked_update_fields(&self, fields: &[(&str, Value)]) -> Result<()> {
        self.check_scope_error()?;
        for (scope_col, expected) in self.locked_eq_scopes() {
            for (col, val) in fields {
                let unqualified = col.rsplit('.').next().unwrap_or(col).trim();
                if unqualified.eq_ignore_ascii_case(scope_col)
                    && !crate::scoped::values_scope_equal(val, expected)
                {
                    tracing::warn!(
                        table = %self.table,
                        col = %scope_col,
                        "Cross-tenant UPDATE of locked scope column rejected"
                    );
                    return Err(SyathirError::Forbidden);
                }
            }
        }
        Ok(())
    }

    /// Require every mandatory locked scope column to be present and equal to the active scope on single-row insert/upsert.
    pub(crate) fn enforce_locked_insert_fields(&self, fields: &[(&str, Value)]) -> Result<()> {
        self.check_scope_error()?;
        for (scope_col, expected) in self.locked_eq_scopes() {
            let mut matched_any = false;
            for (col, val) in fields {
                let unqualified = col.rsplit('.').next().unwrap_or(col).trim();
                if unqualified.eq_ignore_ascii_case(scope_col) {
                    matched_any = true;
                    if !crate::scoped::values_scope_equal(val, expected) {
                        tracing::warn!(
                            table = %self.table,
                            col = %scope_col,
                            "Cross-tenant INSERT/UPSERT rejected"
                        );
                        return Err(SyathirError::Forbidden);
                    }
                }
            }
            if !matched_any {
                tracing::warn!(
                    table = %self.table,
                    col = %scope_col,
                    "Unscoped INSERT/UPSERT rejected"
                );
                return Err(SyathirError::Forbidden);
            }
        }
        Ok(())
    }

    /// Require every mandatory locked scope column to be present and equal to the active scope across bulk rows.
    pub(crate) fn enforce_locked_insert_rows(
        &self,
        columns: &[&str],
        rows: &[Vec<Value>],
    ) -> Result<()> {
        self.check_scope_error()?;
        for (scope_col, expected) in self.locked_eq_scopes() {
            let matching_indices: Vec<usize> = columns
                .iter()
                .enumerate()
                .filter_map(|(i, c)| {
                    c.rsplit('.')
                        .next()
                        .unwrap_or(c)
                        .trim()
                        .eq_ignore_ascii_case(scope_col)
                        .then_some(i)
                })
                .collect();
            if matching_indices.is_empty() {
                tracing::warn!(
                    table = %self.table,
                    col = %scope_col,
                    "Bulk INSERT/UPSERT missing mandatory locked scope column"
                );
                return Err(SyathirError::Forbidden);
            }
            for row in rows {
                for &col_idx in &matching_indices {
                    if !row
                        .get(col_idx)
                        .is_some_and(|v| crate::scoped::values_scope_equal(v, expected))
                    {
                        tracing::warn!(
                            table = %self.table,
                            col = %scope_col,
                            "Cross-tenant bulk INSERT/UPSERT rejected"
                        );
                        return Err(SyathirError::Forbidden);
                    }
                }
            }
        }
        Ok(())
    }

    /// Reject single-column mutators (`increment`, `decrement`, `soft_delete`, `restore`)
    /// when targeting a locked scope column.
    pub(crate) fn enforce_not_locked_scope_col(&self, col: &str) -> Result<()> {
        self.check_scope_error()?;
        let unqualified = col.rsplit('.').next().unwrap_or(col).trim();
        for (scope_col, _) in self.locked_eq_scopes() {
            if unqualified.eq_ignore_ascii_case(scope_col) {
                tracing::warn!(
                    table = %self.table,
                    col = %scope_col,
                    "Mutation of locked scope column rejected"
                );
                return Err(SyathirError::Forbidden);
            }
        }
        Ok(())
    }

    fn table_qualifier(&self) -> Result<String> {
        let trimmed = self.table.trim();
        let parts: Vec<&str> = trimmed.split_whitespace().collect();
        let candidate = match parts.as_slice() {
            [tbl] => *tbl,
            [_, alias] => *alias,
            [_, kw, alias] if kw.eq_ignore_ascii_case("AS") => *alias,
            _ => trimmed,
        };
        validate_ident_for_backend(candidate, self.conn.backend())
    }

    /// Build correlated equality predicates (`AND <rt>.<col> = <base>.<col>`) for all
    /// mandatory locked equality scopes so subqueries on tenant-scoped child tables
    /// cannot leak cross-tenant rows.
    fn locked_subquery_correlated_predicates(&self, rt: &str, base: &str) -> Result<String> {
        let backend = self.conn.backend();
        let mut extra = String::new();
        for (scol, _) in self.locked_eq_scopes() {
            let col = validate_ident_for_backend(scol, backend)?;
            extra.push_str(&format!(" AND {rt}.{col} = {base}.{col}"));
        }
        Ok(extra)
    }

    /// Build parameterized equality predicates (`AND <rt>.<col> = ?` or `AND <rt>.<col> IS NULL`)
    /// and bind values for all mandatory locked equality scopes on `EXISTS` / `NOT EXISTS` subqueries.
    fn locked_subquery_param_predicates(&self, rt: &str) -> Result<(String, Vec<Value>)> {
        let backend = self.conn.backend();
        let locked = self.locked_eq_scopes();
        let mut extra = String::new();
        let mut params = Vec::with_capacity(locked.len());
        for (scol, val) in locked {
            let col = validate_ident_for_backend(scol, backend)?;
            if val.is_null() {
                extra.push_str(&format!(" AND {rt}.{col} IS NULL"));
            } else {
                extra.push_str(&format!(" AND {rt}.{col} = ?"));
                params.push(val.clone());
            }
        }
        Ok((extra, params))
    }
}
