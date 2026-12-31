use crate::driver::{TryGetable, Value};
use crate::query_builder::{DbExec, KeysetPage, Page, SimplePage};
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::super::{
    now_timestamp_param, preload_belongs_to, preload_has_many, preload_many_to_many,
    preload_morph_many, resolve_eager_relations, EagerSchema, FromRow, FromRowValue, Record,
};
use super::ModelQuery;

impl<M: Record> ModelQuery<'_, M> {
    pub async fn get(self) -> Result<Vec<M>> {
        self.warn_if_eager_ignored("get");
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
            total = total.saturating_add(count);
            let keep_going = handler(models?).await?;
            if !keep_going || count < batch_size {
                break;
            }
            let Some(next_offset) = offset.checked_add(batch_size) else {
                break;
            };
            offset = next_offset;
        }
        Ok(total)
    }

    pub async fn first(mut self) -> Result<Option<M>> {
        self.warn_if_eager_ignored("first");
        self.eager_with.clear();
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
        self.warn_if_eager_ignored("paginate");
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
            self.inner = self.inner.group_existing_wheres().where_lt(cursor_col, cur);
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
            self.inner = self.inner.group_existing_wheres().where_gt(cursor_col, cur);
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

    pub async fn sum_decimal(self, col: &str) -> Result<crate::Decimal> {
        self.inner.sum_decimal(col).await
    }

    pub async fn avg_decimal(self, col: &str) -> Result<Option<crate::Decimal>> {
        self.inner.avg_decimal(col).await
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
                pairs.push((col, now_timestamp_param(self.inner.backend())));
            }
        }
        self.inner.update(&pairs).await
    }

    /// Optimistic-locking update (`WHERE version_col = expected_version`, `SET version_col = version_col + 1`).
    /// Returns `SyathirError::Conflict` (`409`) if another writer modified the row first.
    pub async fn update_versioned(
        self,
        version_col: &str,
        expected_version: i64,
        fields: &[(&str, Value)],
    ) -> Result<u64> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        if let Some(col) = M::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now_timestamp_param(self.inner.backend())));
            }
        }
        self.inner
            .update_versioned(version_col, expected_version, &pairs)
            .await
    }

    /// Bulk-insert multiple rows and decode all returned models via `RETURNING *` (PostgreSQL & SQLite).
    pub async fn insert_many_returning(
        self,
        columns: &[&str],
        rows: &[Vec<Value>],
    ) -> Result<Vec<M>> {
        let raw = self.inner.insert_many_returning_rows(columns, rows).await?;
        raw.iter().map(M::from_row).collect()
    }

    /// Bulk-upsert multiple rows in a single SQL statement.
    pub async fn upsert_many(
        self,
        columns: &[&str],
        rows: &[Vec<Value>],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        self.inner
            .upsert_many(columns, rows, conflict_cols, update_cols)
            .await
    }

    /// Bulk-update multiple rows by key in a single atomic SQL statement.
    pub async fn update_many(
        self,
        key_col: &str,
        update_cols: &[&str],
        rows: &[(Value, Vec<Value>)],
    ) -> Result<u64> {
        self.inner.update_many(key_col, update_cols, rows).await
    }

    pub async fn update_returning(self, fields: &[(&str, Value)]) -> Result<Vec<M>> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        if let Some(col) = M::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now_timestamp_param(self.inner.backend())));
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
        E: DbExec,
        FP: Fn(&M) -> K,
        FC: Fn(&C) -> K,
    {
        let parents = self.get().await?;
        let ids: Vec<K> = parents.iter().map(&parent_pk).collect();
        let mut grouped = preload_has_many(exec, ids, fk_col, child_fk).await?;
        Ok(parents
            .into_iter()
            .map(|p| {
                let k = parent_pk(&p);
                let children = grouped.remove(&k).unwrap_or_default();
                (p, children)
            })
            .collect())
    }

    /// Batch insert multiple rows into this model's table.
    pub async fn insert_many(self, columns: &[&str], rows: &[Vec<Value>]) -> Result<u64> {
        self.inner.insert_many(columns, rows).await
    }

    /// Dialect-aware `INSERT ... ON CONFLICT (...) DO UPDATE` (PostgreSQL/SQLite) or `ON DUPLICATE KEY UPDATE` (MySQL).
    pub async fn upsert(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        self.inner.upsert(fields, conflict_cols, update_cols).await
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
        E: DbExec,
        FC: Fn(&M) -> Option<K>,
        FP: Fn(&P) -> K,
    {
        let items = self.get().await?;
        let ids: Vec<K> = items.iter().filter_map(&child_fk).collect();
        let map = preload_belongs_to(exec, ids, parent_pk).await?;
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
        K: Eq + std::hash::Hash + Clone + IntoParam + FromRowValue + Send,
        E: DbExec,
        F: Fn(&M) -> K,
    {
        let owners = self.get().await?;
        let ids: Vec<K> = owners.iter().map(&owner_pk).collect();
        let mut grouped =
            preload_many_to_many(exec, ids, pivot_table, self_fk_col, target_fk_col).await?;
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
        E: DbExec,
        FP: Fn(&M) -> K,
        FC: Fn(&C) -> K,
    {
        let owners = self.get().await?;
        let ids: Vec<K> = owners.iter().map(&owner_pk).collect();
        let mut grouped =
            preload_morph_many(exec, M::TABLE, ids, morph_prefix, child_morph_id).await?;
        Ok(owners
            .into_iter()
            .map(|o| {
                let k = owner_pk(&o);
                let items = grouped.remove(&k).unwrap_or_default();
                (o, items)
            })
            .collect())
    }

    pub async fn get_with_eager<E: DbExec>(
        self,
        exec: &E,
        schema: &EagerSchema,
    ) -> Result<Vec<serde_json::Value>> {
        let rows = self.inner.rows().await?;
        resolve_eager_relations(exec, schema, M::TABLE, rows, &self.eager_with).await
    }

    /// Process matching records in bounded-memory batches of `chunk_size` using keyset pagination
    /// (`WHERE pk_col > last_id ORDER BY pk_col ASC LIMIT chunk_size`).
    /// Safe against row mutations/deletes during iteration and avoids `OFFSET` scan degradation.
    pub async fn chunk_by_id<K, PK, F, Fut>(
        self,
        pk_col: &str,
        chunk_size: u64,
        pk_of: PK,
        mut f: F,
    ) -> Result<u64>
    where
        K: IntoParam + Clone,
        PK: Fn(&M) -> K,
        F: FnMut(Vec<M>) -> Fut,
        Fut: std::future::Future<Output = Result<bool>>,
    {
        let size = chunk_size.max(1);
        let mut last_id: Option<K> = None;
        let mut total_processed = 0u64;
        loop {
            let mut q = self.inner.clone();
            if let Some(ref lid) = last_id {
                q = q.group_existing_wheres().where_gt(pk_col, lid.clone());
            }
            let batch_rows = q
                .reorder()
                .clear_offset()
                .order_asc(pk_col)
                .limit(size)
                .rows()
                .await?;
            let count = batch_rows.len() as u64;
            if count == 0 {
                break;
            }
            let items: Vec<M> = batch_rows
                .iter()
                .map(M::from_row)
                .collect::<Result<Vec<_>>>()?;
            last_id = items.last().map(&pk_of);
            total_processed += count;
            let keep_going = f(items).await?;
            if !keep_going || count < size {
                break;
            }
        }
        Ok(total_processed)
    }
}
