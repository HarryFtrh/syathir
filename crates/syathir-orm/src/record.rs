//! Syathir Native ActiveRecord layer — `Record` trait, `FromRowValue`, typed `ModelQuery<M>`,
//! relations (`has_many`, `has_one`, `belongs_to`), and N+1-free batch preloaders.
//!
//! Works seamlessly on both [`crate::Db`] and [`crate::Tx`] via [`DbExec`].
//! Application code never touches SeaORM (`Entity`, `ActiveModel`, `Set(...)`, `FromQueryResult`).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;
use std::marker::PhantomData;

use async_trait::async_trait;
use crate::driver::{QueryResult, TryGetable, Value};
use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, KeysetPage, Page, QueryBuilder, SimplePage, WhereGroup, MAX_PER_PAGE};
use crate::sql::IntoParam;

/// Opaque database row alias used by [`Record::from_row`].
pub type Row = QueryResult;

/// Decode a single typed column value from a [`Row`].
///
/// Used by `#[derive(Record)]` so application structs do not depend on SeaORM traits.
pub trait FromRowValue: Sized {
    fn from_row_col(row: &Row, col: &str) -> Result<Self>;
}

macro_rules! impl_from_row_primitive {
    ($($ty:ty),* $(,)?) => {
        $(
            impl FromRowValue for $ty {
                fn from_row_col(row: &Row, col: &str) -> Result<Self> {
                    row.try_get("", col).map_err(|e| {
                        SyathirError::Database(format!("Failed to decode column `{col}`: {e}"))
                    })
                }
            }
        )*
    };
}

impl_from_row_primitive!(
    i64,
    i32,
    i16,
    f64,
    f32,
    bool,
    String,
    Vec<u8>,
    chrono::NaiveDate,
    chrono::NaiveDateTime,
    chrono::DateTime<chrono::Utc>,
);

impl FromRowValue for serde_json::Value {
    fn from_row_col(row: &Row, col: &str) -> Result<Self> {
        let s = row.try_get::<String>("", col).map_err(|e| {
            SyathirError::Database(format!("Failed to decode JSON column `{col}`: {e}"))
        })?;
        serde_json::from_str(&s).map_err(|e| {
            SyathirError::Database(format!("Failed to parse JSON column `{col}`: {e}"))
        })
    }
}

impl<T: FromRowValue> FromRowValue for Option<T> {
    fn from_row_col(row: &Row, col: &str) -> Result<Self> {
        if row.is_null(col) {
            return Ok(None);
        }
        T::from_row_col(row, col).map(Some)
    }
}

/// ActiveRecord-style database model trait.
///
/// Works identically with both `&Db` and `&Tx` (any [`DbExec`]).
///
/// Typically derived via `#[derive(Record)]`:
/// ```ignore
/// #[derive(Debug, Clone, Serialize, Deserialize, Record)]
/// #[table("products")]
/// pub struct Product {
///     #[pk]
///     pub id: i64,
///     pub sku: String,
///     pub price: i64,
/// }
/// ```
#[async_trait]
pub trait Record: Sized + Send + Sync {
    /// Underlying SQL table name.
    const TABLE: &'static str;

    /// Primary key column name (defaults to `"id"`).
    const PK: &'static str = "id";

