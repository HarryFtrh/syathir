use serde_json::{json, Map, Value};

use super::super::ir::{Enum, Field, Model, ResolvedType, Schema};
use super::sql::to_snake_plural;
use super::{is_editable_field_for_model, is_sensitive_secret_field};

pub fn generate_openapi_spec(schema: &Schema, title: &str, version: &str) -> Value {
    let prefix = std::env::var("OPENAPI_API_PREFIX")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| "/api".to_string());
    generate_openapi_spec_with_prefix(schema, title, version, &prefix)
}

pub fn generate_openapi_spec_with_prefix(
    schema: &Schema,
    title: &str,
    version: &str,
    api_prefix: &str,
) -> Value {
    let clean_prefix = normalize_api_prefix(api_prefix);
    let mut paths_map = Map::new();
    let mut schemas_map = Map::new();

    for e in &schema.enums {
        schemas_map.insert(e.name.clone(), build_enum_schema(e));
    }

    schemas_map.insert("PaginationMeta".to_string(), build_pagination_meta_schema());

    for model in &schema.models {
        register_model_schemas(model, &mut schemas_map);
        register_model_paths(model, &clean_prefix, &mut paths_map);
    }

    schemas_map.insert(
        "ValidationError".to_string(),
        build_validation_error_schema(),
    );

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": title,
            "version": version,
            "description": "Syathir Application API — precision in motion."
        },
        "paths": paths_map,
        "components": {
            "securitySchemes": {
                "bearerAuth": {
                    "type": "http",
                    "scheme": "bearer"
                }
            },
            "schemas": schemas_map
        }
    })
}

fn normalize_api_prefix(api_prefix: &str) -> String {
    let p = api_prefix.trim().trim_end_matches('/');
    if p.is_empty() || p == "/" {
        String::new()
    } else if p.starts_with('/') {
        p.to_string()
    } else {
        format!("/{p}")
    }
}

fn build_enum_schema(e: &Enum) -> Value {
    let enum_variants: Vec<Value> = e.variants.iter().map(|v| json!(v)).collect();
    json!({
        "type": "string",
        "enum": enum_variants,
        "description": format!("Enum `{}`", e.name)
    })
}

fn build_pagination_meta_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "page": { "type": "integer" },
            "per_page": { "type": "integer" },
            "total": { "type": "integer" },
            "last_page": { "type": "integer" }
        },
        "required": ["page", "per_page", "total", "last_page"]
    })
}

fn build_validation_error_schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "success": { "type": "boolean", "example": false },
            "message": { "type": "string" },
            "errors": {
                "type": "object",
                "additionalProperties": {
                    "type": "array",
                    "items": { "type": "string" }
                }
            }
        },
        "required": ["success", "message", "errors"]
    })
}

fn register_model_schemas(model: &Model, schemas_map: &mut Map<String, Value>) {
    let model_name = &model.name;
    schemas_map.insert(model_name.clone(), build_model_schema(model));
    schemas_map.insert(
        format!("Create{model_name}Request"),
        build_create_request_schema(model),
    );
    schemas_map.insert(
        format!("Update{model_name}Request"),
        build_update_request_schema(model),
    );
}

fn register_model_paths(model: &Model, clean_prefix: &str, paths_map: &mut Map<String, Value>) {
    let model_name = &model.name;
    let plural = to_snake_plural(model_name);
    let collection_path = format!("{clean_prefix}/{plural}");

    paths_map.insert(
        collection_path.clone(),
        build_collection_path_item(model_name, &plural),
    );

    let (pk_name, pk_schema) = resolve_pk_info(model);
    let item_path = format!("{collection_path}/{{{pk_name}}}");
    paths_map.insert(
        item_path,
        build_item_path_item(model_name, &pk_name, pk_schema),
    );
}

fn resolve_pk_info(model: &Model) -> (String, Value) {
    let pk_field = model.primary_field().or_else(|| {
        model
            .primary_keys
            .first()
            .and_then(|pk_name| model.fields.iter().find(|f| &f.name == pk_name))
    });
    match pk_field {
        Some(f) => (f.name.clone(), field_to_json_schema(f)),
        None => ("id".to_string(), json!({ "type": "integer" })),
    }
}

