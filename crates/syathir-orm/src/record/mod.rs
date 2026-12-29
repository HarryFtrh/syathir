use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::driver::{QueryResult, Value};
use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, QueryBuilder};
use crate::sql::IntoParam;

pub type Row = QueryResult;

pub trait FromRow: Sized {
    fn from_row(row: &Row) -> Result<Self>;
}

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

impl FromRowValue for crate::Decimal {
    fn from_row_col(row: &Row, col: &str) -> Result<Self> {
        if let Ok(s) = row.try_get::<String>("", col) {
            return s.trim().parse::<crate::Decimal>().map_err(|e| {
                SyathirError::Database(format!(
                    "Failed to parse Decimal column `{col}` (`{s}`): {e}"
                ))
            });
        }
        if let Ok(i) = row.try_get::<i64>("", col) {
            return Ok(crate::Decimal::from(i));
        }
        if let Ok(f) = row.try_get::<f64>("", col) {
            return format!("{f}").parse::<crate::Decimal>().map_err(|e| {
                SyathirError::Database(format!("Failed to parse Decimal column `{col}`: {e}"))
            });
        }
        Err(SyathirError::Database(format!(
            "Failed to decode Decimal column `{col}`"
        )))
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

#[async_trait]
pub trait Record: Sized + Send + Sync {
    const TABLE: &'static str;

    const PK: &'static str = "id";

    const SELECT_COLS: &'static [&'static str] = &["*"];

    fn select_cols_for_backend(_backend: crate::db::Backend) -> Vec<&'static str> {
        Self::SELECT_COLS.to_vec()
    }

    const SOFT_DELETE_COL: Option<&'static str> = None;

    const CREATED_AT_COL: Option<&'static str> = None;

    const UPDATED_AT_COL: Option<&'static str> = None;

    const VERSION_COL: Option<&'static str> = None;

    /// Required `(scope_name, column_name)` pairs enforced fail-closed on queries and writes.
    const SCOPE_COLS: &'static [(&'static str, &'static str)] = &[];

    fn from_row(row: &Row) -> Result<Self>;

    fn pk_value(&self) -> Value;

    fn version_value(&self) -> Option<i64> {
        None
    }

    fn insert_fields(&self) -> Vec<(&'static str, Value)>;

    fn update_fields(&self) -> Vec<(&'static str, Value)>;

    async fn before_create<E: DbExec>(&mut self, _exec: &E) -> Result<()> {
        Ok(())
    }

    async fn after_create<E: DbExec>(&self, _exec: &E) -> Result<()> {
        Ok(())
    }

    async fn before_update<E: DbExec>(&mut self, _exec: &E) -> Result<()> {
        Ok(())
    }

    async fn after_update<E: DbExec>(&self, _exec: &E) -> Result<()> {
        Ok(())
    }

    async fn before_delete<E: DbExec>(&self, _exec: &E) -> Result<()> {
        Ok(())
    }

    fn unscoped_query<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut q = Self::unscoped_query_with_trashed(exec);
        if let Some(col) = Self::SOFT_DELETE_COL {
            q = q.with_global_scope_null(col);
        }
        q
    }

    fn unscoped_query_with_trashed<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let conn = exec.as_query_conn();
        let backend = match conn.backend() {
            crate::DatabaseBackend::Postgres => crate::db::Backend::Postgres,
            crate::DatabaseBackend::MySql => crate::db::Backend::MySql,
            crate::DatabaseBackend::Sqlite => crate::db::Backend::Sqlite,
        };
        let mut qb = QueryBuilder::new_conn(conn, Self::TABLE);
        let cols = Self::select_cols_for_backend(backend);
        if cols.as_slice() != ["*"] {
            qb = qb.select(&cols);
        }
        ModelQuery::new(qb)
    }

