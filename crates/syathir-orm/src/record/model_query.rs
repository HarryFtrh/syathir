use std::marker::PhantomData;

use crate::driver::{TryGetable, Value};
use crate::query_builder::{KeysetPage, Page, QueryBuilder, SimplePage, WhereGroup};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::{Column, CompatibleParam, FromRow, Record};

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

    pub fn with(mut self, relation_path: &str) -> Self {
        let trimmed = relation_path.trim();
        if !trimmed.is_empty() {
            self.eager_with.push(trimmed.to_string());
        }
        self
    }

    pub fn with_many(mut self, relation_paths: &[&str]) -> Self {
        for p in relation_paths {
            let trimmed = p.trim();
            if !trimmed.is_empty() {
                self.eager_with.push(trimmed.to_string());
            }
        }
        self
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
        self.inner = self.inner.select_running_sum(col, partition_by, order_by, alias);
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

    pub async fn get(self) -> Result<Vec<M>> {
        let rows = self.inner.rows().await?;
        rows.iter().map(M::from_row).collect()
    }

    pub async fn get_as<T: FromRow>(self) -> Result<Vec<T>> {
        self.inner.get_as::<T>().await
    }

    pub async fn first_as<T: FromRow>(self) -> Result<Option<T>> {
        self.inner.first_as::<T>().await
    }

    pub async fn first_or_fail_as<T: FromRow>(self) -> Result<T> {
        self.inner.first_or_fail_as::<T>().await
    }

    pub async fn paginate_as<T: FromRow>(self, page: u64, per_page: u64) -> Result<Page<T>> {
        self.inner.paginate_as::<T>(page, per_page).await
    }

    pub async fn pluck<T: TryGetable>(self, col: &str) -> Result<Vec<T>> {
        self.inner.pluck::<T>(col).await
    }

    pub async fn value<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        self.inner.value::<T>(col).await
    }

    pub async fn chunk<F, Fut>(mut self, size: u64, mut handler: F) -> Result<u64>
    where
        F: FnMut(Vec<M>) -> Fut,
        Fut: std::future::Future<Output = Result<bool>>,
    {
        let batch_size = size.max(1);
        let mut offset = 0u64;
        let mut total = 0u64;
        loop {
            self.inner = self.inner.limit(batch_size).offset(offset);
            let rows = self.inner.rows_ref().await?;
            let count = rows.len() as u64;
            if count == 0 {
                break;
            }
            let models: Result<Vec<M>> = rows.iter().map(M::from_row).collect();
            total += count;
            let keep_going = handler(models?).await?;
            if !keep_going || count < batch_size {
                break;
            }
            offset += batch_size;
        }
        Ok(total)
    }

    pub async fn first(mut self) -> Result<Option<M>> {
        self.inner = self.inner.limit(1);
        let mut items = self.get().await?;
        Ok(items.pop())
    }

    pub async fn first_or_fail(self) -> Result<M> {
        self.first()
            .await?
            .ok_or_else(|| SyathirError::NotFound(format!("{} not found", M::TABLE)))
    }

    pub async fn paginate(mut self, page: u64, per_page: u64) -> Result<Page<M>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, crate::max_per_page_limit());
        let total = self.inner.count_ref().await?;
        self.inner = self
            .inner
            .limit(safe_per_page)
            .offset(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let rows = self.inner.rows_ref().await?;
        let items: Result<Vec<M>> = rows.iter().map(M::from_row).collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    pub async fn simple_paginate(mut self, page: u64, per_page: u64) -> Result<SimplePage<M>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, crate::max_per_page_limit());
        self.inner = self
            .inner
            .limit(safe_per_page.saturating_add(1))
            .offset(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let mut items = self.get().await?;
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

    pub async fn cursor_paginate<K, F>(
        mut self,
        cursor_col: &str,
        after: Option<K>,
        per_page: u64,
        extract_key: F,
    ) -> Result<KeysetPage<M, K>>
    where
        K: IntoParam + Clone,
        F: Fn(&M) -> K,
    {
        let safe_per_page = per_page.clamp(1, crate::max_per_page_limit());
        if let Some(cur) = after {
            self.inner = self.inner.where_lt(cursor_col, cur);
        }
        self.inner = self.inner.order_desc(cursor_col).limit(safe_per_page + 1);
        let mut items = self.get().await?;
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

    pub async fn cursor_paginate_asc<K, F>(
        mut self,
        cursor_col: &str,
        after: Option<K>,
        per_page: u64,
        extract_key: F,
    ) -> Result<KeysetPage<M, K>>
    where
        K: IntoParam + Clone,
        F: Fn(&M) -> K,
    {
        let safe_per_page = per_page.clamp(1, crate::max_per_page_limit());
        if let Some(cur) = after {
            self.inner = self.inner.where_gt(cursor_col, cur);
        }
        self.inner = self.inner.order_asc(cursor_col).limit(safe_per_page + 1);
        let mut items = self.get().await?;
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

    pub async fn count(self) -> Result<i64> {
        self.inner.count().await
    }

    pub async fn exists(self) -> Result<bool> {
        self.inner.exists().await
    }

    pub async fn sum(self, col: &str) -> Result<f64> {
        self.inner.sum(col).await
    }

    pub async fn avg(self, col: &str) -> Result<Option<f64>> {
        self.inner.avg(col).await
    }

    pub async fn min<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        self.inner.min(col).await
    }

    pub async fn max<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        self.inner.max(col).await
    }

    pub async fn increment(self, col: &str, amount: i64) -> Result<u64> {
        self.inner.increment(col, amount).await
    }

    pub async fn decrement(self, col: &str, amount: i64) -> Result<u64> {
        self.inner.decrement(col, amount).await
    }

    pub async fn update(self, fields: &[(&str, Value)]) -> Result<u64> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        if let Some(col) = M::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, chrono::Utc::now().to_rfc3339().into_param()));
            }
        }
        self.inner.update(&pairs).await
    }

    pub async fn update_returning(self, fields: &[(&str, Value)]) -> Result<Vec<M>> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        if let Some(col) = M::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, chrono::Utc::now().to_rfc3339().into_param()));
            }
        }
        let rows = self.inner.update_returning_rows(&pairs).await?;
        rows.iter().map(M::from_row).collect()
    }

    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
        self.inner.soft_delete(deleted_col).await
    }

    pub async fn restore(self) -> Result<u64> {
        let Some(col) = M::SOFT_DELETE_COL else {
            return Ok(0);
        };
        self.inner.restore(col).await
    }

    pub async fn delete(self) -> Result<u64> {
        if let Some(col) = M::SOFT_DELETE_COL {
            self.inner.soft_delete(col).await
        } else {
            self.inner.delete().await
        }
    }

    pub async fn force_delete(self) -> Result<u64> {
        self.inner.delete().await
    }

    pub async fn get_with_has_many<C, K, E, FP, FC>(
        self,
        exec: &E,
        parent_pk: FP,
        fk_col: &str,
        child_fk: FC,
    ) -> Result<Vec<(M, Vec<C>)>>
    where
        C: Record,
        K: Eq + std::hash::Hash + Clone + IntoParam + Send,
        E: super::DbExec,
        FP: Fn(&M) -> K,
        FC: Fn(&C) -> K,
    {
        let parents = self.get().await?;
        let ids: Vec<K> = parents.iter().map(&parent_pk).collect();
        let mut grouped = super::preload_has_many(exec, ids, fk_col, child_fk).await?;
        Ok(parents
            .into_iter()
            .map(|p| {
                let k = parent_pk(&p);
                let children = grouped.remove(&k).unwrap_or_default();
                (p, children)
            })
            .collect())
    }

    pub async fn get_with_belongs_to<P, K, E, FC, FP>(
        self,
        exec: &E,
        child_fk: FC,
        parent_pk: FP,
    ) -> Result<Vec<(M, Option<P>)>>
    where
        P: Record + Clone,
        K: Eq + std::hash::Hash + Clone + IntoParam + Send,
        E: super::DbExec,
        FC: Fn(&M) -> Option<K>,
        FP: Fn(&P) -> K,
    {
        let items = self.get().await?;
        let ids: Vec<K> = items.iter().filter_map(&child_fk).collect();
        let map = super::preload_belongs_to(exec, ids, parent_pk).await?;
        Ok(items
            .into_iter()
            .map(|item| {
                let parent = child_fk(&item).and_then(|k| map.get(&k).cloned());
                (item, parent)
            })
            .collect())
    }

    pub async fn get_with_many_to_many<T, K, E, F>(
        self,
        exec: &E,
        owner_pk: F,
        pivot_table: &str,
        self_fk_col: &str,
        target_fk_col: &str,
    ) -> Result<Vec<(M, Vec<T>)>>
    where
        T: Record,
        K: Eq + std::hash::Hash + Clone + IntoParam + super::FromRowValue + Send,
        E: super::DbExec,
        F: Fn(&M) -> K,
    {
        let owners = self.get().await?;
        let ids: Vec<K> = owners.iter().map(&owner_pk).collect();
        let mut grouped =
            super::preload_many_to_many(exec, ids, pivot_table, self_fk_col, target_fk_col).await?;
        Ok(owners
            .into_iter()
            .map(|o| {
                let k = owner_pk(&o);
                let items = grouped.remove(&k).unwrap_or_default();
                (o, items)
            })
            .collect())
    }

    pub async fn get_with_morph_many<C, K, E, FP, FC>(
        self,
        exec: &E,
        owner_pk: FP,
        morph_prefix: &str,
        child_morph_id: FC,
    ) -> Result<Vec<(M, Vec<C>)>>
    where
        C: Record,
        K: Eq + std::hash::Hash + Clone + IntoParam + Send,
        E: super::DbExec,
        FP: Fn(&M) -> K,
        FC: Fn(&C) -> K,
    {
        let owners = self.get().await?;
        let ids: Vec<K> = owners.iter().map(&owner_pk).collect();
        let mut grouped =
            super::preload_morph_many(exec, M::TABLE, ids, morph_prefix, child_morph_id).await?;
        Ok(owners
            .into_iter()
            .map(|o| {
                let k = owner_pk(&o);
                let items = grouped.remove(&k).unwrap_or_default();
                (o, items)
            })
            .collect())
    }

    pub async fn get_with_eager<E: super::DbExec>(
        self,
        exec: &E,
        schema: &super::EagerSchema,
    ) -> Result<Vec<serde_json::Value>> {
        let rows = self.inner.rows().await?;
        super::resolve_eager_relations(exec, schema, M::TABLE, rows, &self.eager_with).await
    }
}
