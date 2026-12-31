use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value as JsonValue};
use syathir_core::{Result, SyathirError};

use crate::driver::{QueryResult, Value};
use crate::query_builder::{DbExec, QueryBuilder};
use crate::validate_sql_ident;

/// Variants representing `RelationKind` in eager.
#[derive(Debug, Clone)]
pub enum RelationKind {
    HasMany {
        target_table: String,
        fk_col: String,
        owner_col: String,
    },
    HasOne {
        target_table: String,
        fk_col: String,
        owner_col: String,
    },
    BelongsTo {
        target_table: String,
        fk_col: String,
        target_pk: String,
    },
    ManyToMany {
        target_table: String,
        pivot_table: String,
        self_fk: String,
        target_fk: String,
        target_pk: String,
        owner_col: String,
    },
    MorphMany {
        target_table: String,
        morph_prefix: String,
        parent_type: String,
        owner_col: String,
    },
}

/// `RelationSpec` type for eager.
#[derive(Debug, Clone)]
pub struct RelationSpec {
    pub owner_table: String,
    pub name: String,
    pub target_table: String,
    pub kind: RelationKind,
}

/// `EagerSchema` type for eager.
#[derive(Debug, Clone, Default)]
pub struct EagerSchema {
    relations: HashMap<(String, String), RelationSpec>,
    soft_deletes: HashMap<String, String>,
    table_scopes: HashMap<String, Vec<(String, Value)>>,
    dynamic_scopes: HashMap<String, Vec<(String, String)>>,
    unscoped_tables: HashSet<String>,
}

impl EagerSchema {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn has_many(
        mut self,
        owner_table: impl Into<String>,
        name: impl Into<String>,
        target_table: impl Into<String>,
        fk_col: impl Into<String>,
        owner_col: impl Into<String>,
    ) -> Self {
        let o = owner_table.into();
        let n = name.into();
        let t = target_table.into();
        self.relations.insert(
            (o.clone(), n.clone()),
            RelationSpec {
                owner_table: o,
                name: n,
                target_table: t.clone(),
                kind: RelationKind::HasMany {
                    target_table: t,
                    fk_col: fk_col.into(),
                    owner_col: owner_col.into(),
                },
            },
        );
        self
    }

    pub fn has_one(
        mut self,
        owner_table: impl Into<String>,
        name: impl Into<String>,
        target_table: impl Into<String>,
        fk_col: impl Into<String>,
        owner_col: impl Into<String>,
    ) -> Self {
        let o = owner_table.into();
        let n = name.into();
        let t = target_table.into();
        self.relations.insert(
            (o.clone(), n.clone()),
            RelationSpec {
                owner_table: o,
                name: n,
                target_table: t.clone(),
                kind: RelationKind::HasOne {
                    target_table: t,
                    fk_col: fk_col.into(),
                    owner_col: owner_col.into(),
                },
            },
        );
        self
    }

    pub fn belongs_to(
        mut self,
        owner_table: impl Into<String>,
        name: impl Into<String>,
        target_table: impl Into<String>,
        fk_col: impl Into<String>,
        target_pk: impl Into<String>,
    ) -> Self {
        let o = owner_table.into();
        let n = name.into();
        let t = target_table.into();
        self.relations.insert(
            (o.clone(), n.clone()),
            RelationSpec {
                owner_table: o,
                name: n,
                target_table: t.clone(),
                kind: RelationKind::BelongsTo {
                    target_table: t,
                    fk_col: fk_col.into(),
                    target_pk: target_pk.into(),
                },
            },
        );
        self
    }
}

/// Configuration options for `ManyToManyConfig` in eager.
#[derive(Debug, Clone)]
pub struct ManyToManyConfig {
    pub owner_table: String,
    pub name: String,
    pub target_table: String,
    pub pivot_table: String,
    pub self_fk: String,
    pub target_fk: String,
    pub target_pk: String,
    pub owner_col: String,
}

impl EagerSchema {
    pub fn many_to_many(mut self, cfg: ManyToManyConfig) -> Self {
        let o = cfg.owner_table;
        let n = cfg.name;
        let t = cfg.target_table;
        self.relations.insert(
            (o.clone(), n.clone()),
            RelationSpec {
                owner_table: o,
                name: n,
                target_table: t.clone(),
                kind: RelationKind::ManyToMany {
                    target_table: t,
                    pivot_table: cfg.pivot_table,
                    self_fk: cfg.self_fk,
                    target_fk: cfg.target_fk,
                    target_pk: cfg.target_pk,
                    owner_col: cfg.owner_col,
                },
            },
        );
        self
    }

