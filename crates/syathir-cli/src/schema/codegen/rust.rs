//! Rust code generator for `.syathir` Schema DSL.
//!
//! Consumes the Semantic IR (`ir::Model`) and produces:
//! - Domain models implementing `syathir::orm::Model`
//! - `Create<Model>Request` DTO
//! - `Update<Model>Request` DTO (for partial updates)
//! - `<Model>Resource` transformer implementing `syathir::resource::Resource`
//! - Optional domain `Module` descriptor
//!
//! All generation is powered by overridable stub files managed by [`StubManager`].

use std::collections::HashMap;

use super::super::ir::{Enum, Field, Model, ResolvedType};
use super::super::stubs::StubManager;
use super::sql::to_snake_plural;

pub fn generate_enum_rs(enum_def: &Enum) -> String {
    let name = &enum_def.name;
    let variants = enum_def
        .variants
        .iter()
        .map(|v| format!("    {v},"))
        .collect::<Vec<_>>()
        .join("\n");

    format!(
        r#"//! `{name}` enum generated from `schema.syathir`.

use serde::{{Deserialize, Serialize}};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum {name} {{
{variants}
}}
"#
    )
}

pub fn generate_model_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let mut fields = Vec::new();

    for f in &model.fields {
        let rust_type = field_to_rust_type(f);
        fields.push(format!("    pub {}: {},", f.name, rust_type));
    }

    let fields_str = fields.join("\n");
    let (primary_field, primary_type, pk_is_copy) = resolve_primary_key(model);
    let primary_field_expr = if pk_is_copy {
        primary_field.clone()
    } else {
        format!("{primary_field}.clone()")
    };

    let mut relations = Vec::new();
    let current_mod = to_snake(&model.name);
    for f in &model.fields {
        if let Some(fk) = &f.foreign_key {
            let target = &fk.target_model_name;
            let rel_fn = to_snake(target);
            let target_mod = to_snake(target);
            let fk_field = &f.name;
            let fk_type = field_to_rust_type(f);
            let fk_expr = if is_field_copy(f) {
                format!("self.{fk_field}")
            } else {
                format!("self.{fk_field}.clone()")
            };
            let is_cross_module = modular && (target_mod != current_mod);

            if is_cross_module {
                relations.push(format!(
                    r#"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    ///
    /// Cross-domain relation: resolve via `{target_mod}` contract interface
    /// (`crate::modules::{target_mod}::api`) rather than direct model memory store.
    pub fn {rel_fn}_id(&self) -> {fk_type} {{
        {fk_expr}
    }}"#
                ));
            } else {
                let target_type = if modular {
                    format!("crate::modules::{target_mod}::models::{target}")
                } else {
                    format!("crate::models::{target_mod}::{target}")
                };
                relations.push(format!(
                    r#"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    pub fn {rel_fn}_id(&self) -> {fk_type} {{
        {fk_expr}
    }}

    /// Resolve belongs-to relation model from a memory store.
    pub async fn {rel_fn}(&self, store: &syathir::orm::MemoryStore<{target_type}>) -> syathir::core::Result<Option<{target_type}>> {{
        store.find(&self.{fk_field}).await
    }}"#
                ));
            }
        }
    }

    let relations_impl = if relations.is_empty() {
        String::new()
    } else {
        format!("\nimpl {name} {{\n{}\n}}\n", relations.join("\n\n"))
    };

    let stub = manager.load_stub("rust/model.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ModelName", name.clone());
    vars.insert("ModelFields", fields_str);
    vars.insert("PrimaryKeyField", primary_field_expr.clone());
    vars.insert("PkField", primary_field_expr);
    vars.insert("PkType", primary_type.clone());
    vars.insert("PrimaryKeyType", primary_type);
    vars.insert("RelationsImpl", relations_impl);

    StubManager::render(&stub, &vars)
}

