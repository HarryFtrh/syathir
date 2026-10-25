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
    let primary_field = model
        .primary_field()
        .map(|f| f.name.as_str())
        .unwrap_or("id");

    let mut relations = Vec::new();
    let current_mod = to_snake(&model.name);
    for f in &model.fields {
        if let Some(fk) = &f.foreign_key {
            let target = &fk.target_model_name;
            let rel_fn = to_snake(target);
            let target_mod = to_snake(target);
            let fk_field = &f.name;
            let is_cross_module = modular && (target_mod != current_mod);

            if is_cross_module {
                relations.push(format!(
                    r#"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    ///
    /// Cross-domain relation: resolve via `{target_mod}` contract interface
    /// (`crate::modules::{target_mod}::api`) rather than direct model memory store.
    pub fn {rel_fn}_id(&self) -> i64 {{
        self.{fk_field}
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
    pub fn {rel_fn}_id(&self) -> i64 {{
        self.{fk_field}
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
    vars.insert("PrimaryKeyField", primary_field.to_string());
    vars.insert("RelationsImpl", relations_impl);

    StubManager::render(&stub, &vars)
}

pub fn generate_create_request_rs(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let req_name = format!("Create{name}Request");
    let mut fields = Vec::new();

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

        let rust_type = field_to_rust_type(f);
        let validates = build_validation_attributes(f, false);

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

    let stub = manager.load_stub("rust/request.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("RequestName", req_name);
    vars.insert("RequestFields", fields.join("\n"));

    StubManager::render(&stub, &vars)
}

pub fn generate_update_request_rs(model: &Model, manager: &StubManager) -> String {
    let name = &model.name;
    let req_name = format!("Update{name}Request");
    let mut fields = Vec::new();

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

        // In partial update (PATCH), fields are optional
        let base_type = field_base_rust_type(f);
        let rust_type = format!("Option<{base_type}>");
        let validates = build_validation_attributes(f, true);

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

    let stub = manager.load_stub("rust/request.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("RequestName", req_name);
    vars.insert("RequestFields", fields.join("\n"));

    StubManager::render(&stub, &vars)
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

    let stub = manager.load_stub("rust/controller.rs.stub");
    let mut vars = HashMap::new();
    vars.insert("ControllerName", ctrl_name);
    vars.insert("ModelName", name.clone());
    vars.insert("ResourceName", res_name);
    vars.insert("ModelImport", model_import);
    vars.insert("CreateRequestImport", create_import);
    vars.insert("UpdateRequestImport", update_import);
    vars.insert("ResourceImport", resource_import);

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

    if let Some(max) = f.max_len {
        validates.push(format!("length(max = {max})"));
    }
    if let Some(min) = f.min_val {
        validates.push(format!("range(min = {min})"));
    }
    if f.is_email {
        validates.push("email".to_string());
    }
    if !is_update
        && !f.optional
        && matches!(f.field_type, ResolvedType::String(_) | ResolvedType::Text)
        && f.max_len.is_none()
    {
        validates.push("length(min = 1)".to_string());
    }

    validates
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
