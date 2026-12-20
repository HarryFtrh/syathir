mod exec;
mod sql_gen;
pub(crate) mod types;
mod where_group;

#[cfg(all(test, feature = "sqlite"))]
mod tests;

pub use types::{
    max_per_page_limit, KeysetPage, Page, SimplePage, MAX_PER_PAGE, MAX_SEARCH_CHARS,
    MAX_SEARCH_TOKENS,
};
pub use where_group::WhereGroup;

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, ExecResult,
    QueryResult, Statement, Value,
};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use types::{
    escape_like_literal, rewrite_raw_placeholders, sanitize_search_query, validate_col_op,
    validate_expr_or_alias, validate_ident, CteClause, HavingClause, JoinClause,
    LateralJoinClause, LockMode, UnionClause, WhereClause, WindowClause,
};

#[derive(Clone, Copy)]
pub enum QueryConn<'a> {
    Db(&'a DatabaseConnection),
    Tx(&'a DatabaseTransaction),
    Replicated(&'a crate::replicated::ReplicatedDb),
}

impl<'a> QueryConn<'a> {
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
}

impl<'a> QueryBuilder<'a> {
    pub(crate) fn new(conn: &'a DatabaseConnection, table: impl Into<String>) -> Self {
        Self::new_conn(QueryConn::Db(conn), table)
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
        }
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
                        let col = s.column.rsplit('.').next().unwrap_or(&s.column);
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
                let unqualified = col.rsplit('.').next().unwrap_or(col);
                if unqualified.eq_ignore_ascii_case(scope_col) && val != expected {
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
                let unqualified = col.rsplit('.').next().unwrap_or(col);
                if unqualified.eq_ignore_ascii_case(scope_col) {
                    matched_any = true;
                    if val != expected {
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
                    if row.get(col_idx) != Some(expected) {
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
        let unqualified = col.rsplit('.').next().unwrap_or(col);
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

    pub fn with_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.ctes.push(CteClause {
            name: name.to_string(),
            recursive: false,
            sql: cte_sql.to_string(),
            params,
        });
        self
    }

    pub fn with_recursive_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.ctes.push(CteClause {
            name: name.to_string(),
            recursive: true,
            sql: cte_sql.to_string(),
            params,
        });
        self
    }

    pub fn union(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.unions.push(UnionClause {
            all: false,
            sql: select_sql.to_string(),
            params,
        });
        self
    }

    pub fn union_all(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.unions.push(UnionClause {
            all: true,
            sql: select_sql.to_string(),
            params,
        });
        self
    }

    pub fn when<F>(self, condition: bool, f: F) -> Self
    where
        F: FnOnce(Self) -> Self,
    {
        if condition {
            f(self)
        } else {
            self
        }
    }

    pub fn when_some<T, F>(self, opt: Option<T>, f: F) -> Self
    where
        F: FnOnce(Self, T) -> Self,
    {
        if let Some(val) = opt {
            f(self, val)
        } else {
            self
        }
    }

    pub fn distinct(mut self) -> Self {
        self.distinct_flag = true;
        self
    }

    pub fn select(mut self, cols: &[&str]) -> Self {
        self.columns = cols.iter().map(|c| (*c).to_string()).collect();
        self
    }

    pub fn select_raw(mut self, expr: &str) -> Self {
        self.raw_selects.push(expr.to_string());
        self
    }

    /// Add a SQL window function select expression (`<func_expr> OVER (PARTITION BY ... ORDER BY ...) AS <alias>`).
    pub fn select_window(
        mut self,
        func_expr: &str,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.window_selects.push(WindowClause {
            func_expr: func_expr.to_string(),
            partition_by: partition_by.iter().map(|c| (*c).to_string()).collect(),
            order_by: order_by
                .iter()
                .map(|(c, d)| ((*c).to_string(), (*d).to_string()))
                .collect(),
            alias: alias.to_string(),
        });
        self
    }

    /// Add an `INNER JOIN LATERAL (<subquery_sql>) AS <alias> ON TRUE` clause (PostgreSQL / MySQL 8+).
    pub fn join_lateral(
        mut self,
        subquery_sql: &str,
        alias: &str,
        params: Vec<Value>,
    ) -> Self {
        self.lateral_joins.push(LateralJoinClause {
            kind: "JOIN LATERAL",
            sql: subquery_sql.to_string(),
            alias: alias.to_string(),
            params,
        });
        self
    }

    /// Add a `LEFT JOIN LATERAL (<subquery_sql>) AS <alias> ON TRUE` clause (PostgreSQL / MySQL 8+).
    pub fn left_join_lateral(
        mut self,
        subquery_sql: &str,
        alias: &str,
        params: Vec<Value>,
    ) -> Self {
        self.lateral_joins.push(LateralJoinClause {
            kind: "LEFT JOIN LATERAL",
            sql: subquery_sql.to_string(),
            alias: alias.to_string(),
            params,
        });
        self
    }

    pub fn with_count(
        mut self,
        related_table: &str,
        fk_col: &str,
        owner_col: &str,
        alias: &str,
    ) -> Self {
        if let (Ok(rt), Ok(fk), Ok(oc), Ok(al), Ok(base)) = (
            validate_ident(related_table),
            validate_ident(fk_col),
            validate_ident(owner_col),
            validate_ident(alias),
            validate_ident(&self.table),
        ) {
            if self.columns.is_empty() && self.raw_selects.is_empty() {
                self.columns.push(format!("{base}.*"));
            }
            self.raw_selects.push(format!(
                "(SELECT COUNT(*) FROM {rt} WHERE {rt}.{fk} = {base}.{oc}) AS {al}"
            ));
        }
        self
    }

    pub fn with_global_scope(mut self, scope: GlobalScope) -> Self {
        self.global_scopes.push(scope);
        self
    }

    pub fn with_global_scope_null(mut self, col: &str) -> Self {
        self.global_scopes.push(GlobalScope::is_null(col));
        self
    }

    pub fn with_global_scope_not_null(mut self, col: &str) -> Self {
        self.global_scopes.push(GlobalScope::is_not_null(col));
        self
    }

    pub fn without_global_scope(mut self, column: &str) -> Self {
        self.global_scopes.retain(|s| s.locked || s.column != column);
        self
    }

    pub fn without_global_scopes(mut self) -> Self {
        self.global_scopes.retain(|s| s.locked);
        self
    }

    fn format_window_over(partition_by: &[&str], order_by: &[(&str, &str)]) -> Option<String> {
        let mut parts = Vec::new();
        if !partition_by.is_empty() {
            let cols: std::result::Result<Vec<_>, _> =
                partition_by.iter().map(|c| validate_ident(c)).collect();
            parts.push(format!("PARTITION BY {}", cols.ok()?.join(", ")));
        }
        if !order_by.is_empty() {
            let mut ord = Vec::with_capacity(order_by.len());
            for (col, dir) in order_by {
                let c = validate_ident(col).ok()?;
                let d = if dir.eq_ignore_ascii_case("DESC") {
                    "DESC"
                } else {
                    "ASC"
                };
                ord.push(format!("{c} {d}"));
            }
            parts.push(format!("ORDER BY {}", ord.join(", ")));
        }
        Some(parts.join(" "))
    }

    fn preserve_base_star(&mut self) {
        if self.columns.is_empty() && self.raw_selects.is_empty() {
            if let Ok(base) = validate_ident(&self.table) {
                self.columns.push(format!("{base}.*"));
            }
        }
    }

    pub fn select_row_number(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        if let (Some(over), Ok(al)) = (Self::format_window_over(partition_by, order_by), validate_ident(alias)) {
            self.preserve_base_star();
            self.raw_selects.push(format!("ROW_NUMBER() OVER ({over}) AS {al}"));
        }
        self
    }

    pub fn select_rank(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        if let (Some(over), Ok(al)) = (Self::format_window_over(partition_by, order_by), validate_ident(alias)) {
            self.preserve_base_star();
            self.raw_selects.push(format!("RANK() OVER ({over}) AS {al}"));
        }
        self
    }

    pub fn select_running_sum(
        mut self,
        col: &str,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        if let (Ok(c), Some(over), Ok(al)) = (
            validate_ident(col),
            Self::format_window_over(partition_by, order_by),
            validate_ident(alias),
        ) {
            self.preserve_base_star();
            self.raw_selects.push(format!("SUM({c}) OVER ({over}) AS {al}"));
        }
        self
    }

    pub fn join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.joins.push(JoinClause {
            kind: "INNER JOIN",
            table: table.to_string(),
            left_col: left_col.to_string(),
            right_col: right_col.to_string(),
        });
        self
    }

    pub fn left_join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.joins.push(JoinClause {
            kind: "LEFT JOIN",
            table: table.to_string(),
            left_col: left_col.to_string(),
            right_col: right_col.to_string(),
        });
        self
    }

    pub fn right_join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.joins.push(JoinClause {
            kind: "RIGHT JOIN",
            table: table.to_string(),
            left_col: left_col.to_string(),
            right_col: right_col.to_string(),
        });
        self
    }

    pub fn where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    pub fn or_where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_ne(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "!=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_gt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">",
            val: val.into_param(),
        });
        self
    }

    pub fn where_gte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_lt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<",
            val: val.into_param(),
        });
        self
    }

    pub fn where_lte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        let op = match self.conn.backend() {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op,
            val: pattern.into().into_param(),
        });
        self
    }

    pub fn or_where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        let op = match self.conn.backend() {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        self.wheres.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op,
            val: pattern.into().into_param(),
        });
        self
    }

    pub fn where_starts_with(mut self, col: &str, prefix: &str) -> Self {
        let Some(clean) = sanitize_search_query(prefix) else {
            return self;
        };
        let op = match self.conn.backend() {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        let escaped = format!("{}%", escape_like_literal(&clean));
        self.wheres.push(WhereClause::LikeEscaped {
            or: false,
            col: col.to_string(),
            op,
            val: escaped.into_param(),
        });
        self
    }

    pub fn search(mut self, cols: &[&str], query: Option<&str>) -> Self {
        if cols.is_empty() {
            return self;
        }
        let Some(clean) = query.and_then(sanitize_search_query) else {
            return self;
        };
        let op = match self.conn.backend() {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        for token in clean.split_whitespace().take(MAX_SEARCH_TOKENS) {
            let pat = format!("%{}%", escape_like_literal(token));
            let mut group = Vec::with_capacity(cols.len());
            for (i, c) in cols.iter().enumerate() {
                group.push(WhereClause::LikeEscaped {
                    or: i > 0,
                    col: (*c).to_string(),
                    op,
                    val: pat.clone().into_param(),
                });
            }
            self.wheres.push(WhereClause::Group {
                or: false,
                clauses: group,
            });
        }
        self
    }

    pub fn where_fulltext(mut self, cols: &[&str], query: Option<&str>) -> Self {
        if cols.is_empty() {
            return self;
        }
        let Some(clean) = query.and_then(sanitize_search_query) else {
            return self;
        };
        self.wheres.push(WhereClause::FullText {
            cols: cols.iter().map(|c| (*c).to_string()).collect(),
            query: clean,
        });
        self
    }

    pub fn where_null(mut self, col: &str) -> Self {
        self.wheres.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: false,
        });
        self
    }

    pub fn where_not_null(mut self, col: &str) -> Self {
        self.wheres.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: true,
        });
        self
    }

    pub fn where_in<I, V>(mut self, col: &str, vals: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: IntoParam,
    {
        self.wheres.push(WhereClause::InList {
            or: false,
            col: col.to_string(),
            negated: false,
            vals: vals.into_iter().map(IntoParam::into_param).collect(),
        });
        self
    }

    pub fn where_not_in<I, V>(mut self, col: &str, vals: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: IntoParam,
    {
        self.wheres.push(WhereClause::InList {
            or: false,
            col: col.to_string(),
            negated: true,
            vals: vals.into_iter().map(IntoParam::into_param).collect(),
        });
        self
    }

    pub fn where_between(
        mut self,
        col: &str,
        min: impl IntoParam,
        max: impl IntoParam,
    ) -> Self {
        self.wheres.push(WhereClause::Between {
            or: false,
            col: col.to_string(),
            min: min.into_param(),
            max: max.into_param(),
        });
        self
    }

    pub fn where_date_range<V: IntoParam>(
        mut self,
        col: &str,
        from: Option<V>,
        to: Option<V>,
    ) -> Self {
        if let Some(f) = from {
            self = self.where_gte(col, f);
        }
        if let Some(t) = to {
            self = self.where_lte(col, t);
        }
        self
    }

    pub fn where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        let sub = f(WhereGroup::new(self.conn.backend()));
        if !sub.clauses.is_empty() {
            self.wheres.push(WhereClause::Group {
                or: false,
                clauses: sub.clauses,
            });
        }
        self
    }

    pub fn or_where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        let sub = f(WhereGroup::new(self.conn.backend()));
        if !sub.clauses.is_empty() {
            self.wheres.push(WhereClause::Group {
                or: true,
                clauses: sub.clauses,
            });
        }
        self
    }

    pub fn group_by(mut self, cols: &[&str]) -> Self {
        self.group_bys.extend(cols.iter().map(|c| (*c).to_string()));
        self
    }

    pub fn having(mut self, func: &str, col: &str, op: &str, val: impl IntoParam) -> Self {
        let canonical_func = match func.trim().to_ascii_uppercase().as_str() {
            "COUNT" => "COUNT",
            "SUM" => "SUM",
            "AVG" => "AVG",
            "MIN" => "MIN",
            "MAX" => "MAX",
            _ => "INVALID_FUNC",
        };
        let canonical_op = match op.trim() {
            "=" => "=",
            "!=" | "<>" => "!=",
            ">" => ">",
            ">=" => ">=",
            "<" => "<",
            "<=" => "<=",
            _ => "INVALID_OP",
        };
        self.havings.push(HavingClause {
            func: canonical_func,
            col: col.to_string(),
            op: canonical_op,
            val: val.into_param(),
        });
        self
    }

    pub fn for_update(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdate);
        self
    }

    pub fn for_update_skip_locked(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdateSkipLocked);
        self
    }

    pub fn for_update_nowait(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdateNowait);
        self
    }

    pub fn for_share(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForShare);
        self
    }

    pub fn for_share_skip_locked(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForShareSkipLocked);
        self
    }

    pub fn for_share_nowait(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForShareNowait);
        self
    }

    pub fn where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.wheres.push(WhereClause::ColOp {
            or: false,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    pub fn or_where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.wheres.push(WhereClause::ColOp {
            or: true,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    pub fn where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Raw {
            or: false,
            sql: sql.to_string(),
            params,
        });
        self
    }

    pub fn or_where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Raw {
            or: true,
            sql: sql.to_string(),
            params,
        });
        self
    }

    pub fn where_exists_raw(mut self, subquery_sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Exists {
            or: false,
            negated: false,
            subquery_sql: subquery_sql.to_string(),
            params,
        });
        self
    }

    pub fn where_not_exists_raw(mut self, subquery_sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Exists {
            or: false,
            negated: true,
            subquery_sql: subquery_sql.to_string(),
            params,
        });
        self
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
        validate_ident(candidate)
    }

    pub fn where_has(mut self, related_table: &str, fk_col: &str, owner_col: &str) -> Self {
        if let (Ok(rt), Ok(fk), Ok(oc), Ok(base)) = (
            validate_ident(related_table),
            validate_ident(fk_col),
            validate_ident(owner_col),
            self.table_qualifier(),
        ) {
            self.wheres.push(WhereClause::Exists {
                or: false,
                negated: false,
                subquery_sql: format!("SELECT 1 FROM {rt} WHERE {rt}.{fk} = {base}.{oc}"),
                params: Vec::new(),
            });
        } else {

            self.wheres.push(WhereClause::Raw {
                or: false,
                sql: "1 = 0".to_string(),
                params: Vec::new(),
            });
        }
        self
    }

    pub fn where_doesnt_have(mut self, related_table: &str, fk_col: &str, owner_col: &str) -> Self {
        if let (Ok(rt), Ok(fk), Ok(oc), Ok(base)) = (
            validate_ident(related_table),
            validate_ident(fk_col),
            validate_ident(owner_col),
            self.table_qualifier(),
        ) {
            self.wheres.push(WhereClause::Exists {
                or: false,
                negated: true,
                subquery_sql: format!("SELECT 1 FROM {rt} WHERE {rt}.{fk} = {base}.{oc}"),
                params: Vec::new(),
            });
        } else {
            self.wheres.push(WhereClause::Raw {
                or: false,
                sql: "1 = 0".to_string(),
                params: Vec::new(),
            });
        }
        self
    }

    pub fn where_json_eq(mut self, col: &str, key_path: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::JsonEq {
            or: false,
            col: col.to_string(),
            path: key_path.to_string(),
            val: val.into_param(),
        });
        self
    }

    pub fn where_json_contains(mut self, col: &str, json_val: serde_json::Value) -> Self {
        self.wheres.push(WhereClause::JsonContains {
            or: false,
            col: col.to_string(),
            json: json_val,
        });
        self
    }

    pub fn where_json_has_key(mut self, col: &str, key: &str) -> Self {
        self.wheres.push(WhereClause::JsonHasKey {
            or: false,
            col: col.to_string(),
            key: key.to_string(),
        });
        self
    }

    pub fn reorder(mut self) -> Self {
        self.orders.clear();
        self.raw_orders.clear();
        self
    }

    pub fn clear_offset(mut self) -> Self {
        self.offset_val = None;
        self
    }

    pub fn order_asc(mut self, col: &str) -> Self {
        self.orders.push((col.to_string(), "ASC"));
        self
    }

    pub fn order_desc(mut self, col: &str) -> Self {
        self.orders.push((col.to_string(), "DESC"));
        self
    }

    pub fn order_raw(mut self, expr: &str) -> Self {
        self.raw_orders.push(expr.to_string());
        self
    }

    pub fn latest(self) -> Self {
        self.order_desc("id")
    }

    pub fn oldest(self) -> Self {
        self.order_asc("id")
    }

    pub fn latest_by(self, col: &str) -> Self {
        self.order_desc(col)
    }

    pub fn oldest_by(self, col: &str) -> Self {
        self.order_asc(col)
    }

    pub fn page(self, page: u64, per_page: u64) -> Self {
        self.page_with_max(page, per_page, types::max_per_page_limit())
    }

    pub fn page_with_max(self, page: u64, per_page: u64, max_per_page: u64) -> Self {
        let cap = max_per_page.max(1);
        let limit = per_page.clamp(1, cap);
        let offset = page.saturating_sub(1).saturating_mul(limit);
        self.limit(limit).offset(offset)
    }

    pub fn limit(mut self, n: u64) -> Self {
        self.limit_val = Some(n);
        self
    }

    pub fn offset(mut self, n: u64) -> Self {
        self.offset_val = Some(n);
        self
    }

}