fn schema_ref(name: &str) -> Value {
    json!({ "$ref": format!("#/components/schemas/{name}") })
}

fn json_content(schema: Value) -> Value {
    json!({
        "application/json": {
            "schema": schema
        }
    })
}

fn json_ref_content(schema_name: &str) -> Value {
    json_content(schema_ref(schema_name))
}

fn validation_error_response() -> Value {
    json!({
        "description": "Validation error",
        "content": json_ref_content("ValidationError")
    })
}

fn build_collection_path_item(model_name: &str, plural: &str) -> Value {
    json!({
        "get": build_list_operation(model_name, plural),
        "post": build_create_operation(model_name)
    })
}

fn build_list_operation(model_name: &str, plural: &str) -> Value {
    let list_data_schema = json!({
        "type": "object",
        "properties": {
            "data": {
                "type": "array",
                "items": schema_ref(model_name)
            },
            "meta": schema_ref("PaginationMeta")
        },
        "required": ["data", "meta"]
    });
    let envelope_schema = json!({
        "type": "object",
        "properties": {
            "success": { "type": "boolean" },
            "data": list_data_schema
        },
        "required": ["success", "data"]
    });

    json!({
        "tags": [model_name],
        "summary": format!("List all {plural}"),
        "security": [{ "bearerAuth": [] }],
        "parameters": [
            {
                "name": "page",
                "in": "query",
                "required": false,
                "description": "1-indexed page number (default 1)",
                "schema": { "type": "integer", "default": 1 }
            },
            {
                "name": "per_page",
                "in": "query",
                "required": false,
                "description": "Items per page (default 15, max 100)",
                "schema": { "type": "integer", "default": 15 }
            },
            {
                "name": "sort",
                "in": "query",
                "required": false,
                "description": "Field to sort by (prefix with '-' for descending)",
                "schema": { "type": "string" }
            }
        ],
        "responses": {
            "200": {
                "description": "Successful retrieval of records",
                "content": json_content(envelope_schema)
            }
        }
    })
}

fn build_create_operation(model_name: &str) -> Value {
    let req_name = format!("Create{model_name}Request");
    json!({
        "tags": [model_name],
        "summary": format!("Create a new {model_name}"),
        "security": [{ "bearerAuth": [] }],
        "requestBody": {
            "required": true,
            "content": json_ref_content(&req_name)
        },
        "responses": {
            "201": {
                "description": format!("{model_name} created successfully"),
                "content": json_ref_content(model_name)
            },
            "422": validation_error_response()
        }
    })
}

fn build_item_path_item(model_name: &str, pk_name: &str, pk_schema: Value) -> Value {
    json!({
        "parameters": [
            {
                "name": pk_name,
                "in": "path",
                "required": true,
                "description": format!("Primary key of the {model_name}"),
                "schema": pk_schema
            }
        ],
        "get": build_get_by_id_operation(model_name),
        "put": build_update_operation(model_name, format!("Replace/Update {model_name} by ID")),
        "patch": build_update_operation(model_name, format!("Update {model_name} by ID")),
        "delete": build_delete_operation(model_name)
    })
}

fn build_get_by_id_operation(model_name: &str) -> Value {
    json!({
        "tags": [model_name],
        "summary": format!("Get {model_name} by ID"),
        "security": [{ "bearerAuth": [] }],
        "responses": {
            "200": {
                "description": "Record found",
                "content": json_ref_content(model_name)
            },
            "404": {
                "description": "Record not found"
            }
        }
    })
}

fn build_update_operation(model_name: &str, summary: String) -> Value {
    let req_name = format!("Update{model_name}Request");
    json!({
        "tags": [model_name],
        "summary": summary,
        "security": [{ "bearerAuth": [] }],
        "requestBody": {
            "required": true,
            "content": json_ref_content(&req_name)
        },
        "responses": {
            "200": {
                "description": format!("{model_name} updated successfully"),
                "content": json_ref_content(model_name)
            },
            "404": {
                "description": "Record not found"
            },
            "422": validation_error_response()
        }
    })
}

