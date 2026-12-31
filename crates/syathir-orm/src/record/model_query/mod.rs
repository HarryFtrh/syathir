use std::marker::PhantomData;

use crate::driver::Value;
use crate::query_builder::{QueryBuilder, WhereGroup};
use crate::sql::IntoParam;

use super::{Column, CompatibleParam, Record};

mod exec;
#[cfg(all(test, feature = "sqlite"))]
mod tests;

pub struct ModelQuery<'a, M: Record> {
    inner: QueryBuilder<'a>,
    eager_with: Vec<String>,
    _marker: PhantomData<M>,
}

impl<'a, M: Record> ModelQuery<'a, M> {
    pub(crate) fn new(inner: QueryBuilder<'a>) -> Self {
        Self {
            inner,
            eager_with: Vec::new(),
            _marker: PhantomData,
        }
    }

    /// Queue an eager-loaded relation path (e.g. `"items.product"`).
    ///
    /// Relations queued via `with()` are hydrated when executing [`Self::get_with_eager`];
    /// calling `get()`, `first()`, or `paginate()` returns plain `M` models without attached relations.
    pub fn with(mut self, relation_path: &str) -> Self {
        let trimmed = relation_path.trim();
        if !trimmed.is_empty() {
            self.eager_with.push(trimmed.to_string());
        }
        self
    }