    pub fn morph_many(
        mut self,
        owner_table: impl Into<String>,
        name: impl Into<String>,
        target_table: impl Into<String>,
        morph_prefix: impl Into<String>,
        owner_col: impl Into<String>,
    ) -> Self {
        let o = owner_table.into();
        let n = name.into();
        let t = target_table.into();
        self.relations.insert(
            (o.clone(), n.clone()),
            RelationSpec {
                owner_table: o.clone(),
                name: n,
                target_table: t.clone(),
                kind: RelationKind::MorphMany {
                    target_table: t,
                    morph_prefix: morph_prefix.into(),
                    parent_type: o,
                    owner_col: owner_col.into(),
                },
            },
        );
        self
    }

    pub fn get(&self, owner_table: &str, rel_name: &str) -> Option<&RelationSpec> {
        self.relations
            .get(&(owner_table.to_string(), rel_name.to_string()))
    }

    /// Excludes soft-deleted rows (`<col> IS NULL`) whenever `table` is eager-loaded.
    pub fn with_soft_delete(
        mut self,
        table: impl Into<String>,
        deleted_at_col: impl Into<String>,
    ) -> Self {
        self.soft_deletes
            .insert(table.into(), deleted_at_col.into());
        self
    }

    /// Excludes soft-deleted rows (`deleted_at IS NULL`) whenever `table` is eager-loaded.
    pub fn with_soft_delete_default(self, table: impl Into<String>) -> Self {
        self.with_soft_delete(table, "deleted_at")
    }

    /// Applies a fixed equality scope (e.g. `tenant_id = ?`) whenever `table` is eager-loaded.
    pub fn with_scope(
        mut self,
        table: impl Into<String>,
        col: impl Into<String>,
        val: impl Into<Value>,
    ) -> Self {
        self.table_scopes
            .entry(table.into())
            .or_default()
            .push((col.into(), val.into()));
        self
    }

    /// Requires and applies an active `ScopedDb`/`ScopedTx` scope (`scope_name` -> `col`)
    /// whenever `table` is eager-loaded (fail-closed `Forbidden` if the scope is missing on `exec`).
    pub fn with_dynamic_scope(
        mut self,
        table: impl Into<String>,
        scope_name: impl Into<String>,
        col: impl Into<String>,
    ) -> Self {
        self.dynamic_scopes
            .entry(table.into())
            .or_default()
            .push((scope_name.into(), col.into()));
        self
    }

    /// Shorthand for `with_dynamic_scope(table, "tenant", "tenant_id")`.
    pub fn with_tenant_scope(self, table: impl Into<String>) -> Self {
        self.with_dynamic_scope(table, "tenant", "tenant_id")
    }

    /// Explicitly opt `table` out of automatic `exec.active_scopes()` enforcement
    /// (for shared reference/lookup tables that do not carry tenant/isolation columns).
    pub fn without_auto_scope(mut self, table: impl Into<String>) -> Self {
        self.unscoped_tables.insert(table.into());
        self
    }

