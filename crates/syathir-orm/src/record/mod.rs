use crate::driver::{QueryResult, Value};
use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, QueryBuilder};
use crate::sql::IntoParam;

use support::{
    bind_scopes_to_qb, create_with_pg_tx_savepoint, enforce_write_scopes_dyn,
    enforce_write_scopes_with_resolved, is_unsaved_pk, resolve_scope_pairs,
};

pub type Row = QueryResult;

/// Active-record model trait providing CRUD, scoping, soft-delete, and relation helpers.
#[async_trait]
pub trait Record: Sized + Send + Sync {
    const TABLE: &'static str;

    const PK: &'static str = "id";

    const SELECT_COLS: &'static [&'static str] = &["*"];

    /// Exhaustive list of mapped database columns for this record (populated by `#[derive(Record)]`).
    const COLUMNS: &'static [&'static str] = &[];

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
        let pk = self.pk_value();
        if is_unsaved_pk(&pk) {
            self.before_create(exec).await?;
            let mut pairs: Vec<(&str, Value)> = self
                .insert_fields()
                .into_iter()
                .filter(|(c, _)| *c != Self::PK)
                .collect();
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
            return Ok(created);
        }

        let scope_pairs = resolve_scope_pairs(exec, Self::SCOPE_COLS, Self::TABLE)?;
        let existing = QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE)
            .where_eq(Self::PK, pk.clone())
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
                    Value::SmallInt(Some(n)) => {
                        existing_row.try_get::<i64>("", scol).ok() == Some(i64::from(*n))
                    }
                    Value::TinyInt(Some(n)) => {
                        existing_row.try_get::<i64>("", scol).ok() == Some(i64::from(*n))
                    }
                    Value::String(Some(s)) => {
                        existing_row.try_get::<String>("", scol).ok().as_deref() == Some(s.as_str())
                    }
                    Value::Uuid(Some(u)) => {
                        existing_row.try_get::<uuid::Uuid>("", scol).ok() == Some(*u)
                    }
                    Value::Decimal(Some(d)) => {
                        existing_row.try_get::<String>("", scol).ok().as_deref() == Some(d.as_str())
                    }
                    _ => false,
                };
                if !row_matches {
                    return Err(SyathirError::Forbidden);
                }
            }

            self.before_update(exec).await?;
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
            let mut qb =
                QueryBuilder::new_conn(exec.as_query_conn(), Self::TABLE).where_eq(Self::PK, pk);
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
                let mut rows = qb.update_returning_rows(&pairs).await?;
                let row = rows.pop().ok_or_else(|| {
                    SyathirError::Conflict(format!(
                        "Optimistic lock conflict on `{}`: record was modified by another transaction",
                        Self::TABLE
                    ))
                })?;
                let saved = Self::from_row(&row)?;
                saved.after_update(exec).await?;
                return Ok(saved);
            }
            let mut rows = qb.update_returning_rows(&pairs).await?;
            let row = rows
                .pop()
                .ok_or_else(|| SyathirError::NotFound(format!("{} not found", Self::TABLE)))?;
            let saved = Self::from_row(&row)?;
            saved.after_update(exec).await?;
            return Ok(saved);
        }

        self.before_create(exec).await?;
        let mut pairs: Vec<(&str, Value)> = self.insert_fields().into_iter().collect();
        enforce_write_scopes_dyn(exec, Self::SCOPE_COLS, Self::TABLE, &mut pairs)?;
        if !pairs.iter().any(|(c, _)| *c == Self::PK) {
            pairs.insert(0, (Self::PK, pk));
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
        match create_with_pg_tx_savepoint::<Self, _>(exec, &all_fields).await {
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
        match create_with_pg_tx_savepoint::<Self, _>(exec, &all_fields).await {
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

    /// Verifies at startup or in tests that `Self::TABLE` and all columns in
    /// `Self::select_columns_for_backend(...)` exist in the connected database.
    ///
    /// Executes a zero-row `SELECT <cols> FROM <table> WHERE 1 = 0` probe so schema
    /// drift between Rust `#[derive(Record)]` structs and SQL migrations fails fast.
    async fn verify_schema<E: DbExec>(exec: &E) -> Result<()> {
        use crate::driver::ConnectionTrait as _;
        let conn = exec.as_query_conn();
        let backend = conn.backend();
        let select_list = if !Self::COLUMNS.is_empty() {
            let mut validated = Vec::with_capacity(Self::COLUMNS.len());
            for col in Self::COLUMNS {
                validated.push(crate::validate_sql_ident(col)?);
            }
            validated.join(", ")
        } else {
            let cols = Self::select_cols_for_backend(backend.into());
            if cols.is_empty() {
                "*".to_string()
            } else {
                cols.join(", ")
            }
        };
        let table = crate::validate_sql_ident(Self::TABLE)?;
        let sql = format!("SELECT {select_list} FROM {table} WHERE 1 = 0");
        let stmt = crate::driver::Statement::from_string(backend, sql);
        match conn {
            crate::query_builder::QueryConn::Db(c) => c.query_all(stmt).await,
            crate::query_builder::QueryConn::Tx(t) => t.query_all(stmt).await,
            crate::query_builder::QueryConn::Replicated(r) => {
                r.primary().conn.query_all(stmt).await
            }
        }
        .map_err(|e| {
            SyathirError::Database(format!(
                "Schema verification failed for Record '{}' (table '{}'): {e}",
                std::any::type_name::<Self>(),
                Self::TABLE
            ))
        })?;
        Ok(())
    }
}

mod column;
pub mod eager;
mod model_query;
pub mod pivot;
mod support;
pub use column::{Column, CompatibleParam};
pub use eager::{resolve_eager_relations, EagerSchema, RelationKind, RelationSpec};
pub use model_query::ModelQuery;
pub use pivot::{Pivot, SyncReport};
pub(crate) use support::now_timestamp_param;
pub use support::{
    preload_belongs_to, preload_has_many, preload_many_to_many, preload_morph_many, FromRow,
    FromRowValue,
};
