//! Schema evolution and migration diff engine for `.syathir` Schema DSL.
//!
//! Compares baseline `ir::Schema` (from `.syathir.lock`) with the target `ir::Schema`
//! and produces structured delta operations for migration generation.

use super::ir::{Field, Model, Schema};
use std::collections::HashMap;

#[derive(Debug, Clone, PartialEq)]
pub struct SchemaDiff {
    pub created_models: Vec<Model>,
    pub dropped_models: Vec<Model>,
    pub altered_models: Vec<ModelDiff>,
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
}

impl ModelDiff {
    pub fn is_empty(&self) -> bool {
        self.added_fields.is_empty()
            && self.dropped_fields.is_empty()
            && self.altered_fields.is_empty()
            && self.added_indexes.is_empty()
            && self.dropped_indexes.is_empty()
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

/// Compute differences between an older schema baseline and a newer schema.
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

    // 1. Detect created or altered models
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

    // 2. Detect dropped models (preserving old model definitions for reversible down-migration)
    for old_m in &old.models {
        if !new_models.contains_key(old_m.name.as_str()) {
            dropped_models.push((*old_m).clone());
        }
    }

    SchemaDiff {
        created_models,
        dropped_models,
        altered_models,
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
            // Check index additions
            if (new_f.is_unique && !old_f.is_unique) || (new_f.is_indexed && !old_f.is_indexed) {
                added_indexes.push(IndexDiff {
                    column_name: new_f.name.clone(),
                    is_unique: new_f.is_unique,
                });
            }
            // Check index removals
            if (!new_f.is_unique && old_f.is_unique) || (!new_f.is_indexed && old_f.is_indexed) {
                dropped_indexes.push(IndexDiff {
                    column_name: new_f.name.clone(),
                    is_unique: old_f.is_unique,
                });
            }

            // Check field alteration: type, nullability, or default value change
            if new_f.field_type != old_f.field_type
                || new_f.optional != old_f.optional
                || new_f.default_value != old_f.default_value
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

    ModelDiff {
        model_name: new.name.clone(),
        old_model: (*old).clone(),
        new_model: (*new).clone(),
        added_fields,
        dropped_fields,
        altered_fields,
        added_indexes,
        dropped_indexes,
    }
}
