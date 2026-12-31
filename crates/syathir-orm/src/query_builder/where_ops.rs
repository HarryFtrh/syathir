use crate::driver::{DatabaseBackend, Value};
use crate::sql::IntoParam;
use syathir_core::Result;

use super::types::{
    escape_like_literal, max_search_tokens, sanitize_search_query, validate_ident_for_backend,
    WhereClause,
};
use super::{QueryBuilder, WhereGroup};

impl QueryBuilder<'_> {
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
        for token in clean.split_whitespace().take(max_search_tokens()) {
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

    pub fn where_between(mut self, col: &str, min: impl IntoParam, max: impl IntoParam) -> Self {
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

    fn where_has_inner(
        mut self,
        related_table: &str,
        fk_col: &str,
        owner_col: &str,
        negated: bool,
        propagate_scopes: bool,
    ) -> Self {
        let backend = self.conn.backend();
        let resolved = (|| -> Result<(String, String, String, String, String, Vec<Value>)> {
            let rt = validate_ident_for_backend(related_table, backend)?;
            let fk = validate_ident_for_backend(fk_col, backend)?;
            let oc = validate_ident_for_backend(owner_col, backend)?;
            let base = self.table_qualifier()?;
            let (scope_sql, params) = if propagate_scopes {
                self.locked_subquery_param_predicates(&rt)?
            } else {
                (String::new(), Vec::new())
            };
            Ok((rt, fk, oc, base, scope_sql, params))
        })();
        match resolved {
            Ok((rt, fk, oc, base, scope_sql, params)) => {
                self.wheres.push(WhereClause::Exists {
                    or: false,
                    negated,
                    subquery_sql: format!(
                        "SELECT 1 FROM {rt} WHERE {rt}.{fk} = {base}.{oc}{scope_sql}"
                    ),
                    params,
                });
            }
            Err(err) => {
                self.record_validation_error(err);
            }
        }
        self
    }

    /// Filter rows that have at least one matching row in `related_table`.
    ///
    /// Automatically propagates mandatory locked isolation scopes (e.g. from `ScopedDb`)
    /// into the `EXISTS` subquery. Use [`Self::where_has_unscoped`] for shared child tables
    /// that do not carry the parent's scope column.
    pub fn where_has(self, related_table: &str, fk_col: &str, owner_col: &str) -> Self {
        self.where_has_inner(related_table, fk_col, owner_col, false, true)
    }

    /// Like [`Self::where_has`], but opts out of propagating parent locked scopes into
    /// `related_table` (for shared/unscoped child tables).
    pub fn where_has_unscoped(self, related_table: &str, fk_col: &str, owner_col: &str) -> Self {
        self.where_has_inner(related_table, fk_col, owner_col, false, false)
    }

    /// Filter rows that have no matching row in `related_table`.
    ///
    /// Automatically propagates mandatory locked isolation scopes (e.g. from `ScopedDb`)
    /// into the `NOT EXISTS` subquery. Use [`Self::where_doesnt_have_unscoped`] for shared
    /// child tables that do not carry the parent's scope column.
    pub fn where_doesnt_have(self, related_table: &str, fk_col: &str, owner_col: &str) -> Self {
        self.where_has_inner(related_table, fk_col, owner_col, true, true)
    }

    /// Like [`Self::where_doesnt_have`], but opts out of propagating parent locked scopes
    /// into `related_table` (for shared/unscoped child tables).
    pub fn where_doesnt_have_unscoped(
        self,
        related_table: &str,
        fk_col: &str,
        owner_col: &str,
    ) -> Self {
        self.where_has_inner(related_table, fk_col, owner_col, true, false)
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

    /// Type-checked equality predicate using a compile-time [`crate::Column`] constant
    /// (e.g. `Order::C_STATUS`) so column typos and type mismatches fail at compile time.
    pub fn where_col_eq<M, T, P: crate::CompatibleParam<T>>(
        self,
        col: crate::Column<M, T>,
        val: P,
    ) -> Self {
        self.where_eq(col.name, val)
    }

    /// Type-checked inequality predicate using a compile-time [`crate::Column`] constant.
    pub fn where_col_ne<M, T, P: crate::CompatibleParam<T>>(
        self,
        col: crate::Column<M, T>,
        val: P,
    ) -> Self {
        self.where_ne(col.name, val)
    }

    /// Type-checked `IN (...)` predicate using a compile-time [`crate::Column`] constant.
    pub fn where_col_in<M, T, I, P>(self, col: crate::Column<M, T>, vals: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: crate::CompatibleParam<T>,
    {
        self.where_in(col.name, vals)
    }

    /// Ascending `ORDER BY` using a compile-time [`crate::Column`] constant.
    pub fn order_col_asc<M, T>(self, col: crate::Column<M, T>) -> Self {
        self.order_asc(col.name)
    }

    /// Descending `ORDER BY` using a compile-time [`crate::Column`] constant.
    pub fn order_col_desc<M, T>(self, col: crate::Column<M, T>) -> Self {
        self.order_desc(col.name)
    }
}
