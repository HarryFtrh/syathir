use std::collections::{HashMap, HashSet};
use std::hash::Hash;

use crate::driver::Value;
use syathir_core::{Result, SyathirError};

use crate::query_builder::{DbExec, QueryBuilder};
use crate::sql::IntoParam;

use super::{Record, Row};

/// Deserializes a complete database row into a typed Rust struct.
pub trait FromRow: Sized {
    fn from_row(row: &Row) -> Result<Self>;
}

/// Decodes a single named column from a database row into a Rust value.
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
        if let Ok(v) = row.try_get::<Self>("", col) {
            return Ok(v);
        }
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
        Self::parse_str(&s).map_err(|e| {
            SyathirError::Database(format!("Failed to parse UUID column `{col}` (`{s}`): {e}"))
        })
    }
}

impl FromRowValue for crate::Decimal {
    fn from_row_col(row: &Row, col: &str) -> Result<Self> {
        if let Ok(s) = row.try_get::<String>("", col) {
            return s.trim().parse::<Self>().map_err(|e| {
                SyathirError::Database(format!(
                    "Failed to parse Decimal column `{col}` (`{s}`): {e}"
                ))
            });
        }
        if let Ok(i) = row.try_get::<i64>("", col) {
            return Ok(Self::from(i));
        }
        if let Ok(f) = row.try_get::<f64>("", col) {
            return format!("{f}").parse::<Self>().map_err(|e| {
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
    let mut map: HashMap<K, Vec<C>> = HashMap::new();
    for chunk in unique.chunks(500) {
        let children = C::query(exec)
            .where_in(fk_col, chunk.to_vec())
            .get()
            .await?;
        for child in children {
            let key = child_fk(&child);
            map.entry(key).or_default().push(child);
        }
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
    let mut map: HashMap<K, P> = HashMap::with_capacity(unique.len());
    for chunk in unique.chunks(500) {
        let parents = P::query(exec).where_in(P::PK, chunk.to_vec()).get().await?;
        for parent in parents {
            let key = parent_pk(&parent);
            map.insert(key, parent);
        }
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

    let mut map: HashMap<K, Vec<T>> = HashMap::new();
    for chunk in unique.chunks(500) {
        let mut qb = QueryBuilder::new_conn(exec.as_query_conn(), T::TABLE)
            .select(&[&target_star, &owner_alias])
            .join(pivot_table, &target_pk, &pivot_target)
            .where_in(&pivot_self, chunk.to_vec());
        qb = bind_scopes_to_qb(exec, qb, T::SCOPE_COLS, T::TABLE, true);
        if let Some(sd_col) = T::SOFT_DELETE_COL {
            qb = qb.with_global_scope_null(&format!("{}.{sd_col}", T::TABLE));
        }
        let rows = qb.rows().await?;
        for row in &rows {
            let owner_key = K::from_row_col(row, "__syathir_pivot_owner_id")?;
            let item = T::from_row(row)?;
            map.entry(owner_key).or_default().push(item);
        }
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
    let mut map: HashMap<K, Vec<C>> = HashMap::new();
    for chunk in unique.chunks(500) {
        let children = C::query(exec)
            .where_eq(&type_col, parent_table.to_string())
            .where_in(&id_col, chunk.to_vec())
            .get()
            .await?;
        for child in children {
            let key = child_morph_id(&child);
            map.entry(key).or_default().push(child);
        }
    }
    Ok(map)
}

static UPSERT_SAVEPOINT_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

pub(super) async fn create_with_pg_tx_savepoint<R: Record, E: DbExec>(
    exec: &E,
    fields: &[(&str, Value)],
) -> Result<R> {
    use crate::driver::{ConnectionTrait, DatabaseBackend};
    if let crate::query_builder::QueryConn::Tx(tx) = exec.as_query_conn() {
        if tx.get_database_backend() == DatabaseBackend::Postgres {
            let sp = format!(
                "syathir_upsert_sp_{}",
                UPSERT_SAVEPOINT_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
            );
            tx.execute_unprepared(&format!("SAVEPOINT {sp}"))
                .await
                .map_err(|e| SyathirError::Database(e.to_string()))?;
            return match R::create(exec, fields).await {
                Ok(created) => {
                    tx.execute_unprepared(&format!("RELEASE SAVEPOINT {sp}"))
                        .await
                        .map_err(|e| SyathirError::Database(e.to_string()))?;
                    Ok(created)
                }
                Err(err) => {
                    let _ = tx
                        .execute_unprepared(&format!("ROLLBACK TO SAVEPOINT {sp}"))
                        .await;
                    let _ = tx
                        .execute_unprepared(&format!("RELEASE SAVEPOINT {sp}"))
                        .await;
                    Err(err)
                }
            };
        }
    }
    R::create(exec, fields).await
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

pub(super) fn resolve_scope_pairs<E: DbExec>(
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

pub(super) fn bind_scopes_to_qb<'a, E: DbExec>(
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

pub(super) fn is_unsaved_pk(v: &Value) -> bool {
    matches!(
        v,
        Value::BigInt(Some(0) | None)
            | Value::Int(Some(0) | None)
            | Value::SmallInt(Some(0) | None)
            | Value::TinyInt(Some(0) | None)
    ) || v.is_null()
}

fn is_empty_scope_placeholder(v: &Value) -> bool {
    matches!(
        v,
        Value::BigInt(Some(0) | None) | Value::Int(Some(0) | None)
    ) || matches!(v, Value::String(Some(s)) if s.is_empty())
        || matches!(v, Value::String(None))
}

pub(super) fn enforce_write_scopes_with_resolved(
    resolved: &[(&'static str, Value)],
    table: &str,
    pairs: &mut Vec<(&str, Value)>,
) -> Result<()> {
    for &(col_name, ref expected_val) in resolved {
        let mut matched_any = false;
        for (c, v) in pairs.iter_mut() {
            let unqualified = c.rsplit('.').next().unwrap_or(c).trim();
            if unqualified.eq_ignore_ascii_case(col_name) {
                matched_any = true;
                if is_empty_scope_placeholder(v) {
                    *v = expected_val.clone();
                } else if !crate::scoped::values_scope_equal(v, expected_val) {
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

pub(super) fn enforce_write_scopes_dyn<E: DbExec>(
    exec: &E,
    scope_cols: &[(&'static str, &'static str)],
    table: &str,
    pairs: &mut Vec<(&str, Value)>,
) -> Result<()> {
    let resolved = resolve_scope_pairs(exec, scope_cols, table)?;
    enforce_write_scopes_with_resolved(&resolved, table, pairs)
}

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
