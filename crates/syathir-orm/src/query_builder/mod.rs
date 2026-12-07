//! Fluent, SQL-injection-safe Query Builder (`db.table("products").where_eq(...).get()`).
//!
//! Automatically adapts parameter placeholders (`$1, $2` for PostgreSQL, `?` for SQLite/MySQL),
//! quotes reserved SQL keywords, and validates all table/column identifiers.

mod exec;
mod sql_gen;
mod types;
mod where_group;

#[cfg(all(test, feature = "sqlite"))]
mod tests;

pub use types::{KeysetPage, Page, SimplePage, MAX_PER_PAGE, MAX_SEARCH_CHARS, MAX_SEARCH_TOKENS};
pub use where_group::WhereGroup;

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, ExecResult,
    QueryResult, Statement, Value,
};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use types::{
    escape_like_literal, rewrite_raw_placeholders, sanitize_search_query, validate_col_op,
    validate_expr_or_alias, validate_ident, CteClause, HavingClause, JoinClause, LockMode,
    UnionClause, WhereClause,
};

/// Borrowed database connection or active transaction for [`QueryBuilder`].
#[derive(Clone, Copy)]
pub enum QueryConn<'a> {
    Db(&'a DatabaseConnection),
    Tx(&'a DatabaseTransaction),
}

impl<'a> QueryConn<'a> {
    fn backend(&self) -> DatabaseBackend {
        match self {
            Self::Db(c) => c.get_database_backend(),
            Self::Tx(t) => t.get_database_backend(),
        }
    }

    async fn query_all(&self, stmt: Statement) -> Result<Vec<QueryResult>> {
        match self {
            Self::Db(c) => c.query_all(stmt).await,
            Self::Tx(t) => t.query_all(stmt).await,
        }
        .map_err(|e| SyathirError::Database(e.to_string()))
    }

    async fn query_one(&self, stmt: Statement) -> Result<Option<QueryResult>> {
        match self {
            Self::Db(c) => c.query_one(stmt).await,
            Self::Tx(t) => t.query_one(stmt).await,
        }
        .map_err(|e| SyathirError::Database(e.to_string()))
    }

    async fn execute(&self, stmt: Statement) -> Result<ExecResult> {
        match self {
            Self::Db(c) => c.execute(stmt).await,
            Self::Tx(t) => t.execute(stmt).await,
        }
        .map_err(|e| SyathirError::Database(e.to_string()))
    }
}

/// Trait implemented for [`crate::Db`] and [`crate::Tx`] so [`QueryBuilder`] and [`crate::Record`]
/// methods work identically inside and outside ACID transactions.
pub trait DbExec: Sync {
    fn as_query_conn(&self) -> QueryConn<'_>;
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

/// Application-level global scope filter (e.g. `tenant_id` / `branch_id` / soft-delete `deleted_at IS NULL`).
#[derive(Debug, Clone)]
pub struct GlobalScope {
    pub column: String,
    pub value: Value,
    pub(crate) kind: GlobalScopeKind,
}

impl GlobalScope {
    pub fn eq(column: impl Into<String>, value: impl IntoParam) -> Self {
        let val = value.into_param();
        Self {
            column: column.into(),
            value: val.clone(),
            kind: GlobalScopeKind::Eq(val),
        }
    }

    pub fn is_null(column: impl Into<String>) -> Self {
        Self {
            column: column.into(),
            value: Value::String(None),
            kind: GlobalScopeKind::IsNull,
        }
    }

    pub fn is_not_null(column: impl Into<String>) -> Self {
        Self {
            column: column.into(),
            value: Value::String(None),
            kind: GlobalScopeKind::IsNotNull,
        }
    }
}

/// Fluent SQL query builder created via [`crate::Db::table`] or [`crate::Tx::table`].
pub struct QueryBuilder<'a> {
    conn: QueryConn<'a>,
    table: String,
    ctes: Vec<CteClause>,
    distinct_flag: bool,
    columns: Vec<String>,
    raw_selects: Vec<String>,
    joins: Vec<JoinClause>,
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
            joins: Vec::new(),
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
        }
    }

    /// Attach a Common Table Expression (`WITH name AS (cte_sql)`).
    /// `?` placeholders inside `cte_sql` automatically adapt to `$N` on PostgreSQL.
    pub fn with_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.ctes.push(CteClause {
            name: name.to_string(),
            recursive: false,
            sql: cte_sql.to_string(),
            params,
        });
        self
    }

    /// Attach a recursive Common Table Expression (`WITH RECURSIVE name AS (cte_sql)`).
    pub fn with_recursive_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.ctes.push(CteClause {
            name: name.to_string(),
            recursive: true,
            sql: cte_sql.to_string(),
            params,
        });
        self
    }

    /// Combine results with another `SELECT` using `UNION` (deduplicated).
    /// `?` placeholders automatically adapt to `$N` on PostgreSQL.
    pub fn union(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.unions.push(UnionClause {
            all: false,
            sql: select_sql.to_string(),
            params,
        });
        self
    }

    /// Combine results with another `SELECT` using `UNION ALL` (preserves duplicates, faster).
    /// `?` placeholders automatically adapt to `$N` on PostgreSQL.
    pub fn union_all(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.unions.push(UnionClause {
            all: true,
            sql: select_sql.to_string(),
            params,
        });
        self
    }

    /// Conditionally apply a builder transformation when `condition` is `true`.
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

    /// Conditionally apply a builder transformation when `opt` is `Some(value)`.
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

    /// Add `DISTINCT` to the `SELECT` clause.
    pub fn distinct(mut self) -> Self {
        self.distinct_flag = true;
        self
    }

    /// Restrict selected columns (defaults to `*`). Supports `col`, `t.col`, `t.*`, and `t.col AS alias`.
    pub fn select(mut self, cols: &[&str]) -> Self {
        self.columns = cols.iter().map(|c| (*c).to_string()).collect();
        self
    }

    /// Append a raw SQL expression to the `SELECT` clause (e.g. `"COALESCE(SUM(total), 0) AS revenue"`).
    ///
    /// Note: Caller is responsible for ensuring the expression is trusted SQL (never interpolate user input).
    pub fn select_raw(mut self, expr: &str) -> Self {
        self.raw_selects.push(expr.to_string());
        self
    }

    /// Add a correlated `COUNT(*)` subquery column for a child relation.
    ///
    /// Example: `db.table("customers").with_count("sales_orders", "customer_id", "id", "orders_count")`
    /// automatically preserves `customers.*` if no explicit `.select(...)` was called.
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

    /// Attach an application-level global scope (e.g. `GlobalScope::eq("tenant_id", 101)`).
    /// Useful for multi-tenant isolation on SQLite & MySQL where database RLS is unavailable.
    pub fn with_global_scope(mut self, scope: GlobalScope) -> Self {
        self.global_scopes.push(scope);
        self
    }

    /// Attach a parenthesized global scope `WHERE col IS NULL` (used for soft-delete isolation
    /// so caller `OR` clauses can never bypass `deleted_at IS NULL`).
    pub fn with_global_scope_null(mut self, col: &str) -> Self {
        self.global_scopes.push(GlobalScope::is_null(col));
        self
    }

    /// Attach a parenthesized global scope `WHERE col IS NOT NULL` (used for `only_trashed`).
    pub fn with_global_scope_not_null(mut self, col: &str) -> Self {
        self.global_scopes.push(GlobalScope::is_not_null(col));
        self
    }

    /// Remove a previously attached global scope for `column`.
    pub fn without_global_scope(mut self, column: &str) -> Self {
        self.global_scopes.retain(|s| s.column != column);
        self
    }

    /// Remove all application-level global scopes for this query (e.g. cross-tenant admin query).
    pub fn without_global_scopes(mut self) -> Self {
        self.global_scopes.clear();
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

    /// Append `ROW_NUMBER() OVER (PARTITION BY ... ORDER BY ...) AS alias`.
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

    /// Append `RANK() OVER (PARTITION BY ... ORDER BY ...) AS alias`.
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

    /// Append `SUM(col) OVER (PARTITION BY ... ORDER BY ...) AS alias` for running balances
    /// (e.g. inventory stock cards & accounting general ledger).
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

    /// Add `INNER JOIN table ON left_col = right_col`.
    pub fn join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.joins.push(JoinClause {
            kind: "INNER JOIN",
            table: table.to_string(),
            left_col: left_col.to_string(),
            right_col: right_col.to_string(),
        });
        self
    }

    /// Add `LEFT JOIN table ON left_col = right_col`.
    pub fn left_join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.joins.push(JoinClause {
            kind: "LEFT JOIN",
            table: table.to_string(),
            left_col: left_col.to_string(),
            right_col: right_col.to_string(),
        });
        self
    }

    /// Add `RIGHT JOIN table ON left_col = right_col`.
    pub fn right_join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.joins.push(JoinClause {
            kind: "RIGHT JOIN",
            table: table.to_string(),
            left_col: left_col.to_string(),
            right_col: right_col.to_string(),
        });
        self
    }

    /// Add `WHERE col = val`.
    pub fn where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    /// Add `OR col = val`.
    pub fn or_where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    /// Add `WHERE col != val`.
    pub fn where_ne(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "!=",
            val: val.into_param(),
        });
        self
    }

    /// Add `WHERE col > val`.
    pub fn where_gt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">",
            val: val.into_param(),
        });
        self
    }

    /// Add `WHERE col >= val`.
    pub fn where_gte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">=",
            val: val.into_param(),
        });
        self
    }

    /// Add `WHERE col < val`.
    pub fn where_lt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<",
            val: val.into_param(),
        });
        self
    }

    /// Add `WHERE col <= val`.
    pub fn where_lte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<=",
            val: val.into_param(),
        });
        self
    }

    /// Add case-insensitive `ILIKE` (PostgreSQL) or `LIKE` (SQLite/MySQL).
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

    /// Add `OR col ILIKE/LIKE pattern`.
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

    /// B-Tree index-friendly prefix search (`col LIKE 'prefix%' ESCAPE '\'`), ideal for autocomplete.
    /// Automatically escapes `%`, `_`, `\` and skips if `prefix` is empty/whitespace.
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

    /// Safe multi-column, multi-word search (tenant-safe parenthesized `AND (...)` per word).
    ///
    /// Automatically escapes `%`, `_`, `\`, caps input length to [`MAX_SEARCH_CHARS`] (200) and
    /// tokens to [`MAX_SEARCH_TOKENS`] (8), and skips cleanly when `query` is `None` or blank.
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

    /// Index-backed Full-Text Search across `cols`.
    ///
    /// - **PostgreSQL**: uses `to_tsvector('simple', coalesce(col, '') || ...) @@ websearch_to_tsquery('simple', $n)`
    ///   (hits GIN index created via `t.fulltext_index(...)`) and auto-ranks via `ts_rank(...) DESC`
    ///   when no explicit `order_asc`/`order_desc` is specified.
    /// - **SQLite / MySQL**: falls back seamlessly to safe multi-word escaped `LIKE`.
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

    /// Add `WHERE col IS NULL`.
    pub fn where_null(mut self, col: &str) -> Self {
        self.wheres.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: false,
        });
        self
    }

    /// Add `WHERE col IS NOT NULL`.
    pub fn where_not_null(mut self, col: &str) -> Self {
        self.wheres.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: true,
        });
        self
    }

    /// Add `WHERE col IN (...)`. Safely emits `1 = 0` when `vals` is empty.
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

    /// Add `WHERE col NOT IN (...)`. Safely emits `1 = 1` when `vals` is empty.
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

    /// Add `WHERE col BETWEEN min AND max`.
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

    /// Optional time/date range filter: applies `col >= from` when `from` is `Some` and
    /// `col <= to` when `to` is `Some`. Ideal for restricting large tables by date window.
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

    /// Add parenthesized `AND ( ... )` condition group.
    ///
    /// Essential for multi-tenant search queries:
    /// `where_eq("tenant_id", tid).where_group(|g| g.where_like("sku", q).or_where_like("name", q))`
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

    /// Add parenthesized `OR ( ... )` condition group.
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

    /// Add `GROUP BY col1, col2, ...`.
    pub fn group_by(mut self, cols: &[&str]) -> Self {
        self.group_bys.extend(cols.iter().map(|c| (*c).to_string()));
        self
    }

    /// Add SQL-injection-safe `HAVING FUNC(col) op val`.
    ///
    /// Supported `func`: `"COUNT"`, `"SUM"`, `"AVG"`, `"MIN"`, `"MAX"` (case-insensitive).
    /// Supported `op`: `"="`, `"!="`, `">"`, `">="`, `"<"`, `"<="`.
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

    /// Append `FOR UPDATE` row lock (PostgreSQL / MySQL; no-op on SQLite).
    pub fn for_update(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdate);
        self
    }

    /// Append `FOR UPDATE SKIP LOCKED` row lock (PostgreSQL / MySQL; no-op on SQLite).
    /// Ideal for concurrent job/batch workers without lock contention.
    pub fn for_update_skip_locked(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdateSkipLocked);
        self
    }

    /// Append `FOR UPDATE NOWAIT` row lock (PostgreSQL / MySQL; no-op on SQLite).
    pub fn for_update_nowait(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForUpdateNowait);
        self
    }

    /// Append `FOR SHARE` / `LOCK IN SHARE MODE` row lock (PostgreSQL / MySQL; no-op on SQLite).
    pub fn for_share(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForShare);
        self
    }

    /// Append `FOR SHARE SKIP LOCKED` row lock (PostgreSQL; no-op on SQLite).
    pub fn for_share_skip_locked(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForShareSkipLocked);
        self
    }

    /// Append `FOR SHARE NOWAIT` row lock (PostgreSQL; no-op on SQLite).
    pub fn for_share_nowait(mut self) -> Self {
        self.lock_mode = Some(LockMode::ForShareNowait);
        self
    }

    /// Compare two columns (`WHERE left <op> right`, e.g. `where_column("paid_amount", "<", "total_amount")`).
    pub fn where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.wheres.push(WhereClause::ColOp {
            or: false,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    /// Compare two columns with `OR` (`OR left <op> right`).
    pub fn or_where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.wheres.push(WhereClause::ColOp {
            or: true,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    /// Add a parameterized raw SQL `WHERE` predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Raw {
            or: false,
            sql: sql.to_string(),
            params,
        });
        self
    }

    /// Add an `OR` parameterized raw SQL `WHERE` predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn or_where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Raw {
            or: true,
            sql: sql.to_string(),
            params,
        });
        self
    }

    /// Add a parameterized `EXISTS (...)` subquery predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn where_exists_raw(mut self, subquery_sql: &str, params: Vec<Value>) -> Self {
        self.wheres.push(WhereClause::Exists {
            or: false,
            negated: false,
            subquery_sql: subquery_sql.to_string(),
            params,
        });
        self
    }

    /// Add a parameterized `NOT EXISTS (...)` subquery predicate.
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

    /// Filter rows that have at least one related row in `related_table`
    /// (`EXISTS (SELECT 1 FROM related_table WHERE related_table.fk_col = table.owner_col)`).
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
            // Fail closed rather than silently dropping the filter on invalid identifiers.
            self.wheres.push(WhereClause::Raw {
                or: false,
                sql: "1 = 0".to_string(),
                params: Vec::new(),
            });
        }
        self
    }

    /// Filter rows that have NO related rows in `related_table`
    /// (`NOT EXISTS (SELECT 1 FROM related_table WHERE related_table.fk_col = table.owner_col)`).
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

    /// Filter a JSON / JSONB column where nested `key_path` (e.g. `"source"` or `"shipping.city"`)
    /// equals `val`. Cross-backend: Postgres `#>>` / `->>`, SQLite `json_extract`, MySQL `JSON_UNQUOTE`.
    pub fn where_json_eq(mut self, col: &str, key_path: &str, val: impl IntoParam) -> Self {
        self.wheres.push(WhereClause::JsonEq {
            or: false,
            col: col.to_string(),
            path: key_path.to_string(),
            val: val.into_param(),
        });
        self
    }

    /// Filter a JSON / JSONB column that contains `json_val` (e.g. `serde_json::json!({"tier": "vip"})`).
    /// Cross-backend: Postgres `col::jsonb @> $1::jsonb`, SQLite `json_extract` / `json_each`, MySQL `JSON_CONTAINS`.
    pub fn where_json_contains(mut self, col: &str, json_val: serde_json::Value) -> Self {
        self.wheres.push(WhereClause::JsonContains {
            or: false,
            col: col.to_string(),
            json: json_val,
        });
        self
    }

    /// Filter a JSON / JSONB column that has a top-level key `key`.
    /// Cross-backend: Postgres `jsonb_exists`, SQLite `json_type(...) IS NOT NULL`, MySQL `JSON_CONTAINS_PATH`.
    pub fn where_json_has_key(mut self, col: &str, key: &str) -> Self {
        self.wheres.push(WhereClause::JsonHasKey {
            or: false,
            col: col.to_string(),
            key: key.to_string(),
        });
        self
    }

    /// Add `ORDER BY col ASC`.
    pub fn order_asc(mut self, col: &str) -> Self {
        self.orders.push((col.to_string(), "ASC"));
        self
    }

    /// Add `ORDER BY col DESC`.
    pub fn order_desc(mut self, col: &str) -> Self {
        self.orders.push((col.to_string(), "DESC"));
        self
    }

    /// Append a raw SQL expression to the `ORDER BY` clause (e.g. `"CASE WHEN status = 'OPEN' THEN 0 ELSE 1 END, created_at DESC"`).
    pub fn order_raw(mut self, expr: &str) -> Self {
        self.raw_orders.push(expr.to_string());
        self
    }

    /// Add `ORDER BY id DESC` shorthand.
    pub fn latest(self) -> Self {
        self.order_desc("id")
    }

    /// Add `ORDER BY id ASC` shorthand.
    pub fn oldest(self) -> Self {
        self.order_asc("id")
    }

    /// Apply safe `1`-based pagination (`LIMIT` clamped to `1..=MAX_PER_PAGE`, `OFFSET` auto-computed).
    pub fn page(self, page: u64, per_page: u64) -> Self {
        let limit = per_page.clamp(1, MAX_PER_PAGE);
        let offset = page.saturating_sub(1).saturating_mul(limit);
        self.limit(limit).offset(offset)
    }

    /// Add `LIMIT n`.
    pub fn limit(mut self, n: u64) -> Self {
        self.limit_val = Some(n);
        self
    }

    /// Add `OFFSET n`.
    pub fn offset(mut self, n: u64) -> Self {
        self.offset_val = Some(n);
        self
    }

}