    fn apply_table_constraints<'a, E: DbExec>(
        &self,
        table: &str,
        mut qb: QueryBuilder<'a>,
        table_prefix: Option<&str>,
        exec: &E,
    ) -> Result<QueryBuilder<'a>> {
        if let Some(del_col) = self.soft_deletes.get(table) {
            let valid_col = validate_sql_ident(del_col)?;
            let expr = match table_prefix {
                Some(p) => format!("{p}.{valid_col}"),
                None => valid_col.to_string(),
            };
            qb = qb.where_null(&expr);
        }
        let mut explicitly_scoped_keys: Vec<String> = Vec::new();
        if let Some(scopes) = self.table_scopes.get(table) {
            for (col, val) in scopes {
                let valid_col = validate_sql_ident(col)?;
                let expr = match table_prefix {
                    Some(p) => format!("{p}.{valid_col}"),
                    None => valid_col.to_string(),
                };
                // Do not suppress mandatory `exec.active_scopes()` enforcement with static table scopes.
                qb = qb.where_eq(&expr, val.clone());
            }
        }
        let active_scopes = exec.active_scopes();
        if let Some(dscopes) = self.dynamic_scopes.get(table) {
            for (scope_name, col) in dscopes {
                let Some((matched_k, raw_val)) = active_scopes
                    .iter()
                    .find(|(k, _)| crate::scoped::scope_key_matches(k, scope_name))
                else {
                    return Err(SyathirError::Forbidden);
                };
                if raw_val.trim().is_empty() {
                    return Err(SyathirError::Forbidden);
                }
                let valid_col = validate_sql_ident(col)?;
                let expr = match table_prefix {
                    Some(p) => format!("{p}.{valid_col}"),
                    None => valid_col.to_string(),
                };
                let val = if exec.is_string_scope(matched_k) || exec.is_string_scope(col) {
                    Value::from(raw_val.trim().to_string())
                } else {
                    crate::scoped::parse_scope_value(raw_val)
                };
                qb = qb.where_eq(&expr, val);
                explicitly_scoped_keys.push(matched_k.clone());
                explicitly_scoped_keys.push(col.clone());
            }
        }
        if !active_scopes.is_empty() && !self.unscoped_tables.contains(table) {
            for (k, raw_val) in active_scopes {
                if explicitly_scoped_keys
                    .iter()
                    .any(|applied| crate::scoped::scope_key_matches(applied, k))
                {
                    continue;
                }
                if raw_val.trim().is_empty() {
                    return Err(SyathirError::Forbidden);
                }
                let col = if k.ends_with("_id") {
                    k.clone()
                } else {
                    format!("{k}_id")
                };
                let valid_col = validate_sql_ident(&col)?;
                let expr = match table_prefix {
                    Some(p) => format!("{p}.{valid_col}"),
                    None => valid_col.to_string(),
                };
                let val = if exec.is_string_scope(k) || exec.is_string_scope(&col) {
                    Value::from(raw_val.trim().to_string())
                } else {
                    crate::scoped::parse_scope_value(raw_val)
                };
                qb = qb.where_eq(&expr, val);
            }
        }
        Ok(qb)
    }
}

fn col_to_param_and_key(row: &QueryResult, col: &str) -> Option<(Value, String)> {
    if row.is_null(col) {
        return None;
    }
    if let Some(ty) = row.column_type_name(col).map(|t| t.to_ascii_uppercase()) {
        if ty == "UUID" {
            if let Ok(u) = row.try_get::<uuid::Uuid>("", col) {
                return Some((Value::Uuid(Some(u)), format!("u:{u}")));
            }
        }
        let is_text = matches!(
            ty.as_str(),
            "TEXT"
                | "VARCHAR"
                | "CHAR"
                | "BPCHAR"
                | "NVARCHAR"
                | "NCHAR"
                | "CLOB"
                | "TINYTEXT"
                | "MEDIUMTEXT"
                | "LONGTEXT"
                | "NAME"
                | "CITEXT"
                | "ENUM"
                | "SET"
        ) || ty.starts_with("VARCHAR(")
            || ty.starts_with("CHAR(")
            || ty.contains("TEXT");
        if is_text {
            if let Ok(s) = row.try_get::<String>("", col) {
                return Some((Value::String(Some(Box::new(s.clone()))), format!("s:{s}")));
            }
        }
    }
    if let Ok(v) = row.try_get::<i64>("", col) {
        if let Ok(s) = row.try_get::<String>("", col) {
            if s != v.to_string() {
                return Some((Value::String(Some(Box::new(s.clone()))), format!("s:{s}")));
            }
        }
        return Some((Value::BigInt(Some(v)), format!("i:{v}")));
    }
    if let Ok(v) = row.try_get::<i32>("", col) {
        if let Ok(s) = row.try_get::<String>("", col) {
            if s != v.to_string() {
                return Some((Value::String(Some(Box::new(s.clone()))), format!("s:{s}")));
            }
        }
        return Some((Value::BigInt(Some(i64::from(v))), format!("i:{v}")));
    }
    if let Ok(v) = row.try_get::<String>("", col) {
        return Some((Value::String(Some(Box::new(v.clone()))), format!("s:{v}")));
    }
    None
}

