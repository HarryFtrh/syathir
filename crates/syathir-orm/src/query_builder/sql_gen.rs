use crate::driver::{DatabaseBackend, Value};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::types::{validate_expr_or_alias_for_backend, validate_ident_for_backend};
use super::{
    escape_like_literal, max_search_tokens, rewrite_raw_placeholders, validate_col_op, LockMode,
    QueryBuilder, WhereClause,
};

fn validate_window_func_expr(expr: &str, backend: DatabaseBackend) -> Result<String> {
    let trimmed = expr.trim();
    if trimmed.is_empty() || trimmed == "INVALID_WINDOW_COL" || trimmed.len() > 128 {
        return Err(SyathirError::Validation(
            "Invalid window function expression".into(),
        ));
    }
    let Some(open) = trimmed.find('(') else {
        return Err(SyathirError::Validation(format!(
            "Invalid window function expression: `{trimmed}`"
        )));
    };
    if !trimmed.ends_with(')') || open == 0 {
        return Err(SyathirError::Validation(format!(
            "Invalid window function expression: `{trimmed}`"
        )));
    }
    let func = trimmed[..open].trim().to_ascii_uppercase();
    let raw_args = trimmed[open + 1..trimmed.len() - 1].trim();

    match func.as_str() {
        "ROW_NUMBER" | "RANK" | "DENSE_RANK" | "PERCENT_RANK" | "CUME_DIST" => {
            if !raw_args.is_empty() {
                return Err(SyathirError::Validation(format!(
                    "Window function `{func}` takes no arguments"
                )));
            }
            Ok(format!("{func}()"))
        }
        "NTILE" => {
            let n: u32 = raw_args.parse().map_err(|_| {
                SyathirError::Validation("NTILE() requires a positive integer argument".into())
            })?;
            if n == 0 {
                return Err(SyathirError::Validation(
                    "NTILE() argument must be >= 1".into(),
                ));
            }
            Ok(format!("NTILE({n})"))
        }
        "COUNT" => {
            if raw_args == "*" {
                Ok("COUNT(*)".to_string())
            } else {
                let col = validate_ident_for_backend(raw_args, backend)?;
                Ok(format!("COUNT({col})"))
            }
        }
        "SUM" | "AVG" | "MIN" | "MAX" | "FIRST_VALUE" | "LAST_VALUE" => {
            let col = validate_ident_for_backend(raw_args, backend)?;
            Ok(format!("{func}({col})"))
        }
        "LAG" | "LEAD" => {
            let parts: Vec<&str> = raw_args.split(',').map(str::trim).collect();
            match parts.as_slice() {
                [col] => {
                    let c = validate_ident_for_backend(col, backend)?;
                    Ok(format!("{func}({c})"))
                }
                [col, offset] => {
                    let c = validate_ident_for_backend(col, backend)?;
                    let off: u32 = offset.parse().map_err(|_| {
                        SyathirError::Validation(format!(
                            "{func}() offset must be a non-negative integer"
                        ))
                    })?;
                    Ok(format!("{func}({c}, {off})"))
                }
                _ => Err(SyathirError::Validation(format!(
                    "Invalid arguments for window function `{func}`"
                ))),
            }
        }
        _ => Err(SyathirError::Validation(format!(
            "Unsupported or disallowed window function: `{func}`"
        ))),
    }
}