    fn query<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut q = Self::query_with_trashed(exec);
        if let Some(col) = Self::SOFT_DELETE_COL {
            q = q.with_global_scope_null(col);
        }
        q
    }

    fn query_with_trashed<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let conn = exec.as_query_conn();
        let backend = match conn.backend() {
            crate::DatabaseBackend::Postgres => crate::db::Backend::Postgres,
            crate::DatabaseBackend::MySql => crate::db::Backend::MySql,
            crate::DatabaseBackend::Sqlite => crate::db::Backend::Sqlite,
        };
        let mut qb = QueryBuilder::new_conn(conn, Self::TABLE);
        let cols = Self::select_cols_for_backend(backend);
        if cols.as_slice() != ["*"] {
            qb = qb.select(&cols);
        }
        qb = bind_scopes_to_qb(exec, qb, Self::SCOPE_COLS, Self::TABLE, false);
        ModelQuery::new(qb)
    }

    fn query_only_trashed<E: DbExec>(exec: &E) -> ModelQuery<'_, Self> {
        let mut q = Self::query_with_trashed(exec);
        if let Some(col) = Self::SOFT_DELETE_COL {
            q = q.with_global_scope_not_null(col);
        }
        q
    }

    async fn all<E: DbExec>(exec: &E) -> Result<Vec<Self>> {
        Self::query(exec).get().await
    }

    async fn find<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<Option<Self>> {
        Self::query(exec).where_eq(Self::PK, id).first().await
    }

    async fn find_or_fail<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<Self> {
        Self::query(exec)
            .where_eq(Self::PK, id)
            .first_or_fail()
            .await
    }

    async fn count<E: DbExec>(exec: &E) -> Result<i64> {
        Self::query(exec).count().await
    }

    async fn delete_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query(exec).where_eq(Self::PK, id).delete().await
    }

    async fn force_delete_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query_with_trashed(exec)
            .where_eq(Self::PK, id)
            .force_delete()
            .await
    }

    async fn restore_by_id<E: DbExec, K: IntoParam + Send>(exec: &E, id: K) -> Result<u64> {
        Self::query_with_trashed(exec)
            .where_eq(Self::PK, id)
            .restore()
            .await
    }

    async fn create<E: DbExec>(exec: &E, fields: &[(&str, Value)]) -> Result<Self> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        let now = now_timestamp_param(exec.as_query_conn().backend());
        if let Some(col) = Self::CREATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.clone()));
            }
        }
        if let Some(col) = Self::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now));
            }
        }
        let row = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_row_with_pk(&pairs, Self::PK)
            .await?;
        let created = Self::from_row(&row)?;
        created.after_create(exec).await?;
        Ok(created)
    }

    async fn insert<E: DbExec>(&self, exec: &E) -> Result<i64> {
        let fields = self.insert_fields();
        let mut pairs: Vec<(&str, Value)> = fields.into_iter().collect();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_id(&pairs, Self::PK)
            .await
    }

    async fn insert_returning<E: DbExec>(&mut self, exec: &E) -> Result<Self> {
        self.before_create(exec).await?;
        let mut pairs: Vec<(&str, Value)> = self.insert_fields().into_iter().collect();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        let now = now_timestamp_param(exec.as_query_conn().backend());
        if let Some(col) = Self::CREATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.clone()));
            }
        }
        if let Some(col) = Self::UPDATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now));
            }
        }
        let row = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .insert_returning_row_with_pk(&pairs, Self::PK)
            .await?;
        let created = Self::from_row(&row)?;
        created.after_create(exec).await?;
        Ok(created)
    }

    async fn save<E: DbExec>(&mut self, exec: &E) -> Result<Self> {
        self.before_create(exec).await?;
        let mut pairs: Vec<(&str, Value)> = self.insert_fields().into_iter().collect();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        if !pairs.iter().any(|(c, _)| *c == Self::PK) {
            pairs.insert(0, (Self::PK, self.pk_value()));
        }
        let now = now_timestamp_param(exec.as_query_conn().backend());
        if let Some(col) = Self::CREATED_AT_COL {
            if !pairs.iter().any(|(c, _)| *c == col) {
                pairs.push((col, now.clone()));
            }
        }
        if let Some(col) = Self::UPDATED_AT_COL {
            if let Some(slot) = pairs.iter_mut().find(|(c, _)| *c == col) {
                slot.1 = now;
            } else {
                pairs.push((col, now));
            }
        }
        let scope_pairs = resolve_scope_pairs(exec, Self::SCOPE_COLS, Self::TABLE)?;
        if !scope_pairs.is_empty() {
            let existing = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
                .where_eq(Self::PK, self.pk_value())
                .limit(1)
                .rows()
                .await?
                .into_iter()
                .next();
            if let Some(existing_row) = existing {
                for (scol, sval) in &scope_pairs {
                    let row_matches = match sval {
                        Value::BigInt(Some(n)) => {
                            existing_row.try_get::<i64>("", scol).ok() == Some(*n)
                        }
                        Value::Int(Some(n)) => {
                            existing_row.try_get::<i64>("", scol).ok() == Some(i64::from(*n))
                        }
                        Value::String(Some(s)) => {
                            existing_row.try_get::<String>("", scol).ok().as_deref()
                                == Some(s.as_str())
                        }
                        _ => false,
                    };
                    if !row_matches {
                        return Err(SyathirError::Forbidden);
                    }
                }
            }
        }
        let update_cols: Vec<&str> = pairs
            .iter()
            .map(|(c, _)| *c)
            .filter(|c| {
                *c != Self::PK
                    && Self::CREATED_AT_COL != Some(*c)
                    && !Self::SCOPE_COLS.iter().any(|(_, col)| col == c)
            })
            .collect();
        let qb = bind_scopes_to_qb(
            exec,
            QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE),
            Self::SCOPE_COLS,
            Self::TABLE,
            false,
        );
        let row = qb
            .upsert_returning_row(&pairs, &[Self::PK], &update_cols)
            .await?
            .ok_or_else(|| SyathirError::Database("UPSERT RETURNING * returned no row".into()))?;
        let saved = Self::from_row(&row)?;
        saved.after_create(exec).await?;
        Ok(saved)
    }

    async fn upsert<E: DbExec>(
        exec: &E,
        fields: &[(&str, Value)],
        conflict_cols: &[&str],
        update_cols: &[&str],
    ) -> Result<u64> {
        let mut pairs: Vec<(&str, Value)> = fields.to_vec();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        let qb = bind_scopes_to_qb(
            exec,
            QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE),
            Self::SCOPE_COLS,
            Self::TABLE,
            false,
        );
        qb.upsert(&pairs, conflict_cols, update_cols).await
    }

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
        match Self::create(exec, &all_fields).await {
            Ok(created) => Ok(created),
            Err(err) => {
                let mut retry = Self::query(exec);
                for (col, val) in match_fields {
                    retry = retry.where_eq(col, val.clone());
                }
                if let Some(found) = retry.first().await? {
                    Ok(found)
                } else {
                    Err(err)
                }
            }
        }
    }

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
        match Self::create(exec, &all_fields).await {
            Ok(created) => Ok(created),
            Err(err) => {
                let mut retry = Self::query(exec);
                for (col, val) in match_fields {
                    retry = retry.where_eq(col, val.clone());
                }
                if let Some(existing) = retry.first().await? {
                    let mut updated = Self::query(exec)
                        .where_eq(Self::PK, existing.pk_value())
                        .update_returning(update_fields)
                        .await?;
                    Ok(updated.pop().unwrap_or(existing))
                } else {
                    Err(err)
                }
            }
        }
    }

    async fn insert_many<E: DbExec>(exec: &E, records: &[Self]) -> Result<u64> {
        let scope_pairs = resolve_scope_pairs(exec, Self::SCOPE_COLS, Self::TABLE)?;
        if records.is_empty() {
            return Ok(0);
        }
        let mut first_owned = records[0].insert_fields();
        enforce_write_scopes_with_resolved(&scope_pairs, Self::TABLE, &mut first_owned)?;
        let cols: Vec<&str> = first_owned.iter().map(|(c, _)| *c).collect();
        let mut rows = Vec::with_capacity(records.len());
        rows.push(first_owned.into_iter().map(|(_, v)| v).collect());
        for rec in &records[1..] {
            let mut rec_fields = rec.insert_fields();
            enforce_write_scopes_with_resolved(&scope_pairs, Self::TABLE, &mut rec_fields)?;
            rows.push(rec_fields.into_iter().map(|(_, v)| v).collect());
        }
        let qb = bind_scopes_to_qb(
            exec,
            QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE),
            Self::SCOPE_COLS,
            Self::TABLE,
            false,
        );
        qb.insert_many(&cols, &rows).await
    }

    async fn update<E: DbExec>(&self, exec: &E) -> Result<u64> {
        let mut pairs: Vec<(&str, Value)> = self.update_fields().into_iter().collect();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        if let Some(col) = Self::UPDATED_AT_COL {
            let now = now_timestamp_param(exec.as_query_conn().backend());
            if let Some(slot) = pairs.iter_mut().find(|(c, _)| *c == col) {
                slot.1 = now;
            } else {
                pairs.push((col, now));
            }
        }
        let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value());
        qb = bind_scopes_to_qb(exec, qb, Self::SCOPE_COLS, Self::TABLE, false);
        if let (Some(vcol), Some(cur_ver)) = (Self::VERSION_COL, self.version_value()) {
            let next_ver = cur_ver.checked_add(1).ok_or_else(|| {
                SyathirError::Validation(format!(
                    "Optimistic lock version overflow on `{}`",
                    Self::TABLE
                ))
            })?;
            if let Some(slot) = pairs.iter_mut().find(|(c, _)| *c == vcol) {
                slot.1 = next_ver.into_param();
            } else {
                pairs.push((vcol, next_ver.into_param()));
            }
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

    async fn update_with_hooks<E: DbExec>(&mut self, exec: &E) -> Result<u64> {
        self.before_update(exec).await?;
        let affected = self.update(exec).await?;
        self.after_update(exec).await?;
        Ok(affected)
    }

    async fn delete<E: DbExec>(&self, exec: &E) -> Result<u64> {
        self.before_delete(exec).await?;
        let qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value());
        let qb = bind_scopes_to_qb(exec, qb, Self::SCOPE_COLS, Self::TABLE, false);
        if let Some(col) = Self::SOFT_DELETE_COL {
            qb.soft_delete(col).await
        } else {
            qb.delete().await
        }
    }

    async fn force_delete<E: DbExec>(&self, exec: &E) -> Result<u64> {
        self.before_delete(exec).await?;
        let qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value());
        bind_scopes_to_qb(exec, qb, Self::SCOPE_COLS, Self::TABLE, false)
            .delete()
            .await
    }

    async fn restore<E: DbExec>(&self, exec: &E) -> Result<u64> {
        let Some(col) = Self::SOFT_DELETE_COL else {
            return Ok(0);
        };
        let qb = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, self.pk_value());
        bind_scopes_to_qb(exec, qb, Self::SCOPE_COLS, Self::TABLE, false)
            .restore(col)
            .await
    }

    async fn has_many<C: Record, E: DbExec>(&self, exec: &E, fk_col: &str) -> Result<Vec<C>> {
        C::query(exec).where_eq(fk_col, self.pk_value()).get().await
    }

    async fn has_one<C: Record, E: DbExec>(&self, exec: &E, fk_col: &str) -> Result<Option<C>> {
        C::query(exec)
            .where_eq(fk_col, self.pk_value())
            .first()
            .await
    }

    async fn belongs_to<P: Record, E: DbExec, K: IntoParam + Send>(
        &self,
        exec: &E,
        fk_value: K,
    ) -> Result<Option<P>> {
        P::find(exec, fk_value).await
    }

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
        let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), T::TABLE)
            .select(&[&target_star])
            .join(pivot_table, &target_pk, &pivot_target)
            .where_eq(&pivot_self, self.pk_value());
        qb = bind_scopes_to_qb(exec, qb, T::SCOPE_COLS, T::TABLE, true);
        if let Some(sd_col) = T::SOFT_DELETE_COL {
            qb = qb.with_global_scope_null(&format!("{}.{sd_col}", T::TABLE));
        }
        let rows = qb.rows().await?;
        rows.iter().map(T::from_row).collect()
    }

    async fn morph_many<C: Record, E: DbExec>(
        &self,
        exec: &E,
        morph_prefix: &str,
    ) -> Result<Vec<C>> {
        let type_col = format!("{morph_prefix}_type");
        let id_col = format!("{morph_prefix}_id");
        C::query(exec)
            .where_eq(&type_col, Self::TABLE)
            .where_eq(&id_col, self.pk_value())
            .get()
            .await
    }

    async fn morph_one<C: Record, E: DbExec>(
        &self,
        exec: &E,
        morph_prefix: &str,
    ) -> Result<Option<C>> {
        let type_col = format!("{morph_prefix}_type");
        let id_col = format!("{morph_prefix}_id");
        C::query(exec)
            .where_eq(&type_col, Self::TABLE)
            .where_eq(&id_col, self.pk_value())
            .first()
            .await
    }
}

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
    qb = bind_scopes_to_qb(exec, qb, T::SCOPE_COLS, T::TABLE, true);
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

