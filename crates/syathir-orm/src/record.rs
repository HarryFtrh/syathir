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

/// Opaque database row alias used by [`Record::from_row`] and [`FromRow::from_row`].
pub type Row = QueryResult;

/// Lightweight trait for decoding any SQL [`Row`] into a custom DTO struct
/// (e.g. `JOIN` results, `GROUP BY` reports, `with_count` projections) without needing
/// `#[table]` or `#[pk]`.
///
/// Typically derived via `#[derive(FromRow)]`. Every `#[derive(Record)]` model also
/// implements `FromRow` automatically.
pub trait FromRow: Sized {
    fn from_row(row: &Row) -> Result<Self>;
}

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

impl FromRowValue for uuid::Uuid {
    fn from_row_col(row: &Row, col: &str) -> Result<Self> {
        let s = row.try_get::<String>("", col).map_err(|e| {
            SyathirError::Database(format!("Failed to decode UUID column `{col}`: {e}"))
        })?;
        uuid::Uuid::parse_str(&s).map_err(|e| {
            SyathirError::Database(format!("Failed to parse UUID column `{col}` (`{s}`): {e}"))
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

    /// Optional soft-delete timestamp column (populated via `#[soft_delete]` / `#[soft_delete("deleted_at")]`).
    const SOFT_DELETE_COL: Option<&'static str> = None;

    /// Optional creation timestamp column (populated via `#[timestamps]`).
    const CREATED_AT_COL: Option<&'static str> = None;

    /// Optional update timestamp column (populated via `#[timestamps]`).
    const UPDATED_AT_COL: Option<&'static str> = None;

    /// Optional optimistic locking version column (populated via `#[version]` on an integer field).
    const VERSION_COL: Option<&'static str> = None;

    /// Decode a [`Row`] into `Self`.
    fn from_row(row: &Row) -> Result<Self>;

    /// Primary key value for this instance.
    fn pk_value(&self) -> Value;

    /// Current optimistic lock version value (when `#[version]` is set).
    fn version_value(&self) -> Option<i64> {
        None
    }

    /// Column/value pairs used by `INSERT`.
    fn insert_fields(&self) -> Vec<(&'static str, Value)>;

    /// Column/value pairs used by `UPDATE` (excludes primary key).
    fn update_fields(&self) -> Vec<(&'static str, Value)>;

    /// Lifecycle hook invoked before `insert_returning` / `save`. Override for validation or audit setup.
    async fn before_create<E: DbExec>(&mut self, _exec: &E) -> Result<()> {
        Ok(())
    }

    /// Lifecycle hook invoked after `insert_returning` / `save`.
    async fn after_create<E: DbExec>(&self, _exec: &E) -> Result<()> {
        Ok(())
    }

    /// Lifecycle hook invoked before `update_with_hooks`.
    async fn before_update<E: DbExec>(&mut self, _exec: &E) -> Result<()> {
        Ok(())
    }

    /// Lifecycle hook invoked after `update_with_hooks`.
    async fn after_update<E: DbExec>(&self, _exec: &E) -> Result<()> {
        Ok(())
    }

    /// Lifecycle hook invoked before `delete` / `force_delete`.
    async fn before_delete<E: DbExec>(&self, _exec: &E) -> Result<()> {
        Ok(())
    }

    /// Start a typed [`ModelQuery`] scoped to [`Self::TABLE`] on either `&Db` or `&Tx`.
    ///
    /// Automatically applies `WHERE <deleted_at> IS NULL` when `#[soft_delete]` is enabled.
    fn query<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut q = Self::query_with_trashed(exec);
        if let Some(col) = Self::SOFT_DELETE_COL {
            q = q.where_null(col);
        }
        q
    }

    /// Start a typed [`ModelQuery`] including soft-deleted rows.
    fn query_with_trashed<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE);
        if Self::SELECT_COLS != ["*"] {
            qb = qb.select(Self::SELECT_COLS);
        }
        ModelQuery::new(qb)
    }

    /// Start a typed [`ModelQuery`] returning ONLY soft-deleted rows.
    fn query_only_trashed<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut q = Self::query_with_trashed(exec);
        if let Some(col) = Self::SOFT_DELETE_COL {
            q = q.where_not_null(col);
        }
        q
    }

    /// Fetch every active row in [`Self::TABLE`].
    async fn all<E: DbExec>(exec: &E) -> Result<Vec<Self>> {
        Self::query(exec).get().await
    }

    /// Find a single active record by its primary key.
    async fn find<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<Option<Self>> {
        Self::query(exec).where_eq(Self::PK, id).first().await
    }

    /// Find a single active record by its primary key, or return [`SyathirError::NotFound`].
    async fn find_or_fail<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<Self> {
        Self::query(exec)
            .where_eq(Self::PK, id)
            .first_or_fail()
            .await
    }

    /// Count all active rows in [`Self::TABLE`].
    async fn count<E: DbExec>(exec: &E) -> Result<i64> {
        Self::query(exec).count().await
    }

    /// Delete (or soft-delete if `#[soft_delete]` is enabled) a record by its primary key.
    async fn delete_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query(exec).where_eq(Self::PK, id).delete().await
    }