pub fn generate_create_request_rs(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let req_name = format!("Create{name}Request");
    let (fields, regex_statics) = build_request_fields_and_statics(model, false);

    let stub = manager.load_stub("rust/request.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("RequestName", req_name);
    vars.insert("RequestFields", fields.join("\n"));

    let rendered = StubManager::render(&stub, &vars);
    inject_regex_statics(rendered, &regex_statics)
}

pub fn generate_update_request_rs(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let req_name = format!("Update{name}Request");
    let (fields, regex_statics) = build_request_fields_and_statics(model, true);

    let stub = manager.load_stub("rust/request.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("RequestName", req_name);
    vars.insert("RequestFields", fields.join("\n"));

    let rendered = StubManager::render(&stub, &vars);
    inject_regex_statics(rendered, &regex_statics)
}

/// Generate a combined `requests.rs` module containing both `Create<Model>Request` and
/// `Update<Model>Request` without duplicate inner doc comments, imports, or regex statics.
pub fn generate_combined_requests_rs(model: &Model, manager: &StubManager) -> String {
    let create_rs = generate_create_request_rs(model, manager);
    let update_rs = generate_update_request_rs(model, manager);

    let stripped_update: Vec<&str> = update_rs
        .lines()
        .filter(|line| {
            let trimmed = line.trim();
            !trimmed.starts_with("//!")
                && trimmed != "use async_trait::async_trait;"
                && trimmed != "use serde::Deserialize;"
                && trimmed != "use syathir::validation::{FormRequest, Validate};"
                && trimmed != "use validator::Validate;"
        })
        .collect();

    let update_body = stripped_update.join("\n").trim().to_string();
    format!("{}\n\n{}\n", create_rs.trim_end(), update_body)
}

fn build_request_fields_and_statics(model: &Model, is_update: bool) -> (Vec<String>, Vec<String>) {
    let mut fields = Vec::new();
    let mut regex_statics = Vec::new();

    for f in &model.fields {
        // Skip autoincrement primary keys, timestamps, and scope fields in input DTO
        if f.is_primary
            || f.name == "created_at"
            || f.name == "updated_at"
            || f.name == "deleted_at"
            || f.scope.is_some()
            || f.name == "tenant_id"
            || f.name == "location_id"
        {
            continue;
        }

        if let Some(ref pat) = f.regex_pattern {
            let static_name = if is_update {
                format!("RE_UPDATE_{}", f.name.to_ascii_uppercase())
            } else {
                format!("RE_{}", f.name.to_ascii_uppercase())
            };
            regex_statics.push(format!(
                "static {static_name}: std::sync::LazyLock<regex::Regex> = std::sync::LazyLock::new(|| regex::Regex::new({pat:?}).expect(\"valid regex\"));"
            ));
        }

        let rust_type = if is_update {
            let base_type = field_base_rust_type(f);
            format!("Option<{base_type}>")
        } else {
            field_to_rust_type(f)
        };
        let validates = build_validation_attributes(f, is_update);

        if !validates.is_empty() {
            let attr = validates.join(", ");
            fields.push(format!(
                "    #[validate({attr})]\n    pub {}: {},",
                f.name, rust_type
            ));
        } else {
            fields.push(format!("    pub {}: {},", f.name, rust_type));
        }
    }

    (fields, regex_statics)
}

fn inject_regex_statics(rendered: String, regex_statics: &[String]) -> String {
    if regex_statics.is_empty() {
        return rendered;
    }
    let statics_block = format!("{}\n\n", regex_statics.join("\n"));
    if let Some(pos) = rendered.find("#[derive(") {
        let mut out = rendered;
        out.insert_str(pos, &statics_block);
        out
    } else {
        format!("{statics_block}{rendered}")
    }
}

pub fn generate_resource_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let res_name = format!("{name}Resource");
    let model_module = to_snake(name);

    let mut puts = Vec::new();
    for f in &model.fields {
        if f.name == "deleted_at" {
            continue;
        }
        let f_name = &f.name;
        puts.push(format!(r#"            .put("{f_name}", &model.{f_name})"#));
    }
    let puts_str = puts.join("\n");

    let model_import = if modular {
        format!("use super::models::{name};")
    } else {
        format!("use crate::models::{model_module}::{name};")
    };

    let stub = manager.load_stub("rust/resource.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ResourceName", res_name);
    vars.insert("ModelName", name.clone());
    vars.insert("ModelImport", model_import);
    vars.insert("ResourcePuts", puts_str);

    StubManager::render(&stub, &vars)
}

pub fn generate_controller_rs(model: &Model, manager: &StubManager, modular: bool) -> String {
    let name = &model.name;
    let ctrl_name = format!("{name}Controller");
    let res_name = format!("{name}Resource");
    let model_module = to_snake(name);

    let (model_import, create_import, update_import, resource_import) = if modular {
        (
            format!("use super::models::{name};"),
            format!("use super::requests::Create{name}Request;"),
            format!("use super::requests::Update{name}Request;"),
            format!("use super::resources::{res_name};"),
        )
    } else {
        (
            format!("use crate::models::{model_module}::{name};"),
            format!(
                "use crate::http::requests::create_{model_module}_request::Create{name}Request;"
            ),
            format!(
                "use crate::http::requests::update_{model_module}_request::Update{name}Request;"
            ),
            format!("use crate::resources::{res_name};"),
        )
    };

    let (primary_field, primary_type, _) = resolve_primary_key(model);

    let stub = manager.load_stub("rust/controller.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ControllerName", ctrl_name);
    vars.insert("ModelName", name.clone());
    vars.insert("ResourceName", res_name);
    vars.insert("ModelImport", model_import);
    vars.insert("CreateRequestImport", create_import);
    vars.insert("UpdateRequestImport", update_import);
    vars.insert("ResourceImport", resource_import);
    vars.insert("PkType", primary_type.clone());
    vars.insert("PrimaryKeyType", primary_type);
    vars.insert("PkField", primary_field.clone());
    vars.insert("PrimaryKeyField", primary_field);

    StubManager::render(&stub, &vars)
}

pub fn generate_module_rs(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let plural = to_snake_plural(name);
    let module_struct = format!("{name}Module");

    let stub = manager.load_stub("rust/module.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ModuleName", name.clone());
    vars.insert("ModuleStructName", module_struct);
    vars.insert("ModuleSlug", plural);
    vars.insert(
        "ModuleRouterCall",
        format!("controllers::{}Controller::router()", name),
    );

    StubManager::render(&stub, &vars)
}

fn build_validation_attributes(f: &Field, is_update: bool) -> Vec<String> {
    let mut validates = Vec::new();
    let is_str = matches!(f.field_type, ResolvedType::String(_) | ResolvedType::Text);

    if is_str {
        if let Some(max) = f.max_len {
            validates.push(format!("length(max = {max})"));
        }
        if let Some(min) = f.min_val {
            validates.push(format!("length(min = {min})"));
        }
    } else {
        if let Some(min) = f.min_val {
            validates.push(format!("range(min = {min})"));
        }
        if let Some(max) = f.max_len {
            validates.push(format!("range(max = {max})"));
        }
    }
    if f.is_email {
        validates.push("email".to_string());
    }
    if f.regex_pattern.is_some() {
        let static_name = if is_update {
            format!("RE_UPDATE_{}", f.name.to_ascii_uppercase())
        } else {
            format!("RE_{}", f.name.to_ascii_uppercase())
        };
        validates.push(format!("regex(path = *{static_name})"));
    }
    if !is_update && !f.optional && is_str && f.max_len.is_none() && f.min_val.is_none() {
        validates.push("length(min = 1)".to_string());
    }

    validates
}

fn resolve_primary_key(model: &Model) -> (String, String, bool) {
    let pk_field = model.primary_field().or_else(|| {
        model
            .primary_keys
            .first()
            .and_then(|pk_name| model.fields.iter().find(|f| &f.name == pk_name))
    });
    if let Some(f) = pk_field {
        (f.name.clone(), field_base_rust_type(f), is_field_copy(f))
    } else {
        ("id".to_string(), "i64".to_string(), true)
    }
}

fn is_field_copy(f: &Field) -> bool {
    if f.optional {
        return matches!(
            f.field_type,
            ResolvedType::Id
                | ResolvedType::Int
                | ResolvedType::BigInt
                | ResolvedType::Decimal(_)
                | ResolvedType::Double
                | ResolvedType::Boolean
                | ResolvedType::DateTime
                | ResolvedType::Uuid
                | ResolvedType::Enum { .. }
        );
    }
    matches!(
        f.field_type,
        ResolvedType::Id
            | ResolvedType::Int
            | ResolvedType::BigInt
            | ResolvedType::Decimal(_)
            | ResolvedType::Double
            | ResolvedType::Boolean
            | ResolvedType::DateTime
            | ResolvedType::Uuid
            | ResolvedType::Enum { .. }
    )
}

pub fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

fn field_to_rust_type(f: &Field) -> String {
    let base = field_base_rust_type(f);
    if f.optional {
        format!("Option<{base}>")
    } else {
        base
    }
}

fn field_base_rust_type(f: &Field) -> String {
    match &f.field_type {
        ResolvedType::Id => "i64".to_string(),
        ResolvedType::String(_) | ResolvedType::Text => "String".to_string(),
        ResolvedType::Int | ResolvedType::BigInt => "i64".to_string(),
        ResolvedType::Decimal(_) | ResolvedType::Double => "f64".to_string(),
        ResolvedType::Boolean => "bool".to_string(),
        ResolvedType::DateTime => "chrono::DateTime<chrono::Utc>".to_string(),
        ResolvedType::Uuid => "uuid::Uuid".to_string(),
        ResolvedType::Json => "serde_json::Value".to_string(),
        ResolvedType::Bytes => "Vec<u8>".to_string(),
        ResolvedType::Enum { name, .. } => format!("crate::models::enums::{name}"),
    }
}
