use crate::driver::{FromQueryResult, QueryResult, Statement, TryGetable};
use crate::row_ext::RowExt;
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::types::validate_ident_for_backend;
use super::{KeysetPage, Page, QueryBuilder, SimplePage};

impl QueryBuilder<'_> {
    pub async fn rows(self) -> Result<Vec<QueryResult>> {
        self.rows_ref().await
    }

    pub(crate) async fn rows_ref(&self) -> Result<Vec<QueryResult>> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(None)?;
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    pub(crate) async fn count_ref(&self) -> Result<i64> {
        let backend = self.conn.backend();
        let needs_subquery = self.distinct_flag
            || !self.group_bys.is_empty()
            || !self.havings.is_empty()
            || !self.unions.is_empty();
        let (sql, vals) = if needs_subquery {
            let mut sub = self.clone();
            sub.orders.clear();
            sub.raw_orders.clear();
            sub.limit_val = None;
            sub.offset_val = None;
            sub.lock_mode = None;
            let (inner_sql, inner_vals) = sub.build_select(None)?;
            (
                format!("SELECT COUNT(*) AS cnt FROM ({inner_sql}) AS _syathir_cnt"),
                inner_vals,
            )
        } else {
            self.build_select(Some("COUNT(*) AS cnt"))?
        };
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.i64("cnt")).unwrap_or(0))
    }

    pub async fn get<T: FromQueryResult>(self) -> Result<Vec<T>> {
        let rows = self.rows().await?;
        rows.iter()
            .map(|r| T::from_query_result(r, "").map_err(|e| SyathirError::Database(e.to_string())))
            .collect()
    }

    pub async fn get_as<T: crate::record::FromRow>(self) -> Result<Vec<T>> {
        let rows = self.rows().await?;
        rows.iter().map(T::from_row).collect()
    }

    pub async fn first_as<T: crate::record::FromRow>(mut self) -> Result<Option<T>> {
        self.limit_val = Some(1);
        let mut items = self.get_as::<T>().await?;
        Ok(items.pop())
    }

    pub async fn first_or_fail_as<T: crate::record::FromRow>(self) -> Result<T> {
        self.first_as::<T>()
            .await?
            .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
    }

    pub async fn paginate_as<T: crate::record::FromRow>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<Page<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, super::types::max_per_page_limit());
        let total = self.count_ref().await?;
        self.limit_val = Some(safe_per_page);
        self.offset_val = Some(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let rows = self.rows_ref().await?;
        let items: Result<Vec<T>> = rows.iter().map(T::from_row).collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    pub async fn pluck<T: TryGetable>(mut self, col: &str) -> Result<Vec<T>> {
        let backend = self.conn.backend();
        let _ = validate_ident_for_backend(col, backend)?;
        let trimmed = col.trim();
        let alias = trimmed.rsplit('.').next().unwrap_or(trimmed).to_string();
        self.columns = vec![col.trim().to_string()];
        self.raw_selects.clear();
        let (sql, vals) = self.build_select(None)?;
        let rows = self
            .conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        rows.iter()
            .map(|r| {
                r.try_get::<T>("", &alias)
                    .map_err(|e| SyathirError::Database(format!("Failed to pluck `{col}`: {e}")))
            })
            .collect()
    }

    pub async fn value<T: TryGetable>(mut self, col: &str) -> Result<Option<T>> {
        let backend = self.conn.backend();
        let _ = validate_ident_for_backend(col, backend)?;
        let trimmed = col.trim();
        let alias = trimmed.rsplit('.').next().unwrap_or(trimmed).to_string();
        self.columns = vec![col.trim().to_string()];
        self.raw_selects.clear();
        self.limit_val = Some(1);
        let (sql, vals) = self.build_select(None)?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row {
            Some(r) => r
                .try_get::<Option<T>>("", &alias)
                .map_err(|e| SyathirError::Database(format!("Failed to fetch value `{col}`: {e}"))),
            None => Ok(None),
        }
    }

    pub async fn chunk<F, Fut>(mut self, size: u64, mut handler: F) -> Result<u64>
    where
        F: FnMut(Vec<QueryResult>) -> Fut,
        Fut: std::future::Future<Output = Result<bool>>,
    {
        let batch_size = size.max(1);
        let mut offset = 0u64;
        let mut total = 0u64;
        loop {
            self.limit_val = Some(batch_size);
            self.offset_val = Some(offset);
            let rows = self.rows_ref().await?;
            let count = rows.len() as u64;
            if count == 0 {
                break;
            }
            total = total.saturating_add(count);
            let keep_going = handler(rows).await?;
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

    pub async fn chunk_by_id<F, Fut>(
        mut self,
        id_col: &str,
        size: u64,
        mut handler: F,
    ) -> Result<u64>
    where
        F: FnMut(Vec<QueryResult>) -> Fut,
        Fut: std::future::Future<Output = Result<bool>>,
    {
        let batch_size = size.max(1);
        let mut last_id: Option<i64> = None;
        let mut total = 0u64;
        self.orders.clear();
        self.orders.push((id_col.to_string(), "ASC"));
        self.offset_val = None;

        loop {
            let mut batch_qb = self.clone();
            batch_qb.limit_val = Some(batch_size);
            batch_qb.offset_val = None;
            if let Some(cursor) = last_id {
                batch_qb = batch_qb.group_existing_wheres().where_gt(id_col, cursor);
            }
            let rows = batch_qb.rows_ref().await?;
            let count = rows.len() as u64;
            if count == 0 {
                break;
            }
            let trimmed_id = id_col.trim();
            let id_alias = trimmed_id.rsplit('.').next().unwrap_or(trimmed_id);
            let next_cursor: i64 = rows
                .last()
                .ok_or_else(|| SyathirError::Internal("Empty batch".into()))?
                .try_get("", id_alias)
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            last_id = Some(next_cursor);
            total += count;
            let keep_going = handler(rows).await?;
            if !keep_going || count < batch_size {
                break;
            }
        }
        Ok(total)
    }

    pub async fn first<T: FromQueryResult>(mut self) -> Result<Option<T>> {
        self.limit_val = Some(1);
        let mut items = self.get::<T>().await?;
        Ok(items.pop())
    }

    pub async fn first_or_fail<T: FromQueryResult>(self) -> Result<T> {
        self.first::<T>()
            .await?
            .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
    }

    pub async fn find<T: FromQueryResult>(
        self,
        pk_col: &str,
        id: impl IntoParam,
    ) -> Result<Option<T>> {
        self.where_eq(pk_col, id).first::<T>().await
    }

    pub async fn find_or_fail<T: FromQueryResult>(
        self,
        pk_col: &str,
        id: impl IntoParam,
    ) -> Result<T> {
        self.where_eq(pk_col, id).first_or_fail::<T>().await
    }

    pub async fn paginate<T: FromQueryResult>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<Page<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, super::types::max_per_page_limit());
        let total = self.count_ref().await?;
        self.limit_val = Some(safe_per_page);
        self.offset_val = Some(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let rows = self.rows_ref().await?;
        let items: Result<Vec<T>> = rows
            .iter()
            .map(|r| T::from_query_result(r, "").map_err(|e| SyathirError::Database(e.to_string())))
            .collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    pub async fn simple_paginate<T: FromQueryResult>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<SimplePage<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, super::types::max_per_page_limit());
        self.limit_val = Some(safe_per_page + 1);
        self.offset_val = Some(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let mut items = self.get::<T>().await?;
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

    pub async fn cursor_paginate<T, K, F>(
        mut self,
        cursor_col: &str,
        after: Option<K>,
        per_page: u64,
        extract_key: F,
    ) -> Result<KeysetPage<T, K>>
    where
        T: FromQueryResult,
        K: IntoParam + Clone,
        F: Fn(&T) -> K,
    {
        let safe_per_page = per_page.clamp(1, super::types::max_per_page_limit());
        if let Some(cur) = after {
            self = self.group_existing_wheres().where_lt(cursor_col, cur);
        }
        self = self.order_desc(cursor_col).limit(safe_per_page + 1);
        let mut items = self.get::<T>().await?;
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

    pub async fn cursor_paginate_asc<T, K, F>(
        mut self,
        cursor_col: &str,
        after: Option<K>,
        per_page: u64,
        extract_key: F,
    ) -> Result<KeysetPage<T, K>>
    where
        T: FromQueryResult,
        K: IntoParam + Clone,
        F: Fn(&T) -> K,
    {
        let safe_per_page = per_page.clamp(1, super::types::max_per_page_limit());
        if let Some(cur) = after {
            self = self.group_existing_wheres().where_gt(cursor_col, cur);
        }
        self = self.order_asc(cursor_col).limit(safe_per_page + 1);
        let mut items = self.get::<T>().await?;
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
        self.count_ref().await
    }

    pub async fn exists(mut self) -> Result<bool> {
        let backend = self.conn.backend();
        let needs_subquery = self.distinct_flag
            || !self.group_bys.is_empty()
            || !self.havings.is_empty()
            || !self.unions.is_empty()
            || self.offset_val.is_some();
        let (sql, vals) = if needs_subquery {
            self.lock_mode = None;
            if self.limit_val.is_none() && self.offset_val.is_none() {
                self.orders.clear();
                self.raw_orders.clear();
            }
            let (inner_sql, inner_vals) = self.build_select(None)?;
            (
                format!("SELECT 1 FROM ({inner_sql}) AS _syathir_exists LIMIT 1"),
                inner_vals,
            )
        } else {
            self.columns.clear();
            self.raw_selects = vec!["1".to_string()];
            self.window_selects.clear();
            self.orders.clear();
            self.raw_orders.clear();
            self.lock_mode = None;
            self.limit_val = Some(self.limit_val.map_or(1, |l| l.min(1)));
            self.build_select(None)?
        };
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.is_some())
    }

    fn build_aggregate_select(
        &self,
        col: &str,
        agg_expr: impl FnOnce(&str) -> String,
    ) -> Result<(String, Vec<crate::driver::Value>)> {
        let backend = self.conn.backend();
        let c = validate_ident_for_backend(col, backend)?;
        let needs_subquery = self.distinct_flag
            || !self.group_bys.is_empty()
            || !self.havings.is_empty()
            || !self.unions.is_empty()
            || self.limit_val.is_some()
            || self.offset_val.is_some();
        if needs_subquery {
            let mut sub = self.clone();
            sub.lock_mode = None;
            if sub.limit_val.is_none() && sub.offset_val.is_none() {
                sub.orders.clear();
                sub.raw_orders.clear();
            }
            let outer_col = if sub.columns.is_empty()
                && sub.raw_selects.is_empty()
                && sub.window_selects.is_empty()
                && !sub.distinct_flag
                && sub.unions.is_empty()
            {
                sub.raw_selects.push(format!("{c} AS _syathir_agg_col"));
                "_syathir_agg_col".to_string()
            } else {
                let trimmed = col.trim();
                let unqualified = trimmed.rsplit('.').next().unwrap_or(trimmed);
                if !sub.columns.is_empty() && sub.unions.is_empty() {
                    let already_projected = sub.columns.iter().any(|existing| {
                        let t = existing.trim();
                        if t == "*" || t.ends_with(".*") {
                            return true;
                        }
                        let alias_or_col = t
                            .rsplit_once(" AS ")
                            .or_else(|| t.rsplit_once(" as "))
                            .map_or(t, |(_, a)| a.trim());
                        let existing_unqual = alias_or_col
                            .rsplit('.')
                            .next()
                            .unwrap_or(alias_or_col)
                            .trim_matches('"')
                            .trim_matches('`');
                        existing_unqual.eq_ignore_ascii_case(unqualified)
                    });
                    if !already_projected {
                        sub.columns.push(col.trim().to_string());
                    }
                }
                validate_ident_for_backend(unqualified, backend)?
            };
            let (inner_sql, inner_vals) = sub.build_select(None)?;
            let expr = agg_expr(&outer_col);
            Ok((
                format!("SELECT {expr} AS agg_val FROM ({inner_sql}) AS _syathir_agg"),
                inner_vals,
            ))
        } else {
            let expr = agg_expr(&c);
            self.build_select(Some(&format!("{expr} AS agg_val")))
        }
    }

    pub async fn sum(self, col: &str) -> Result<f64> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_aggregate_select(col, |c| format!("SUM({c})"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.f64("agg_val")).unwrap_or(0.0))
    }

    pub async fn avg(self, col: &str) -> Result<Option<f64>> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_aggregate_select(col, |c| format!("AVG({c})"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.f64("agg_val")))
    }

    /// Exact-precision `SUM(col)` returned as [`crate::Decimal`] (avoids `f64` rounding drift
    /// on financial / accounting totals). Returns `Decimal::zero()` when no rows match.
    pub async fn sum_decimal(self, col: &str) -> Result<crate::Decimal> {
        let backend = self.conn.backend();
        let cast_type = match backend {
            crate::driver::DatabaseBackend::MySql => "CHAR",
            _ => "TEXT",
        };
        let (sql, vals) =
            self.build_aggregate_select(col, |c| format!("CAST(SUM({c}) AS {cast_type})"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row.and_then(|r| r.str("agg_val")) {
            Some(raw) if !raw.trim().is_empty() => raw
                .trim()
                .parse::<crate::Decimal>()
                .map_err(|e| SyathirError::Database(format!("Invalid DECIMAL sum '{raw}': {e}"))),
            _ => Ok(crate::Decimal::zero()),
        }
    }

    /// Exact-precision `AVG(col)` returned as `Option<crate::Decimal>` (avoids `f64` drift).
    pub async fn avg_decimal(self, col: &str) -> Result<Option<crate::Decimal>> {
        let backend = self.conn.backend();
        let cast_type = match backend {
            crate::driver::DatabaseBackend::MySql => "CHAR",
            _ => "TEXT",
        };
        let (sql, vals) =
            self.build_aggregate_select(col, |c| format!("CAST(AVG({c}) AS {cast_type})"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row.and_then(|r| r.str("agg_val")) {
            Some(raw) if !raw.trim().is_empty() => {
                raw.trim().parse::<crate::Decimal>().map(Some).map_err(|e| {
                    SyathirError::Database(format!("Invalid DECIMAL avg '{raw}': {e}"))
                })
            }
            _ => Ok(None),
        }
    }

    pub async fn min<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_aggregate_select(col, |c| format!("MIN({c})"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row {
            Some(r) => r
                .try_get::<Option<T>>("", "agg_val")
                .map_err(|e| SyathirError::Database(e.to_string())),
            None => Ok(None),
        }
    }

    pub async fn max<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        let backend = self.conn.backend();
        let (sql, vals) = self.build_aggregate_select(col, |c| format!("MAX({c})"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        match row {
            Some(r) => r
                .try_get::<Option<T>>("", "agg_val")
                .map_err(|e| SyathirError::Database(e.to_string())),
            None => Ok(None),
        }
    }
}