fn row_to_json_map(row: &QueryResult) -> JsonValue {
    let mut map = Map::new();
    for col in row.column_names() {
        if col.starts_with("__syathir_pivot_") {
            continue;
        }
        if row.is_null(&col) {
            map.insert(col, JsonValue::Null);
            continue;
        }
        let type_upper = row.column_type_name(&col).map(|t| t.to_ascii_uppercase());
        let is_bool_col = type_upper
            .as_deref()
            .is_some_and(|up| matches!(up, "BOOL" | "BOOLEAN" | "TINYINT(1)"));
        let is_json_col = type_upper
            .as_deref()
            .is_some_and(|up| matches!(up, "JSON" | "JSONB"));
        let is_text_col = type_upper.as_deref().is_some_and(|up| {
            matches!(
                up,
                "TEXT"
                    | "VARCHAR"
                    | "CHAR"
                    | "BPCHAR"
                    | "NVARCHAR"
                    | "NCHAR"
                    | "CLOB"
                    | "TINYTEXT"
                    | "MEDIUMTEXT"
                    | "LONGTEXT"
                    | "NAME"
                    | "UUID"
                    | "CITEXT"
                    | "ENUM"
                    | "SET"
            ) || up.starts_with("VARCHAR(")
                || up.starts_with("CHAR(")
                || up.contains("TEXT")
        });
        let val = if is_bool_col {
            if let Ok(Some(b)) = row.try_get::<Option<bool>>("", &col) {
                JsonValue::from(b)
            } else if let Ok(Some(n)) = row.try_get::<Option<i64>>("", &col) {
                JsonValue::from(n != 0)
            } else {
                JsonValue::Null
            }
        } else if is_json_col {
            if let Ok(Some(j)) = row.try_get::<Option<JsonValue>>("", &col) {
                j
            } else if let Ok(Some(s)) = row.try_get::<Option<String>>("", &col) {
                JsonValue::from(s)
            } else {
                JsonValue::Null
            }
        } else if is_text_col {
            if let Ok(Some(s)) = row.try_get::<Option<String>>("", &col) {
                JsonValue::from(s)
            } else {
                JsonValue::Null
            }
        } else if let Ok(Some(n)) = row.try_get::<Option<i64>>("", &col) {
            if let Ok(Some(s)) = row.try_get::<Option<String>>("", &col) {
                if s != n.to_string() {
                    JsonValue::from(s)
                } else {
                    JsonValue::from(n)
                }
            } else {
                JsonValue::from(n)
            }
        } else if let Ok(Some(n)) = row.try_get::<Option<f64>>("", &col) {
            if let Ok(Some(s)) = row.try_get::<Option<String>>("", &col) {
                if s.starts_with('0') && !s.starts_with("0.") && s != "0" {
                    JsonValue::from(s)
                } else {
                    JsonValue::from(n)
                }
            } else {
                JsonValue::from(n)
            }
        } else if let Ok(Some(b)) = row.try_get::<Option<bool>>("", &col) {
            JsonValue::from(b)
        } else if let Ok(Some(dt)) = row.try_get::<Option<chrono::DateTime<chrono::Utc>>>("", &col)
        {
            JsonValue::from(dt.to_rfc3339())
        } else if let Ok(Some(dt)) = row.try_get::<Option<chrono::NaiveDateTime>>("", &col) {
            JsonValue::from(dt.to_string())
        } else if let Ok(Some(d)) = row.try_get::<Option<chrono::NaiveDate>>("", &col) {
            JsonValue::from(d.to_string())
        } else if let Ok(Some(s)) = row.try_get::<Option<String>>("", &col) {
            JsonValue::from(s)
        } else if let Ok(Some(j)) = row.try_get::<Option<JsonValue>>("", &col) {
            j
        } else {
            JsonValue::Null
        };
        map.insert(col, val);
    }
    JsonValue::Object(map)
}

/// Maximum nesting depth allowed for eager-loaded relation paths (guards against
/// stack/query amplification from deeply nested relation graphs).
pub const MAX_EAGER_DEPTH: usize = 16;

#[derive(Default)]
struct EagerTree {
    children: HashMap<String, Self>,
}

