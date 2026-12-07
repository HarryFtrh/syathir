use std::marker::PhantomData;

use crate::driver::{TryGetable, Value};
use crate::query_builder::{KeysetPage, Page, QueryBuilder, SimplePage, WhereGroup, MAX_PER_PAGE};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::{FromRow, Record};

/// Typed fluent query builder for a [`Record`] model, created via `MyModel::query(&db)` or `MyModel::query(&tx)`.
pub struct ModelQuery<'a, M: Record> {
    inner: QueryBuilder<'a>,
    _marker: PhantomData<M>,
}

impl<'a, M: Record> ModelQuery<'a, M> {
    pub(crate) fn new(inner: QueryBuilder<'a>) -> Self {
        Self {
            inner,
            _marker: PhantomData,
        }
    }

    pub fn distinct(mut self) -> Self {
        self.inner = self.inner.distinct();
        self
    }

    /// Conditionally apply a query transformation when `condition` is `true`.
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

    /// Conditionally apply a query transformation when `opt` is `Some(val)`.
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

    /// Append a raw SQL expression to the `SELECT` clause.
    pub fn select_raw(mut self, expr: &str) -> Self {
        self.inner = self.inner.select_raw(expr);
        self
    }

    /// Attach an application-level [`crate::query_builder::GlobalScope`] (e.g. `tenant_id` for SQLite/MySQL).
    pub fn with_global_scope(mut self, scope: crate::query_builder::GlobalScope) -> Self {
        self.inner = self.inner.with_global_scope(scope);
        self
    }

    /// Attach a parenthesized global scope `WHERE col IS NULL`.
    pub fn with_global_scope_null(mut self, col: &str) -> Self {
        self.inner = self.inner.with_global_scope_null(col);
        self
    }

    /// Attach a parenthesized global scope `WHERE col IS NOT NULL`.
    pub fn with_global_scope_not_null(mut self, col: &str) -> Self {
        self.inner = self.inner.with_global_scope_not_null(col);
        self
    }

    /// Remove a previously attached global scope by column name.
    pub fn without_global_scope(mut self, column: &str) -> Self {
        self.inner = self.inner.without_global_scope(column);
        self
    }

    /// Remove all attached global scopes on this query.
    pub fn without_global_scopes(mut self) -> Self {
        self.inner = self.inner.without_global_scopes();
        self
    }

    /// Append `ROW_NUMBER() OVER (PARTITION BY ... ORDER BY ...) AS alias`.
    pub fn select_row_number(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.inner = self.inner.select_row_number(partition_by, order_by, alias);
        self
    }

    /// Append `RANK() OVER (PARTITION BY ... ORDER BY ...) AS alias`.
    pub fn select_rank(
        mut self,
        partition_by: &[&str],
        order_by: &[(&str, &str)],
        alias: &str,
    ) -> Self {
        self.inner = self.inner.select_rank(partition_by, order_by, alias);
        self
    }

    /// Append `SUM(col) OVER (PARTITION BY ... ORDER BY ...) AS alias` (running balance).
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

    /// Add a correlated `COUNT(*)` subquery column for a child relation
    /// (`WHERE related_table.fk_col = M::TABLE.M::PK`).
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

    /// Filter models that have at least one related child row (`WHERE related_table.fk_col = M::TABLE.M::PK`).
    pub fn where_has(mut self, related_table: &str, fk_col: &str) -> Self {
        self.inner = self.inner.where_has(related_table, fk_col, M::PK);
        self
    }

    /// Filter models that have NO related child rows (`NOT EXISTS ...`).
    pub fn where_doesnt_have(mut self, related_table: &str, fk_col: &str) -> Self {
        self.inner = self.inner.where_doesnt_have(related_table, fk_col, M::PK);
        self
    }

