//! Rust code generator for `.syathir` Schema DSL.
//!
//! Consumes the Semantic IR (`ir::Model`) and produces:
//! - Domain models implementing `syathir::orm::Model`
//! - `Create<Model>Request` DTO
//! - `Update<Model>Request` DTO (for partial updates)
//! - `<Model>Resource` transformer implementing `syathir::resource::Resource`

use super::super::ir::{Enum, Field, Model, ResolvedType};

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

pub fn generate_model_rs(model: &Model) -> String {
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
    for f in &model.fields {
        if let Some(fk) = &f.foreign_key {
            let target = &fk.target_model_name;
            let rel_fn = to_snake(target);
            let target_mod = to_snake(target);
            let fk_field = &f.name;
            relations.push(format!(
                r#"    /// Belongs-to relation to [`{target}`] via `{fk_field}` foreign key.
    pub fn {rel_fn}_id(&self) -> i64 {{
        self.{fk_field}
    }}

    /// Resolve belongs-to relation model from a memory store.
    pub async fn {rel_fn}(&self, store: &syathir::orm::MemoryStore<crate::models::{target_mod}::{target}>) -> syathir::core::Result<Option<crate::models::{target_mod}::{target}>> {{
        store.find(&self.{fk_field}).await
    }}"#
            ));
        }
    }

    let relations_impl = if relations.is_empty() {
        String::new()
    } else {
        format!("\nimpl {name} {{\n{}\n}}\n", relations.join("\n\n"))
    };

    format!(
        r#"//! `{name}` domain model generated from `schema.syathir`.

use serde::{{Deserialize, Serialize}};
use syathir::orm::Model;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct {name} {{
{fields_str}
}}

impl Model for {name} {{
    type Key = i64;

    fn key(&self) -> Self::Key {{
        self.{primary_field}
    }}
}}
{relations_impl}"#
    )
}

pub fn generate_create_request_rs(model: &Model) -> String {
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
            fields.push(format!("    #[validate({attr})]\n    pub {}: {},", f.name, rust_type));
        } else {
            fields.push(format!("    pub {}: {},", f.name, rust_type));
        }
    }

    let fields_str = fields.join("\n");

    format!(
        r#"//! `{req_name}` input validation DTO generated from `schema.syathir`.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{{FormRequest, Validate}};

#[derive(Debug, Deserialize, Validate)]
pub struct {req_name} {{
{fields_str}
}}

#[async_trait]
impl FormRequest for {req_name} {{
    async fn authorize(&self) -> bool {{
        true
    }}
}}
"#
    )
}

pub fn generate_update_request_rs(model: &Model) -> String {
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
            fields.push(format!("    #[validate({attr})]\n    pub {}: {},", f.name, rust_type));
        } else {
            fields.push(format!("    pub {}: {},", f.name, rust_type));
        }
    }

    let fields_str = fields.join("\n");

    format!(
        r#"//! `{req_name}` partial update validation DTO generated from `schema.syathir`.
//! All fields are optional to support HTTP PATCH / partial updates.

use async_trait::async_trait;
use serde::Deserialize;
use syathir::validation::{{FormRequest, Validate}};

#[derive(Debug, Deserialize, Validate)]
pub struct {req_name} {{
{fields_str}
}}

#[async_trait]
impl FormRequest for {req_name} {{
    async fn authorize(&self) -> bool {{
        true
    }}
}}
"#
    )
}

pub fn generate_resource_rs(model: &Model) -> String {
    let name = &model.name;
    let res_name = format!("{name}Resource");
    let model_module = to_snake(name);

    let mut puts = Vec::new();
    for f in &model.fields {
        if f.name == "deleted_at" {
            continue;
        }
        let f_name = &f.name;
        puts.push(format!(
            r#"            .put("{f_name}", &model.{f_name})"#
        ));
    }
    let puts_str = puts.join("\n");

    format!(
        r#"//! `{res_name}` API response transformer generated from `schema.syathir`.

use syathir::resource::{{Resource, ResourceObject}};
use crate::models::{model_module}::{name};

pub struct {res_name};

impl Resource for {res_name} {{
    type Model = {name};

    fn to_object(model: &Self::Model) -> ResourceObject {{
        ResourceObject::new()
{puts_str}
    }}
}}
"#
    )
}