impl EagerTree {
    fn insert_path(&mut self, path: &str) -> Result<()> {
        let mut node = self;
        let mut depth = 0usize;
        for part in path.split('.').map(str::trim).filter(|s| !s.is_empty()) {
            depth += 1;
            if depth > MAX_EAGER_DEPTH {
                return Err(SyathirError::Validation(format!(
                    "Eager loading depth exceeds maximum of {MAX_EAGER_DEPTH}"
                )));
            }
            node = node.children.entry(part.to_string()).or_default();
        }
        Ok(())
    }
}

pub async fn resolve_eager_relations<E: DbExec>(
    exec: &E,
    schema: &EagerSchema,
    root_table: &str,
    root_rows: Vec<QueryResult>,
    relations: &[String],
) -> Result<Vec<JsonValue>> {
    let mut tree = EagerTree::default();
    for rel in relations {
        tree.insert_path(rel)?;
    }
    resolve_level(exec, schema, root_table, &root_rows, &tree, 0).await
}

fn collect_distinct_keys(
    rows: &[QueryResult],
    col: &str,
) -> (Vec<crate::ParamValue>, Vec<Option<String>>) {
    let mut seen = HashSet::new();
    let mut ids = Vec::new();
    let mut keys = Vec::with_capacity(rows.len());
    for row in rows {
        if let Some((val, key)) = col_to_param_and_key(row, col) {
            if seen.insert(key.clone()) {
                ids.push(val);
            }
            keys.push(Some(key));
        } else {
            keys.push(None);
        }
    }
    (ids, keys)
}

fn attach_grouped_lists(
    json_rows: &mut [JsonValue],
    owner_keys: &[Option<String>],
    child_rows: &[QueryResult],
    child_json: Vec<JsonValue>,
    key_col: &str,
    rel_name: &str,
) {
    let mut grouped: HashMap<String, Vec<JsonValue>> = HashMap::new();
    for (cr, cj) in child_rows.iter().zip(child_json) {
        if let Some((_, key)) = col_to_param_and_key(cr, key_col) {
            grouped.entry(key).or_default().push(cj);
        }
    }
    for (idx, jr) in json_rows.iter_mut().enumerate() {
        let list = owner_keys[idx]
            .as_ref()
            .and_then(|k| grouped.get(k).cloned())
            .unwrap_or_default();
        if let JsonValue::Object(ref mut m) = jr {
            m.insert(rel_name.to_string(), JsonValue::Array(list));
        }
    }
}

fn attach_single_items(
    json_rows: &mut [JsonValue],
    owner_keys: &[Option<String>],
    child_rows: &[QueryResult],
    child_json: Vec<JsonValue>,
    key_col: &str,
    rel_name: &str,
    keep_first: bool,
) {
    let mut by_key: HashMap<String, JsonValue> = HashMap::new();
    for (cr, cj) in child_rows.iter().zip(child_json) {
        if let Some((_, key)) = col_to_param_and_key(cr, key_col) {
            if keep_first {
                by_key.entry(key).or_insert(cj);
            } else {
                by_key.insert(key, cj);
            }
        }
    }
    for (idx, jr) in json_rows.iter_mut().enumerate() {
        let item = owner_keys[idx]
            .as_ref()
            .and_then(|k| by_key.get(k).cloned())
            .unwrap_or(JsonValue::Null);
        if let JsonValue::Object(ref mut m) = jr {
            m.insert(rel_name.to_string(), item);
        }
    }
}

async fn fetch_rows_by_in_chunks<E: DbExec>(
    exec: &E,
    schema: &EagerSchema,
    target_table: &str,
    filter_col: &str,
    ids: &[crate::ParamValue],
) -> Result<Vec<QueryResult>> {
    let mut rows = Vec::new();
    for chunk in ids.chunks(500) {
        let qb = QueryBuilder::new_conn(exec.as_query_conn(), target_table)
            .where_in(filter_col, chunk.to_vec());
        let mut batch = schema
            .apply_table_constraints(target_table, qb, None, exec)?
            .rows()
            .await?;
        rows.append(&mut batch);
    }
    Ok(rows)
}

