use crate::driver::{DatabaseBackend, Value};
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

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

pub(super) fn validate_ident(ident: &str) -> Result<String> {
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

pub(super) fn validate_json_key(key: &str) -> Result<String> {
    let trimmed = key.trim();
    if trimmed.is_empty()
        || !trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-')
    {
        return Err(SyathirError::Validation(format!(
            "Invalid JSON key path: `{key}`"
        )));
    }
    Ok(trimmed.to_string())
}

pub(super) fn validate_col_op(op: &str) -> Result<&'static str> {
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

pub(super) fn rewrite_raw_placeholders(raw: &str, backend: DatabaseBackend, idx: &mut usize) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let mut in_single_quote = false;
    let mut chars = raw.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\'' {
            out.push(c);
            if in_single_quote && chars.peek() == Some(&'\'') {
                if let Some(next_c) = chars.next() {
                    out.push(next_c);
                }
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

pub(super) fn validate_expr_or_alias(expr: &str) -> Result<String> {
    let trimmed = expr.trim();
    if trimmed == "*" {
        return Ok("*".to_string());
    }
    if let Some(prefix) = trimmed.strip_suffix(".*") {
        let p = validate_ident(prefix)?;
        return Ok(format!("{p}.*"));
    }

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

pub const MAX_PER_PAGE: u64 = 100;

pub const MAX_SEARCH_CHARS: usize = 200;

pub const MAX_SEARCH_TOKENS: usize = 8;

pub fn max_per_page_limit() -> u64 {
    syathir_core::env_parse("ORM_MAX_PER_PAGE", MAX_PER_PAGE)
        .unwrap_or(MAX_PER_PAGE)
        .max(1)
}

pub(crate) fn configured_fts_language() -> String {
    let raw = syathir_core::env_or("ORM_FTS_LANGUAGE", "simple");
    let clean = raw.trim().to_ascii_lowercase();
    if !clean.is_empty() && clean.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        clean
    } else {
        "simple".to_string()
    }
}

pub(super) fn escape_like_literal(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}

pub(super) fn sanitize_search_query(raw: &str) -> Option<String> {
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
        Self::new_with_max(items, total, page, per_page, max_per_page_limit())
    }

    pub fn new_with_max(items: Vec<T>, total: i64, page: u64, per_page: u64, max_per_page: u64) -> Self {
        let safe_per_page = per_page.clamp(1, max_per_page.max(1));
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimplePage<T> {
    pub items: Vec<T>,
    pub page: u64,
    pub per_page: u64,
    pub has_more: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeysetPage<T, K = i64> {
    pub items: Vec<T>,
    pub per_page: u64,
    pub has_more: bool,
    pub next_cursor: Option<K>,
}

#[derive(Clone)]
pub(super) struct JoinClause {
    pub(super) kind: &'static str,
    pub(super) table: String,
    pub(super) left_col: String,
    pub(super) right_col: String,
}

#[derive(Clone)]
pub(super) struct LateralJoinClause {
    pub(super) kind: &'static str,
    pub(super) sql: String,
    pub(super) alias: String,
    pub(super) params: Vec<Value>,
}

#[derive(Clone)]
pub(super) struct WindowClause {
    pub(super) func_expr: String,
    pub(super) partition_by: Vec<String>,
    pub(super) order_by: Vec<(String, String)>,
    pub(super) alias: String,
}

#[derive(Clone)]
pub(super) struct CteClause {
    pub(super) name: String,
    pub(super) recursive: bool,
    pub(super) sql: String,
    pub(super) params: Vec<Value>,
}

#[derive(Clone)]
pub(super) struct UnionClause {
    pub(super) all: bool,
    pub(super) sql: String,
    pub(super) params: Vec<Value>,
}

#[derive(Clone)]
pub(super) enum WhereClause {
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
#[allow(clippy::enum_variant_names)]
pub(super) enum LockMode {
    ForUpdate,
    ForUpdateSkipLocked,
    ForUpdateNowait,
    ForShare,
    ForShareSkipLocked,
    ForShareNowait,
}

#[derive(Clone)]
pub(super) struct HavingClause {
    pub(super) func: &'static str,
    pub(super) col: String,
    pub(super) op: &'static str,
    pub(super) val: Value,
}
