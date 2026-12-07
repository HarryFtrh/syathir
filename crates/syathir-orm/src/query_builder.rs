//! Fluent, SQL-injection-safe Query Builder (`db.table("products").where_eq(...).get()`).
//!
//! Automatically adapts parameter placeholders (`$1, $2` for PostgreSQL, `?` for SQLite/MySQL)
//! and validates all table/column identifiers against strict `[A-Za-z0-9_.]` rules.

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, ExecResult,
    FromQueryResult, QueryResult, Statement, TryGetable, Value,
};
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

use crate::row_ext::RowExt;
use crate::sql::IntoParam;

fn validate_ident(ident: &str) -> Result<&str> {
    let trimmed = ident.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid SQL identifier: `{ident}`"
        )));
    }
    Ok(trimmed)
}

fn validate_col_op(op: &str) -> Result<&'static str> {
    match op.trim() {
        "=" => Ok("="),
        "!=" => Ok("!="),
        "<>" => Ok("<>"),
        ">" => Ok(">"),
        ">=" => Ok(">="),
        "<" => Ok("<"),
        "<=" => Ok("<="),
        _ => Err(SyathirError::Validation(format!(
            "Invalid SQL comparison operator: `{op}`"
        ))),
    }
}

/// Rewrites `?` placeholders (outside single-quoted string literals) to `$N` on PostgreSQL,
/// advancing `idx` for every bound parameter.
fn rewrite_raw_placeholders(raw: &str, backend: DatabaseBackend, idx: &mut usize) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut in_single_quote = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            out.push(c);
            if in_single_quote && chars.peek() == Some(&'\'') {
                out.push(chars.next().unwrap());
            } else {
                in_single_quote = !in_single_quote;
            }
        } else if c == '?' && !in_single_quote {
            match backend {
                DatabaseBackend::Postgres => out.push_str(&format!("${}", *idx)),
                _ => out.push('?'),
            }
            *idx += 1;
        } else {
            out.push(c);
        }
    }
    out
}

/// Validates either `ident` or `ident AS alias` (case-insensitive `AS`), where both parts
/// strictly match `[A-Za-z0-9_.]`. Also allows `*` or `table.*`.
fn validate_ident_or_cast(expr: &str) -> Result<String> {
    if let Some((col, ty)) = expr.split_once("::") {
        let c = validate_ident(col)?;
        let ty_lower = ty.trim().to_ascii_lowercase();
        let allowed = matches!(
            ty_lower.as_str(),
            "text" | "bigint" | "int" | "integer" | "smallint" | "numeric" | "boolean" | "bool" | "date" | "varchar"
        );
        if !allowed {
            return Err(SyathirError::Validation(format!(
                "Disallowed SQL cast type: `{ty}`"
            )));
        }
        return Ok(format!("{c}::{ty_lower}"));
    }
    Ok(validate_ident(expr)?.to_string())
}

fn validate_expr_or_alias(expr: &str) -> Result<String> {
    let trimmed = expr.trim();
    if trimmed == "*" {
        return Ok("*".to_string());
    }
    if let Some(prefix) = trimmed.strip_suffix(".*") {
        let p = validate_ident(prefix)?;
        return Ok(format!("{p}.*"));
    }
    // Check for ` AS ` (case-insensitive)
    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    match parts.as_slice() {
        [col] => validate_ident_or_cast(col),
        [col, kw, alias] if kw.eq_ignore_ascii_case("AS") => {
            let c = validate_ident_or_cast(col)?;
            let a = validate_ident(alias)?;
            Ok(format!("{c} AS {a}"))
        }
        _ => Err(SyathirError::Validation(format!(
            "Invalid SQL identifier or alias: `{expr}`"
        ))),
    }
}

/// Safe upper bound for `per_page` across all pagination helpers to prevent OOM / heavy scans.
pub const MAX_PER_PAGE: u64 = 100;

/// Maximum character length accepted by `.search()` and `.where_fulltext()` to prevent DoS queries.
pub const MAX_SEARCH_CHARS: usize = 200;

/// Maximum whitespace-separated tokens expanded by `.search()`.
pub const MAX_SEARCH_TOKENS: usize = 8;

fn escape_like_literal(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

fn sanitize_search_query(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let truncated: String = trimmed.chars().take(MAX_SEARCH_CHARS).collect();
    if truncated.trim().is_empty() {
        None
    } else {
        Some(truncated)
    }
}

/// Standard paginated result returned by [`QueryBuilder::paginate`] and `ModelQuery::paginate`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Page<T> {
    pub items: Vec<T>,
    pub total: i64,
    pub page: u64,
    pub per_page: u64,
    pub last_page: u64,
}

impl<T> Page<T> {
    pub fn new(items: Vec<T>, total: i64, page: u64, per_page: u64) -> Self {
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        let total_u64 = total.max(0) as u64;
        let last_page = if total_u64 == 0 {
            1
        } else {
            total_u64.div_ceil(safe_per_page)
        };
        Self {
            items,
            total,
            page: page.max(1),
            per_page: safe_per_page,
            last_page,
        }
    }
}

/// Lightweight Prev/Next paginated result returned by `simple_paginate` (skips `SELECT COUNT(*)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimplePage<T> {
    pub items: Vec<T>,
    pub page: u64,
    pub per_page: u64,
    pub has_more: bool,
}

/// O(1) keyset / infinite-scroll paginated result returned by `cursor_paginate` (zero `OFFSET`, zero `COUNT(*)`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeysetPage<T, K = i64> {
    pub items: Vec<T>,
    pub per_page: u64,
    pub has_more: bool,
    pub next_cursor: Option<K>,
}

#[derive(Clone)]
struct JoinClause {
    kind: &'static str,
    table: String,
    left_col: String,
    right_col: String,
}

#[derive(Clone)]
struct CteClause {
    name: String,
    recursive: bool,
    sql: String,
    params: Vec<Value>,
}

#[derive(Clone)]
struct UnionClause {
    all: bool,
    sql: String,
    params: Vec<Value>,
}

