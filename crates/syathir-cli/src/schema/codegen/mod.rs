pub mod admin;
pub mod factory;
pub mod flutter;
pub mod migration;
pub mod openapi;
pub mod openapi_ts;
pub mod react;
pub mod rust;
pub mod rust_migration;
pub mod sql;
pub mod svelte;
pub mod vue;

use super::ir::{Field, Model, ResolvedType};

pub(crate) fn to_title(s: &str) -> String {
    let mut words = Vec::new();
    for part in s.split('_') {
        let mut chars = part.chars();
        if let Some(first) = chars.next() {
            let capitalized = first.to_uppercase().collect::<String>() + chars.as_str();
            words.push(capitalized);
        }
    }
    words.join(" ")
}

pub(crate) fn is_sensitive_secret_field(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "password"
            | "password_hash"
            | "secret"
            | "token"
            | "api_key"
            | "refresh_token"
            | "remember_token"
            | "private_key"
            | "secret_key"
            | "api_secret"
    ) || lower.ends_with("_secret")
        || lower.ends_with("_token")
        || lower.ends_with("_password")
        || lower.starts_with("password_")
        || lower.ends_with("_private_key")
        || lower.ends_with("_api_key")
}

pub(crate) fn is_sensitive_mass_assign_field(name: &str) -> bool {
    if is_sensitive_secret_field(name) {
        return true;
    }
    let lower = name.to_ascii_lowercase();
    matches!(
        lower.as_str(),
        "role" | "roles" | "is_admin" | "is_superuser" | "permissions"
    )
}

pub(crate) fn is_model_scope_field(model: &Model, f: &Field) -> bool {
    if f.scope.is_some() {
        return true;
    }
    if !model.is_tenant_scoped || model.fields.iter().any(|mf| mf.scope.is_some()) {
        return false;
    }
    let auto_tenant_field = ["tenant_id", "org_id", "account_id"]
        .into_iter()
        .find(|&candidate| model.fields.iter().any(|mf| mf.name == candidate));
    auto_tenant_field == Some(f.name.as_str())
}

pub(crate) fn is_editable_field(f: &Field) -> bool {
    !f.is_primary
        && f.name != "created_at"
        && f.name != "updated_at"
        && f.name != "deleted_at"
        && f.scope.is_none()
        && !is_sensitive_mass_assign_field(&f.name)
}

pub(crate) fn is_editable_field_for_model(model: &Model, f: &Field) -> bool {
    is_editable_field(f) && !is_model_scope_field(model, f)
}

pub(crate) fn resolve_pk_name(model: &Model) -> String {
    model
        .primary_field()
        .map(|f| f.name.clone())
        .or_else(|| model.primary_keys.first().cloned())
        .unwrap_or_else(|| "id".to_string())
}

pub(crate) fn field_to_ts_type(field: &Field, enum_as_name: bool) -> String {
    let base = match &field.field_type {
        ResolvedType::Id
        | ResolvedType::Int
        | ResolvedType::BigInt
        | ResolvedType::Decimal(_)
        | ResolvedType::Double => "number".to_string(),
        ResolvedType::String(_)
        | ResolvedType::Text
        | ResolvedType::DateTime
        | ResolvedType::Uuid => "string".to_string(),
        ResolvedType::Boolean => "boolean".to_string(),
        ResolvedType::Json => "Record<string, unknown>".to_string(),
        ResolvedType::Bytes => "number[]".to_string(),
        ResolvedType::Enum { name, variants } => {
            if enum_as_name {
                name.clone()
            } else if variants.is_empty() {
                "string".to_string()
            } else {
                variants
                    .iter()
                    .map(|v| format!("'{v}'"))
                    .collect::<Vec<_>>()
                    .join(" | ")
            }
        }
    };
    if field.optional {
        format!("{base} | null")
    } else {
        base
    }
}
