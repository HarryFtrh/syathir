use crate::driver::{
    DatabaseBackend, FromQueryResult, QueryResult, Statement, TryGetable, Value,
};
use crate::row_ext::RowExt;
use crate::sql::IntoParam;
use syathir_core::{Result, SyathirError};

use super::{validate_ident, KeysetPage, Page, QueryBuilder, SimplePage, MAX_PER_PAGE};

impl<'a> QueryBuilder<'a> {
    /// Execute `SELECT` and return raw [`QueryResult`] rows.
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
        let (sql, vals) = self.build_select(Some("COUNT(*) AS cnt"))?;
        let row = self
            .conn
            .query_one(Statement::from_sql_and_values(backend, sql, vals))
            .await?;
        Ok(row.and_then(|r| r.i64("cnt")).unwrap_or(0))
    }

    /// Execute `SELECT` and deserialize all rows into `Vec<T>`.
    pub async fn get<T: FromQueryResult>(self) -> Result<Vec<T>> {
        let rows = self.rows().await?;
        rows.iter()
            .map(|r| T::from_query_result(r, "").map_err(|e| SyathirError::Database(e.to_string())))
            .collect()
    }

    /// Execute `SELECT` and decode all rows into any `#[derive(FromRow)]` or `#[derive(Record)]` DTO.
    pub async fn get_as<T: crate::record::FromRow>(self) -> Result<Vec<T>> {
        let rows = self.rows().await?;
        rows.iter().map(T::from_row).collect()
    }

    /// Execute `SELECT ... LIMIT 1` and decode into `Option<T>` using [`crate::record::FromRow`].
    pub async fn first_as<T: crate::record::FromRow>(mut self) -> Result<Option<T>> {
        self.limit_val = Some(1);
        let mut items = self.get_as::<T>().await?;
        Ok(items.pop())
    }

    /// Execute `SELECT ... LIMIT 1` using [`crate::record::FromRow`], returning `NotFound` if empty.
    pub async fn first_or_fail_as<T: crate::record::FromRow>(self) -> Result<T> {
        self.first_as::<T>()
            .await?
            .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
    }

    /// Execute a paginated query decoded via [`crate::record::FromRow`] (ideal for `JOIN` / `GROUP BY` DTOs).
    pub async fn paginate_as<T: crate::record::FromRow>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<Page<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        let total = self.count_ref().await?;
        self.limit_val = Some(safe_per_page);
        self.offset_val = Some(safe_page.saturating_sub(1).saturating_mul(safe_per_page));
        let rows = self.rows_ref().await?;
        let items: Result<Vec<T>> = rows.iter().map(T::from_row).collect();
        Ok(Page::new(items?, total, safe_page, safe_per_page))
    }

    /// Fetch a single column across all matching rows as `Vec<T>` (e.g. `pluck::<String>("id")`).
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

    /// Fetch a single scalar column value from the first matching row (`LIMIT 1`).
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

    /// Process matching rows in fixed-size memory-safe batches (`LIMIT size OFFSET ...`).
    ///
    /// Stops early if `handler` returns `Ok(false)`. Returns the total number of rows processed.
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

    /// Process matching rows in O(1) keyset batches (`WHERE <id_col> > last_id ORDER BY <id_col> ASC LIMIT size`).
    ///
    /// Unlike `OFFSET`-based [`Self::chunk`], `chunk_by_id` maintains constant performance on
    /// millions of rows and never skips rows under concurrent inserts/deletes.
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
            let mut batch_qb = QueryBuilder {
                conn: self.conn,
                table: self.table.clone(),
                ctes: self.ctes.clone(),
                distinct_flag: self.distinct_flag,
                columns: self.columns.clone(),
                raw_selects: self.raw_selects.clone(),
                joins: self.joins.clone(),
                wheres: self.wheres.clone(),
                global_scopes: self.global_scopes.clone(),
                group_bys: self.group_bys.clone(),
                havings: self.havings.clone(),
                unions: self.unions.clone(),
                orders: self.orders.clone(),
                raw_orders: self.raw_orders.clone(),
                limit_val: Some(batch_size),
                offset_val: None,
                lock_mode: self.lock_mode,
            };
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

    /// Execute `SELECT ... LIMIT 1` and deserialize into `Option<T>`.
    pub async fn first<T: FromQueryResult>(mut self) -> Result<Option<T>> {
        self.limit_val = Some(1);
        let mut items = self.get::<T>().await?;
        Ok(items.pop())
    }

    /// Execute `SELECT ... LIMIT 1`, returning [`SyathirError::NotFound`] if no row matches.
    pub async fn first_or_fail<T: FromQueryResult>(self) -> Result<T> {
        self.first::<T>()
            .await?
            .ok_or_else(|| SyathirError::NotFound("Record not found".to_string()))
    }

    /// Find a single record by primary key column value.
    pub async fn find<T: FromQueryResult>(
        self,
        pk_col: &str,
        id: impl IntoParam,
    ) -> Result<Option<T>> {
        self.where_eq(pk_col, id).first::<T>().await
    }

    /// Find a single record by primary key column value, or return [`SyathirError::NotFound`].
    pub async fn find_or_fail<T: FromQueryResult>(
        self,
        pk_col: &str,
        id: impl IntoParam,
    ) -> Result<T> {
        self.where_eq(pk_col, id).first_or_fail::<T>().await
    }

    /// Execute a paginated query (`1`-based `page`, hard-capped to [`MAX_PER_PAGE`]), returning [`Page<T>`].
    pub async fn paginate<T: FromQueryResult>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<Page<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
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

    /// Lightweight Prev/Next pagination (`LIMIT per_page + 1`, no `SELECT COUNT(*)`).
    pub async fn simple_paginate<T: FromQueryResult>(
        mut self,
        page: u64,
        per_page: u64,
    ) -> Result<SimplePage<T>> {
        let safe_page = page.max(1);
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
        self.limit_val = Some(safe_per_page + 1);
        self.offset_val = Some((safe_page - 1) * safe_per_page);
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

    /// O(1) keyset / infinite-scroll pagination (newest first: `WHERE col < after ORDER BY col DESC LIMIT per_page + 1`).
    /// Zero `OFFSET` and zero `COUNT(*)` — stays fast even on multi-million-row tables.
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
        let safe_per_page = per_page.clamp(1, MAX_PER_PAGE);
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

    /// Count matching rows (`SELECT COUNT(*) AS cnt`).
    pub async fn count(self) -> Result<i64> {
        self.count_ref().await
    }

    /// Returns `true` if at least one matching row exists.
    pub async fn exists(self) -> Result<bool> {
        Ok(self.count().await? > 0)
    }

    /// Compute `SUM(col)` as `f64` (returns `0.0` if no matching rows).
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

    /// Compute `AVG(col)` as `Option<f64>`.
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

    /// Compute `MIN(col)` decoded into `Option<T>`.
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

    /// Compute `MAX(col)` decoded into `Option<T>`.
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

    /// Atomically increment a numeric column (`UPDATE table SET col = col + amount WHERE ...`).
    pub async fn increment(self, col: &str, amount: i64) -> Result<u64> {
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

    /// Atomically decrement a numeric column (`UPDATE table SET col = col - amount WHERE ...`).
    pub async fn decrement(self, col: &str, amount: i64) -> Result<u64> {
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

    /// Bulk multi-row `INSERT INTO table (cols...) VALUES (...), (...), ...`.
    /// Returns `0` immediately without executing a query if `rows` is empty.
    pub async fn insert_many(self, columns: &[&str], rows: &[Vec<Value>]) -> Result<u64> {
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

    /// Cross-backend `UPSERT` (`ON CONFLICT (...) DO UPDATE SET ...` on Postgres/SQLite,
    /// `ON DUPLICATE KEY UPDATE ...` on MySQL). If `update_cols` is empty, performs `DO NOTHING`.
    pub async fn upsert(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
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
                    format!(
                        "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {}",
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
                    let mut sets = Vec::with_capacity(update_cols.len());
                    for u in update_cols {
                        let uc = validate_ident(u)?;
                        sets.push(format!("{uc} = VALUES({uc})"));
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

    /// Insert a new row from `(column, Value)` pairs and return `rows_affected`.
    pub async fn insert(self, fields: &[(&str, Value)]) -> Result<u64> {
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

    /// Insert a new row and return its generated `i64` primary key.
    ///
    /// Uses `RETURNING <pk_col>` on PostgreSQL and `last_insert_id` on SQLite/MySQL.
    pub async fn insert_returning_id(
        self,
        fields: &[(&str, Value)],
        pk_col: &str,
    ) -> Result<i64> {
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

    /// Insert a new row and return the inserted [`QueryResult`] row via `RETURNING *`.
    /// Works on PostgreSQL and SQLite 3.35+ (ideal for UUID primary keys and DB defaults).
    pub async fn insert_returning_row(self, fields: &[(&str, Value)]) -> Result<QueryResult> {
        if fields.is_empty() {
            return Err(SyathirError::Validation(
                "Insert requires at least 1 field".into(),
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

    /// Upsert a row and return the resulting [`QueryResult`] row via `RETURNING *` (PostgreSQL / SQLite).
    pub async fn upsert_returning_row(
        self,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<Option<QueryResult>> {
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
            format!(
                "INSERT INTO {table} ({}) VALUES ({}) ON CONFLICT ({}) DO UPDATE SET {} RETURNING *",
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

    /// Update matching rows from `(column, Value)` pairs and return `rows_affected`.
    pub async fn update(self, fields: &[(&str, Value)]) -> Result<u64> {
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

    /// Update matching rows and return all updated [`QueryResult`] rows via `RETURNING *`
    /// (PostgreSQL / SQLite 3.35+).
    pub async fn update_returning_rows(
        self,
        fields: &[(&str, Value)],
    ) -> Result<Vec<QueryResult>> {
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
        let sql = format!(
            "UPDATE {table} SET {}{where_sql} RETURNING *",
            sets.join(", ")
        );
        self.conn
            .query_all(Statement::from_sql_and_values(backend, sql, vals))
            .await
    }

    /// Soft-delete matching rows by setting `deleted_col = CURRENT_TIMESTAMP`.
    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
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

    /// Restore soft-deleted matching rows by setting `deleted_col = NULL`.
    pub async fn restore(self, deleted_col: &str) -> Result<u64> {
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

    /// Delete matching rows and return `rows_affected`.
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