impl QueryBuilder<'_> {
    pub(super) fn ph(backend: DatabaseBackend, idx: usize) -> String {
        backend.placeholder(idx)
    }

    fn build_joins(&self, backend: DatabaseBackend) -> Result<String> {
        if self.joins.is_empty() {
            return Ok(String::new());
        }
        let mut out = String::new();
        for j in &self.joins {
            let tbl = validate_expr_or_alias_for_backend(&j.table, backend)?;
            let left = validate_ident_for_backend(&j.left_col, backend)?;
            let right = validate_ident_for_backend(&j.right_col, backend)?;
            out.push_str(&format!(" {} {tbl} ON {left} = {right}", j.kind));
        }
        Ok(out)
    }

    fn build_fulltext_clause(
        cols: &[String],
        query: &str,
        backend: DatabaseBackend,
        idx: &mut usize,
        vals: &mut Vec<Value>,
    ) -> Result<String> {
        let mut vcols = Vec::with_capacity(cols.len());
        for c in cols {
            vcols.push(validate_ident_for_backend(c, backend)?);
        }
        if backend == DatabaseBackend::Postgres {
            let expr = vcols
                .iter()
                .map(|c| format!("coalesce({c}, '')"))
                .collect::<Vec<_>>()
                .join(" || ' ' || ");
            let p = Self::ph(backend, *idx);
            vals.push(query.to_string().into_param());
            *idx += 1;
            let fts_lang = super::types::configured_fts_language();
            Ok(format!(
                "to_tsvector('{fts_lang}', {expr}) @@ websearch_to_tsquery('{fts_lang}', {p})"
            ))
        } else {
            let esc = match backend {
                DatabaseBackend::MySql => "ESCAPE '\\\\'",
                _ => "ESCAPE '\\'",
            };
            let mut token_groups = Vec::new();
            for token in query.split_whitespace().take(max_search_tokens()) {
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
            Ok(format!("({})", token_groups.join(" AND ")))
        }
    }

    fn build_json_contains_clause(
        col: &str,
        json: &serde_json::Value,
        backend: DatabaseBackend,
        idx: &mut usize,
        vals: &mut Vec<Value>,
    ) -> Result<String> {
        let c = validate_ident_for_backend(col, backend)?;
        match backend {
            DatabaseBackend::Postgres => {
                let p = Self::ph(backend, *idx);
                vals.push(json.to_string().into_param());
                *idx += 1;
                Ok(format!("{c}::jsonb @> {p}::jsonb"))
            }
            DatabaseBackend::MySql => {
                let p = Self::ph(backend, *idx);
                vals.push(json.to_string().into_param());
                *idx += 1;
                Ok(format!("JSON_CONTAINS({c}, {p})"))
            }
            DatabaseBackend::Sqlite => {
                if let Some(obj) = json.as_object() {
                    if obj.is_empty() {
                        return Ok("1 = 1".to_string());
                    }
                    let mut parts = Vec::with_capacity(obj.len());
                    for (k, v) in obj {
                        let vk = super::types::validate_json_key(k)?;
                        let jp = format_json_path(&vk);
                        if v.is_null() {
                            parts.push(format!("json_type({c}, '{jp}') = 'null'"));
                            continue;
                        }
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
                        parts.push(format!("json_extract({c}, '{jp}') = {p}"));
                    }
                    Ok(format!("({})", parts.join(" AND ")))
                } else {
                    if json.is_null() {
                        return Ok(format!(
                            "EXISTS (SELECT 1 FROM json_each({c}) WHERE json_each.type = 'null')"
                        ));
                    }
                    let p = Self::ph(backend, *idx);
                    let param = match json {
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
                    Ok(format!(
                        "EXISTS (SELECT 1 FROM json_each({c}) WHERE json_each.value = {p})"
                    ))
                }
            }
        }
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
                    let c = validate_ident_for_backend(col, backend)?;
                    let p = Self::ph(backend, *idx);
                    vals.push(val.clone());
                    *idx += 1;
                    (*or, format!("{c} {op} {p}"))
                }
                WhereClause::IsNull { or, col, negated } => {
                    let c = validate_ident_for_backend(col, backend)?;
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
                    let c = validate_ident_for_backend(col, backend)?;
                    let frag = if list.is_empty() {
                        if *negated {
                            "1 = 1".to_string()
                        } else {
                            "1 = 0".to_string()
                        }
                    } else {
                        let phs = backend.placeholders_from(*idx, list.len());
                        vals.extend(list.iter().cloned());
                        *idx += list.len();
                        let kw = if *negated { "NOT IN" } else { "IN" };
                        format!("{c} {kw} ({phs})")
                    };
                    (*or, frag)
                }
                WhereClause::Between { or, col, min, max } => {
                    let c = validate_ident_for_backend(col, backend)?;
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
                    let c = validate_ident_for_backend(col, backend)?;
                    let p = Self::ph(backend, *idx);
                    vals.push(val.clone());
                    *idx += 1;
                    let esc = match backend {
                        DatabaseBackend::MySql => "ESCAPE '\\\\'",
                        _ => "ESCAPE '\\'",
                    };
                    (*or, format!("{c} {op} {p} {esc}"))
                }
                WhereClause::FullText { cols, query } => (
                    false,
                    Self::build_fulltext_clause(cols, query, backend, idx, vals)?,
                ),
                WhereClause::ColOp {
                    or,
                    left,
                    op,
                    right,
                } => {
                    let l = validate_ident_for_backend(left, backend)?;
                    let r = validate_ident_for_backend(right, backend)?;
                    let valid_op = validate_col_op(op)?;
                    (*or, format!("{l} {valid_op} {r}"))
                }
                WhereClause::Raw { or, sql, params } => {
                    let start_idx = *idx;
                    let rewritten = rewrite_raw_placeholders(sql, backend, idx);
                    let placeholder_count = idx.saturating_sub(start_idx);
                    if placeholder_count != params.len() {
                        return Err(SyathirError::Validation(format!(
                            "WhereClause::Raw placeholder count ({placeholder_count}) does not match param count ({})",
                            params.len()
                        )));
                    }
                    vals.extend(params.iter().cloned());
                    (*or, format!("({rewritten})"))
                }
                WhereClause::Exists {
                    or,
                    negated,
                    subquery_sql,
                    params,
                } => {
                    let start_idx = *idx;
                    let rewritten = rewrite_raw_placeholders(subquery_sql, backend, idx);
                    let placeholder_count = idx.saturating_sub(start_idx);
                    if placeholder_count != params.len() {
                        return Err(SyathirError::Validation(format!(
                            "WhereClause::Exists placeholder count ({placeholder_count}) does not match param count ({})",
                            params.len()
                        )));
                    }
                    vals.extend(params.iter().cloned());
                    let kw = if *negated { "NOT EXISTS" } else { "EXISTS" };
                    (*or, format!("{kw} ({rewritten})"))
                }
                WhereClause::JsonEq { or, col, path, val } => {
                    let c = validate_ident_for_backend(col, backend)?;
                    let p_clean = super::types::validate_json_key(path)?;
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
                            let jp = format_json_path(&p_clean);
                            format!("json_extract({c}, '{jp}') = {p}")
                        }
                        DatabaseBackend::MySql => {
                            let jp = format_json_path(&p_clean);
                            format!("JSON_UNQUOTE(JSON_EXTRACT({c}, '{jp}')) = {p}")
                        }
                    };
                    (*or, frag)
                }
                WhereClause::JsonContains { or, col, json } => (
                    *or,
                    Self::build_json_contains_clause(col, json, backend, idx, vals)?,
                ),
                WhereClause::JsonHasKey { or, col, key } => {
                    let c = validate_ident_for_backend(col, backend)?;
                    let k = super::types::validate_json_key(key)?;
                    let frag = match backend {
                        DatabaseBackend::Postgres => {
                            let p = Self::ph(backend, *idx);
                            vals.push(k.clone().into_param());
                            *idx += 1;
                            format!("jsonb_exists({c}::jsonb, {p})")
                        }
                        DatabaseBackend::Sqlite => {
                            let jp = format_json_path(&k);
                            format!("json_type({c}, '{jp}') IS NOT NULL")
                        }
                        DatabaseBackend::MySql => {
                            let jp = format_json_path(&k);
                            format!("JSON_CONTAINS_PATH({c}, 'one', '{jp}')")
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

    pub(super) fn build_where(
        &self,
        backend: DatabaseBackend,
        start_idx: usize,
    ) -> Result<(String, Vec<Value>)> {
        self.check_scope_error()?;
        self.check_validation_error()?;
        if self.wheres.is_empty() && self.global_scopes.is_empty() {
            return Ok((String::new(), Vec::new()));
        }
        let mut vals = Vec::new();
        let mut idx = start_idx;
        let qualify_base = if !self.joins.is_empty() || !self.lateral_joins.is_empty() {
            let trimmed = self.table.trim();
            let parts: Vec<&str> = trimmed.split_whitespace().collect();
            let base = match parts.as_slice() {
                [tbl] => *tbl,
                [_, alias] => *alias,
                [_, kw, alias] if kw.eq_ignore_ascii_case("AS") => *alias,
                _ => trimmed,
            };
            Some(base)
        } else {
            None
        };
        let mut combined: Vec<WhereClause> = Vec::with_capacity(self.global_scopes.len() + 1);
        for gs in &self.global_scopes {
            let col = if let Some(base) = qualify_base {
                if gs.column.contains('.') {
                    gs.column.clone()
                } else {
                    format!("{base}.{}", gs.column)
                }
            } else {
                gs.column.clone()
            };
            match &gs.kind {
                super::GlobalScopeKind::Eq(v) if gs.locked && v.is_null() => {
                    combined.push(WhereClause::IsNull {
                        or: false,
                        col,
                        negated: false,
                    });
                }
                super::GlobalScopeKind::Eq(v) => combined.push(WhereClause::Op {
                    or: false,
                    col,
                    op: "=",
                    val: v.clone(),
                }),
                super::GlobalScopeKind::IsNull => combined.push(WhereClause::IsNull {
                    or: false,
                    col,
                    negated: false,
                }),
                super::GlobalScopeKind::IsNotNull => combined.push(WhereClause::IsNull {
                    or: false,
                    col,
                    negated: true,
                }),
            }
        }
        if !self.wheres.is_empty() {
            if self.global_scopes.is_empty() {
                combined.extend(self.wheres.iter().cloned());
            } else {
                combined.push(WhereClause::Group {
                    or: false,
                    clauses: self.wheres.clone(),
                });
            }
        }
        let inner = Self::build_clauses(&combined, backend, &mut idx, &mut vals)?;
        Ok((format!(" WHERE {inner}"), vals))
    }

    fn build_select_columns(
        &self,
        backend: DatabaseBackend,
        override_select: Option<&str>,
    ) -> Result<String> {
        if let Some(ov) = override_select {
            return Ok(ov.to_string());
        }
        if self.columns.is_empty() && self.raw_selects.is_empty() && self.window_selects.is_empty()
        {
            return Ok("*".to_string());
        }
        let mut parts = Vec::with_capacity(
            self.columns.len() + self.raw_selects.len() + self.window_selects.len(),
        );
        if self.columns.is_empty() && self.raw_selects.is_empty() && !self.window_selects.is_empty()
        {
            parts.push("*".to_string());
        }
        for c in &self.columns {
            parts.push(validate_expr_or_alias_for_backend(c, backend)?);
        }
        for raw in &self.raw_selects {
            parts.push(raw.clone());
        }
        for w in &self.window_selects {
            let func_sql = validate_window_func_expr(&w.func_expr, backend)?;
            let alias = validate_ident_for_backend(&w.alias, backend)?;
            let mut over_parts = Vec::new();
            if !w.partition_by.is_empty() {
                let mut pcols = Vec::with_capacity(w.partition_by.len());
                for p in &w.partition_by {
                    pcols.push(validate_ident_for_backend(p, backend)?);
                }
                over_parts.push(format!("PARTITION BY {}", pcols.join(", ")));
            }
            if !w.order_by.is_empty() {
                let mut ocols = Vec::with_capacity(w.order_by.len());
                for (col, dir) in &w.order_by {
                    let c = validate_ident_for_backend(col, backend)?;
                    let d = match dir.trim().to_ascii_uppercase().as_str() {
                        "ASC" => "ASC",
                        "DESC" => "DESC",
                        _ => {
                            return Err(SyathirError::Validation(format!(
                                "Invalid window ORDER BY direction: `{dir}`"
                            )))
                        }
                    };
                    ocols.push(format!("{c} {d}"));
                }
                over_parts.push(format!("ORDER BY {}", ocols.join(", ")));
            }
            parts.push(format!(
                "{func_sql} OVER ({}) AS {alias}",
                over_parts.join(" ")
            ));
        }
        Ok(parts.join(", "))
    }

    fn build_ctes(
        &self,
        backend: DatabaseBackend,
        idx: &mut usize,
        vals: &mut Vec<Value>,
    ) -> Result<String> {
        if self.ctes.is_empty() {
            return Ok(String::new());
        }
        let any_recursive = self.ctes.iter().any(|c| c.recursive);
        let mut cte_parts = Vec::with_capacity(self.ctes.len());
        for cte in &self.ctes {
            let name = validate_ident_for_backend(&cte.name, backend)?;
            let before_idx = *idx;
            let rewritten = rewrite_raw_placeholders(&cte.sql, backend, idx);
            let placeholder_count = idx.saturating_sub(before_idx);
            if placeholder_count != cte.params.len() {
                return Err(SyathirError::Validation(format!(
                    "CTE '{}' placeholder count ({placeholder_count}) does not match param count ({})",
                    cte.name,
                    cte.params.len()
                )));
            }
            vals.extend(cte.params.iter().cloned());
            cte_parts.push(format!("{name} AS ({rewritten})"));
        }
        if any_recursive {
            Ok(format!("WITH RECURSIVE {} ", cte_parts.join(", ")))
        } else {
            Ok(format!("WITH {} ", cte_parts.join(", ")))
        }
    }

    fn append_select_tail(
        &self,
        sql: &mut String,
        backend: DatabaseBackend,
        idx: &mut usize,
        vals: &mut Vec<Value>,
    ) -> Result<()> {
        if !self.group_bys.is_empty() {
            let mut gb = Vec::with_capacity(self.group_bys.len());
            for c in &self.group_bys {
                gb.push(validate_ident_for_backend(c, backend)?);
            }
            sql.push_str(&format!(" GROUP BY {}", gb.join(", ")));
        }
        if !self.havings.is_empty() {
            let mut hv_parts = Vec::with_capacity(self.havings.len());
            for h in &self.havings {
                if h.func == "INVALID_FUNC" {
                    return Err(SyathirError::Validation(
                        "Invalid HAVING aggregate function; expected COUNT/SUM/AVG/MIN/MAX".into(),
                    ));
                }
                if h.op == "INVALID_OP" {
                    return Err(SyathirError::Validation(
                        "Invalid HAVING comparison operator".into(),
                    ));
                }
                let c = if h.col.trim() == "*" {
                    "*".to_string()
                } else {
                    validate_ident_for_backend(&h.col, backend)?
                };
                hv_parts.push(format!(
                    "{}({c}) {} {}",
                    h.func,
                    h.op,
                    Self::ph(backend, *idx)
                ));
                vals.push(h.val.clone());
                *idx += 1;
            }
            sql.push_str(&format!(" HAVING {}", hv_parts.join(" AND ")));
        }
        if !self.unions.is_empty() && self.global_scopes.iter().any(|s| s.locked) {
            return Err(SyathirError::Forbidden);
        }
        for u in &self.unions {
            let kw = if u.all { "UNION ALL" } else { "UNION" };
            let before_idx = *idx;
            let rewritten = rewrite_raw_placeholders(&u.sql, backend, idx);
            let placeholder_count = idx.saturating_sub(before_idx);
            if placeholder_count != u.params.len() {
                return Err(SyathirError::Validation(format!(
                    "{kw} placeholder count ({placeholder_count}) does not match param count ({})",
                    u.params.len()
                )));
            }
            vals.extend(u.params.iter().cloned());
            sql.push_str(&format!(" {kw} {rewritten}"));
        }
        if !self.orders.is_empty() || !self.raw_orders.is_empty() {
            let mut ord_parts = Vec::with_capacity(self.orders.len() + self.raw_orders.len());
            for (c, dir) in &self.orders {
                ord_parts.push(format!("{} {dir}", validate_ident_for_backend(c, backend)?));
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
                    vcols.push(validate_ident_for_backend(c, backend)?);
                }
                let expr = vcols
                    .iter()
                    .map(|c| format!("coalesce({c}, '')"))
                    .collect::<Vec<_>>()
                    .join(" || ' ' || ");
                let p = Self::ph(backend, vals.len() + 1);
                vals.push(query.clone().into_param());
                let fts_lang = super::types::configured_fts_language();
                sql.push_str(&format!(
                    " ORDER BY ts_rank(to_tsvector('{fts_lang}', {expr}), websearch_to_tsquery('{fts_lang}', {p})) DESC"
                ));
            }
        }
        match (self.limit_val, self.offset_val) {
            (Some(lim), Some(off)) => {
                let lim_c = lim.min(i64::MAX as u64);
                let off_c = off.min(i64::MAX as u64);
                sql.push_str(&format!(" LIMIT {lim_c} OFFSET {off_c}"));
            }
            (Some(lim), None) => {
                let lim_c = lim.min(i64::MAX as u64);
                sql.push_str(&format!(" LIMIT {lim_c}"));
            }
            (None, Some(off)) => {
                let off_c = off.min(i64::MAX as u64);
                match backend {
                    DatabaseBackend::Postgres => {
                        sql.push_str(&format!(" OFFSET {off_c}"));
                    }
                    DatabaseBackend::Sqlite => {
                        sql.push_str(&format!(" LIMIT -1 OFFSET {off_c}"));
                    }
                    DatabaseBackend::MySql => {
                        sql.push_str(&format!(" LIMIT 18446744073709551615 OFFSET {off_c}"));
                    }
                }
            }
            (None, None) => {}
        }
        if let Some(lock) = self.lock_mode {
            match (backend, lock) {
                (DatabaseBackend::Postgres | DatabaseBackend::MySql, LockMode::ForUpdate) => {
                    sql.push_str(" FOR UPDATE");
                }
                (
                    DatabaseBackend::Postgres | DatabaseBackend::MySql,
                    LockMode::ForUpdateSkipLocked,
                ) => {
                    sql.push_str(" FOR UPDATE SKIP LOCKED");
                }
                (DatabaseBackend::Postgres | DatabaseBackend::MySql, LockMode::ForUpdateNowait) => {
                    sql.push_str(" FOR UPDATE NOWAIT");
                }
                (DatabaseBackend::Postgres | DatabaseBackend::MySql, LockMode::ForShare) => {
                    sql.push_str(" FOR SHARE");
                }
                (
                    DatabaseBackend::Postgres | DatabaseBackend::MySql,
                    LockMode::ForShareSkipLocked,
                ) => {
                    sql.push_str(" FOR SHARE SKIP LOCKED");
                }
                (DatabaseBackend::Postgres | DatabaseBackend::MySql, LockMode::ForShareNowait) => {
                    sql.push_str(" FOR SHARE NOWAIT");
                }
                (DatabaseBackend::Sqlite, _) => {}
            }
        }
        Ok(())
    }

    pub(super) fn build_select(
        &self,
        override_select: Option<&str>,
    ) -> Result<(String, Vec<Value>)> {
        self.check_scope_error()?;
        self.check_validation_error()?;
        let backend = self.conn.backend();
        let table = validate_expr_or_alias_for_backend(&self.table, backend)?;
        let distinct = if self.distinct_flag && override_select.is_none() {
            "DISTINCT "
        } else {
            ""
        };
        let cols = self.build_select_columns(backend, override_select)?;
        let mut join_sql = self.build_joins(backend)?;
        let mut vals = Vec::new();
        let mut idx = 1usize;

        let cte_prefix = self.build_ctes(backend, &mut idx, &mut vals)?;

        for lj in &self.lateral_joins {
            let alias = validate_ident_for_backend(&lj.alias, backend)?;
            let before_idx = idx;
            let rewritten = rewrite_raw_placeholders(&lj.sql, backend, &mut idx);
            let placeholder_count = idx.saturating_sub(before_idx);
            if placeholder_count != lj.params.len() {
                return Err(SyathirError::Validation(format!(
                    "LATERAL JOIN '{}' placeholder count ({placeholder_count}) does not match param count ({})",
                    lj.alias,
                    lj.params.len()
                )));
            }
            vals.extend(lj.params.iter().cloned());
            join_sql.push_str(&format!(" {} ({rewritten}) AS {alias} ON TRUE", lj.kind));
        }

        let (where_sql, where_vals) = self.build_where(backend, idx)?;
        idx += where_vals.len();
        vals.extend(where_vals);

        let mut sql =
            format!("{cte_prefix}SELECT {distinct}{cols} FROM {table}{join_sql}{where_sql}");

        if override_select.is_none() {
            self.append_select_tail(&mut sql, backend, &mut idx, &mut vals)?;
        }
        Ok((sql, vals))
    }
}

fn format_json_path(path: &str) -> String {
    let mut out = String::from("$");
    for seg in path.split('.') {
        out.push('.');
        if seg.contains('-') {
            out.push('"');
            out.push_str(seg);
            out.push('"');
        } else {
            out.push_str(seg);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_json_path_quotes_hyphenated_segments() {
        assert_eq!(format_json_path("role"), "$.role");
        assert_eq!(format_json_path("meta.role"), "$.meta.role");
        assert_eq!(format_json_path("user-id"), "$.\"user-id\"");
        assert_eq!(format_json_path("meta.user-id"), "$.meta.\"user-id\"");
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_json_extract_handles_hyphenated_keys() {
        let db = crate::Db::memory().await.unwrap();
        crate::SqlExt::exec(
            &db,
            "CREATE TABLE profiles (id INTEGER PRIMARY KEY, meta TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        crate::SqlExt::exec(
            &db,
            r#"INSERT INTO profiles (id, meta) VALUES (1, '{"user-id":"u-1"}'), (2, '{"user-id":"u-2"}')"#,
            (),
        )
        .await
        .unwrap();

        let rows = db
            .table("profiles")
            .where_json_eq("meta", "user-id", "u-1")
            .rows()
            .await
            .unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].try_get::<i64>("", "id").unwrap(), 1);

        let has_key = db
            .table("profiles")
            .where_json_has_key("meta", "user-id")
            .count()
            .await
            .unwrap();
        assert_eq!(has_key, 2);
    }

    #[cfg(feature = "sqlite")]
    #[tokio::test]
    async fn sqlite_where_json_contains_handles_null_and_float_elements() {
        let db = crate::Db::memory().await.unwrap();
        crate::SqlExt::exec(
            &db,
            "CREATE TABLE items (id INTEGER PRIMARY KEY, meta TEXT NOT NULL, tags TEXT NOT NULL)",
            (),
        )
        .await
        .unwrap();
        crate::SqlExt::exec(
            &db,
            r#"INSERT INTO items (id, meta, tags) VALUES
                (1, '{"deleted_at":null,"active":true}', '[1, null, "a"]'),
                (2, '{"deleted_at":"2026-01-01","active":false}', '[1.5, 2.5]'),
                (3, '{"active":true}', '[1, 2]')"#,
            (),
        )
        .await
        .unwrap();

        // JSON null in object matches only row 1 (not row 3 where key is absent, nor row 2)
        let null_obj_rows = db
            .table("items")
            .where_json_contains("meta", serde_json::json!({"deleted_at": null}))
            .rows()
            .await
            .unwrap();
        assert_eq!(null_obj_rows.len(), 1);
        assert_eq!(null_obj_rows[0].try_get::<i64>("", "id").unwrap(), 1);

        // JSON null in array matches only row 1
        let null_arr_rows = db
            .table("items")
            .where_json_contains("tags", serde_json::Value::Null)
            .rows()
            .await
            .unwrap();
        assert_eq!(null_arr_rows.len(), 1);
        assert_eq!(null_arr_rows[0].try_get::<i64>("", "id").unwrap(), 1);

        // Float in array matches only row 2
        let float_arr_rows = db
            .table("items")
            .where_json_contains("tags", serde_json::json!(1.5))
            .rows()
            .await
            .unwrap();
        assert_eq!(float_arr_rows.len(), 1);
        assert_eq!(float_arr_rows[0].try_get::<i64>("", "id").unwrap(), 2);
    }
}
