use super::super::ir::{Enum, Field, Model, ResolvedType};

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
    pub fn new() -> Self {{
        let mut attributes = HashMap::new();
{inits_str}
        Self {{ attributes }}
    }}

    pub fn set(mut self, key: &str, value: impl Into<Value>) -> Self {{
        self.attributes.insert(key.to_string(), value.into());
        self
    }}

    pub fn state(self, key: &str, value: impl Into<Value>) -> Self {{
        self.set(key, value)
    }}

    pub fn for_scope(mut self, scope: &str, id: impl Into<Value>) -> Self {{
        self.attributes.insert(format!("{{scope}}_id"), id.into());
        self
    }}

    pub fn make(&self) -> Value {{
        Value::Object(self.attributes.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
    }}

    pub fn make_many(&self, count: usize) -> Vec<Value> {{
        (0..count).map(|_| self.make()).collect()
    }}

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
            ResolvedType::Uuid => "json!(syathir::orm::Uuid::new_v4().to_string())".to_string(),
            ResolvedType::String(_) | ResolvedType::Text => "json!(\"sample-id\")".to_string(),
            _ => "json!(1)".to_string(),
        };
    }

    if field.scope.is_some() {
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

    match &field.field_type {
        ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt => "json!(1)".to_string(),
        ResolvedType::Decimal(_) | ResolvedType::Double => {
            if f_name.contains("price") || f_name.contains("amount") || f_name.contains("total") {
                "json!(150.00)".to_string()
            } else {
                "json!(10.0)".to_string()
            }
        }
        ResolvedType::String(_) | ResolvedType::Text => {
            if f_name.contains("email") {
                "json!(\"user@example.com\")".to_string()
            } else if f_name.contains("phone") {
                "json!(\"+15550100000\")".to_string()
            } else if f_name.contains("name") {
                format!("json!(\"Sample {}\")", model.name)
            } else if f_name.contains("description") || f_name.contains("note") {
                "json!(\"Auto-generated factory note.\")".to_string()
            } else if matches!(field.field_type, ResolvedType::Text) {
                "json!(\"Sample text content for factory.\")".to_string()
            } else {
                "json!(\"Sample text\")".to_string()
            }
        }
        ResolvedType::Boolean => "json!(true)".to_string(),
        ResolvedType::DateTime => "json!(\"2026-01-01T00:00:00Z\")".to_string(),
        ResolvedType::Uuid => "json!(\"00000000-0000-0000-0000-000000000000\")".to_string(),
        ResolvedType::Json => "json!({})".to_string(),
        ResolvedType::Bytes => "json!([])".to_string(),
        ResolvedType::Enum { .. } => unreachable!("handled above"),
    }
}
