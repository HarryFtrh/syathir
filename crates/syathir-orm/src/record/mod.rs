//! Syathir Native ActiveRecord layer — `Record` trait, `FromRowValue`, typed `ModelQuery<M>`,
//! relations (`has_many`, `has_one`, `belongs_to`), and N+1-free batch preloaders.
//!
//! Works seamlessly on both [`crate::Db`] and [`crate::Tx`] via [`DbExec`].
//! Application code never touches SeaORM (`Entity`, `ActiveModel`, `Set(...)`, `FromQueryResult`).

use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use async_trait::async_trait;
use crate::driver::{QueryResult, Value};
use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, QueryBuilder};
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
    /// Automatically applies `WHERE <deleted_at> IS NULL` as a parenthesized global scope
    /// when `#[soft_delete]` is enabled so `.or_where_*` can never bypass soft-delete isolation.
    fn query<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut q = Self::query_with_trashed(exec);
        if let Some(col) = Self::SOFT_DELETE_COL {
            q = q.with_global_scope_null(col);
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
            q = q.with_global_scope_not_null(col);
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

    /// Load polymorphic child records (`WHERE <prefix>_type = Self::TABLE AND <prefix>_id = self.<PK>`).
    ///
    /// Example: `invoice.morph_many::<Attachment>(&db, "attachable").await?`
    async fn morph_many<C: Record, E: DbExec>(&self, exec: &E, morph_prefix: &str) -> Result<Vec<C>> {
        let type_col = format!("{morph_prefix}_type");
        let id_col = format!("{morph_prefix}_id");
        C::query(exec)
            .where_eq(&type_col, Self::TABLE)
            .where_eq(&id_col, self.pk_value())
            .get()
            .await
    }

    /// Load a single polymorphic child record (`LIMIT 1`).
    ///
    /// Example: `product.morph_one::<Image>(&db, "imageable").await?`
    async fn morph_one<C: Record, E: DbExec>(&self, exec: &E, morph_prefix: &str) -> Result<Option<C>> {
        let type_col = format!("{morph_prefix}_type");
        let id_col = format!("{morph_prefix}_id");
        C::query(exec)
            .where_eq(&type_col, Self::TABLE)
            .where_eq(&id_col, self.pk_value())
            .first()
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

/// N+1-free batch preloader for many-to-many (`belongs_to_many`) pivot relations.
///
/// Executes a single `JOIN` query selecting `<Target::TABLE>.*` plus the pivot owner key,
/// returning `HashMap<K, Vec<T>>`. Executes 0 queries if `owner_ids` is empty.
pub async fn preload_many_to_many<T, K, E>(
    exec: &E,
    owner_ids: impl IntoIterator<Item = K>,
    pivot_table: &str,
    self_fk_col: &str,
    target_fk_col: &str,
) -> Result<HashMap<K, Vec<T>>>
where
    T: Record,
    K: Eq + Hash + Clone + IntoParam + FromRowValue + Send,
    E: DbExec,
{
    let unique: Vec<K> = owner_ids
        .into_iter()
        .collect::<HashSet<_>>()
        .into_iter()
        .collect();
    if unique.is_empty() {
        return Ok(HashMap::new());
    }
    let target_star = format!("{}.*", T::TABLE);
    let owner_alias = format!("{pivot_table}.{self_fk_col} AS __syathir_pivot_owner_id");
    let target_pk = format!("{}.{}", T::TABLE, T::PK);
    let pivot_target = format!("{pivot_table}.{target_fk_col}");
    let pivot_self = format!("{pivot_table}.{self_fk_col}");

    let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), T::TABLE)
        .select(&[&target_star, &owner_alias])
        .join(pivot_table, &target_pk, &pivot_target)
        .where_in(&pivot_self, unique);
    if let Some(sd_col) = T::SOFT_DELETE_COL {
        qb = qb.with_global_scope_null(&format!("{}.{sd_col}", T::TABLE));
    }
    let rows = qb.rows().await?;

    let mut map: HashMap<K, Vec<T>> = HashMap::new();
    for row in &rows {
        let owner_key = K::from_row_col(row, "__syathir_pivot_owner_id")?;
        let item = T::from_row(row)?;
        map.entry(owner_key).or_default().push(item);
    }
    Ok(map)
}


mod model_query;
pub use model_query::ModelQuery;