#[derive(Clone)]
enum WhereClause {
    Op {
        or: bool,
        col: String,
        op: &'static str,
        val: Value,
    },
    IsNull {
        or: bool,
        col: String,
        negated: bool,
    },
    InList {
        or: bool,
        col: String,
        negated: bool,
        vals: Vec<Value>,
    },
    Between {
        or: bool,
        col: String,
        min: Value,
        max: Value,
    },
    Group {
        or: bool,
        clauses: Vec<WhereClause>,
    },
    LikeEscaped {
        or: bool,
        col: String,
        op: &'static str,
        val: Value,
    },
    FullText {
        cols: Vec<String>,
        query: String,
    },
    ColOp {
        or: bool,
        left: String,
        op: String,
        right: String,
    },
    Raw {
        or: bool,
        sql: String,
        params: Vec<Value>,
    },
    Exists {
        or: bool,
        negated: bool,
        subquery_sql: String,
        params: Vec<Value>,
    },
    JsonEq {
        or: bool,
        col: String,
        path: String,
        val: Value,
    },
    JsonContains {
        or: bool,
        col: String,
        json: serde_json::Value,
    },
    JsonHasKey {
        or: bool,
        col: String,
        key: String,
    },
}

#[derive(Clone, Copy)]
enum LockMode {
    ForUpdate,
    ForUpdateSkipLocked,
    ForUpdateNowait,
    ForShare,
    ForShareSkipLocked,
    ForShareNowait,
}

#[derive(Clone)]
struct HavingClause {
    func: &'static str,
    col: String,
    op: &'static str,
    val: Value,
}

/// Nested `WHERE (...)` condition group builder passed to [`QueryBuilder::where_group`]
/// and [`crate::ModelQuery::where_group`].
pub struct WhereGroup {
    backend: DatabaseBackend,
    clauses: Vec<WhereClause>,
}

impl WhereGroup {
    pub(crate) fn new(backend: DatabaseBackend) -> Self {
        Self {
            backend,
            clauses: Vec::new(),
        }
    }

