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

pub(super) fn validate_ident_for_backend(ident: &str, backend: DatabaseBackend) -> Result<String> {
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
    let quote = if backend == DatabaseBackend::MySql {
        '`'
    } else {
        '"'
    };
    let quoted = trimmed
        .split('.')
        .map(|seg| {
            if is_reserved_sql_keyword(seg) {
                format!("{quote}{seg}{quote}")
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

pub(crate) fn rewrite_raw_placeholders(
    raw: &str,
    backend: DatabaseBackend,
    idx: &mut usize,
) -> String {
    let mut out = String::with_capacity(raw.len() + 8);
    let bytes = raw.as_bytes();
    let len = bytes.len();
    let mut i = 0;
    let mut in_single_quote = false;
    let mut in_double_quote = false;
    let mut in_line_comment = false;
    let mut block_comment_depth = 0usize;
    let mut dollar_tag: Option<&str> = None;

    while i < len {
        let b = bytes[i];

        if in_line_comment {
            let ch = raw[i..].chars().next().unwrap_or('\0');
            out.push(ch);
            i += ch.len_utf8();
            if ch == '\n' {
                in_line_comment = false;
            }
            continue;
        }

        if block_comment_depth > 0 {
            if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
                out.push_str("/*");
                i += 2;
                block_comment_depth += 1;
            } else if b == b'*' && i + 1 < len && bytes[i + 1] == b'/' {
                out.push_str("*/");
                i += 2;
                block_comment_depth -= 1;
            } else {
                let ch = raw[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }

        if let Some(tag) = dollar_tag {
            if raw[i..].starts_with(tag) {
                out.push_str(tag);
                i += tag.len();
                dollar_tag = None;
            } else {
                let ch = raw[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }

        if in_single_quote {
            if b == b'\'' {
                out.push('\'');
                if i + 1 < len && bytes[i + 1] == b'\'' {
                    out.push('\'');
                    i += 2;
                } else {
                    i += 1;
                    in_single_quote = false;
                }
            } else {
                let ch = raw[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }

        if in_double_quote {
            if b == b'"' {
                out.push('"');
                if i + 1 < len && bytes[i + 1] == b'"' {
                    out.push('"');
                    i += 2;
                } else {
                    i += 1;
                    in_double_quote = false;
                }
            } else {
                let ch = raw[i..].chars().next().unwrap_or('\0');
                out.push(ch);
                i += ch.len_utf8();
            }
            continue;
        }

        // Start of single-quoted string
        if b == b'\'' {
            out.push('\'');
            i += 1;
            in_single_quote = true;
            continue;
        }

        // Start of double-quoted identifier
        if b == b'"' {
            out.push('"');
            i += 1;
            in_double_quote = true;
            continue;
        }

        // Start of `--` line comment
        if b == b'-' && i + 1 < len && bytes[i + 1] == b'-' {
            out.push_str("--");
            i += 2;
            in_line_comment = true;
            continue;
        }

        // Start of `/*` block comment (nested-aware)
        if b == b'/' && i + 1 < len && bytes[i + 1] == b'*' {
            out.push_str("/*");
            i += 2;
            block_comment_depth = 1;
            continue;
        }

        // Start of PostgreSQL dollar-quoted string (`$$...$$` or `$tag$...$tag$`)
        if b == b'$' {
            if let Some(rel_end) = raw[i + 1..].find('$') {
                let inner = &raw[i + 1..i + 1 + rel_end];
                if inner.is_empty()
                    || (inner.as_bytes()[0].is_ascii_alphabetic() || inner.as_bytes()[0] == b'_')
                        && inner
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_')
                {
                    let tag = &raw[i..=i + 1 + rel_end];
                    out.push_str(tag);
                    i += tag.len();
                    dollar_tag = Some(tag);
                    continue;
                }
            }
        }

        // Preserve PostgreSQL JSONB operators `?|`, `?&`, and escaped `\?`
        if b == b'\\' && i + 1 < len && bytes[i + 1] == b'?' {
            out.push('?');
            i += 2;
            continue;
        }
        if b == b'?' {
            if i + 1 < len && (bytes[i + 1] == b'|' || bytes[i + 1] == b'&') {
                out.push('?');
                out.push(bytes[i + 1] as char);
                i += 2;
                continue;
            }
            match backend {
                DatabaseBackend::Postgres => out.push_str(&format!("${}", *idx)),
                _ => out.push('?'),
            }
            *idx += 1;
            i += 1;
            continue;
        }

        let ch = raw[i..].chars().next().unwrap_or('\0');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn is_allowed_cast_type(ty_lower: &str) -> bool {
    matches!(
        ty_lower,
        "text"
            | "bigint"
            | "int"
            | "integer"
            | "smallint"
            | "numeric"
            | "decimal"
            | "real"
            | "float"
            | "double"
            | "boolean"
            | "bool"
            | "date"
            | "varchar"
            | "char"
            | "signed"
            | "unsigned"
    )
}

fn validate_ident_or_cast_for_backend(expr: &str, backend: DatabaseBackend) -> Result<String> {
    if let Some((col, ty)) = expr.split_once("::") {
        let c = validate_ident_for_backend(col, backend)?;
        let ty_lower = ty.trim().to_ascii_lowercase();
        if !is_allowed_cast_type(&ty_lower) {
            return Err(SyathirError::Validation(format!(
                "Disallowed SQL cast type: `{ty}`"
            )));
        }
        return Ok(format!("{c}::{ty_lower}"));
    }
    validate_ident_for_backend(expr, backend)
}

pub(super) fn validate_expr_or_alias_for_backend(
    expr: &str,
    backend: DatabaseBackend,
) -> Result<String> {
    let trimmed = expr.trim();
    if trimmed == "*" {
        return Ok("*".to_string());
    }
    if let Some(prefix) = trimmed.strip_suffix(".*") {
        let p = validate_ident_for_backend(prefix, backend)?;
        return Ok(format!("{p}.*"));
    }

    // Support ANSI `CAST(col AS type)` and `CAST(col AS type) AS alias` (used by `#[cast(...)]` on SQLite/MySQL)
    if trimmed
        .get(..5)
        .is_some_and(|p| p.eq_ignore_ascii_case("CAST("))
    {
        if let Some(close_idx) = trimmed.find(')') {
            let inner = trimmed[5..close_idx].trim();
            let rest = trimmed[close_idx + 1..].trim();
            let inner_parts: Vec<&str> = inner.split_whitespace().collect();
            if let [col, as_kw, ty] = inner_parts.as_slice() {
                if as_kw.eq_ignore_ascii_case("AS") {
                    let c = validate_ident_for_backend(col, backend)?;
                    let ty_lower = ty.trim().to_ascii_lowercase();
                    if !is_allowed_cast_type(&ty_lower) {
                        return Err(SyathirError::Validation(format!(
                            "Disallowed SQL cast type: `{ty}`"
                        )));
                    }
                    let cast_sql = format!("CAST({c} AS {})", ty.trim().to_ascii_uppercase());
                    if rest.is_empty() {
                        return Ok(cast_sql);
                    }
                    let rest_parts: Vec<&str> = rest.split_whitespace().collect();
                    if let [kw, alias] = rest_parts.as_slice() {
                        if kw.eq_ignore_ascii_case("AS") {
                            let a = validate_ident_for_backend(alias, backend)?;
                            return Ok(format!("{cast_sql} AS {a}"));
                        }
                    }
                }
            }
        }
    }

    let parts: Vec<&str> = trimmed.split_whitespace().collect();
    match parts.as_slice() {
        [col] => validate_ident_or_cast_for_backend(col, backend),
        [col, kw, alias] if kw.eq_ignore_ascii_case("AS") => {
            let c = validate_ident_or_cast_for_backend(col, backend)?;
            let a = validate_ident_for_backend(alias, backend)?;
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

pub fn max_search_chars() -> usize {
    syathir_core::env_parse("ORM_MAX_SEARCH_CHARS", MAX_SEARCH_CHARS)
        .unwrap_or(MAX_SEARCH_CHARS)
        .max(1)
}

pub fn max_search_tokens() -> usize {
    syathir_core::env_parse("ORM_MAX_SEARCH_TOKENS", MAX_SEARCH_TOKENS)
        .unwrap_or(MAX_SEARCH_TOKENS)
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
    let truncated: String = trimmed.chars().take(max_search_chars()).collect();
    if truncated.trim().is_empty() {
        None
    } else {
        Some(truncated)
    }
}

/// `Page` type for types.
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

    pub fn new_with_max(
        items: Vec<T>,
        total: i64,
        page: u64,
        per_page: u64,
        max_per_page: u64,
    ) -> Self {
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

/// `SimplePage` type for types.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SimplePage<T> {
    pub items: Vec<T>,
    pub page: u64,
    pub per_page: u64,
    pub has_more: bool,
}

/// `KeysetPage` type for types.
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
        clauses: Vec<Self>,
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