fn build_delete_operation(model_name: &str) -> Value {
    json!({
        "tags": [model_name],
        "summary": format!("Delete {model_name} by ID"),
        "security": [{ "bearerAuth": [] }],
        "responses": {
            "204": {
                "description": format!("{model_name} deleted successfully")
            },
            "404": {
                "description": "Record not found"
            }
        }
    })
}

fn field_to_json_schema(field: &Field) -> Value {
    let mut obj = Map::new();

    match &field.field_type {
        ResolvedType::Id | ResolvedType::Int | ResolvedType::BigInt => {
            obj.insert("type".to_string(), json!("integer"));
        }
        ResolvedType::Decimal(_) | ResolvedType::Double => {
            obj.insert("type".to_string(), json!("number"));
            obj.insert("format".to_string(), json!("double"));
        }
        ResolvedType::String(max) => {
            obj.insert("type".to_string(), json!("string"));
            if let Some(m) = max {
                obj.insert("maxLength".to_string(), json!(m));
            }
        }
        ResolvedType::Text => {
            obj.insert("type".to_string(), json!("string"));
        }
        ResolvedType::Boolean => {
            obj.insert("type".to_string(), json!("boolean"));
        }
        ResolvedType::DateTime => {
            obj.insert("type".to_string(), json!("string"));
            obj.insert("format".to_string(), json!("date-time"));
        }
        ResolvedType::Uuid => {
            obj.insert("type".to_string(), json!("string"));
            obj.insert("format".to_string(), json!("uuid"));
        }
        ResolvedType::Json => {
            obj.insert("type".to_string(), json!("object"));
        }
        ResolvedType::Bytes => {
            obj.insert("type".to_string(), json!("string"));
            obj.insert("format".to_string(), json!("binary"));
        }
        ResolvedType::Enum { name, .. } => {
            obj.insert(
                "$ref".to_string(),
                json!(format!("#/components/schemas/{name}")),
            );
        }
    }

    if let Some(min) = field.min_val {
        let (key, val) = match field.field_type {
            ResolvedType::String(_) | ResolvedType::Text => ("minLength", json!(min as u64)),
            _ => ("minimum", json!(min)),
        };
        obj.insert(key.to_string(), val);
    }

    if let Some(max) = field.max_len {
        let (key, val) = match field.field_type {
            ResolvedType::String(_) | ResolvedType::Text => ("maxLength", json!(max as u64)),
            _ => ("maximum", json!(max)),
        };
        obj.insert(key.to_string(), val);
    }

    if field.is_email {
        obj.insert("format".to_string(), json!("email"));
    }

    Value::Object(obj)
}

fn build_model_schema(model: &Model) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();

    for f in &model.fields {
        if is_sensitive_secret_field(&f.name) {
            continue;
        }
        props.insert(f.name.clone(), field_to_json_schema(f));
        if !f.optional {
            required.push(json!(f.name));
        }
    }

    json!({
        "type": "object",
        "description": format!("Domain model `{}`", model.name),
        "properties": props,
        "required": required
    })
}

fn build_create_request_schema(model: &Model) -> Value {
    let mut props = Map::new();
    let mut required = Vec::new();

    for f in &model.fields {
        if !is_editable_field_for_model(model, f) {
            continue;
        }
        props.insert(f.name.clone(), field_to_json_schema(f));
        if !f.optional && f.default_value.is_none() {
            required.push(json!(f.name));
        }
    }

    json!({
        "type": "object",
        "description": format!("Request body payload to create a `{}`", model.name),
        "properties": props,
        "required": required
    })
}

fn build_update_request_schema(model: &Model) -> Value {
    let mut props = Map::new();

    for f in &model.fields {
        if !is_editable_field_for_model(model, f) {
            continue;
        }
        props.insert(f.name.clone(), field_to_json_schema(f));
    }

    json!({
        "type": "object",
        "description": format!("Request body payload to partially update a `{}`", model.name),
        "properties": props
    })
}