    /// Attach a CTE (`WITH name AS (cte_sql)`).
    pub fn with_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.with_cte(name, cte_sql, params);
        self
    }

    /// Attach a recursive CTE (`WITH RECURSIVE name AS (cte_sql)`).
    pub fn with_recursive_cte(mut self, name: &str, cte_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.with_recursive_cte(name, cte_sql, params);
        self
    }

    /// Combine results with another `SELECT` using `UNION`.
    pub fn union(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.union(select_sql, params);
        self
    }

    /// Combine results with another `SELECT` using `UNION ALL`.
    pub fn union_all(mut self, select_sql: &str, params: Vec<Value>) -> Self {
        self.inner = self.inner.union_all(select_sql, params);
        self
    }

    /// Filter a JSON / JSONB column where `key_path` equals `val`.
    pub fn where_json_eq(mut self, col: &str, key_path: &str, val: impl IntoParam) -> Self {
        self.inner = self.inner.where_json_eq(col, key_path, val);
        self
    }

    /// Filter a JSON / JSONB column that contains `json_val`.
    pub fn where_json_contains(mut self, col: &str, json_val: serde_json::Value) -> Self {
        self.inner = self.inner.where_json_contains(col, json_val);
        self
    }

    /// Filter a JSON / JSONB column that has a top-level key `key`.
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

    /// Order by primary key descending (`ORDER BY <PK> DESC`).
    pub fn latest(self) -> Self {
        self.order_desc(M::PK)
    }

    /// Order by primary key ascending (`ORDER BY <PK> ASC`).
    pub fn oldest(self) -> Self {
        self.order_asc(M::PK)
    }

    /// Apply safe `1`-based pagination (`LIMIT` clamped to `1..=MAX_PER_PAGE`, `OFFSET` auto-computed).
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

    /// Execute `SELECT` and decode every row into `M`.
    pub async fn get(self) -> Result<Vec<M>> {
        let rows = self.inner.rows().await?;
        rows.iter().map(M::from_row).collect()
    }

    /// Execute `SELECT` and decode every row into a custom `#[derive(FromRow)]` DTO
    /// (ideal for `JOIN`, `GROUP BY`, or `with_count` queries).
    pub async fn get_as<T: FromRow>(self) -> Result<Vec<T>> {
        self.inner.get_as::<T>().await
    }

    /// Execute `SELECT ... LIMIT 1` and decode into `Option<T>` using [`FromRow`].
    pub async fn first_as<T: FromRow>(self) -> Result<Option<T>> {
        self.inner.first_as::<T>().await
    }

    /// Execute `SELECT ... LIMIT 1` using [`FromRow`], returning `NotFound` if empty.
    pub async fn first_or_fail_as<T: FromRow>(self) -> Result<T> {
        self.inner.first_or_fail_as::<T>().await
    }

    /// Execute a paginated query decoded into a custom `#[derive(FromRow)]` DTO.
    pub async fn paginate_as<T: FromRow>(self, page: u64, per_page: u64) -> Result<Page<T>> {
        self.inner.paginate_as::<T>(page, per_page).await
    }

    /// Fetch a single column across all matching rows as `Vec<T>`.
    pub async fn pluck<T: TryGetable>(self, col: &str) -> Result<Vec<T>> {
        self.inner.pluck::<T>(col).await
    }

    /// Fetch a single scalar column value from the first matching row.
    pub async fn value<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        self.inner.value::<T>(col).await
    }

    /// Process matching models in fixed-size memory-safe batches (`LIMIT size OFFSET ...`).
    /// Stops early if `handler` returns `Ok(false)`. Returns total models processed.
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

    /// Execute `SELECT ... LIMIT 1` and decode into `Option<M>`.
    pub async fn first(mut self) -> Result<Option<M>> {
        self.inner = self.inner.limit(1);
        let mut items = self.get().await?;
        Ok(items.pop())
    }

    /// Execute `SELECT ... LIMIT 1`, returning [`SyathirError::NotFound`] if empty.
    pub async fn first_or_fail(self) -> Result<M> {
        self.first()
            .await?
            .ok_or_else(|| SyathirError::NotFound(format!("{} not found", M::TABLE)))
    }

    /// Execute a paginated query (`1`-based `page`, hard-capped to [`MAX_PER_PAGE`]), returning [`Page<M>`].
    pub async fn paginate(mut self, page: u64, per_page: u64) -> Result<Page<M>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        let total = self.inner.count_ref().await?;
        self.inner = self
            .inner
            .limit(safe_per_page)
            .offset(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let rows = self.inner.rows_ref().await?;
        let items: Result<Vec<M>> = rows.iter().map(M::from_row).collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    /// Lightweight Prev/Next pagination (`LIMIT per_page + 1`, zero `SELECT COUNT(*)`).
    pub async fn simple_paginate(mut self, page: u64, per_page: u64) -> Result<SimplePage<M>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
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

    /// O(1) keyset / infinite-scroll pagination (newest first: `WHERE col < after ORDER BY col DESC LIMIT per_page + 1`).
    /// Zero `OFFSET` and zero `COUNT(*)` — ideal for large tables.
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
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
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

    /// Count matching rows.
    pub async fn count(self) -> Result<i64> {
        self.inner.count().await
    }

    /// Returns `true` if at least one matching row exists.
    pub async fn exists(self) -> Result<bool> {
        self.inner.exists().await
    }

    /// Compute `SUM(col)` as `f64`.
    pub async fn sum(self, col: &str) -> Result<f64> {
        self.inner.sum(col).await
    }

    /// Compute `AVG(col)` as `Option<f64>`.
    pub async fn avg(self, col: &str) -> Result<Option<f64>> {
        self.inner.avg(col).await
    }

    /// Compute `MIN(col)` decoded into `Option<T>`.
    pub async fn min<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        self.inner.min(col).await
    }

    /// Compute `MAX(col)` decoded into `Option<T>`.
    pub async fn max<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        self.inner.max(col).await
    }

    /// Atomically increment a numeric column (`SET col = col + amount`).
    pub async fn increment(self, col: &str, amount: i64) -> Result<u64> {
        self.inner.increment(col, amount).await
    }

    /// Atomically decrement a numeric column (`SET col = col - amount`).
    pub async fn decrement(self, col: &str, amount: i64) -> Result<u64> {
        self.inner.decrement(col, amount).await
    }

    /// Partial-update matching rows from `(column, Value)` pairs and return `rows_affected`.
    /// Automatically sets `updated_at` if `#[timestamps]` is enabled on `M`.
    pub async fn update(self, fields: &[(&str, Value)]) -> Result<u64> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        if let Some(col) = M::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, chrono::Utc::now().to_rfc3339().into_param()));
            }
        }
        self.inner.update(&pairs).await
    }

    /// Partial-update matching rows and return the updated models via `RETURNING *`.
    /// Automatically sets `updated_at` if `#[timestamps]` is enabled on `M`.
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

    /// Soft-delete matching rows by setting `deleted_col = CURRENT_TIMESTAMP`.
    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
        self.inner.soft_delete(deleted_col).await
    }

    /// Restore soft-deleted matching rows (`SET deleted_at = NULL`) when `#[soft_delete]` is enabled.
    pub async fn restore(self) -> Result<u64> {
        let Some(col) = M::SOFT_DELETE_COL else {
            return Ok(0);
        };
        self.inner.restore(col).await
    }

    /// Delete (or soft-delete if `#[soft_delete]` is enabled on `M`) matching rows.
    pub async fn delete(self) -> Result<u64> {
        if let Some(col) = M::SOFT_DELETE_COL {
            self.inner.soft_delete(col).await
        } else {
            self.inner.delete().await
        }
    }

    /// Permanently hard-delete matching rows (even if `#[soft_delete]` is enabled on `M`).
    pub async fn force_delete(self) -> Result<u64> {
        self.inner.delete().await
    }
}