pub async fn preload_morph_many<C, K, E, F>(
    exec: &E,
    parent_table: &str,
    parent_ids: impl IntoIterator<Item = K>,
    morph_prefix: &str,
    child_morph_id: F,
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
    let mp = crate::validate_sql_ident(morph_prefix)?;
    let type_col = format!("{mp}_type");
    let id_col = format!("{mp}_id");
    let children = C::query(exec)
        .where_eq(&type_col, parent_table.to_string())
        .where_in(&id_col, unique)
        .get()
        .await?;
    let mut map: HashMap<K, Vec<C>> = HashMap::new();
    for child in children {
        let key = child_morph_id(&child);
        map.entry(key).or_default().push(child);
    }
    Ok(map)
}

pub(crate) fn now_timestamp_param(backend: crate::driver::DatabaseBackend) -> Value {
    let now = chrono::Utc::now();
    match backend {
        crate::driver::DatabaseBackend::Postgres => Value::DateTime(Some(now)),
        crate::driver::DatabaseBackend::MySql => Value::String(Some(Box::new(
            now.format("%Y-%m-%d %H:%M:%S%.6f").to_string(),
        ))),
        crate::driver::DatabaseBackend::Sqlite => Value::String(Some(Box::new(now.to_rfc3339()))),
    }
}

