use super::ast::Span;
use super::ir::{Field, Model, ResolvedDefault, ResolvedType, Schema};
use super::symbols::FieldId;
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaDiff {
    pub created_models: Vec<Model>,
    pub dropped_models: Vec<Model>,
    pub altered_models: Vec<ModelDiff>,
    pub all_models: Vec<Model>,
}

impl SchemaDiff {
    pub fn is_empty(&self) -> bool {
        self.created_models.is_empty()
            && self.dropped_models.is_empty()
            && self.altered_models.is_empty()
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct ModelDiff {
    pub model_name: String,
    pub old_model: Model,
    pub new_model: Model,
    pub added_fields: Vec<Field>,
    pub dropped_fields: Vec<Field>,
    pub altered_fields: Vec<FieldAlterDiff>,
    pub added_indexes: Vec<IndexDiff>,
    pub dropped_indexes: Vec<IndexDiff>,
    pub timestamps_changed: bool,
    pub soft_deletes_changed: bool,
    pub tenant_scoped_changed: Option<bool>,
    pub scope_fields_changed: bool,
    pub composite_uniques_changed: bool,
    pub composite_indexes_changed: bool,
    pub primary_keys_changed: bool,
    pub many_to_many_changed: bool,
}

impl ModelDiff {
    pub fn is_empty(&self) -> bool {
        self.added_fields.is_empty()
            && self.dropped_fields.is_empty()
            && self.altered_fields.is_empty()
            && self.added_indexes.is_empty()
            && self.dropped_indexes.is_empty()
            && !self.timestamps_changed
            && !self.soft_deletes_changed
            && self.tenant_scoped_changed.is_none()
            && !self.scope_fields_changed
            && !self.composite_uniques_changed
            && !self.composite_indexes_changed
            && !self.primary_keys_changed
            && !self.many_to_many_changed
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct FieldAlterDiff {
    pub old_field: Field,
    pub new_field: Field,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexDiff {
    pub column_name: String,
    pub is_unique: bool,
}

pub fn diff_schemas(old: &Schema, new: &Schema) -> SchemaDiff {
    let mut old_models: HashMap<&str, &Model> = HashMap::new();
    for m in &old.models {
        old_models.insert(&m.name, m);
    }

    let mut new_models: HashMap<&str, &Model> = HashMap::new();
    for m in &new.models {
        new_models.insert(&m.name, m);
    }

    let mut created_models = Vec::new();
    let mut dropped_models = Vec::new();
    let mut altered_models = Vec::new();

    for new_m in &new.models {
        if let Some(old_m) = old_models.get(new_m.name.as_str()) {
            let m_diff = diff_model(old_m, new_m);
            if !m_diff.is_empty() {
                altered_models.push(m_diff);
            }
        } else {
            created_models.push((*new_m).clone());
        }
    }

    for old_m in &old.models {
        if !new_models.contains_key(old_m.name.as_str()) {
            dropped_models.push((*old_m).clone());
        }
    }

    SchemaDiff {
        created_models,
        dropped_models,
        altered_models,
        all_models: new.models.clone(),
    }
}

fn synthetic_datetime_field(
    name: &str,
    optional: bool,
    default_value: Option<ResolvedDefault>,
) -> Field {
    Field {
        id: FieldId(usize::MAX),
        name: name.to_string(),
        field_type: ResolvedType::DateTime,
        optional,
        is_primary: false,
        is_autoincrement: false,
        is_unique: false,
        is_indexed: false,
        scope: None,
        min_val: None,
        max_len: None,
        is_email: false,
        default_value,
        foreign_key: None,
        check_expr: None,
        regex_pattern: None,
        span: Span::dummy(),
    }
}

fn diff_model(old: &Model, new: &Model) -> ModelDiff {
    let old_fields: HashMap<&str, &Field> =
        old.fields.iter().map(|f| (f.name.as_str(), f)).collect();
    let new_fields: HashMap<&str, &Field> =
        new.fields.iter().map(|f| (f.name.as_str(), f)).collect();

    let mut added_fields = Vec::new();
    let mut dropped_fields = Vec::new();
    let mut altered_fields = Vec::new();
    let mut added_indexes = Vec::new();
    let mut dropped_indexes = Vec::new();

    for new_f in &new.fields {
        if let Some(old_f) = old_fields.get(new_f.name.as_str()) {
            let old_idx = (!old_f.is_primary && (old_f.is_unique || old_f.is_indexed))
                .then_some(old_f.is_unique);
            let new_idx = (!new_f.is_primary && (new_f.is_unique || new_f.is_indexed))
                .then_some(new_f.is_unique);
            if old_idx != new_idx {
                if let Some(was_unique) = old_idx {
                    dropped_indexes.push(IndexDiff {
                        column_name: old_f.name.clone(),
                        is_unique: was_unique,
                    });
                }
                if let Some(is_unique) = new_idx {
                    added_indexes.push(IndexDiff {
                        column_name: new_f.name.clone(),
                        is_unique,
                    });
                }
            }

            let fk_changed = old_f.foreign_key.as_ref().map(|fk| {
                (
                    fk.target_model_name.as_str(),
                    fk.target_field_name.as_str(),
                    fk.on_delete.as_deref(),
                )
            }) != new_f.foreign_key.as_ref().map(|fk| {
                (
                    fk.target_model_name.as_str(),
                    fk.target_field_name.as_str(),
                    fk.on_delete.as_deref(),
                )
            });

            if new_f.field_type != old_f.field_type
                || new_f.optional != old_f.optional
                || new_f.default_value != old_f.default_value
                || fk_changed
                || new_f.check_expr != old_f.check_expr
            {
                altered_fields.push(FieldAlterDiff {
                    old_field: (*old_f).clone(),
                    new_field: (*new_f).clone(),
                });
            }
        } else {
            added_fields.push((*new_f).clone());
        }
    }

    for old_f in &old.fields {
        if !new_fields.contains_key(old_f.name.as_str()) {
            dropped_fields.push((*old_f).clone());
        }
    }

    let timestamps_changed = old.has_timestamps != new.has_timestamps;
    let soft_deletes_changed = old.is_soft_deletes != new.is_soft_deletes;
    let tenant_scoped_changed =
        (old.is_tenant_scoped != new.is_tenant_scoped).then_some(new.is_tenant_scoped);

    let mut old_scopes: Vec<(&str, &str, &ResolvedType)> = old
        .fields
        .iter()
        .filter_map(|f| {
            f.scope
                .as_deref()
                .map(|s| (f.name.as_str(), s, &f.field_type))
        })
        .collect();
    old_scopes.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let mut new_scopes: Vec<(&str, &str, &ResolvedType)> = new
        .fields
        .iter()
        .filter_map(|f| {
            f.scope
                .as_deref()
                .map(|s| (f.name.as_str(), s, &f.field_type))
        })
        .collect();
    new_scopes.sort_by(|a, b| (a.0, a.1).cmp(&(b.0, b.1)));
    let scope_fields_changed = old_scopes != new_scopes;

    if timestamps_changed {
        for ts_col in ["created_at", "updated_at"] {
            if new.has_timestamps
                && !old_fields.contains_key(ts_col)
                && !added_fields.iter().any(|f| f.name == ts_col)
            {
                added_fields.push(synthetic_datetime_field(
                    ts_col,
                    false,
                    Some(ResolvedDefault::Now),
                ));
            } else if !new.has_timestamps
                && !new_fields.contains_key(ts_col)
                && !dropped_fields.iter().any(|f| f.name == ts_col)
            {
                dropped_fields.push(synthetic_datetime_field(
                    ts_col,
                    false,
                    Some(ResolvedDefault::Now),
                ));
            }
        }
    }

    if soft_deletes_changed
        && new.is_soft_deletes
        && !old_fields.contains_key("deleted_at")
        && !added_fields.iter().any(|f| f.name == "deleted_at")
    {
        added_fields.push(synthetic_datetime_field("deleted_at", true, None));
    } else if soft_deletes_changed
        && !new.is_soft_deletes
        && !new_fields.contains_key("deleted_at")
        && !dropped_fields.iter().any(|f| f.name == "deleted_at")
    {
        dropped_fields.push(synthetic_datetime_field("deleted_at", true, None));
    }

    let composite_uniques_changed = old.composite_uniques != new.composite_uniques;
    let composite_indexes_changed = old.composite_indexes != new.composite_indexes;
    let primary_keys_changed = old.primary_keys != new.primary_keys;
    let many_to_many_changed = old.many_to_many != new.many_to_many;

    ModelDiff {
        model_name: new.name.clone(),
        old_model: (*old).clone(),
        new_model: (*new).clone(),
        added_fields,
        dropped_fields,
        altered_fields,
        added_indexes,
        dropped_indexes,
        timestamps_changed,
        soft_deletes_changed,
        tenant_scoped_changed,
        scope_fields_changed,
        composite_uniques_changed,
        composite_indexes_changed,
        primary_keys_changed,
        many_to_many_changed,
    }
}