    /// Permanently hard-delete a record by its primary key (even if `#[soft_delete]` is enabled).
    async fn force_delete_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query_with_trashed(exec)
            .where_eq(Self::PK, id)
            .force_delete()
            .await
    }

    /// Restore a soft-deleted record by its primary key (`SET deleted_at = NULL`).
    async fn restore_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query_with_trashed(exec)
            .where_eq(Self::PK, id)
            .restore()
            .await
    }

    /// Insert a new row from `(column, Value)` pairs and return the decoded `Self` via `RETURNING *`.
    ///
    /// Works seamlessly with both `UUID`/`String` and `i64` primary keys. Automatically populates
    /// `created_at` / `updated_at` if `#[timestamps]` is enabled and not already supplied.
    async fn create<E: DbExec>(exec: &E, fields: &[(&str, Value)]) -> Result<Self> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        let now = chrono::Utc::now().to_rfc3339();
        if let Some(col) = Self::CREATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.clone().into_param()));
            }
        }
        if let Some(col) = Self::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.into_param()));
            }
        }
        let row = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_row(&pairs)
            .await?;
        let created = Self::from_row(&row)?;
        created.after_create(exec).await?;
        Ok(created)
    }

    /// Insert this record into [`Self::TABLE`] and return the generated `i64` primary key.
    async fn insert<E: DbExec>(&self, exec: &E) -> Result<i64> {
        let fields = self.insert_fields();
        let pairs: Vec<(&str, Value)> = fields.into_iter().collect();
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_id(&pairs, Self::PK)
            .await
    }

    /// Insert this record with lifecycle hooks (`before_create` / `after_create`), auto-timestamps,
    /// and return the newly inserted `Self` via `RETURNING *` (supports UUID & integer PKs).
    async fn insert_returning<E: DbExec>(&mut self, exec: &E) -> Result<Self> {
        self.before_create(exec).await?;
        let mut pairs: Vec<(&str, Value)> = self.insert_fields().into_iter().collect();
        let now = chrono::Utc::now().to_rfc3339();
        if let Some(col) = Self::CREATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.clone().into_param()));
            }
        }
        if let Some(col) = Self::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.into_param()));
            }
        }
        let row = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_row(&pairs)
            .await?;
        let created = Self::from_row(&row)?;
        created.after_create(exec).await?;
        Ok(created)
    }

    /// Save (upsert on `Self::PK`) this record and return the persisted `Self` via `RETURNING *`.
    /// Invokes `before_create` and `after_create` hooks and auto-populates `#[timestamps]`.
    async fn save<E: DbExec>(&mut self, exec: &E) -> Result<Self> {
        self.before_create(exec).await?;
        let mut pairs: Vec<(&str, Value)> = self.insert_fields().into_iter().collect();
        if !pairs.iter().any(|(c, _)| *c == Self::PK) {
            pairs.insert(0, (Self::PK, self.pk_value()));
        }
        let now = chrono::Utc::now().to_rfc3339();
        if let Some(col) = Self::CREATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.clone().into_param()));
            }
        }
        if let Some(col) = Self::UPDATED_AT_COL {
            if let Some(slot) = pairs.iter_mut().find(|(c, _)| *c == col) {
                slot.1 = now.into_param();
            } else {
                pairs.push((col, now.into_param()));
            }
        }
        let update_cols: Vec<&str> = pairs
            .iter()
            .map(|(c, _)| *c)
            .filter(|c| *c != Self::PK && Self::CREATED_AT_COL != Some(*c))
            .collect();
        let row = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .upsert_returning_row(&pairs, &[Self::PK], &update_cols)
            .await?
            .ok_or_else(|| SyathirError::Database("UPSERT RETURNING * returned no row".into()))?;
        let saved = Self::from_row(&row)?;
        saved.after_create(exec).await?;
        Ok(saved)
    }

    /// Cross-backend `UPSERT` on [`Self::TABLE`].
    async fn upsert<E: DbExec>(
        exec: &E,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .upsert(fields, conflict_cols, update_cols)
            .await
    }

    /// Return the first record matching `match_fields`, or insert a new record combining
    /// `match_fields` + `extra_fields` and return it.
    async fn first_or_create<E: DbExec>(
        exec: &E,
        match_fields: &[(&str, Value)],
        extra_fields: &[(&str, Value)],
    ) -> Result<Self> {
        let mut q = Self::query(exec);
        for (col, val) in match_fields {
            q = q.where_eq(col, val.clone());
        }
        if let Some(found) = q.first().await? {
            return Ok(found);
        }
        let mut all_fields = Vec::with_capacity(match_fields.len() + extra_fields.len());
        all_fields.extend_from_slice(match_fields);
        for (col, val) in extra_fields {
            if !all_fields.iter().any(|(c, _)| c == col) {
                all_fields.push((*col, val.clone()));
            }
        }
        Self::create(exec, &all_fields).await
    }

    /// Update the first record matching `match_fields` with `update_fields` (and return it),
    /// or insert a new record combining `match_fields` + `update_fields`.
    async fn update_or_create<E: DbExec>(
        exec: &E,
        match_fields: &[(&str, Value)],
        update_fields: &[(&str, Value)],
    ) -> Result<Self> {
        let mut q = Self::query(exec);
        for (col, val) in match_fields {
            q = q.where_eq(col, val.clone());
        }
        if let Some(existing) = q.first().await? {
            let mut updated = Self::query(exec)
                .where_eq(Self::PK, existing.pk_value())
                .update_returning(update_fields)
                .await?;
            return Ok(updated.pop().unwrap_or(existing));
        }
        let mut all_fields = Vec::with_capacity(match_fields.len() + update_fields.len());
        all_fields.extend_from_slice(match_fields);
        for (col, val) in update_fields {
            if let Some(slot) = all_fields.iter_mut().find(|(c, _)| c == col) {
                slot.1 = val.clone();
            } else {
                all_fields.push((*col, val.clone()));
            }
        }
        Self::create(exec, &all_fields).await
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
    ///
    /// When `#[version]` is enabled, automatically enforces optimistic locking
    /// (`WHERE <PK> = id AND <version> = old_ver`, setting `<version> = old_ver + 1`)
    /// and returns [`SyathirError::Conflict`] (HTTP 409) if another transaction modified the row.
    async fn update<E: DbExec>(&self, exec: &E) -> Result<u64> {
        let mut pairs: Vec<(&str, Value)> = self.update_fields().into_iter().collect();
        if let Some(col) = Self::UPDATED_AT_COL {
            let now = chrono::Utc::now().to_rfc3339();
            if let Some(slot) = pairs.iter_mut().find(|(c, _)| *c == col) {
                slot.1 = now.into_param();
            } else {
                pairs.push((col, now.into_param()));
            }
        }
        let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value());
        if let (Some(vcol), Some(cur_ver)) = (Self::VERSION_COL, self.version_value()) {
            pairs.push((vcol, (cur_ver + 1).into_param()));
            qb = qb.where_eq(vcol, cur_ver);
            let affected = qb.update(&pairs).await?;
            if affected == 0 {
                return Err(SyathirError::Conflict(format!(
                    "Optimistic lock conflict on `{}`: record was modified by another transaction",
                    Self::TABLE
                )));
            }
            return Ok(affected);
        }
        qb.update(&pairs).await
    }

    /// Update this record with `before_update` and `after_update` lifecycle hooks.
    async fn update_with_hooks<E: DbExec>(&mut self, exec: &E) -> Result<u64> {
        self.before_update(exec).await?;
        let affected = self.update(exec).await?;
        self.after_update(exec).await?;
        Ok(affected)
    }

    /// Delete (or soft-delete if `#[soft_delete]` is enabled) this record from [`Self::TABLE`].
    async fn delete<E: DbExec>(&self, exec: &E) -> Result<u64> {
        self.before_delete(exec).await?;
        let qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value());
        if let Some(col) = Self::SOFT_DELETE_COL {
            qb.soft_delete(col).await
        } else {
            qb.delete().await
        }
    }

    /// Permanently hard-delete this record from [`Self::TABLE`] (ignores `#[soft_delete]`).
    async fn force_delete<E: DbExec>(&self, exec: &E) -> Result<u64> {
        self.before_delete(exec).await?;
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value())
            .delete()
            .await
    }

    /// Restore this soft-deleted record (`SET deleted_at = NULL`).
    async fn restore<E: DbExec>(&self, exec: &E) -> Result<u64> {
        let Some(col) = Self::SOFT_DELETE_COL else {
            return Ok(0);
        };
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value())
            .restore(col)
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