fn parse_scope_param(raw: &str) -> Value {
    crate::scoped::parse_scope_value(raw)
}

fn resolve_scope_pairs<E: DbExec>(
    exec: &E,
    scope_cols: &[(&'static str, &'static str)],
    table: &str,
) -> Result<Vec<(&'static str, Value)>> {
    if scope_cols.is_empty() {
        return Ok(Vec::new());
    }
    let active = exec.active_scopes();
    let mut resolved = Vec::with_capacity(scope_cols.len());
    for &(scope_name, col_name) in scope_cols {
        let Some((matched_k, val)) = active
            .iter()
            .find(|(k, _)| crate::scoped::scope_key_matches(k, scope_name))
        else {
            tracing::warn!(
                scope = %scope_name,
                table = %table,
                "Missing required scope for `{table}` — use `ScopedDb`/`ScopedTx` or explicit `unscoped_query`"
            );
            return Err(SyathirError::Forbidden);
        };
        if val.trim().is_empty() {
            tracing::warn!(scope = %scope_name, table = %table, "Empty scope value");
            return Err(SyathirError::Forbidden);
        }
        let param = if exec.is_string_scope(matched_k) || exec.is_string_scope(col_name) {
            Value::from(val.trim().to_string())
        } else {
            parse_scope_param(val)
        };
        resolved.push((col_name, param));
    }
    Ok(resolved)
}