    /// Columns selected by [`Self::query`] / [`Self::find`] (defaults to `&["*"]`).
    /// Automatically populated by `#[derive(Record)]` when fields use `#[cast("text")]`.
    const SELECT_COLS: &'static [&'static str] = &["*"];

    /// Decode a [`Row`] into `Self`.
    fn from_row(row: &Row) -> Result<Self>;

    /// Primary key value for this instance.
    fn pk_value(&self) -> Value;

    /// Column/value pairs used by `INSERT`.
    fn insert_fields(&self) -> Vec<(&'static str, Value)>;

    /// Column/value pairs used by `UPDATE` (excludes primary key).
    fn update_fields(&self) -> Vec<(&'static str, Value)>;

    /// Start a typed [`ModelQuery`] scoped to [`Self::TABLE`] on either `&Db` or `&Tx`.
    fn query<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE);
        if Self::SELECT_COLS != ["*"] {
            qb = qb.select(Self::SELECT_COLS);
        }
        ModelQuery::new(qb)
    }

    /// Fetch every row in [`Self::TABLE`].
    async fn all<E: DbExec>(exec: &E) -> Result<Vec<Self>> {
        Self::query(exec).get().await
    }

    /// Find a single record by its primary key.
    async fn find<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<Option<Self>> {
        Self::query(exec).where_eq(Self::PK, id).first().await
    }

    /// Find a single record by its primary key, or return [`SyathirError::NotFound`].
    async fn find_or_fail<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<Self> {
        Self::query(exec)
            .where_eq(Self::PK, id)
            .first_or_fail()
            .await
    }

    /// Count all rows in [`Self::TABLE`].
    async fn count<E: DbExec>(exec: &E) -> Result<i64> {
        Self::query(exec).count().await
    }

    /// Delete a record by its primary key and return `rows_affected`.
    async fn delete_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query(exec).where_eq(Self::PK, id).delete().await
    }

    /// Insert this record into [`Self::TABLE`] and return the generated `i64` primary key.
    async fn insert<E: DbExec>(&self, exec: &E) -> Result<i64> {
        let fields = self.insert_fields();
        let pairs: Vec<(&str, Value)> = fields.into_iter().collect();
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_id(&pairs, Self::PK)
            .await
    }

    /// Bulk-insert multiple records in a single multi-row `INSERT` statement.
    async fn insert_many<E: DbExec>(exec: &E, records: &[Self]) -> Result<u64> {
        if records.is_empty() {
            return Ok(0);
        }
        let first_fields = records[0].insert_fields();
        let cols: Vec<&str> = first_fields.iter().map(|(c, _)| *c).collect();
        let mut rows = Vec::with_capacity(records.len());
        rows.push(first_fields.into_iter().map(|(_, v)| v).collect());
        for rec in &records[1..] {
            rows.push(rec.insert_fields().into_iter().map(|(_, v)| v).collect());
        }
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_many(&cols, &rows)
            .await
    }

    /// Update this record in [`Self::TABLE`] matching `WHERE <PK> = self.pk_value()`.
    async fn update<E: DbExec>(&self, exec: &E) -> Result<u64> {
        let fields = self.update_fields();
        let pairs: Vec<(&str, Value)> = fields.into_iter().collect();
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value())
            .update(&pairs)
            .await
    }

    /// Delete this record from [`Self::TABLE`] matching `WHERE <PK> = self.pk_value()`.
    async fn delete<E: DbExec>(&self, exec: &E) -> Result<u64> {
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value())
            .delete()
            .await
    }

    /// Load child records belonging to this record (`WHERE child.<fk_col> = self.<PK>`).
    async fn has_many<C: Record, E: DbExec>(&self, exec: &E, fk_col: &str) -> Result<Vec<C>> {
        C::query(exec).where_eq(fk_col, self.pk_value()).get().await
    }

    /// Load a single child record belonging to this record (`WHERE child.<fk_col> = self.<PK> LIMIT 1`).
    async fn has_one<C: Record, E: DbExec>(&self, exec: &E, fk_col: &str) -> Result<Option<C>> {
        C::query(exec)
            .where_eq(fk_col, self.pk_value())
            .first()
            .await
    }

    /// Load the parent record referenced by `fk_value` (`WHERE parent.<PK> = fk_value`).
    async fn belongs_to<P: Record, E: DbExec, K: IntoParam + Send>(
        &self,
        exec: &E,
        fk_value: K,
    ) -> Result<Option<P>> {
        P::find(exec, fk_value).await
    }

    /// Load many-to-many related records via a pivot table.
    ///
    /// Example: `user.belongs_to_many::<Role>(&db, "user_roles", "user_id", "role_id").await?`
    async fn belongs_to_many<T: Record, E: DbExec>(
        &self,
        exec: &E,
        pivot_table: &str,
        self_fk_col: &str,
        target_fk_col: &str,
    ) -> Result<Vec<T>> {
        let target_star = format!("{}.*", T::TABLE);
        let target_pk = format!("{}.{}", T::TABLE, T::PK);
        let pivot_target = format!("{pivot_table}.{target_fk_col}");
        let pivot_self = format!("{pivot_table}.{self_fk_col}");
        T::query(exec)
            .select(&[&target_star])
            .join(pivot_table, &target_pk, &pivot_target)
            .where_eq(&pivot_self, self.pk_value())
            .get()
            .await
    }
}

/// N+1-free batch preloader for `has_many` relations.
///
/// Executes a single `SELECT * FROM <Child::TABLE> WHERE <fk_col> IN (...)` query and groups
/// children by parent key `K`. Executes 0 queries if `parent_ids` is empty.
pub async fn preload_has_many<C, K, E, F>(
    exec: &E,
    parent_ids: impl IntoIterator<Item = K>,
    fk_col: &str,
    child_fk: F,
) -> Result<HashMap<K, Vec<C>>>
where
    C: Record,
    K: Eq + Hash + Clone + IntoParam + Send,
    E: DbExec,
    F: Fn(&C) -> K,
{
    let unique: Vec<K> = parent_ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    let children = C::query(exec).where_in(fk_col, unique).get().await?;
    let mut map: HashMap<K, Vec<C>> = HashMap::new();
    for child in children {
        let key = child_fk(&child);
        map.entry(key).or_default().push(child);
    }
    Ok(map)
}

/// N+1-free batch preloader for `belongs_to` relations.
///
/// Executes a single `SELECT * FROM <Parent::TABLE> WHERE <Parent::PK> IN (...)` query and maps
/// parent key `K -> Parent`. Executes 0 queries if `fk_ids` is empty.
pub async fn preload_belongs_to<P, K, E, F>(
    exec: &E,
    fk_ids: impl IntoIterator<Item = K>,
    parent_pk: F,
) -> Result<HashMap<K, P>>
where
    P: Record,
    K: Eq + Hash + Clone + IntoParam + Send,
    E: DbExec,
    F: Fn(&P) -> K,
{
    let unique: Vec<K> = fk_ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    let parents = P::query(exec).where_in(P::PK, unique).get().await?;
    let mut map: HashMap<K, P> = HashMap::with_capacity(parents.len());
    for parent in parents {
        let key = parent_pk(&parent);
        map.insert(key, parent);
    }
    Ok(map)
}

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

    pub fn select(mut self, cols: &[&str]) -> Self {
        self.inner = self.inner.select(cols);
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

    pub fn for_share(mut self) -> Self {
        self.inner = self.inner.for_share();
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
            .offset((safe_page - 1) * safe_per_page);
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
            .limit(safe_per_page + 1)
            .offset((safe_page - 1) * safe_per_page);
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

    /// Soft-delete matching rows by setting `deleted_col = CURRENT_TIMESTAMP`.
    pub async fn soft_delete(self, deleted_col: &str) -> Result<u64> {
        self.inner.soft_delete(deleted_col).await
    }

    /// Delete matching rows and return `rows_affected`.
    pub async fn delete(self) -> Result<u64> {
        self.inner.delete().await
    }
}
