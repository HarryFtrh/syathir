//! Model factory generator for `.syathir` Schema DSL.
//!
//! Generates type-safe model factories in `src/factories/<snake>_factory.rs`
//! with realistic deterministic mock defaults, foreign key placeholders,
//! and fail-closed tenant scoping defaults (`tenant_id = 1`, `location_id = 1`).

use super::super::ir::{Enum, Field, Model, ResolvedType};

/// Generate Rust Factory struct for a Model.
pub fn generate_factory_rs(model: &Model, enums: &[Enum]) -> String {
    let name = &model.name;
    let factory_name = format!("{name}Factory");

    let mut inits = Vec::new();

    for f in &model.fields {
        if (f.is_primary
            && matches!(
                f.field_type,
                ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt
            ))
            || f.name == "created_at"
            || f.name == "updated_at"
            || f.name == "deleted_at"
        {
            continue;
        }

        let f_name = &f.name;
        let default_val = generate_field_default(f, enums, model);

        inits.push(format!(
            r#"        attributes.insert("{f_name}".to_string(), {default_val});"#
        ));
    }

    let inits_str = inits.join("\n");

    format!(
        r#"//! `{factory_name}` generated from `schema.syathir`.

use std::collections::HashMap;
use serde_json::{{json, Value}};

#[derive(Debug, Clone)]
pub struct {factory_name} {{
    pub attributes: HashMap<String, Value>,
}}

impl Default for {factory_name} {{
    fn default() -> Self {{
        Self::new()
    }}
}}

impl {factory_name} {{
    /// Create a new factory instance with schema-driven defaults.
    pub fn new() -> Self {{
        let mut attributes = HashMap::new();
{inits_str}
        Self {{ attributes }}
    }}

    /// Override a specific field value on the factory.
    pub fn set(mut self, key: &str, value: impl Into<Value>) -> Self {{
        self.attributes.insert(key.to_string(), value.into());
        self
    }}

    /// Alias for `.set(...)`.
    pub fn state(self, key: &str, value: impl Into<Value>) -> Self {{
        self.set(key, value)
    }}

    /// Scope-aware helper to assign a tenant, organization, branch, etc.
    pub fn for_scope(mut self, scope: &str, id: impl Into<Value>) -> Self {{
        self.attributes.insert(format!("{{scope}}_id"), id.into());
        self
    }}

    /// Build the JSON representation of the model attributes.
    pub fn make(&self) -> Value {{
        Value::Object(self.attributes.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    }}

    /// Generate multiple JSON mock records in bulk.
    pub fn make_many(&self, count: usize) -> Vec<Value> {{
        (0..count).map(|_| self.make()).collect()
    }}

    /// Alias for `.make_many(count)`.
    pub fn count(&self, count: usize) -> Vec<Value> {{
        self.make_many(count)
    }}
}}
"#
    )
}

fn generate_field_default(field: &Field, enums: &[Enum], model: &Model) -> String {
    let f_name = field.name.to_ascii_lowercase();

    if field.is_primary {
        return match &field.field_type {
            ResolvedType::Uuid => "json!(uuid::Uuid::new_v4().to_string())".to_string(),
            ResolvedType::String(_) | ResolvedType::Text => "json!(\"sample-id\")".to_string(),
            _ => "json!(1)".to_string(),
        };
    }

    // Any scoped field (tenant, organization, branch, etc.) defaults to id 1
    if field.scope.is_some() || f_name == "tenant_id" || f_name == "location_id" {
        return match &field.field_type {
            ResolvedType::Uuid => "json!(\"00000000-0000-0000-0000-000000000000\")".to_string(),
            ResolvedType::String(_) | ResolvedType::Text => "json!(\"tenant-1\")".to_string(),
            _ => "json!(1)".to_string(),
        };
    }

    if field.foreign_key.is_some() {
        return match &field.field_type {
            ResolvedType::Uuid => "json!(\"00000000-0000-0000-0000-000000000000\")".to_string(),
            ResolvedType::String(_) | ResolvedType::Text => "json!(\"ref-1\")".to_string(),
            _ => "json!(1)".to_string(),
        };
    }

    if let ResolvedType::Enum {
        name: enum_name,
        variants: resolved_variants,
    } = &field.field_type
    {
        let first_var = enums
            .iter()
            .find(|e| &e.name == enum_name)
            .and_then(|e| e.variants.first())
            .or_else(|| resolved_variants.first());
        return if field.optional {
            match first_var {
                Some(v) => format!("json!(Some(\"{v}\"))"),
                None => "json!(None::<String>)".to_string(),
            }
        } else {
            match first_var {
                Some(v) => format!("json!(\"{v}\")"),
                None => "json!(\"\")".to_string(),
            }
        };
    }

    if f_name.contains("email") {
        return "json!(\"user@example.com\")".to_string();
    }
    if f_name.contains("phone") {
        return "json!(\"+6281234567890\")".to_string();
    }
    if f_name.contains("price") || f_name.contains("amount") || f_name.contains("total") {
        return "json!(150.00)".to_string();
    }
    if f_name.contains("quantity") || f_name.contains("qty") || f_name.contains("count") {
        return "json!(1)".to_string();
    }
    if f_name.contains("name") {
        return format!("json!(\"Sample {}\")", model.name);
    }
    if f_name.contains("description") || f_name.contains("note") {
        return "json!(\"Auto-generated factory note.\")".to_string();
    }

    match &field.field_type {
        ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt => "json!(1)".to_string(),
        ResolvedType::Decimal(_) | ResolvedType::Double => "json!(10.0)".to_string(),
        ResolvedType::String(_) => "json!(\"Sample text\")".to_string(),
        ResolvedType::Text => "json!(\"Sample text content for factory.\")".to_string(),
        ResolvedType::Boolean => "json!(true)".to_string(),
        ResolvedType::DateTime => "json!(\"2026-01-01T00:00:00Z\")".to_string(),
        ResolvedType::Uuid => "json!(\"00000000-0000-0000-0000-000000000000\")".to_string(),
        ResolvedType::Json => "json!({})".to_string(),
        ResolvedType::Bytes => "json!([])".to_string(),
        ResolvedType::Enum { .. } => unreachable!("handled above"),
    }
}