fn bind_scopes_to_qb<'a, E: DbExec>(
    exec: &E,
    mut qb: QueryBuilder<'a>,
    scope_cols: &[(&'static str, &'static str)],
    table: &str,
    qualify_table: bool,
) -> QueryBuilder<'a> {
    match resolve_scope_pairs(exec, scope_cols, table) {
        Ok(pairs) => {
            for (col, val) in pairs {
                let target_col = if qualify_table {
                    format!("{table}.{col}")
                } else {
                    col.to_string()
                };
                qb = qb.with_global_scope(crate::query_builder::GlobalScope::eq_locked(
                    target_col, val,
                ));
            }
            qb
        }
        Err(err) => qb.with_scope_error(err.to_string()),
    }
}

fn is_empty_scope_placeholder(v: &Value) -> bool {
    matches!(
        v,
        Value::BigInt(Some(0)) | Value::BigInt(None) | Value::Int(Some(0)) | Value::Int(None)
    ) || matches!(v, Value::String(Some(s)) if s.is_empty())
        || matches!(v, Value::String(None))
}

fn enforce_write_scopes_with_resolved(
    resolved: &[(&'static str, Value)],
    table: &str,
    pairs: &mut Vec<(&str, Value)>,
) -> Result<()> {
    for &(col_name, ref expected_val) in resolved {
        let mut matched_any = false;
        for (c, v) in pairs.iter_mut() {
            let unqualified = c.rsplit('.').next().unwrap_or(c);
            if unqualified.eq_ignore_ascii_case(col_name) {
                matched_any = true;
                if is_empty_scope_placeholder(v) {
                    *v = expected_val.clone();
                } else if v != expected_val {
                    tracing::warn!(table = %table, col = %col_name, "Cross-scope write rejected");
                    return Err(SyathirError::Forbidden);
                }
            }
        }
        if !matched_any {
            pairs.push((col_name, expected_val.clone()));
        }
    }
    Ok(())
}

fn enforce_write_scopes_dyn<E: DbExec>(
    exec: &E,
    scope_cols: &[(&'static str, &'static str)],
    table: &str,
    pairs: &mut Vec<(&str, Value)>,
) -> Result<()> {
    let resolved = resolve_scope_pairs(exec, scope_cols, table)?;
    enforce_write_scopes_with_resolved(&resolved, table, pairs)
}

mod column;
pub mod eager;
mod model_query;
pub mod pivot;
pub use column::{Column, CompatibleParam};
pub use eager::{resolve_eager_relations, EagerSchema, RelationKind, RelationSpec};
pub use model_query::ModelQuery;
pub use pivot::{Pivot, SyncReport};

#[cfg(all(test, feature = "sqlite"))]
mod scope_tests {
    use super::*;

    #[tokio::test]
    async fn resolve_scope_pairs_honors_string_scope_and_id_suffix() {
        let db = crate::Db::memory().await.unwrap();
        let scoped = db
            .scoped(&[("tenant_id", "42")])
            .unwrap()
            .with_string_scope("tenant_id", "42")
            .unwrap();

        let pairs = resolve_scope_pairs(&scoped, &[("tenant", "tenant_id")], "orders").unwrap();
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0].0, "tenant_id");
        assert_eq!(pairs[0].1, Value::from("42".to_string()));
    }
}
