//! Fluent, SQL-injection-safe Query Builder (`db.table("products").where_eq(...).get()`).
//!
//! Automatically adapts parameter placeholders (`$1, $2` for PostgreSQL, `?` for SQLite/MySQL)
//! and validates all table/column identifiers against strict `[A-Za-z0-9_.]` rules.

use crate::driver::{
    ConnectionTrait, DatabaseBackend, DatabaseConnection, DatabaseTransaction, ExecResult,
    QueryResult, Statement, Value,
};
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

use crate::sql::IntoParam;

fn is_reserved_sql_keyword(seg: &str) -> bool {
    matches!(
        seg.to_ascii_lowercase().as_str(),
        "all"
            | "alter"
            | "and"
            | "any"
            | "as"
            | "asc"
            | "between"
            | "by"
            | "case"
            | "check"
            | "column"
            | "constraint"
            | "create"
            | "default"
            | "delete"
            | "desc"
            | "distinct"
            | "do"
            | "drop"
            | "else"
            | "end"
            | "exists"
            | "false"
            | "foreign"
            | "from"
            | "grant"
            | "group"
            | "having"
            | "in"
            | "index"
            | "inner"
            | "insert"
            | "into"
            | "is"
            | "join"
            | "key"
            | "left"
            | "like"
            | "limit"
            | "not"
            | "null"
            | "offset"
            | "on"
            | "or"
            | "order"
            | "outer"
            | "primary"
            | "references"
            | "returning"
            | "right"
            | "role"
            | "select"
            | "set"
            | "table"
            | "then"
            | "to"
            | "true"
            | "union"
            | "unique"
            | "update"
            | "user"
            | "values"
            | "when"
            | "where"
            | "window"
    )
}

fn validate_ident(ident: &str) -> Result<String> {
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
    let quoted = trimmed
        .split('.')
        .map(|seg| {
            if is_reserved_sql_keyword(seg) {
                format!("\"{seg}\"")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join(".");
    Ok(quoted)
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

}

mod exec;
mod sql_gen;

#[cfg(all(test, feature = "sqlite"))]
mod tests;
