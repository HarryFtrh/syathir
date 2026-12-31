use crate::driver::{DatabaseBackend, Value};
use crate::sql::IntoParam;
use syathir_core::Result;

use super::types::{
    self, validate_ident_for_backend, CteClause, HavingClause, JoinClause, LateralJoinClause,
    LockMode, UnionClause, WindowClause,
};
use super::{GlobalScope, QueryBuilder};

impl QueryBuilder<'_> {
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
    pub fn join_lateral(mut self, subquery_sql: &str, alias: &str, params: Vec<Value>) -> Self {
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

    fn with_count_inner(
        mut self,
        related_table: &str,
        fk_col: &str,
        owner_col: &str,
        alias: &str,
        propagate_scopes: bool,
    ) -> Self {
        let backend = self.conn.backend();
        let resolved = (|| -> Result<(String, String, String, String, String, String)> {
            let rt = validate_ident_for_backend(related_table, backend)?;
            let fk = validate_ident_for_backend(fk_col, backend)?;
            let oc = validate_ident_for_backend(owner_col, backend)?;
            let al = validate_ident_for_backend(alias, backend)?;
            let base = self.table_qualifier()?;
            let scope_sql = if propagate_scopes {
                self.locked_subquery_correlated_predicates(&rt, &base)?
            } else {
                String::new()
            };
            Ok((rt, fk, oc, al, base, scope_sql))
        })();
        match resolved {
            Ok((rt, fk, oc, al, base, scope_sql)) => {
                if self.columns.is_empty() && self.raw_selects.is_empty() {
                    self.raw_selects.push(format!("{base}.*"));
                }
                self.raw_selects.push(format!(
                    "(SELECT COUNT(*) FROM {rt} WHERE {rt}.{fk} = {base}.{oc}{scope_sql}) AS {al}"
                ));
            }
            Err(err) => {
                self.record_validation_error(err);
            }
        }
        self
    }

    /// Add a correlated `COUNT(*)` subquery column for `related_table`.
    ///
    /// When this query carries mandatory locked isolation scopes (e.g. from `ScopedDb`),
    /// those scope columns are automatically propagated to `related_table` to prevent
    /// cross-tenant count leakage. Use [`Self::with_count_unscoped`] if `related_table`
    /// is a shared lookup table that does not carry the parent's scope column.
    pub fn with_count(
        self,
        related_table: &str,
        fk_col: &str,
        owner_col: &str,
        alias: &str,
    ) -> Self {
        self.with_count_inner(related_table, fk_col, owner_col, alias, true)
    }

    /// Add a correlated `COUNT(*)` subquery column without propagating parent locked
    /// scopes onto `related_table` (for shared/unscoped related tables).
    pub fn with_count_unscoped(
        self,
        related_table: &str,
        fk_col: &str,
        owner_col: &str,
        alias: &str,
    ) -> Self {
        self.with_count_inner(related_table, fk_col, owner_col, alias, false)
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
        self.global_scopes
            .retain(|s| s.locked || s.column != column);
        self
    }

    pub fn without_global_scopes(mut self) -> Self {
        self.global_scopes.retain(|s| s.locked);
        self
    }

    fn format_window_over(
        backend: DatabaseBackend,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
    ) -> Result<String> {
        let mut parts = Vec::new();
        if !partition_by.is_empty() {
            let cols: Result<Vec<_>> = partition_by
                .iter()
                .map(|c| validate_ident_for_backend(c, backend))
                .collect();
            parts.push(format!("PARTITION BY {}", cols?.join(", ")));
        }
        if !order_by.is_empty() {
            let mut ord = Vec::with_capacity(order_by.len());
            for (col, dir) in order_by {
                let c = validate_ident_for_backend(col, backend)?;
                let d = if dir.eq_ignore_ascii_case("DESC") {
                    "DESC"
                } else {
                    "ASC"
                };
                ord.push(format!("{c} {d}"));
            }
            parts.push(format!("ORDER BY {}", ord.join(", ")));
        }
        Ok(parts.join(" "))
    }

    fn preserve_base_star(&mut self) {
        if self.columns.is_empty() && self.raw_selects.is_empty() {
            if let Ok(base) = self.table_qualifier() {
                self.raw_selects.push(format!("{base}.*"));
            }
        }
    }

    pub fn select_row_number(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        let backend = self.conn.backend();
        match (
            Self::format_window_over(backend, partition_by, order_by),
            validate_ident_for_backend(alias, backend),
        ) {
            (Ok(over), Ok(al)) => {
                self.preserve_base_star();
                self.raw_selects
                    .push(format!("ROW_NUMBER() OVER ({over}) AS {al}"));
            }
            (Err(err), _) | (_, Err(err)) => {
                self.record_validation_error(err);
            }
        }
        self
    }

    pub fn select_rank(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        let backend = self.conn.backend();
        match (
            Self::format_window_over(backend, partition_by, order_by),
            validate_ident_for_backend(alias, backend),
        ) {
            (Ok(over), Ok(al)) => {
                self.preserve_base_star();
                self.raw_selects
                    .push(format!("RANK() OVER ({over}) AS {al}"));
            }
            (Err(err), _) | (_, Err(err)) => {
                self.record_validation_error(err);
            }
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
        let backend = self.conn.backend();
        match (
            validate_ident_for_backend(col, backend),
            Self::format_window_over(backend, partition_by, order_by),
            validate_ident_for_backend(alias, backend),
        ) {
            (Ok(c), Ok(over), Ok(al)) => {
                self.preserve_base_star();
                self.raw_selects
                    .push(format!("SUM({c}) OVER ({over}) AS {al}"));
            }
            (Err(err), _, _) | (_, Err(err), _) | (_, _, Err(err)) => {
                self.record_validation_error(err);
            }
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
