use std::collections::{HashMap, HashSet};

use serde_json::{Map, Value as JsonValue};
use syathir_core::{Result, SyathirError};

use crate::driver::{QueryResult, Value};
use crate::query_builder::{DbExec, QueryBuilder};
use crate::validate_sql_ident;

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

#[derive(Debug, Clone)]
pub struct RelationSpec {
    pub owner_table: String,
    pub name: String,
    pub target_table: String,
    pub kind: RelationKind,
}

#[derive(Debug, Clone, Default)]
pub struct EagerSchema {
    relations: HashMap<(String, String), RelationSpec>,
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

    #[allow(clippy::too_many_arguments)]
    pub fn many_to_many(
        mut self,
        owner_table: impl Into<String>,
        name: impl Into<String>,
        target_table: impl Into<String>,
        pivot_table: impl Into<String>,
        self_fk: impl Into<String>,
        target_fk: impl Into<String>,
        target_pk: impl Into<String>,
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
                kind: RelationKind::ManyToMany {
                    target_table: t,
                    pivot_table: pivot_table.into(),
                    self_fk: self_fk.into(),
                    target_fk: target_fk.into(),
                    target_pk: target_pk.into(),
                    owner_col: owner_col.into(),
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
}

fn col_to_param_and_key(row: &QueryResult, col: &str) -> Option<(Value, String)> {
    if let Ok(v) = row.try_get::<i64>("", col) {
        return Some((Value::BigInt(Some(v)), format!("i:{v}")));
    }
    if let Ok(v) = row.try_get::<i32>("", col) {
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
        let val = if let Ok(v) = row.try_get::<Option<i64>>("", &col) {
            match v {
                Some(n) => JsonValue::from(n),
                None => JsonValue::Null,
            }
        } else if let Ok(v) = row.try_get::<Option<f64>>("", &col) {
            match v {
                Some(n) => JsonValue::from(n),
                None => JsonValue::Null,
            }
        } else if let Ok(v) = row.try_get::<Option<bool>>("", &col) {
            match v {
                Some(b) => JsonValue::from(b),
                None => JsonValue::Null,
            }
        } else if let Ok(v) = row.try_get::<Option<String>>("", &col) {
            match v {
                Some(s) => JsonValue::from(s),
                None => JsonValue::Null,
            }
        } else {
            JsonValue::Null
        };
        map.insert(col, val);
    }
    JsonValue::Object(map)
}

#[derive(Default)]
struct EagerTree {
    children: HashMap<String, EagerTree>,
}

impl EagerTree {
    fn insert_path(&mut self, path: &str) {
        let mut node = self;
        for part in path.split('.').map(str::trim).filter(|s| !s.is_empty()) {
            node = node.children.entry(part.to_string()).or_default();
        }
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
        tree.insert_path(rel);
    }
    resolve_level(exec, schema, root_table, &root_rows, &tree).await
}

fn resolve_level<'a, E: DbExec>(
    exec: &'a E,
    schema: &'a EagerSchema,
    owner_table: &'a str,
    owner_rows: &'a [QueryResult],
    tree: &'a EagerTree,
) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<Vec<JsonValue>>> + Send + 'a>> {
    Box::pin(async move {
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
                    let mut seen = HashSet::new();
                    let mut ids = Vec::new();
                    let mut owner_keys = Vec::with_capacity(owner_rows.len());
                    for row in owner_rows {
                        if let Some((val, key)) = col_to_param_and_key(row, owner_col) {
                            if seen.insert(key.clone()) {
                                ids.push(val);
                            }
                            owner_keys.push(Some(key));
                        } else {
                            owner_keys.push(None);
                        }
                    }

                    let child_rows = if ids.is_empty() {
                        Vec::new()
                    } else {
                        QueryBuilder::new_conn(exec.as_query_conn(), tt)
                            .where_in(fk, ids)
                            .rows()
                            .await?
                    };
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree).await?;
                    let mut grouped: HashMap<String, Vec<JsonValue>> = HashMap::new();
                    for (cr, cj) in child_rows.iter().zip(child_json.into_iter()) {
                        if let Some((_, key)) = col_to_param_and_key(cr, fk) {
                            grouped.entry(key).or_default().push(cj);
                        }
                    }
                    for (idx, jr) in json_rows.iter_mut().enumerate() {
                        let list = owner_keys[idx]
                            .as_ref()
                            .and_then(|k| grouped.get(k).cloned())
                            .unwrap_or_default();
                        if let JsonValue::Object(ref mut m) = jr {
                            m.insert(rel_name.clone(), JsonValue::Array(list));
                        }
                    }
                }
                RelationKind::HasOne {
                    target_table,
                    fk_col,
                    owner_col,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let fk = validate_sql_ident(fk_col)?;
                    let mut seen = HashSet::new();
                    let mut ids = Vec::new();
                    let mut owner_keys = Vec::with_capacity(owner_rows.len());
                    for row in owner_rows {
                        if let Some((val, key)) = col_to_param_and_key(row, owner_col) {
                            if seen.insert(key.clone()) {
                                ids.push(val);
                            }
                            owner_keys.push(Some(key));
                        } else {
                            owner_keys.push(None);
                        }
                    }
                    let child_rows = if ids.is_empty() {
                        Vec::new()
                    } else {
                        QueryBuilder::new_conn(exec.as_query_conn(), tt)
                            .where_in(fk, ids)
                            .rows()
                            .await?
                    };
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree).await?;
                    let mut by_owner: HashMap<String, JsonValue> = HashMap::new();
                    for (cr, cj) in child_rows.iter().zip(child_json.into_iter()) {
                        if let Some((_, key)) = col_to_param_and_key(cr, fk) {
                            by_owner.entry(key).or_insert(cj);
                        }
                    }
                    for (idx, jr) in json_rows.iter_mut().enumerate() {
                        let item = owner_keys[idx]
                            .as_ref()
                            .and_then(|k| by_owner.get(k).cloned())
                            .unwrap_or(JsonValue::Null);
                        if let JsonValue::Object(ref mut m) = jr {
                            m.insert(rel_name.clone(), item);
                        }
                    }
                }
                RelationKind::BelongsTo {
                    target_table,
                    fk_col,
                    target_pk,
                } => {
                    let tt = validate_sql_ident(target_table)?;
                    let tp = validate_sql_ident(target_pk)?;
                    let mut seen = HashSet::new();
                    let mut ids = Vec::new();
                    let mut fk_keys = Vec::with_capacity(owner_rows.len());
                    for row in owner_rows {
                        if let Some((val, key)) = col_to_param_and_key(row, fk_col) {
                            if seen.insert(key.clone()) {
                                ids.push(val);
                            }
                            fk_keys.push(Some(key));
                        } else {
                            fk_keys.push(None);
                        }
                    }
                    let parent_rows = if ids.is_empty() {
                        Vec::new()
                    } else {
                        QueryBuilder::new_conn(exec.as_query_conn(), tt)
                            .where_in(tp, ids)
                            .rows()
                            .await?
                    };
                    let parent_json =
                        resolve_level(exec, schema, tt, &parent_rows, sub_tree).await?;
                    let mut by_pk: HashMap<String, JsonValue> = HashMap::new();
                    for (pr, pj) in parent_rows.iter().zip(parent_json.into_iter()) {
                        if let Some((_, key)) = col_to_param_and_key(pr, tp) {
                            by_pk.insert(key, pj);
                        }
                    }
                    for (idx, jr) in json_rows.iter_mut().enumerate() {
                        let parent = fk_keys[idx]
                            .as_ref()
                            .and_then(|k| by_pk.get(k).cloned())
                            .unwrap_or(JsonValue::Null);
                        if let JsonValue::Object(ref mut m) = jr {
                            m.insert(rel_name.clone(), parent);
                        }
                    }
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
                    let mut seen = HashSet::new();
                    let mut ids = Vec::new();
                    let mut owner_keys = Vec::with_capacity(owner_rows.len());
                    for row in owner_rows {
                        if let Some((val, key)) = col_to_param_and_key(row, owner_col) {
                            if seen.insert(key.clone()) {
                                ids.push(val);
                            }
                            owner_keys.push(Some(key));
                        } else {
                            owner_keys.push(None);
                        }
                    }
                    let child_rows = if ids.is_empty() {
                        Vec::new()
                    } else {
                        let target_star = format!("{tt}.*");
                        let owner_alias = format!("{pt}.{sfk} AS __syathir_pivot_owner_id");
                        let target_pk_expr = format!("{tt}.{tpk}");
                        let pivot_target_expr = format!("{pt}.{tfk}");
                        let pivot_self_expr = format!("{pt}.{sfk}");
                        QueryBuilder::new_conn(exec.as_query_conn(), tt)
                            .select(&[&target_star, &owner_alias])
                            .join(pt, &target_pk_expr, &pivot_target_expr)
                            .where_in(&pivot_self_expr, ids)
                            .rows()
                            .await?
                    };
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree).await?;
                    let mut grouped: HashMap<String, Vec<JsonValue>> = HashMap::new();
                    for (cr, cj) in child_rows.iter().zip(child_json.into_iter()) {
                        if let Some((_, key)) = col_to_param_and_key(cr, "__syathir_pivot_owner_id") {
                            grouped.entry(key).or_default().push(cj);
                        }
                    }
                    for (idx, jr) in json_rows.iter_mut().enumerate() {
                        let list = owner_keys[idx]
                            .as_ref()
                            .and_then(|k| grouped.get(k).cloned())
                            .unwrap_or_default();
                        if let JsonValue::Object(ref mut m) = jr {
                            m.insert(rel_name.clone(), JsonValue::Array(list));
                        }
                    }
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
                    let mut seen = HashSet::new();
                    let mut ids = Vec::new();
                    let mut owner_keys = Vec::with_capacity(owner_rows.len());
                    for row in owner_rows {
                        if let Some((val, key)) = col_to_param_and_key(row, owner_col) {
                            if seen.insert(key.clone()) {
                                ids.push(val);
                            }
                            owner_keys.push(Some(key));
                        } else {
                            owner_keys.push(None);
                        }
                    }
                    let child_rows = if ids.is_empty() {
                        Vec::new()
                    } else {
                        QueryBuilder::new_conn(exec.as_query_conn(), tt)
                            .where_eq(&type_col, parent_type.clone())
                            .where_in(&id_col, ids)
                            .rows()
                            .await?
                    };
                    let child_json =
                        resolve_level(exec, schema, tt, &child_rows, sub_tree).await?;
                    let mut grouped: HashMap<String, Vec<JsonValue>> = HashMap::new();
                    for (cr, cj) in child_rows.iter().zip(child_json.into_iter()) {
                        if let Some((_, key)) = col_to_param_and_key(cr, &id_col) {
                            grouped.entry(key).or_default().push(cj);
                        }
                    }
                    for (idx, jr) in json_rows.iter_mut().enumerate() {
                        let list = owner_keys[idx]
                            .as_ref()
                            .and_then(|k| grouped.get(k).cloned())
                            .unwrap_or_default();
                        if let JsonValue::Object(ref mut m) = jr {
                            m.insert(rel_name.clone(), JsonValue::Array(list));
                        }
                    }
                }
            }
        }

        Ok(json_rows)
    })
}