    pub fn where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    pub fn or_where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op: "=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_ne(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "!=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_gt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">",
            val: val.into_param(),
        });
        self
    }

    pub fn where_gte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: ">=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_lt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<",
            val: val.into_param(),
        });
        self
    }

    pub fn where_lte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op: "<=",
            val: val.into_param(),
        });
        self
    }

    pub fn where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        let op = match self.backend {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        self.clauses.push(WhereClause::Op {
            or: false,
            col: col.to_string(),
            op,
            val: pattern.into().into_param(),
        });
        self
    }

    pub fn or_where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        let op = match self.backend {
            DatabaseBackend::Postgres => "ILIKE",
            _ => "LIKE",
        };
        self.clauses.push(WhereClause::Op {
            or: true,
            col: col.to_string(),
            op,
            val: pattern.into().into_param(),
        });
        self
    }

    pub fn where_null(mut self, col: &str) -> Self {
        self.clauses.push(WhereClause::IsNull {
            or: false,
            col: col.to_string(),
            negated: false,
        });
        self
    }

    pub fn where_not_null(mut self, col: &str) -> Self {
        self.clauses.push(WhereClause::IsNull {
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
        self.clauses.push(WhereClause::InList {
            or: false,
            col: col.to_string(),
            negated: false,
            vals: vals.into_iter().map(IntoParam::into_param).collect(),
        });
        self
    }

    pub fn where_between(mut self, col: &str, min: impl IntoParam, max: impl IntoParam) -> Self {
        self.clauses.push(WhereClause::Between {
            or: false,
            col: col.to_string(),
            min: min.into_param(),
            max: max.into_param(),
        });
        self
    }

    pub fn where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        let sub = f(WhereGroup::new(self.backend));
        if !sub.clauses.is_empty() {
            self.clauses.push(WhereClause::Group {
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
        let sub = f(WhereGroup::new(self.backend));
        if !sub.clauses.is_empty() {
            self.clauses.push(WhereClause::Group {
                or: true,
                clauses: sub.clauses,
            });
        }
        self
    }

    /// Compare two columns (`AND left <op> right`).
    pub fn where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.clauses.push(WhereClause::ColOp {
            or: false,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    /// Compare two columns (`OR left <op> right`).
    pub fn or_where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.clauses.push(WhereClause::ColOp {
            or: true,
            left: left.to_string(),
            op: op.to_string(),
            right: right.to_string(),
        });
        self
    }

    /// Add a parameterized raw SQL predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.clauses.push(WhereClause::Raw {
            or: false,
            sql: sql.to_string(),
            params,
        });
        self
    }

    /// Add an `OR` parameterized raw SQL predicate (`?` placeholders auto-adapt to `$N` on PostgreSQL).
    pub fn or_where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.clauses.push(WhereClause::Raw {
            or: true,
            sql: sql.to_string(),
            params,
        });
        self
    }
}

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

    /// Filter rows that have at least one related row in `related_table`
    /// (`EXISTS (SELECT 1 FROM related_table WHERE related_table.fk_col = table.owner_col)`).
    pub fn where_has(mut self, related_table: &str, fk_col: &str, owner_col: &str) -> Self {
        if let (Ok(rt), Ok(fk), Ok(oc), Ok(base)) = (
            validate_ident(related_table),
            validate_ident(fk_col),
            validate_ident(owner_col),
            validate_ident(&self.table),
        ) {
            self.wheres.push(WhereClause::Exists {
                or: false,
                negated: false,
                subquery_sql: format!("SELECT 1 FROM {rt} WHERE {rt}.{fk} = {base}.{oc}"),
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
            validate_ident(&self.table),
        ) {
            self.wheres.push(WhereClause::Exists {
                or: false,
                negated: true,
                subquery_sql: format!("SELECT 1 FROM {rt} WHERE {rt}.{fk} = {base}.{oc}"),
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

    fn ph(backend: DatabaseBackend, idx: usize) -> String {
        match backend {
            DatabaseBackend::Postgres => format!("${idx}"),
            _ => "?".to_string(),
        }
    }

    fn build_joins(&self) -> Result<String> {
        if self.joins.is_empty() {
            return Ok(String::new());
        }
        let mut out = String::new();
        for j in &self.joins {
            let tbl = validate_expr_or_alias(&j.table)?;
            let left = validate_ident(&j.left_col)?;
            let right = validate_ident(&j.right_col)?;
            out.push_str(&format!(" {} {tbl} ON {left} = {right}", j.kind));
        }
        Ok(out)
    }

    fn build_clauses(
        clauses: &[WhereClause],
        backend: DatabaseBackend,
        idx: &mut usize,
        vals: &mut Vec<Value>,
    ) -> Result<String> {
        let mut sql = String::new();
        for (i, w) in clauses.iter().enumerate() {
            let (is_or, fragment) = match w {
                WhereClause::Op { or, col, op, val } => {
                    let c = validate_ident(col)?;
                    let p = Self::ph(backend, *idx);
                    vals.push(val.clone());
                    *idx += 1;
                    (*or, format!("{c} {op} {p}"))
                }
                WhereClause::IsNull { or, col, negated } => {
                    let c = validate_ident(col)?;
                    let frag = if *negated {
                        format!("{c} IS NOT NULL")
                    } else {
                        format!("{c} IS NULL")
                    };
                    (*or, frag)
                }
                WhereClause::InList {
                    or,
                    col,
                    negated,
                    vals: list,
                } => {
                    let c = validate_ident(col)?;
                    let frag = if list.is_empty() {
                        if *negated {
                            "1 = 1".to_string()
                        } else {
                            "1 = 0".to_string()
                        }
                    } else {
                        let mut phs = Vec::with_capacity(list.len());
                        for v in list {
                            phs.push(Self::ph(backend, *idx));
                            vals.push(v.clone());
                            *idx += 1;
                        }
                        let kw = if *negated { "NOT IN" } else { "IN" };
                        format!("{c} {kw} ({})", phs.join(", "))
                    };
                    (*or, frag)
                }
                WhereClause::Between { or, col, min, max } => {
                    let c = validate_ident(col)?;
                    let p1 = Self::ph(backend, *idx);
                    let p2 = Self::ph(backend, *idx + 1);
                    vals.push(min.clone());
                    vals.push(max.clone());
                    *idx += 2;
                    (*or, format!("{c} BETWEEN {p1} AND {p2}"))
                }
                WhereClause::Group { or, clauses: sub } => {
                    let inner = Self::build_clauses(sub, backend, idx, vals)?;
                    (*or, format!("({inner})"))
                }
                WhereClause::LikeEscaped { or, col, op, val } => {
                    let c = validate_ident(col)?;
                    let p = Self::ph(backend, *idx);
                    vals.push(val.clone());
                    *idx += 1;
                    let esc = match backend {
                        DatabaseBackend::MySql => "ESCAPE '\\\\'",
                        _ => "ESCAPE '\\'",
                    };
                    (*or, format!("{c} {op} {p} {esc}"))
                }
                WhereClause::FullText { cols, query } => {
                    let mut vcols = Vec::with_capacity(cols.len());
                    for c in cols {
                        vcols.push(validate_ident(c)?);
                    }
                    if backend == DatabaseBackend::Postgres {
                        let expr = vcols
                            .iter()
                            .map(|c| format!("coalesce({c}, '')"))
                            .collect::<Vec<_>>()
                            .join(" || ' ' || ");
                        let p = Self::ph(backend, *idx);
                        vals.push(query.clone().into_param());
                        *idx += 1;
                        (
                            false,
                            format!("to_tsvector('simple', {expr}) @@ websearch_to_tsquery('simple', {p})"),
                        )
                    } else {
                        let esc = match backend {
                            DatabaseBackend::MySql => "ESCAPE '\\\\'",
                            _ => "ESCAPE '\\'",
                        };
                        let mut token_groups = Vec::new();
                        for token in query.split_whitespace().take(MAX_SEARCH_TOKENS) {
                            let pat = format!("%{}%", escape_like_literal(token));
                            let mut col_parts = Vec::with_capacity(vcols.len());
                            for c in &vcols {
                                let p = Self::ph(backend, *idx);
                                vals.push(pat.clone().into_param());
                                *idx += 1;
                                col_parts.push(format!("{c} LIKE {p} {esc}"));
                            }
                            token_groups.push(format!("({})", col_parts.join(" OR ")));
                        }
                        (false, format!("({})", token_groups.join(" AND ")))
                    }
                }
                WhereClause::ColOp {
                    or,
                    left,
                    op,
                    right,
                } => {
                    let l = validate_ident(left)?;
                    let r = validate_ident(right)?;
                    let valid_op = validate_col_op(op)?;
                    (*or, format!("{l} {valid_op} {r}"))
                }
                WhereClause::Raw { or, sql, params } => {
                    let rewritten = rewrite_raw_placeholders(sql, backend, idx);
                    vals.extend(params.iter().cloned());
                    (*or, format!("({rewritten})"))
                }
                WhereClause::Exists {
                    or,
                    negated,
                    subquery_sql,
                    params,
                } => {
                    let rewritten = rewrite_raw_placeholders(subquery_sql, backend, idx);
                    vals.extend(params.iter().cloned());
                    let kw = if *negated { "NOT EXISTS" } else { "EXISTS" };
                    (*or, format!("{kw} ({rewritten})"))
                }
                WhereClause::JsonEq { or, col, path, val } => {
                    let c = validate_ident(col)?;
                    let p_clean = validate_ident(path)?;
                    let p = Self::ph(backend, *idx);
                    vals.push(val.clone());
                    *idx += 1;
                    let frag = match backend {
                        DatabaseBackend::Postgres => {
                            if p_clean.contains('.') {
                                let pg_path = p_clean.split('.').collect::<Vec<_>>().join(",");
                                format!("{c}::jsonb#>>'{{{pg_path}}}' = {p}")
                            } else {
                                format!("{c}::jsonb->>'{p_clean}' = {p}")
                            }
                        }
                        DatabaseBackend::Sqlite => {
                            format!("json_extract({c}, '$.{p_clean}') = {p}")
                        }
                        DatabaseBackend::MySql => {
                            format!("JSON_UNQUOTE(JSON_EXTRACT({c}, '$.{p_clean}')) = {p}")
                        }
                    };
                    (*or, frag)
                }
                WhereClause::JsonContains { or, col, json } => {
                    let c = validate_ident(col)?;
                    let frag = match backend {
                        DatabaseBackend::Postgres => {
                            let p = Self::ph(backend, *idx);
                            vals.push(json.to_string().into_param());
                            *idx += 1;
                            format!("{c}::jsonb @> {p}::jsonb")
                        }
                        DatabaseBackend::MySql => {
                            let p = Self::ph(backend, *idx);
                            vals.push(json.to_string().into_param());
                            *idx += 1;
                            format!("JSON_CONTAINS({c}, {p})")
                        }
                        DatabaseBackend::Sqlite => {
                            if let Some(obj) = json.as_object() {
                                if obj.is_empty() {
                                    "1 = 1".to_string()
                                } else {
                                    let mut parts = Vec::with_capacity(obj.len());
                                    for (k, v) in obj {
                                        let vk = validate_ident(k)?;
                                        let p = Self::ph(backend, *idx);
                                        let param = match v {
                                            serde_json::Value::String(s) => s.clone().into_param(),
                                            serde_json::Value::Number(n) => {
                                                if let Some(i) = n.as_i64() {
                                                    i.into_param()
                                                } else if let Some(f) = n.as_f64() {
                                                    f.into_param()
                                                } else {
                                                    n.to_string().into_param()
                                                }
                                            }
                                            serde_json::Value::Bool(b) => (*b).into_param(),
                                            other => other.to_string().into_param(),
                                        };
                                        vals.push(param);
                                        *idx += 1;
                                        parts.push(format!("json_extract({c}, '$.{vk}') = {p}"));
                                    }
                                    format!("({})", parts.join(" AND "))
                                }
                            } else {
                                let p = Self::ph(backend, *idx);
                                let param = match json {
                                    serde_json::Value::String(s) => s.clone().into_param(),
                                    serde_json::Value::Number(n) => n
                                        .as_i64()
                                        .map(IntoParam::into_param)
                                        .unwrap_or_else(|| n.to_string().into_param()),
                                    serde_json::Value::Bool(b) => (*b).into_param(),
                                    other => other.to_string().into_param(),
                                };
                                vals.push(param);
                                *idx += 1;
                                format!(
                                    "EXISTS (SELECT 1 FROM json_each({c}) WHERE json_each.value = {p})"
                                )
                            }
                        }
                    };
                    (*or, frag)
                }
                WhereClause::JsonHasKey { or, col, key } => {
                    let c = validate_ident(col)?;
                    let k = validate_ident(key)?;
                    let frag = match backend {
                        DatabaseBackend::Postgres => {
                            let p = Self::ph(backend, *idx);
                            vals.push(k.to_string().into_param());
                            *idx += 1;
                            format!("jsonb_exists({c}::jsonb, {p})")
                        }
                        DatabaseBackend::Sqlite => {
                            format!("json_type({c}, '$.{k}') IS NOT NULL")
                        }
                        DatabaseBackend::MySql => {
                            format!("JSON_CONTAINS_PATH({c}, 'one', '$.{k}')")
                        }
                    };
                    (*or, frag)
                }
            };

            if i > 0 {
                sql.push_str(if is_or { " OR " } else { " AND " });
            }
            sql.push_str(&fragment);
        }
        Ok(sql)
    }

    fn build_where(&self, backend: DatabaseBackend, start_idx: usize) -> Result<(String, Vec<Value>)> {
        if self.wheres.is_empty() {
            return Ok((String::new(), Vec::new()));
        }
        let mut vals = Vec::new();
        let mut idx = start_idx;
        let inner = Self::build_clauses(&self.wheres, backend, &mut idx, &mut vals)?;
        Ok((format!(" WHERE {inner}"), vals))
    }

    fn build_select(&self, override_select: Option<&str>) -> Result<(String, Vec<Value>)> {
        let backend = self.conn.backend();
        let table = validate_expr_or_alias(&self.table)?;
        let distinct = if self.distinct_flag && override_select.is_none() {
            "DISTINCT "
        } else {
            ""
        };
        let cols = if let Some(ov) = override_select {
            ov.to_string()
        } else if self.columns.is_empty() && self.raw_selects.is_empty() {
            "*".to_string()
        } else {
            let mut parts = Vec::with_capacity(self.columns.len() + self.raw_selects.len());
            for c in &self.columns {
                parts.push(validate_expr_or_alias(c)?);
            }
            for raw in &self.raw_selects {
                parts.push(raw.clone());
            }
            parts.join(", ")
        };

        let join_sql = self.build_joins()?;
        let mut vals = Vec::new();
        let mut idx = 1usize;

        let cte_prefix = if self.ctes.is_empty() {
            String::new()
        } else {
            let any_recursive = self.ctes.iter().any(|c| c.recursive);
            let mut cte_parts = Vec::with_capacity(self.ctes.len());
            for cte in &self.ctes {
                let name = validate_ident(&cte.name)?;
                let rewritten = rewrite_raw_placeholders(&cte.sql, backend, &mut idx);
                vals.extend(cte.params.iter().cloned());
                cte_parts.push(format!("{name} AS ({rewritten})"));
            }
            if any_recursive {
                format!("WITH RECURSIVE {} ", cte_parts.join(", "))
            } else {
                format!("WITH {} ", cte_parts.join(", "))
            }
        };

        let (where_sql, where_vals) = self.build_where(backend, idx)?;
        idx += where_vals.len();
        vals.extend(where_vals);

        let mut sql = format!("{cte_prefix}SELECT {distinct}{cols} FROM {table}{join_sql}{where_sql}");

        if override_select.is_none() {
            if !self.group_bys.is_empty() {
                let mut gb = Vec::with_capacity(self.group_bys.len());
                for c in &self.group_bys {
                    gb.push(validate_ident(c)?);
                }
                sql.push_str(&format!(" GROUP BY {}", gb.join(", ")));
            }
            if !self.havings.is_empty() {
                let mut hv_parts = Vec::with_capacity(self.havings.len());
                for h in &self.havings {
                    if h.func == "INVALID_FUNC" {
                        return Err(SyathirError::Validation(
                            "Invalid HAVING aggregate function; expected COUNT/SUM/AVG/MIN/MAX"
                                .into(),
                        ));
                    }
                    if h.op == "INVALID_OP" {
                        return Err(SyathirError::Validation(
                            "Invalid HAVING comparison operator".into(),
                        ));
                    }
                    let c = if h.col.trim() == "*" {
                        "*"
                    } else {
                        validate_ident(&h.col)?
                    };
                    hv_parts.push(format!("{}({c}) {} {}", h.func, h.op, Self::ph(backend, idx)));
                    vals.push(h.val.clone());
                    idx += 1;
                }
                sql.push_str(&format!(" HAVING {}", hv_parts.join(" AND ")));
            }
            for u in &self.unions {
                let kw = if u.all { "UNION ALL" } else { "UNION" };
                let rewritten = rewrite_raw_placeholders(&u.sql, backend, &mut idx);
                vals.extend(u.params.iter().cloned());
                sql.push_str(&format!(" {kw} {rewritten}"));
            }
            if !self.orders.is_empty() || !self.raw_orders.is_empty() {
                let mut ord_parts = Vec::with_capacity(self.orders.len() + self.raw_orders.len());
                for (c, dir) in &self.orders {
                    ord_parts.push(format!("{} {dir}", validate_ident(c)?));
                }
                for raw in &self.raw_orders {
                    ord_parts.push(raw.clone());
                }
                sql.push_str(&format!(" ORDER BY {}", ord_parts.join(", ")));
            } else if backend == DatabaseBackend::Postgres {
                if let Some(WhereClause::FullText { cols, query }) = self
                    .wheres
                    .iter()
                    .find(|w| matches!(w, WhereClause::FullText { .. }))
                {
                    let mut vcols = Vec::with_capacity(cols.len());
                    for c in cols {
                        vcols.push(validate_ident(c)?);
                    }
                    let expr = vcols
                        .iter()
                        .map(|c| format!("coalesce({c}, '')"))
                        .collect::<Vec<_>>()
                        .join(" || ' ' || ");
                    let p = Self::ph(backend, vals.len() + 1);
                    vals.push(query.clone().into_param());
                    sql.push_str(&format!(
                        " ORDER BY ts_rank(to_tsvector('simple', {expr}), websearch_to_tsquery('simple', {p})) DESC"
                    ));
                }
            }
            if let Some(lim) = self.limit_val {
                sql.push_str(&format!(" LIMIT {lim}"));
            }
            if let Some(off) = self.offset_val {
                sql.push_str(&format!(" OFFSET {off}"));
            }
            if let Some(lock) = self.lock_mode {
                match (backend, lock) {
                    (DatabaseBackend::Postgres, LockMode::ForUpdate)
                    | (DatabaseBackend::MySql, LockMode::ForUpdate) => sql.push_str(" FOR UPDATE"),
                    (DatabaseBackend::Postgres, LockMode::ForUpdateSkipLocked)
                    | (DatabaseBackend::MySql, LockMode::ForUpdateSkipLocked) => {
                        sql.push_str(" FOR UPDATE SKIP LOCKED")
                    }
                    (DatabaseBackend::Postgres, LockMode::ForUpdateNowait)
                    | (DatabaseBackend::MySql, LockMode::ForUpdateNowait) => {
                        sql.push_str(" FOR UPDATE NOWAIT")
                    }
                    (DatabaseBackend::Postgres, LockMode::ForShare) => sql.push_str(" FOR SHARE"),
                    (DatabaseBackend::Postgres, LockMode::ForShareSkipLocked) => {
                        sql.push_str(" FOR SHARE SKIP LOCKED")
                    }
                    (DatabaseBackend::Postgres, LockMode::ForShareNowait) => {
                        sql.push_str(" FOR SHARE NOWAIT")
                    }
                    (DatabaseBackend::MySql, LockMode::ForShare)
                    | (DatabaseBackend::MySql, LockMode::ForShareSkipLocked)
                    | (DatabaseBackend::MySql, LockMode::ForShareNowait) => {
                        sql.push_str(" LOCK IN SHARE MODE")
                    }
                    (DatabaseBackend::Sqlite, _) => {}
                }
            }
        }
        Ok((sql, vals))
    }

    /// Execute `SELECT` and return raw [`QueryResult`] rows.
    pub async fn rows(self) -> Result<Vec<QueryResult>> {
        self.rows_ref().await
    }

    pub(crate) async fn rows_ref(&self) -> Result<Vec<QueryResult>> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(None)?;
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    pub(crate) async fn count_ref(&self) -> Result<i64> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some("COUNT(*) AS cnt"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.i64("cnt")).unwrap_or(0))
    }

    /// Execute `SELECT` and deserialize all rows into `Vec<T>`.
    pub async fn get<T: FromQueryResult>(self) -> Result<Vec<T>> {
        let rows = self.rows().await?;
        rows.iter()
            .map(|r| T::from_query_result(r, "").map_err(|e| SyathirError::Database(e.to_string())))
            .collect()
    }

    /// Execute `SELECT` and decode all rows into any `#[derive(FromRow)]` or `#[derive(Record)]` DTO.
    pub async fn get_as<T: crate::record::FromRow>(self) -> Result<Vec<T>> {
        let rows = self.rows().await?;
        rows.iter().map(T::from_row).collect()
    }

    /// Execute `SELECT ... LIMIT 1` and decode into `Option<T>` using [`crate::record::FromRow`].
    pub async fn first_as<T: crate::record::FromRow>(mut self) -> Result<Option<T>> {
        self.limit_val = Some(1);
        let mut items = self.get_as::<T>().await?;
        Ok(items.pop())
    }

    /// Execute `SELECT ... LIMIT 1` using [`crate::record::FromRow`], returning `NotFound` if empty.
    pub async fn first_or_fail_as<T: crate::record::FromRow>(self) -> Result<T> {
        self.first_as::<T>()
            .await?
            .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
    }

    /// Execute a paginated query decoded via [`crate::record::FromRow`] (ideal for `JOIN` / `GROUP BY` DTOs).
    pub async fn paginate_as<T: crate::record::FromRow>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<Page<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        let total = self.count_ref().await?;
        self.limit_val = Some(safe_per_page);
        self.offset_val = Some((safe_page - 1) * safe_per_page);
        let rows = self.rows_ref().await?;
        let items: Result<Vec<T>> = rows.iter().map(T::from_row).collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    /// Fetch a single column across all matching rows as `Vec<T>` (e.g. `pluck::<String>("id")`).
    pub async fn pluck<T: TryGetable>(mut self, col: &str) -> Result<Vec<T>> {
        let c = validate_ident(col)?.to_string();
        let alias = c.rsplit('.').next().unwrap_or(&c).to_string();
        self.columns = vec![c];
        self.raw_selects.clear();
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(None)?;
        let rows = self
            .conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        rows.iter()
            .map(|r| {
                r.try_get::<T>("", &alias)
                    .map_err(|e| SyathirError::Database(format!("Failed to pluck `{col}`: {e}")))
            })
            .collect()
    }

    /// Fetch a single scalar column value from the first matching row (`LIMIT 1`).
    pub async fn value<T: TryGetable>(mut self, col: &str) -> Result<Option<T>> {
        let c = validate_ident(col)?.to_string();
        let alias = c.rsplit('.').next().unwrap_or(&c).to_string();
        self.columns = vec![c];
        self.raw_selects.clear();
        self.limit_val = Some(1);
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(None)?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row {
            Some(r) => r
                .try_get::<Option<T>>("", &alias)
                .map_err(|e| SyathirError::Database(format!("Failed to fetch value `{col}`: {e}"))),
            None => Ok(None),
        }
    }

    /// Process matching rows in fixed-size memory-safe batches (`LIMIT size OFFSET ...`).
    ///
    /// Stops early if `handler` returns `Ok(false)`. Returns the total number of rows processed.
    pub async fn chunk<F, Fut>(mut self, size: u64, mut handler: F) -> Result<u64>
    where
        F: FnMut(Vec<QueryResult>) -> Fut,
        Fut: std::future::Future<Output = Result<bool>>,
    {
        let batch_size = size.max(1);
        let mut offset = 0u64;
        let mut total = 0u64;
        loop {
            self.limit_val = Some(batch_size);
            self.offset_val = Some(offset);
            let rows = self.rows_ref().await?;
            let count = rows.len() as u64;
            if count == 0 {
                break;
            }
            total += count;
            let keep_going = handler(rows).await?;
            if !keep_going || count < batch_size {
                break;
            }
            offset += batch_size;
        }
        Ok(total)
    }

    /// Execute `SELECT ... LIMIT 1` and deserialize into `Option<T>`.
    pub async fn first<T: FromQueryResult>(mut self) -> Result<Option<T>> {
        self.limit_val = Some(1);
        let mut items = self.get::<T>().await?;
        Ok(items.pop())
    }

    /// Execute `SELECT ... LIMIT 1`, returning [`SyathirError::NotFound`] if no row matches.
    pub async fn first_or_fail<T: FromQueryResult>(self) -> Result<T> {
        self.first::<T>()
            .await?
            .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
    }

    /// Find a single record by primary key column value.
    pub async fn find<T: FromQueryResult>(
        self,
        pk_col: &str,
        id: impl IntoParam,
    ) -> Result<Option<T>> {
        self.where_eq(pk_col, id).first::<T>().await
    }

    /// Find a single record by primary key column value, or return [`SyathirError::NotFound`].
    pub async fn find_or_fail<T: FromQueryResult>(
        self,
        pk_col: &str,
        id: impl IntoParam,
    ) -> Result<T> {
        self.where_eq(pk_col, id).first_or_fail::<T>().await
    }

    /// Execute a paginated query (`1`-based `page`, hard-capped to [`MAX_PER_PAGE`]), returning [`Page<T>`].
    pub async fn paginate<T: FromQueryResult>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<Page<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        let total = self.count_ref().await?;
        self.limit_val = Some(safe_per_page);
        self.offset_val = Some((safe_page - 1) * safe_per_page);
        let rows = self.rows_ref().await?;
        let items: Result<Vec<T>> = rows
            .iter()
            .map(|r| T::from_query_result(r, "").map_err(|e| SyathirError::Database(e.to_string())))
            .collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    /// Lightweight Prev/Next pagination (`LIMIT per_page + 1`, no `SELECT COUNT(*)`).
    pub async fn simple_paginate<T: FromQueryResult>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<SimplePage<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        self.limit_val = Some(safe_per_page + 1);
        self.offset_val = Some((safe_page - 1) * safe_per_page);
        let mut items = self.get::<T>().await?;
        let has_more = items.len() as u64 > safe_per_page;
        if has_more {
            items.truncate(safe_per_page as usize);
        }
        Ok(SimplePage {
            items,
            page: safe_page,
            per_page: safe_per_page,
            has_more,
        })
    }

    /// O(1) keyset / infinite-scroll pagination (newest first: `WHERE col < after ORDER BY col DESC LIMIT per_page + 1`).
    /// Zero `OFFSET` and zero `COUNT(*)` — stays fast even on multi-million-row tables.
    pub async fn cursor_paginate<T, K, F>(
        mut self,
        cursor_col: &str,
        after: Option<K>,
        per_page: u64,
        extract_key: F,
    ) -> Result<KeysetPage<T, K>>
    where
        T: FromQueryResult,
        K: IntoParam + Clone,
        F: Fn(&T) -> K,
    {
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        if let Some(cur) = after {
            self = self.where_lt(cursor_col, cur);
        }
        self = self.order_desc(cursor_col).limit(safe_per_page + 1);
        let mut items = self.get::<T>().await?;
        let has_more = items.len() as u64 > safe_per_page;
        if has_more {
            items.truncate(safe_per_page as usize);
        }
        let next_cursor = if has_more {
            items.last().map(extract_key)
        } else {
            None
        };
        Ok(KeysetPage {
            items,
            per_page: safe_per_page,
            has_more,
            next_cursor,
        })
    }

    /// Count matching rows (`SELECT COUNT(*) AS cnt`).
    pub async fn count(self) -> Result<i64> {
        self.count_ref().await
    }

    /// Returns `true` if at least one matching row exists.
    pub async fn exists(self) -> Result<bool> {
        Ok(self.count().await? > 0)
    }

    /// Compute `SUM(col)` as `f64` (returns `0.0` if no matching rows).
    pub async fn sum(self, col: &str) -> Result<f64> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("SUM({c}) AS agg_val")))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.f64("agg_val")).unwrap_or(0.0))
    }

    /// Compute `AVG(col)` as `Option<f64>`.
    pub async fn avg(self, col: &str) -> Result<Option<f64>> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("AVG({c}) AS agg_val")))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.f64("agg_val")))
    }

    /// Compute `MIN(col)` decoded into `Option<T>`.
    pub async fn min<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("MIN({c}) AS agg_val")))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row {
            Some(r) => r
                .try_get::<Option<T>>("", "agg_val")
                .map_err(|e| SyathirError::Database(e.to_string())),
            None => Ok(None),
        }
    }

    /// Compute `MAX(col)` decoded into `Option<T>`.
    pub async fn max<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("MAX({c}) AS agg_val")))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row {
            Some(r) => r
                .try_get::<Option<T>>("", "agg_val")
                .map_err(|e| SyathirError::Database(e.to_string())),
            None => Ok(None),
        }
    }

    /// Atomically increment a numeric column (`UPDATE table SET col = col + amount WHERE ...`).
    pub async fn increment(self, col: &str, amount: i64) -> Result<u64> {
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let c = validate_ident(col)?;
        let mut vals = vec![amount.into_param()];
        let (where_sql, where_vals) = self.build_where(backend, 2)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {c} = {c} + {}{where_sql}", Self::ph(backend, 1));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Atomically decrement a numeric column (`UPDATE table SET col = col - amount WHERE ...`).
    pub async fn decrement(self, col: &str, amount: i64) -> Result<u64> {
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let c = validate_ident(col)?;
        let mut vals = vec![amount.into_param()];
        let (where_sql, where_vals) = self.build_where(backend, 2)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {c} = {c} - {}{where_sql}", Self::ph(backend, 1));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Bulk multi-row `INSERT INTO table (cols...) VALUES (...), (...), ...`.
    /// Returns `0` immediately without executing a query if `rows` is empty.
    pub async fn insert_many(self, columns: &[&str], rows: &[Vec<Value>]) -> Result<u64> {
        if rows.is_empty() {
            return Ok(0);
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "insert_many requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident(c)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "insert_many row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES {}",
            cols.join(", "),
            groups.join(", ")
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Cross-backend `UPSERT` (`ON CONFLICT (...) DO UPDATE SET ...` on Postgres/SQLite,
    /// `ON DUPLICATE KEY UPDATE ...` on MySQL). If `update_cols` is empty, performs `DO NOTHING`.
    pub async fn upsert(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        if fields.is_empty() {
            return Err(SyathirError::Validation("Upsert requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }

        let sql = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                if conflict_cols.is_empty() {
                    return Err(SyathirError::Validation(
                        "Upsert requires at least 1 conflict column on Postgres/SQLite".into(),
                    ));
                }
                let mut ccols = Vec::with_capacity(conflict_cols.len());
                for c in conflict_cols {
                    ccols.push(validate_ident(c)?);
                }
                if update_cols.is_empty() {
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO NOTHING",
                        cols.join(", "),
                        phs.join(", "),
                        ccols.join(", ")
                    )
                } else {
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        sets.push(format!("{uc} = EXCLUDED.{uc}"));
                    }
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}",
                        cols.join(", "),
                        phs.join(", "),
                        ccols.join(", "),
                        sets.join(", ")
                    )
                }
            }
            DatabaseBackend::MySql => {
                if update_cols.is_empty() {
                    format!(
                        "INSERT IGNORE INTO {table} ({}) VALUES ({})",
                        cols.join(", "),
                        phs.join(", ")
                    )
                } else {
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        sets.push(format!("{uc} = VALUES({uc})"));
                    }
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON DUPLICATE KEY UPDATE {}",
                        cols.join(", "),
                        phs.join(", "),
                        sets.join(", ")
                    )
                }
            }
        };

        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Insert a new row from `(column, Value)` pairs and return `rows_affected`.
    pub async fn insert(self, fields: &[(&str, Value)]) -> Result<u64> {
        if fields.is_empty() {
            return Err(SyathirError::Validation("Insert requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            cols.join(", "),
            phs.join(", ")
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Insert a new row and return its generated `i64` primary key.
    ///
    /// Uses `RETURNING <pk_col>` on PostgreSQL and `last_insert_id` on SQLite/MySQL.
    pub async fn insert_returning_id(
        self,
        fields: &[(&str, Value)],
        pk_col: &str,
    ) -> Result<i64> {
        if fields.is_empty() {
            return Err(SyathirError::Validation("Insert requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let pk = validate_ident(pk_col)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }

        if backend == DatabaseBackend::Postgres {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({}) RETURNING {pk}",
                cols.join(", "),
                phs.join(", ")
            );
            let row = self
                .conn
                .query_one(Statement::from_sql_and_values(backend, sql, vals))
                .await?
                .ok_or_else(|| SyathirError::Database("INSERT RETURNING returned no row".into()))?;
            row.i64(pk)
                .ok_or_else(|| SyathirError::Database(format!("Failed to decode returning `{pk}`")))
        } else {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                cols.join(", "),
                phs.join(", ")
            );
            let res = self
                .conn
                .execute(Statement::from_sql_and_values(backend, sql, vals))
                .await?;
            Ok(res.last_insert_id() as i64)
        }
    }

    /// Insert a new row and return the inserted [`QueryResult`] row via `RETURNING *`.
    /// Works on PostgreSQL and SQLite 3.35+ (ideal for UUID primary keys and DB defaults).
    pub async fn insert_returning_row(self, fields: &[(&str, Value)]) -> Result<QueryResult> {
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Insert requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({}) RETURNING *",
            cols.join(", "),
            phs.join(", ")
        );
        self.conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?
            .ok_or_else(|| SyathirError::Database("INSERT RETURNING * returned no row".into()))
    }

    /// Upsert a row and return the resulting [`QueryResult`] row via `RETURNING *` (PostgreSQL / SQLite).
    pub async fn upsert_returning_row(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<Option<QueryResult>> {
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 field".into(),
            ));
        }
        if conflict_cols.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 conflict column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let mut ccols = Vec::with_capacity(conflict_cols.len());
        for c in conflict_cols {
            ccols.push(validate_ident(c)?);
        }
        let sql = if update_cols.is_empty() {
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO NOTHING RETURNING *",
                cols.join(", "),
                phs.join(", "),
                ccols.join(", ")
            )
        } else {
            let mut sets = Vec::with_capacity(update_cols.len());
            for u in update_cols {
                let uc = validate_ident(u)?;
                sets.push(format!("{uc} = EXCLUDED.{uc}"));
            }
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {} RETURNING *",
                cols.join(", "),
                phs.join(", "),
                ccols.join(", "),
                sets.join(", ")
            )
        };
        self.conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    /// Update matching rows from `(column, Value)` pairs and return `rows_affected`.
    pub async fn update(self, fields: &[(&str, Value)]) -> Result<u64> {
        if fields.is_empty() {
            return Err(SyathirError::Validation("Update requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut sets = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident(col)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {}{where_sql}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Update matching rows and return all updated [`QueryResult`] rows via `RETURNING *`
    /// (PostgreSQL / SQLite 3.35+).
    pub async fn update_returning_rows(
        self,
        fields: &[(&str, Value)],
    ) -> Result<Vec<QueryResult>> {
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Update requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut sets = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident(col)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!(
            "UPDATE {table} SET {}{where_sql} RETURNING *",
            sets.join(", ")
        );
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    /// Soft-delete matching rows by setting `deleted_col = CURRENT_TIMESTAMP`.
    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let col = validate_ident(deleted_col)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("UPDATE {table} SET {col} = CURRENT_TIMESTAMP{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Restore soft-deleted matching rows by setting `deleted_col = NULL`.
    pub async fn restore(self, deleted_col: &str) -> Result<u64> {
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let col = validate_ident(deleted_col)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("UPDATE {table} SET {col} = NULL{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Delete matching rows and return `rows_affected`.
    pub async fn delete(self) -> Result<u64> {
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("DELETE FROM {table}{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::db::Db;
    use crate::sql::SqlExt;

    #[derive(Debug, crate::FromQueryResult, PartialEq)]
    #[from_query_result(crate_path = "crate")]
    struct Prod {
        id: i64,
        sku: String,
        price: i64,
        active: bool,
    }

    #[derive(Debug, crate::FromQueryResult, PartialEq)]
    #[from_query_result(crate_path = "crate")]
    struct ProdWithCat {
        sku: String,
        cat_name: String,
    }

    #[tokio::test]
    async fn fluent_query_builder_crud_filter_order_and_count() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE products (id INTEGER PRIMARY KEY AUTOINCREMENT, sku TEXT NOT NULL, price INTEGER NOT NULL, active BOOLEAN NOT NULL, deleted_at TEXT)",
            (),
        )
        .await
        .unwrap();

        let id1 = db
            .table("products")
            .insert_returning_id(
                &[
                    ("sku", "LKB-48".into_param()),
                    ("price", 7000_i64.into_param()),
                    ("active", true.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id1, 1);

        let id2 = db
            .table("products")
            .insert_returning_id(
                &[
                    ("sku", "PEF-05".into_param()),
                    ("price", 690000_i64.into_param()),
                    ("active", false.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id2, 2);

        let id3 = db
            .table("products")
            .insert_returning_id(
                &[
                    ("sku", "BBL-12".into_param()),
                    ("price", 150000_i64.into_param()),
                    ("active", true.into_param()),
                ],
                "id",
            )
            .await
            .unwrap();
        assert_eq!(id3, 3);

        // where_in & where_between
        let in_items: Vec<Prod> = db
            .table("products")
            .where_in("sku", ["LKB-48", "BBL-12"])
            .order_asc("id")
            .get()
            .await
            .unwrap();
        assert_eq!(in_items.len(), 2);

        let mid_price: Vec<Prod> = db
            .table("products")
            .where_between("price", 5000_i64, 200000_i64)
            .get()
            .await
            .unwrap();
        assert_eq!(mid_price.len(), 2);

        // empty where_in returns 0 rows safely
        let empty: Vec<Prod> = db
            .table("products")
            .where_in::<_, &str>("sku", [])
            .get()
            .await
            .unwrap();
        assert!(empty.is_empty());

        // paginate
        let page1: Page<Prod> = db
            .table("products")
            .order_asc("id")
            .paginate(1, 2)
            .await
            .unwrap();
        assert_eq!(page1.total, 3);
        assert_eq!(page1.items.len(), 2);
        assert_eq!(page1.last_page, 2);

        // or_where_eq
        let or_rows: Vec<Prod> = db
            .table("products")
            .where_eq("sku", "LKB-48")
            .or_where_eq("sku", "PEF-05")
            .get()
            .await
            .unwrap();
        assert_eq!(or_rows.len(), 2);

        // soft_delete
        let sd = db
            .table("products")
            .where_eq("sku", "PEF-05")
            .soft_delete("deleted_at")
            .await
            .unwrap();
        assert_eq!(sd, 1);
        assert_eq!(
            db.table("products").where_null("deleted_at").count().await.unwrap(),
            2
        );

        // update & find_or_fail
        let updated = db
            .table("products")
            .where_eq("sku", "LKB-48")
            .update(&[("price", 7500_i64.into_param())])
            .await
            .unwrap();
        assert_eq!(updated, 1);

        let item: Prod = db.table("products").find_or_fail("id", 1_i64).await.unwrap();
        assert_eq!(item.price, 7500);

        let deleted = db
            .table("products")
            .where_eq("active", false)
            .delete()
            .await
            .unwrap();
        assert_eq!(deleted, 1);
        assert_eq!(db.table("products").count().await.unwrap(), 2);
    }

    #[tokio::test]
    async fn fluent_query_builder_joins() {
        let db = Db::memory().await.unwrap();
        db.exec(
            "CREATE TABLE categories (id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        db.exec(
            "CREATE TABLE items (id INTEGER PRIMARY KEY AUTOINCREMENT, sku TEXT NOT NULL, category_id INTEGER NOT NULL)",
            (),
        )
        .await
        .unwrap();

        let cat_id = db
            .table("categories")
            .insert_returning_id(&[("name", "Packaging".into_param())], "id")
            .await
            .unwrap();
        db.table("items")
            .insert(&[
                ("sku", "LKB-48".into_param()),
                ("category_id", cat_id.into_param()),
            ])
            .await
            .unwrap();

        let joined: Vec<ProdWithCat> = db
            .table("items AS i")
            .select(&["i.sku", "c.name AS cat_name"])
            .join("categories AS c", "i.category_id", "c.id")
            .where_eq("c.name", "Packaging")
            .get()
            .await
            .unwrap();
        assert_eq!(joined.len(), 1);
        assert_eq!(joined[0].sku, "LKB-48");
        assert_eq!(joined[0].cat_name, "Packaging");
    }
}