fn resolve_level<'a, E: DbExec>(
    exec: &'a E,
    schema: &'a EagerSchema,
    owner_table: &'a str,
    owner_rows: &'a [QueryResult],
    tree: &'a EagerTree,
    depth: usize,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<JsonValue>>> + Send + 'a>> {
    Box::pin(async move {
        if depth > MAX_EAGER_DEPTH {
            return Err(SyathirError::Validation(format!(
                "Eager loading depth exceeds maximum of {MAX_EAGER_DEPTH}"
            )));
        }
        if owner_rows.is_empty() {
            return Ok(Vec::new());
        }
        let mut json_rows: Vec<JsonValue> = owner_rows.iter().map(row_to_json_map).collect();

        for (rel_name, sub_tree) in &tree.children {
            let spec = schema.get(owner_table, rel_name).ok_or_else(|| {
                SyathirError::Validation(format!(
                    "Unknown eager relation '{rel_name}' on table '{owner_table}'"
                ))
            })?;

            match &spec.kind {
                RelationKind::HasMany {
                    target_table,
                    fk_col,
                    owner_col,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let fk = validate_sql_ident(fk_col)?;
                    let (ids, owner_keys) = collect_distinct_keys(owner_rows, owner_col);
                    let child_rows = fetch_rows_by_in_chunks(exec, schema, tt, fk, &ids).await?;
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree, depth + 1).await?;
                    attach_grouped_lists(
                        &mut json_rows,
                        &owner_keys,
                        &child_rows,
                        child_json,
                        fk,
                        rel_name,
                    );
                }
                RelationKind::HasOne {
                    target_table,
                    fk_col,
                    owner_col,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let fk = validate_sql_ident(fk_col)?;
                    let (ids, owner_keys) = collect_distinct_keys(owner_rows, owner_col);
                    let child_rows = fetch_rows_by_in_chunks(exec, schema, tt, fk, &ids).await?;
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree, depth + 1).await?;
                    attach_single_items(
                        &mut json_rows,
                        &owner_keys,
                        &child_rows,
                        child_json,
                        fk,
                        rel_name,
                        true,
                    );
                }
                RelationKind::BelongsTo {
                    target_table,
                    fk_col,
                    target_pk,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let tp = validate_sql_ident(target_pk)?;
                    let (ids, fk_keys) = collect_distinct_keys(owner_rows, fk_col);
                    let parent_rows = fetch_rows_by_in_chunks(exec, schema, tt, tp, &ids).await?;
                    let parent_json =
                        resolve_level(exec, schema, tt, &parent_rows, sub_tree, depth + 1).await?;
                    attach_single_items(
                        &mut json_rows,
                        &fk_keys,
                        &parent_rows,
                        parent_json,
                        tp,
                        rel_name,
                        false,
                    );
                }
                RelationKind::ManyToMany {
                    target_table,
                    pivot_table,
                    self_fk,
                    target_fk,
                    target_pk,
                    owner_col,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let pt = validate_sql_ident(pivot_table)?;
                    let sfk = validate_sql_ident(self_fk)?;
                    let tfk = validate_sql_ident(target_fk)?;
                    let tpk = validate_sql_ident(target_pk)?;
                    let (ids, owner_keys) = collect_distinct_keys(owner_rows, owner_col);
                    let mut child_rows = Vec::new();
                    if !ids.is_empty() {
                        let target_star = format!("{tt}.*");
                        let owner_alias = format!("{pt}.{sfk} AS __syathir_pivot_owner_id");
                        let target_pk_expr = format!("{tt}.{tpk}");
                        let pivot_target_expr = format!("{pt}.{tfk}");
                        let pivot_self_expr = format!("{pt}.{sfk}");
                        for chunk in ids.chunks(500) {
                            let qb = QueryBuilder::new_conn(exec.as_query_conn(), tt)
                                .select(&[&target_star, &owner_alias])
                                .join(pt, &target_pk_expr, &pivot_target_expr)
                                .where_in(&pivot_self_expr, chunk.to_vec());
                            let qb = schema.apply_table_constraints(tt, qb, Some(tt), exec)?;
                            let mut batch = schema
                                .apply_table_constraints(pt, qb, Some(pt), exec)?
                                .rows()
                                .await?;
                            child_rows.append(&mut batch);
                        }
                    }
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree, depth + 1).await?;
                    attach_grouped_lists(
                        &mut json_rows,
                        &owner_keys,
                        &child_rows,
                        child_json,
                        "__syathir_pivot_owner_id",
                        rel_name,
                    );
                }
                RelationKind::MorphMany {
                    target_table,
                    morph_prefix,
                    parent_type,
                    owner_col,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let mp = validate_sql_ident(morph_prefix)?;
                    let type_col = format!("{mp}_type");
                    let id_col = format!("{mp}_id");
                    let (ids, owner_keys) = collect_distinct_keys(owner_rows, owner_col);
                    let mut child_rows = Vec::new();
                    for chunk in ids.chunks(500) {
                        let qb = QueryBuilder::new_conn(exec.as_query_conn(), tt)
                            .where_eq(&type_col, parent_type.clone())
                            .where_in(&id_col, chunk.to_vec());
                        let mut batch = schema
                            .apply_table_constraints(tt, qb, None, exec)?
                            .rows()
                            .await?;
                        child_rows.append(&mut batch);
                    }
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree, depth + 1).await?;
                    attach_grouped_lists(
                        &mut json_rows,
                        &owner_keys,
                        &child_rows,
                        child_json,
                        &id_col,
                        rel_name,
                    );
                }
            }
        }

        Ok(json_rows)
    })
}