pub fn generate_controller_rs(model: &Model) -> String {
    let name = &model.name;
    let ctrl_name = format!("{name}Controller");
    let model_module = to_snake(name);

    format!(
        r#"//! `{ctrl_name}` RESTful CRUD endpoints generated from `schema.syathir`.

use axum::{{
    extract::Path,
    http::StatusCode,
    response::IntoResponse,
    routing::get,
    Json, Router,
}};
use syathir::validation::FormReq;
use crate::models::{model_module}::{name};
use crate::http::requests::create_{model_module}_request::Create{name}Request;
use crate::http::requests::update_{model_module}_request::Update{name}Request;

pub struct {ctrl_name};

impl {ctrl_name} {{
    /// `GET /` — List / paginate records.
    pub async fn index() -> impl IntoResponse {{
        (StatusCode::OK, Json(serde_json::json!({{ "data": [] }})))
    }}

    /// `GET /:id` — Show single record by ID.
    pub async fn show(Path(id): Path<i64>) -> impl IntoResponse {{
        (StatusCode::OK, Json(serde_json::json!({{ "id": id }})))
    }}

    /// `POST /` — Create a new record with validated input.
    pub async fn store(FormReq(_payload): FormReq<Create{name}Request>) -> impl IntoResponse {{
        (
            StatusCode::CREATED,
            Json(serde_json::json!({{ "message": "Record created successfully" }})),
        )
    }}

    /// `PATCH /:id` — Partial update existing record.
    pub async fn update(
        Path(_id): Path<i64>,
        FormReq(_payload): FormReq<Update{name}Request>,
    ) -> impl IntoResponse {{
        (
            StatusCode::OK,
            Json(serde_json::json!({{ "message": "Record updated successfully" }})),
        )
    }}

    /// `DELETE /:id` — Remove record by ID.
    pub async fn destroy(Path(_id): Path<i64>) -> impl IntoResponse {{
        StatusCode::NO_CONTENT
    }}

    /// Pre-wired Axum Router for this model's RESTful resource.
    pub fn router<S>() -> Router<S>
    where
        S: Clone + Send + Sync + 'static,
    {{
        Router::new()
            .route("/", get(Self::index).post(Self::store))
            .route("/:id", get(Self::show).patch(Self::update).delete(Self::destroy))
    }}
}}
"#
    )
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
    if !is_update && !f.optional && matches!(f.field_type, ResolvedType::String(_) | ResolvedType::Text) && f.max_len.is_none() {
        validates.push("length(min = 1)".to_string());
    }

    validates
}

fn field_base_rust_type(field: &Field) -> String {
    match &field.field_type {
        ResolvedType::Id => "i64".to_string(),
        ResolvedType::String(_) | ResolvedType::Text => "String".to_string(),
        ResolvedType::Int => "i64".to_string(),
        ResolvedType::Decimal(_) => "f64".to_string(),
        ResolvedType::Boolean => "bool".to_string(),
        ResolvedType::DateTime => "String".to_string(),
        ResolvedType::Enum { name, .. } => name.clone(),
    }
}

fn field_to_rust_type(field: &Field) -> String {
    let base = field_base_rust_type(field);
    if field.optional {
        format!("Option<{base}>")
    } else {
        base
    }
}

pub fn to_snake(s: &str) -> String {
    let mut out = String::new();
    for (i, ch) in s.chars().enumerate() {
        if ch.is_uppercase() {
            if i > 0 {
                out.push('_');
            }
            snake_append(&mut out, ch);
        } else {
            out.push(ch);
        }
    }
    out
}

fn snake_append(out: &mut String, ch: char) {
    for lower in ch.to_lowercase() {
        out.push(lower);
    }
}