    /// Queue multiple eager-loaded relation paths for [`Self::get_with_eager`].
    pub fn with_many(mut self, relation_paths: &[&str]) -> Self {
        for p in relation_paths {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                self.eager_with.push(trimmed.to_string());
            }
        }
        self
    }

    pub(super) fn warn_if_eager_ignored(&self, method: &str) {
        if !self.eager_with.is_empty() {
            tracing::warn!(
                table = M::TABLE,
                method = method,
                relations = ?self.eager_with,
                "ModelQuery::with()/with_many() eager relations are ignored by `{method}()`; call `get_with_eager(exec, schema)` to hydrate relations"
            );
        }
    }

    pub fn distinct(mut self) -> Self {
        self.inner = self.inner.distinct();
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

    pub fn select(mut self, cols: &[&str]) -> Self {
        self.inner = self.inner.select(cols);
        self
    }

    pub fn select_raw(mut self, expr: &str) -> Self {
        self.inner = self.inner.select_raw(expr);
        self
    }

    pub fn with_global_scope(mut self, scope: crate::query_builder::GlobalScope) -> Self {
        self.inner = self.inner.with_global_scope(scope);
        self
    }

    pub fn with_global_scope_null(mut self, col: &str) -> Self {
        self.inner = self.inner.with_global_scope_null(col);
        self
    }

    pub fn with_global_scope_not_null(mut self, col: &str) -> Self {
        self.inner = self.inner.with_global_scope_not_null(col);
        self
    }

    pub fn without_global_scope(mut self, column: &str) -> Self {
        self.inner = self.inner.without_global_scope(column);
        self
    }

    pub fn without_global_scopes(mut self) -> Self {
        self.inner = self.inner.without_global_scopes();
        self
    }

    pub fn select_row_number(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.inner = self.inner.select_row_number(partition_by, order_by, alias);
        self
    }

    pub fn select_rank(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.inner = self.inner.select_rank(partition_by, order_by, alias);
        self
    }

    pub fn select_running_sum(
        mut self,
        col: &str,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.inner = self
            .inner
            .select_running_sum(col, partition_by, order_by, alias);
        self
    }

    pub fn with_count(mut self, related_table: &str, fk_col: &str, alias: &str) -> Self {
        self.inner = self.inner.with_count(related_table, fk_col, M::PK, alias);
        self
    }

    pub fn join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.inner = self.inner.join(table, left_col, right_col);
        self
    }

    pub fn left_join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.inner = self.inner.left_join(table, left_col, right_col);
        self
    }

    pub fn right_join(mut self, table: &str, left_col: &str, right_col: &str) -> Self {
        self.inner = self.inner.right_join(table, left_col, right_col);
        self
    }

    pub fn where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_eq(col, val);
        self
    }

    pub fn where_col_eq<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.where_eq(col.name, val);
        self
    }

    pub fn or_where_col_eq<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.or_where_eq(col.name, val);
        self
    }

    pub fn where_col_ne<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.where_ne(col.name, val);
        self
    }

    pub fn where_col_gt<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.where_gt(col.name, val);
        self
    }

    pub fn where_col_gte<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.where_gte(col.name, val);
        self
    }

    pub fn where_col_lt<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.where_lt(col.name, val);
        self
    }

    pub fn where_col_lte<T, P: CompatibleParam<T>>(mut self, col: Column<M, T>, val: P) -> Self {
        self.inner = self.inner.where_lte(col.name, val);
        self
    }

    pub fn where_col_null<T>(mut self, col: Column<M, T>) -> Self {
        self.inner = self.inner.where_null(col.name);
        self
    }

    pub fn where_col_not_null<T>(mut self, col: Column<M, T>) -> Self {
        self.inner = self.inner.where_not_null(col.name);
        self
    }

    pub fn where_col_in<T, I, P>(mut self, col: Column<M, T>, vals: I) -> Self
    where
        I: IntoIterator<Item = P>,
        P: CompatibleParam<T>,
    {
        self.inner = self.inner.where_in(col.name, vals);
        self
    }

    pub fn order_col_asc<T>(mut self, col: Column<M, T>) -> Self {
        self.inner = self.inner.order_asc(col.name);
        self
    }

    pub fn order_col_desc<T>(mut self, col: Column<M, T>) -> Self {
        self.inner = self.inner.order_desc(col.name);
        self
    }

    pub fn or_where_eq(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.or_where_eq(col, val);
        self
    }

    pub fn where_ne(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_ne(col, val);
        self
    }

    pub fn where_gt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_gt(col, val);
        self
    }

    pub fn where_gte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_gte(col, val);
        self
    }

    pub fn where_lt(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_lt(col, val);
        self
    }

    pub fn where_lte(mut self, col: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_lte(col, val);
        self
    }

    pub fn where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        self.inner = self.inner.where_like(col, pattern);
        self
    }

    pub fn or_where_like(mut self, col: &str, pattern: impl Into<String>) -> Self {
        self.inner = self.inner.or_where_like(col, pattern);
        self
    }

    pub fn where_starts_with(mut self, col: &str, prefix: &str) -> Self {
        self.inner = self.inner.where_starts_with(col, prefix);
        self
    }

    pub fn search(mut self, cols: &[&str], query: Option<&str>) -> Self {
        self.inner = self.inner.search(cols, query);
        self
    }

    pub fn where_fulltext(mut self, cols: &[&str], query: Option<&str>) -> Self {
        self.inner = self.inner.where_fulltext(cols, query);
        self
    }

    pub fn where_null(mut self, col: &str) -> Self {
        self.inner = self.inner.where_null(col);
        self
    }

    pub fn where_not_null(mut self, col: &str) -> Self {
        self.inner = self.inner.where_not_null(col);
        self
    }

    pub fn where_in<I, V>(mut self, col: &str, vals: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: IntoParam,
    {
        self.inner = self.inner.where_in(col, vals);
        self
    }

    pub fn where_not_in<I, V>(mut self, col: &str, vals: I) -> Self
    where
        I: IntoIterator<Item = V>,
        V: IntoParam,
    {
        self.inner = self.inner.where_not_in(col, vals);
        self
    }

    pub fn where_between(mut self, col: &str, min: impl IntoParam, max: impl IntoParam) -> Self {
        self.inner = self.inner.where_between(col, min, max);
        self
    }

    pub fn where_date_range<V: IntoParam>(
        mut self,
        col: &str,
        from: Option<V>,
        to: Option<V>,
    ) -> Self {
        self.inner = self.inner.where_date_range(col, from, to);
        self
    }

    pub fn where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        self.inner = self.inner.where_group(f);
        self
    }

    pub fn or_where_group<F>(mut self, f: F) -> Self
    where
        F: FnOnce(WhereGroup) -> WhereGroup,
    {
        self.inner = self.inner.or_where_group(f);
        self
    }

    pub fn group_by(mut self, cols: &[&str]) -> Self {
        self.inner = self.inner.group_by(cols);
        self
    }

    pub fn having(mut self, func: &str, col: &str, op: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.having(func, col, op, val);
        self
    }

    pub fn for_update(mut self) -> Self {
        self.inner = self.inner.for_update();
        self
    }

    pub fn for_update_skip_locked(mut self) -> Self {
        self.inner = self.inner.for_update_skip_locked();
        self
    }

    pub fn for_update_nowait(mut self) -> Self {
        self.inner = self.inner.for_update_nowait();
        self
    }

    pub fn for_share(mut self) -> Self {
        self.inner = self.inner.for_share();
        self
    }

    pub fn for_share_skip_locked(mut self) -> Self {
        self.inner = self.inner.for_share_skip_locked();
        self
    }

    pub fn for_share_nowait(mut self) -> Self {
        self.inner = self.inner.for_share_nowait();
        self
    }

    pub fn where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.inner = self.inner.where_column(left, op, right);
        self
    }

    pub fn or_where_column(mut self, left: &str, op: &str, right: &str) -> Self {
        self.inner = self.inner.or_where_column(left, op, right);
        self
    }

    pub fn where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.where_raw(sql, params);
        self
    }

    pub fn or_where_raw(mut self, sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.or_where_raw(sql, params);
        self
    }

    pub fn where_exists_raw(mut self, subquery_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.where_exists_raw(subquery_sql, params);
        self
    }

    pub fn where_not_exists_raw(mut self, subquery_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.where_not_exists_raw(subquery_sql, params);
        self
    }

    pub fn where_has(mut self, related_table: &str, fk_col: &str) -> Self {
        self.inner = self.inner.where_has(related_table, fk_col, M::PK);
        self
    }

    pub fn where_doesnt_have(mut self, related_table: &str, fk_col: &str) -> Self {
        self.inner = self.inner.where_doesnt_have(related_table, fk_col, M::PK);
        self
    }

    pub fn with_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.with_cte(name, cte_sql, params);
        self
    }

    pub fn select_window(
        mut self,
        func_expr: &str,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.inner = self
            .inner
            .select_window(func_expr, partition_by, order_by, alias);
        self
    }

    pub fn join_lateral(mut self, subquery_sql: &str, alias: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.join_lateral(subquery_sql, alias, params);
        self
    }

    pub fn left_join_lateral(
        mut self,
        subquery_sql: &str,
        alias: &str,
        params: Vec<Value>,
    ) -> Self {
        self.inner = self.inner.left_join_lateral(subquery_sql, alias, params);
        self
    }

    pub fn with_recursive_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.with_recursive_cte(name, cte_sql, params);
        self
    }

    pub fn union(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.union(select_sql, params);
        self
    }

    pub fn union_all(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.union_all(select_sql, params);
        self
    }

    pub fn where_json_eq(mut self, col: &str, key_path: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_json_eq(col, key_path, val);
        self
    }

    pub fn where_json_contains(mut self, col: &str, json_val: serde_json::Value) -> Self {
        self.inner = self.inner.where_json_contains(col, json_val);
        self
    }

    pub fn where_json_has_key(mut self, col: &str, key: &str) -> Self {
        self.inner = self.inner.where_json_has_key(col, key);
        self
    }

    pub fn order_asc(mut self, col: &str) -> Self {
        self.inner = self.inner.order_asc(col);
        self
    }

    pub fn order_desc(mut self, col: &str) -> Self {
        self.inner = self.inner.order_desc(col);
        self
    }

    pub fn order_raw(mut self, expr: &str) -> Self {
        self.inner = self.inner.order_raw(expr);
        self
    }

    pub fn latest(self) -> Self {
        self.order_desc(M::PK)
    }

    pub fn oldest(self) -> Self {
        self.order_asc(M::PK)
    }

    pub fn page(mut self, page: u64, per_page: u64) -> Self {
        self.inner = self.inner.page(page, per_page);
        self
    }

    pub fn limit(mut self, n: u64) -> Self {
        self.inner = self.inner.limit(n);
        self
    }

    pub fn offset(mut self, n: u64) -> Self {
        self.inner = self.inner.offset(n);
        self
    }
}