#[cfg(all(test, feature = "sqlite"))]
mod tests {
    use super::*;
    use crate::Db;

    #[tokio::test]
    async fn eager_schema_enforces_soft_delete_and_tenant_scope() {
        use crate::driver::ConnectionTrait;
        let db = Db::memory().await.unwrap();
        db.conn
            .execute_unprepared(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE posts (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, tenant_id INTEGER NOT NULL, title TEXT NOT NULL, deleted_at TEXT);
                 INSERT INTO users (id, name) VALUES (1, 'Alice');
                 INSERT INTO posts (id, user_id, tenant_id, title, deleted_at) VALUES
                   (10, 1, 7, 'Active T7', NULL),
                   (11, 1, 7, 'Deleted T7', '2026-01-01T00:00:00Z'),
                   (12, 1, 9, 'Active T9', NULL);",
            )
            .await
            .unwrap();

        let schema = EagerSchema::new()
            .has_many("users", "posts", "posts", "user_id", "id")
            .with_soft_delete_default("posts")
            .with_scope("posts", "tenant_id", 7i64);

        let roots = QueryBuilder::new(&db.conn, "users").rows().await.unwrap();
        let loaded = resolve_eager_relations(&db, &schema, "users", roots, &["posts".into()])
            .await
            .unwrap();
        assert_eq!(loaded.len(), 1);
        let posts = loaded[0]["posts"].as_array().unwrap();
        assert_eq!(posts.len(), 1);
        assert_eq!(posts[0]["title"], "Active T7");
    }

    #[tokio::test]
    async fn eager_schema_rejects_excessive_nesting_depth() {
        let db = Db::memory().await.unwrap();
        let schema = EagerSchema::new();
        let deep_path = (0..=MAX_EAGER_DEPTH)
            .map(|i| format!("r{i}"))
            .collect::<Vec<_>>()
            .join(".");
        let err = resolve_eager_relations(&db, &schema, "users", Vec::new(), &[deep_path])
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::Validation(_)));
    }

    #[tokio::test]
    async fn eager_schema_honors_string_scope_and_id_suffix_normalization() {
        use crate::driver::ConnectionTrait;
        let db = Db::memory().await.unwrap();
        db.conn
            .execute_unprepared(
                "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT NOT NULL);
                 CREATE TABLE notes (id INTEGER PRIMARY KEY, user_id INTEGER NOT NULL, tenant_id TEXT NOT NULL, body TEXT NOT NULL);
                 INSERT INTO users (id, name) VALUES (1, 'Alice');
                 INSERT INTO notes (id, user_id, tenant_id, body) VALUES
                   (10, 1, '42', 'Scoped note'),
                   (11, 1, '99', 'Other tenant');",
            )
            .await
            .unwrap();

        let scoped = db
            .scoped(&[("tenant_id", "42")])
            .unwrap()
            .with_string_scope("tenant_id", "42")
            .unwrap();

        let schema = EagerSchema::new()
            .has_many("users", "notes", "notes", "user_id", "id")
            .with_tenant_scope("notes");

        let roots = QueryBuilder::new(&db.conn, "users").rows().await.unwrap();
        let loaded = resolve_eager_relations(&scoped, &schema, "users", roots, &["notes".into()])
            .await
            .unwrap();
        let notes = loaded[0]["notes"].as_array().unwrap();
        assert_eq!(notes.len(), 1);
        assert_eq!(notes[0]["body"], "Scoped note");
    }
}
