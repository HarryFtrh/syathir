use crate::driver::{
    DatabaseBackend, FromQueryResult, QueryResult, Statement, TryGetable, Value,
};
use crate::row_ext::RowExt;
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::{validate_ident, KeysetPage, Page, QueryBuilder, SimplePage};

impl<'a> QueryBuilder<'a> {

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
            let (inner_sql, inner_vals) = sub.build_select(None)?;
            (format!("SELECT COUNT(*) AS cnt FROM ({inner_sql}) AS _syathir_cnt"), inner_vals)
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
        let _ = validate_ident(col)?;
        let alias = col.trim().rsplit('.').next().unwrap_or(col.trim()).to_string();
        self.columns = vec![col.trim().to_string()];
        self.raw_selects.clear();
        let backend = self.conn.backend();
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
        let _ = validate_ident(col)?;
        let alias = col.trim().rsplit('.').next().unwrap_or(col.trim()).to_string();
        self.columns = vec![col.trim().to_string()];
        self.raw_selects.clear();
        self.limit_val = Some(1);
        let backend = self.conn.backend();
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
            total += count;
            let keep_going = handler(rows).await?;
            if !keep_going || count < batch_size {
                break;
            }
            offset += batch_size;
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
                batch_qb = batch_qb.where_gt(id_col, cursor);
            }
            let rows = batch_qb.rows_ref().await?;
            let count = rows.len() as u64;
            if count == 0 {
                break;
            }
            let next_cursor: i64 = rows
                .last()
                .ok_or_else(|| SyathirError::Internal("Empty batch".into()))?
                .try_get("", id_col)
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
            self = self.where_lt(cursor_col, cur);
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
            self = self.where_gt(cursor_col, cur);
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

    pub async fn exists(self) -> Result<bool> {
        Ok(self.count().await? > 0)
    }

    pub async fn sum(self, col: &str) -> Result<f64> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("SUM({c}) AS agg_val")))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.f64("agg_val")).unwrap_or(0.0))
    }

    pub async fn avg(self, col: &str) -> Result<Option<f64>> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("AVG({c}) AS agg_val")))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.f64("agg_val")))
    }

    pub async fn min<T: TryGetable>(self, col: &str) -> Result<Option<T>> {
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("MIN({c}) AS agg_val")))?;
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
        let c = validate_ident(col)?;
        let backend = self.conn.backend();
        let (sql, vals) = self.build_select(Some(&format!("MAX({c}) AS agg_val")))?;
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

    pub async fn increment(self, col: &str, amount: i64) -> Result<u64> {
        self.enforce_not_locked_scope_col(col)?;
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let c = validate_ident(col)?;
        let mut vals = vec![amount.into_param()];
        let (where_sql, where_vals) = self.build_where(backend, 2)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {c} = {c} + {}{where_sql}", Self::ph(backend, 1));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn decrement(self, col: &str, amount: i64) -> Result<u64> {
        self.enforce_not_locked_scope_col(col)?;
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let c = validate_ident(col)?;
        let mut vals = vec![amount.into_param()];
        let (where_sql, where_vals) = self.build_where(backend, 2)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {c} = {c} - {}{where_sql}", Self::ph(backend, 1));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn insert_many(self, columns: &[&str], rows: &[Vec<Value>]) -> Result<u64> {
        self.enforce_locked_insert_rows(columns, rows)?;
        if rows.is_empty() {
            return Ok(0);
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "insert_many requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident(c)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "insert_many row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES {}",
            cols.join(", "),
            groups.join(", ")
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Bulk-insert multiple rows and return all inserted rows via `RETURNING *` (PostgreSQL & SQLite).
    pub async fn insert_many_returning_rows(
        self,
        columns: &[&str],
        rows: &[Vec<Value>],
    ) -> Result<Vec<QueryResult>> {
        self.enforce_locked_insert_rows(columns, rows)?;
        if rows.is_empty() {
            return Ok(Vec::new());
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "insert_many_returning_rows requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        if backend == DatabaseBackend::MySql {
            return Err(SyathirError::Validation(
                "insert_many_returning_rows is not supported on MySQL".into(),
            ));
        }
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident(c)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "insert_many_returning_rows row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES {} RETURNING *",
            cols.join(", "),
            groups.join(", ")
        );
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    /// Bulk-upsert multiple rows in a single SQL statement across PostgreSQL, SQLite, and MySQL.
    pub async fn upsert_many(
        self,
        columns: &[&str],
        rows: &[Vec<Value>],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        self.enforce_locked_insert_rows(columns, rows)?;
        if rows.is_empty() {
            return Ok(0);
        }
        if columns.is_empty() {
            return Err(SyathirError::Validation(
                "upsert_many requires at least 1 column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(columns.len());
        for c in columns {
            cols.push(validate_ident(c)?);
        }
        let mut groups = Vec::with_capacity(rows.len());
        let mut vals = Vec::with_capacity(rows.len() * columns.len());
        let mut idx = 1usize;
        for row in rows {
            if row.len() != columns.len() {
                return Err(SyathirError::Validation(format!(
                    "upsert_many row length {} does not match columns length {}",
                    row.len(),
                    columns.len()
                )));
            }
            let mut phs = Vec::with_capacity(row.len());
            for v in row {
                phs.push(Self::ph(backend, idx));
                vals.push(v.clone());
                idx += 1;
            }
            groups.push(format!("({})", phs.join(", ")));
        }
        let sql = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                if conflict_cols.is_empty() {
                    return Err(SyathirError::Validation(
                        "upsert_many requires at least 1 conflict column on Postgres/SQLite".into(),
                    ));
                }
                let mut ccols = Vec::with_capacity(conflict_cols.len());
                for c in conflict_cols {
                    ccols.push(validate_ident(c)?);
                }
                if update_cols.is_empty() {
                    format!(
                        "INSERT INTO {table} ({}) VALUES {} ON CONFLICT ({}) DO NOTHING",
                        cols.join(", "),
                        groups.join(", "),
                        ccols.join(", ")
                    )
                } else {
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        sets.push(format!("{uc} = EXCLUDED.{uc}"));
                    }
                    let mut conflict_where_parts = Vec::new();
                    for (scol, sval) in self.locked_eq_scopes() {
                        let sc = validate_ident(scol)?;
                        conflict_where_parts.push(format!("{table}.{sc} = {}", Self::ph(backend, idx)));
                        vals.push(sval.clone());
                        idx += 1;
                    }
                    let conflict_where = if conflict_where_parts.is_empty() {
                        String::new()
                    } else {
                        format!(" WHERE {}", conflict_where_parts.join(" AND "))
                    };
                    format!(
                        "INSERT INTO {table} ({}) VALUES {} ON CONFLICT ({}) DO UPDATE SET {}{conflict_where}",
                        cols.join(", "),
                        groups.join(", "),
                        ccols.join(", "),
                        sets.join(", ")
                    )
                }
            }
            DatabaseBackend::MySql => {
                if update_cols.is_empty() {
                    format!(
                        "INSERT IGNORE INTO {table} ({}) VALUES {}",
                        cols.join(", "),
                        groups.join(", ")
                    )
                } else {
                    let locked_scopes = self.locked_eq_scopes();
                    let mut scope_guards = Vec::with_capacity(locked_scopes.len());
                    for (sc, _) in &locked_scopes {
                        let sc_ident = validate_ident(sc)?;
                        scope_guards.push(format!("{sc_ident} = VALUES({sc_ident})"));
                    }
                    let guard_expr = scope_guards.join(" AND ");
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        if guard_expr.is_empty() {
                            sets.push(format!("{uc} = VALUES({uc})"));
                        } else {
                            sets.push(format!("{uc} = IF({guard_expr}, VALUES({uc}), {uc})"));
                        }
                    }
                    format!(
                        "INSERT INTO {table} ({}) VALUES {} ON DUPLICATE KEY UPDATE {}",
                        cols.join(", "),
                        groups.join(", "),
                        sets.join(", ")
                    )
                }
            }
        };
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Bulk-update multiple rows by key in a single atomic SQL statement (`CASE key WHEN ... THEN ... END`).
    ///
    /// Each entry in `rows` is `(key_value, values_matching_update_cols)`.
    pub async fn update_many(
        self,
        key_col: &str,
        update_cols: &[&str],
        rows: &[(Value, Vec<Value>)],
    ) -> Result<u64> {
        self.check_scope_error()?;
        for (scope_col, _) in self.locked_eq_scopes() {
            if update_cols
                .iter()
                .any(|c| c.rsplit('.').next().unwrap_or(c).eq_ignore_ascii_case(scope_col))
            {
                return Err(SyathirError::Forbidden);
            }
        }
        if rows.is_empty() {
            return Ok(0);
        }
        if update_cols.is_empty() {
            return Err(SyathirError::Validation(
                "update_many requires at least 1 update column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let key_ident = validate_ident(key_col)?;
        let mut col_idents = Vec::with_capacity(update_cols.len());
        for c in update_cols {
            col_idents.push(validate_ident(c)?);
        }
        for (_, row_vals) in rows {
            if row_vals.len() != update_cols.len() {
                return Err(SyathirError::Validation(format!(
                    "update_many row value count {} does not match update_cols count {}",
                    row_vals.len(),
                    update_cols.len()
                )));
            }
        }

        let mut vals = Vec::with_capacity(rows.len() * (update_cols.len() * 2 + 1));
        let mut idx = 1usize;
        let mut sets = Vec::with_capacity(col_idents.len());
        for (col_idx, col_ident) in col_idents.iter().enumerate() {
            let mut cases = Vec::with_capacity(rows.len());
            for (key_val, row_vals) in rows {
                let k_ph = Self::ph(backend, idx);
                vals.push(key_val.clone());
                idx += 1;
                let v_ph = Self::ph(backend, idx);
                vals.push(row_vals[col_idx].clone());
                idx += 1;
                cases.push(format!("WHEN {k_ph} THEN {v_ph}"));
            }
            sets.push(format!(
                "{col_ident} = CASE {key_ident} {} ELSE {col_ident} END",
                cases.join(" ")
            ));
        }

        let mut in_phs = Vec::with_capacity(rows.len());
        for (key_val, _) in rows {
            in_phs.push(Self::ph(backend, idx));
            vals.push(key_val.clone());
            idx += 1;
        }
        let (extra_where, extra_vals) = self.build_where(backend, idx)?;
        vals.extend(extra_vals);

        let where_clause = if extra_where.is_empty() {
            format!(" WHERE {key_ident} IN ({})", in_phs.join(", "))
        } else {
            let trimmed = extra_where.trim_start().strip_prefix("WHERE ").unwrap_or(&extra_where);
            format!(
                " WHERE {key_ident} IN ({}) AND ({trimmed})",
                in_phs.join(", ")
            )
        };

        let sql = format!("UPDATE {table} SET {}{where_clause}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn upsert(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation("Upsert requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }

        let sql = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::Sqlite => {
                if conflict_cols.is_empty() {
                    return Err(SyathirError::Validation(
                        "Upsert requires at least 1 conflict column on Postgres/SQLite".into(),
                    ));
                }
                let mut ccols = Vec::with_capacity(conflict_cols.len());
                for c in conflict_cols {
                    ccols.push(validate_ident(c)?);
                }
                if update_cols.is_empty() {
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO NOTHING",
                        cols.join(", "),
                        phs.join(", "),
                        ccols.join(", ")
                    )
                } else {
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        sets.push(format!("{uc} = EXCLUDED.{uc}"));
                    }
                    let mut conflict_where_parts = Vec::new();
                    for (offset, (scol, sval)) in self.locked_eq_scopes().into_iter().enumerate() {
                        let sc = validate_ident(scol)?;
                        let next_idx = fields.len() + 1 + offset;
                        conflict_where_parts.push(format!("{table}.{sc} = {}", Self::ph(backend, next_idx)));
                        vals.push(sval.clone());
                    }
                    let conflict_where = if conflict_where_parts.is_empty() {
                        String::new()
                    } else {
                        format!(" WHERE {}", conflict_where_parts.join(" AND "))
                    };
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}{conflict_where}",
                        cols.join(", "),
                        phs.join(", "),
                        ccols.join(", "),
                        sets.join(", ")
                    )
                }
            }
            DatabaseBackend::MySql => {
                if update_cols.is_empty() {
                    format!(
                        "INSERT IGNORE INTO {table} ({}) VALUES ({})",
                        cols.join(", "),
                        phs.join(", ")
                    )
                } else {
                    let locked_scopes = self.locked_eq_scopes();
                    let mut scope_guards = Vec::with_capacity(locked_scopes.len());
                    for (sc, _) in &locked_scopes {
                        let sc_ident = validate_ident(sc)?;
                        scope_guards.push(format!("{sc_ident} = VALUES({sc_ident})"));
                    }
                    let guard_expr = scope_guards.join(" AND ");
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        if guard_expr.is_empty() {
                            sets.push(format!("{uc} = VALUES({uc})"));
                        } else {
                            sets.push(format!("{uc} = IF({guard_expr}, VALUES({uc}), {uc})"));
                        }
                    }
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON DUPLICATE KEY UPDATE {}",
                        cols.join(", "),
                        phs.join(", "),
                        sets.join(", ")
                    )
                }
            }
        };

        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn insert(self, fields: &[(&str, Value)]) -> Result<u64> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation("Insert requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({})",
            cols.join(", "),
            phs.join(", ")
        );
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn insert_returning_id(
        self,
        fields: &[(&str, Value)],
        pk_col: &str,
    ) -> Result<i64> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation("Insert requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let pk = validate_ident(pk_col)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }

        if backend == DatabaseBackend::Postgres {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({}) RETURNING {pk}",
                cols.join(", "),
                phs.join(", ")
            );
            let row = self
                .conn
                .query_one(Statement::from_sql_and_values(backend, sql, vals))
                .await?
                .ok_or_else(|| SyathirError::Database("INSERT RETURNING returned no row".into()))?;
            let pk_alias = pk_col.trim().rsplit('.').next().unwrap_or(pk_col.trim());
            row.i64(pk_alias)
                .ok_or_else(|| SyathirError::Database(format!("Failed to decode returning `{pk}`")))
        } else {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                cols.join(", "),
                phs.join(", ")
            );
            let res = self
                .conn
                .execute(Statement::from_sql_and_values(backend, sql, vals))
                .await?;
            Ok(res.last_insert_id() as i64)
        }
    }

    pub async fn insert_returning_row(self, fields: &[(&str, Value)]) -> Result<QueryResult> {
        self.insert_returning_row_with_pk(fields, "id").await
    }

    /// Inserts a row and returns the inserted record, using `pk_col` to re-fetch
    /// on backends without `RETURNING *` (e.g. MySQL with a custom primary key column).
    pub async fn insert_returning_row_with_pk(
        self,
        fields: &[(&str, Value)],
        pk_col: &str,
    ) -> Result<QueryResult> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Insert requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let pk = validate_ident(pk_col)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        if backend == DatabaseBackend::MySql {
            let sql = format!(
                "INSERT INTO {table} ({}) VALUES ({})",
                cols.join(", "),
                phs.join(", ")
            );
            let res = self
                .conn
                .execute(Statement::from_sql_and_values(backend, sql, vals.clone()))
                .await?;
            let last_id = res.last_insert_id();
            if last_id > 0 {
                let fetch_sql = format!("SELECT * FROM {table} WHERE {pk} = ? LIMIT 1");
                if let Some(row) = self
                    .conn
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        fetch_sql,
                        vec![(last_id as i64).into_param()],
                    ))
                    .await?
                {
                    return Ok(row);
                }
            }
            let mut conds = Vec::new();
            let mut fetch_vals = Vec::new();
            for (col_ident, (_, val)) in cols.iter().zip(fields.iter()) {
                if val.is_null() {
                    conds.push(format!("{col_ident} IS NULL"));
                } else {
                    conds.push(format!("{col_ident} = ?"));
                    fetch_vals.push(val.clone());
                }
            }
            let fetch_sql = format!(
                "SELECT * FROM {table} WHERE {} LIMIT 1",
                conds.join(" AND ")
            );
            return self
                .conn
                .query_one(Statement::from_sql_and_values(backend, fetch_sql, fetch_vals))
                .await?
                .ok_or_else(|| {
                    SyathirError::Database("MySQL insert could not re-select inserted row".into())
                });
        }
        let sql = format!(
            "INSERT INTO {table} ({}) VALUES ({}) RETURNING *",
            cols.join(", "),
            phs.join(", ")
        );
        self.conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?
            .ok_or_else(|| SyathirError::Database("INSERT RETURNING * returned no row".into()))
    }

    pub async fn upsert_returning_row(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<Option<QueryResult>> {
        self.enforce_locked_insert_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 field".into(),
            ));
        }
        if conflict_cols.is_empty() {
            return Err(SyathirError::Validation(
                "Upsert requires at least 1 conflict column".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut cols = Vec::with_capacity(fields.len());
        let mut phs = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            cols.push(validate_ident(col)?);
            phs.push(Self::ph(backend, i + 1));
            vals.push(val.clone());
        }
        let mut ccols = Vec::with_capacity(conflict_cols.len());
        for c in conflict_cols {
            ccols.push(validate_ident(c)?);
        }
        if backend == DatabaseBackend::MySql {
            let locked_scopes = self.locked_eq_scopes();
            let res = if update_cols.is_empty() {
                let sql = format!(
                    "INSERT IGNORE INTO {table} ({}) VALUES ({})",
                    cols.join(", "),
                    phs.join(", ")
                );
                let res = self
                    .conn
                    .execute(Statement::from_sql_and_values(backend, sql, vals))
                    .await?;
                if res.rows_affected() == 0 {
                    return Ok(None);
                }
                res
            } else {
                let mut scope_guards = Vec::with_capacity(locked_scopes.len());
                for (sc, _) in &locked_scopes {
                    let sc_ident = validate_ident(sc)?;
                    scope_guards.push(format!("{sc_ident} = VALUES({sc_ident})"));
                }
                let guard_expr = scope_guards.join(" AND ");
                let mut sets = Vec::with_capacity(update_cols.len());
                for u in update_cols {
                    let uc = validate_ident(u)?;
                    if guard_expr.is_empty() {
                        sets.push(format!("{uc} = VALUES({uc})"));
                    } else {
                        sets.push(format!("{uc} = IF({guard_expr}, VALUES({uc}), {uc})"));
                    }
                }
                let sql = format!(
                    "INSERT INTO {table} ({}) VALUES ({}) ON DUPLICATE KEY UPDATE {}",
                    cols.join(", "),
                    phs.join(", "),
                    sets.join(", ")
                );
                self.conn
                    .execute(Statement::from_sql_and_values(backend, sql, vals))
                    .await?
            };

            let mut conds = Vec::new();
            let mut fetch_vals = Vec::new();
            for c in conflict_cols {
                let c_ident = validate_ident(c)?;
                if let Some((_, val)) = fields.iter().find(|(col_name, _)| *col_name == *c) {
                    if val.is_null() {
                        conds.push(format!("{c_ident} IS NULL"));
                    } else {
                        conds.push(format!("{c_ident} = ?"));
                        fetch_vals.push(val.clone());
                    }
                }
            }
            for (sc, sv) in &locked_scopes {
                let sc_ident = validate_ident(sc)?;
                conds.push(format!("{sc_ident} = ?"));
                fetch_vals.push((*sv).clone());
            }
            if !conds.is_empty() {
                let fetch_sql = format!(
                    "SELECT * FROM {table} WHERE {} LIMIT 1",
                    conds.join(" AND ")
                );
                if let Some(row) = self
                    .conn
                    .query_one(Statement::from_sql_and_values(backend, fetch_sql, fetch_vals))
                    .await?
                {
                    return Ok(Some(row));
                }
            }
            let last_id = res.last_insert_id();
            if last_id > 0 {
                let mut id_conds = vec!["id = ?".to_string()];
                let mut id_vals = vec![(last_id as i64).into_param()];
                for (sc, sv) in &locked_scopes {
                    let sc_ident = validate_ident(sc)?;
                    id_conds.push(format!("{sc_ident} = ?"));
                    id_vals.push((*sv).clone());
                }
                let fetch_sql = format!(
                    "SELECT * FROM {table} WHERE {} LIMIT 1",
                    id_conds.join(" AND ")
                );
                return self
                    .conn
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        fetch_sql,
                        id_vals,
                    ))
                    .await;
            }
            return Ok(None);
        }
        let sql = if update_cols.is_empty() {
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO NOTHING RETURNING *",
                cols.join(", "),
                phs.join(", "),
                ccols.join(", ")
            )
        } else {
            let mut sets = Vec::with_capacity(update_cols.len());
            for u in update_cols {
                let uc = validate_ident(u)?;
                sets.push(format!("{uc} = EXCLUDED.{uc}"));
            }
            let mut conflict_where_parts = Vec::new();
            for (offset, (scol, sval)) in self.locked_eq_scopes().into_iter().enumerate() {
                let sc = validate_ident(scol)?;
                let next_idx = fields.len() + 1 + offset;
                conflict_where_parts.push(format!("{table}.{sc} = {}", Self::ph(backend, next_idx)));
                vals.push(sval.clone());
            }
            let conflict_where = if conflict_where_parts.is_empty() {
                String::new()
            } else {
                format!(" WHERE {}", conflict_where_parts.join(" AND "))
            };
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}{conflict_where} RETURNING *",
                cols.join(", "),
                phs.join(", "),
                ccols.join(", "),
                sets.join(", ")
            )
        };
        self.conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    pub async fn update(self, fields: &[(&str, Value)]) -> Result<u64> {
        self.enforce_locked_update_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation("Update requires at least 1 field".into()));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut sets = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident(col)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {}{where_sql}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    /// Optimistic-locking update: requires `version_col = expected_version` and atomically increments
    /// `version_col = version_col + 1`. Returns `SyathirError::Conflict` (`409`) if 0 rows matched.
    pub async fn update_versioned(
        mut self,
        version_col: &str,
        expected_version: i64,
        fields: &[(&str, Value)],
    ) -> Result<u64> {
        self.enforce_locked_update_fields(fields)?;
        self.enforce_not_locked_scope_col(version_col)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "update_versioned requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let vcol = validate_ident(version_col)?;
        self = self.where_eq(version_col, expected_version);

        let mut sets = Vec::with_capacity(fields.len() + 1);
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident(col)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        sets.push(format!("{vcol} = {vcol} + 1"));
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        let sql = format!("UPDATE {table} SET {}{where_sql}", sets.join(", "));
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        let affected = res.rows_affected();
        if affected == 0 {
            return Err(SyathirError::Conflict(format!(
                "Optimistic lock conflict on `{table}`: expected `{version_col}` = {expected_version}"
            )));
        }
        Ok(affected)
    }

    pub async fn update_returning_rows(
        self,
        fields: &[(&str, Value)],
    ) -> Result<Vec<QueryResult>> {
        self.enforce_locked_update_fields(fields)?;
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Update requires at least 1 field".into(),
            ));
        }
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let mut sets = Vec::with_capacity(fields.len());
        let mut vals = Vec::with_capacity(fields.len());
        for (i, (col, val)) in fields.iter().enumerate() {
            sets.push(format!(
                "{} = {}",
                validate_ident(col)?,
                Self::ph(backend, i + 1)
            ));
            vals.push(val.clone());
        }
        let (where_sql, where_vals) = self.build_where(backend, fields.len() + 1)?;
        vals.extend(where_vals);
        if backend == DatabaseBackend::MySql {
            let pre_rows = self.rows_ref().await?;
            if pre_rows.is_empty() {
                return Ok(Vec::new());
            }
            let mut ids = Vec::with_capacity(pre_rows.len());
            for r in &pre_rows {
                let id_val = if let Ok(id) = r.try_get::<i64>("", "id") {
                    id.into_param()
                } else if let Ok(id) = r.try_get::<String>("", "id") {
                    id.into_param()
                } else {
                    return Err(SyathirError::Database(
                        "update_returning_rows on MySQL requires an `id` column (integer or string)"
                            .into(),
                    ));
                };
                ids.push(id_val);
            }
            let sql = format!("UPDATE {table} SET {}{where_sql}", sets.join(", "));
            self.conn
                .execute(Statement::from_sql_and_values(backend, sql, vals))
                .await?;
            let id_phs: Vec<&str> = std::iter::repeat_n("?", ids.len()).collect();
            let fetch_sql = format!("SELECT * FROM {table} WHERE id IN ({})", id_phs.join(", "));
            return self
                .conn
                .query_all(Statement::from_sql_and_values(backend, fetch_sql, ids))
                .await;
        }
        let sql = format!(
            "UPDATE {table} SET {}{where_sql} RETURNING *",
            sets.join(", ")
        );
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
        self.enforce_not_locked_scope_col(deleted_col)?;
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let col = validate_ident(deleted_col)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("UPDATE {table} SET {col} = CURRENT_TIMESTAMP{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn restore(self, deleted_col: &str) -> Result<u64> {
        self.enforce_not_locked_scope_col(deleted_col)?;
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let col = validate_ident(deleted_col)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("UPDATE {table} SET {col} = NULL{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }

    pub async fn delete(self) -> Result<u64> {
        let backend = self.conn.backend();
        let table = validate_ident(&self.table)?;
        let (where_sql, vals) = self.build_where(backend, 1)?;
        let sql = format!("DELETE FROM {table}{where_sql}");
        let res = self
            .conn
            .execute(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(res.rows_affected())
    }
}
