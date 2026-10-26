//! OpenAPI v3.1 specification generator for `.syathir` Schema DSL.
//!
//! Produces fully compliant OpenAPI 3.1 JSON definitions including:
//! - RESTful paths (`/api/<plural>` and `/api/<plural>/{id}`)
//! - JSON Schema components for Models, Enums, and FormRequest DTOs
//! - Validation rules (`minLength`, `maxLength`, `minimum`, `maximum`, `format: "email"`)
//! - Multi-tenant metadata tags

use serde_json::{json, Map, Value};

use super::super::ir::{Field, Model, ResolvedType, Schema};
use super::sql::to_snake_plural;

/// Generate OpenAPI 3.1 JSON specification from validated Syathir Schema.
pub fn generate_openapi_spec(schema: &Schema, title: &str, version: &str) -> Value {
    let mut paths_map = Map::new();
    let mut schemas_map = Map::new();

    // 1. Generate schemas for Enums
    for e in &schema.enums {
        let enum_variants: Vec<Value> = e.variants.iter().map(|v| json!(v)).collect();
        schemas_map.insert(
            e.name.clone(),
            json!({
                "type": "string",
                "enum": enum_variants,
                "description": format!("Enum `{}`", e.name)
            }),
        );
    }

    // Standard pagination metadata schema
    schemas_map.insert(
        "PaginationMeta".to_string(),
        json!({
            "type": "object",
            "properties": {
                "current_page": { "type": "integer" },
                "per_page": { "type": "integer" },
                "total": { "type": "integer" },
                "last_page": { "type": "integer" },
                "from": { "type": ["integer", "null"] },
                "to": { "type": ["integer", "null"] }
            },
            "required": ["current_page", "per_page", "total", "last_page"]
        }),
    );

    // 2. Generate schemas and endpoints for each Model
    for model in &schema.models {
        let model_name = &model.name;
        let plural = to_snake_plural(model_name);

        // Model Schema
        let model_schema = build_model_schema(model);
        schemas_map.insert(model_name.clone(), model_schema);

        // Create Request Schema
        let create_req_schema = build_create_request_schema(model);
        schemas_map.insert(format!("Create{model_name}Request"), create_req_schema);

        // Update Request Schema
        let update_req_schema = build_update_request_schema(model);
        schemas_map.insert(format!("Update{model_name}Request"), update_req_schema);

        // Path /api/<plural>
        let collection_path = format!("/api/{plural}");
        paths_map.insert(
            collection_path,
            json!({
                "get": {
                    "tags": [model_name],
                    "summary": format!("List all {plural}"),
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
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "success": { "type": "boolean" },
                                            "data": {
                                                "type": "array",
                                                "items": {
                                                    "$ref": format!("#/components/schemas/{model_name}")
                                                }
                                            },
                                            "meta": {
                                                "$ref": "#/components/schemas/PaginationMeta"
                                            }
                                        },
                                        "required": ["success", "data", "meta"]
                                    }
                                }
                            }
                        }
                    }
                },
                "post": {
                    "tags": [model_name],
                    "summary": format!("Create a new {model_name}"),
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "$ref": format!("#/components/schemas/Create{model_name}Request")
                                }
                            }
                        }
                    },
                    "responses": {
                        "201": {
                            "description": format!("{model_name} created successfully"),
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": format!("#/components/schemas/{model_name}")
                                    }
                                }
                            }
                        },
                        "422": {
                            "description": "Validation error",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": "#/components/schemas/ValidationError"
                                    }
                                }
                            }
                        }
                    }
                }
            }),
        );

        // Path /api/<plural>/{id}
        let item_path = format!("/api/{plural}/{{id}}");
        paths_map.insert(
            item_path,
            json!({
                "parameters": [
                    {
                        "name": "id",
                        "in": "path",
                        "required": true,
                        "description": format!("ID of the {model_name}"),
                        "schema": {
                            "type": "integer"
                        }
                    }
                ],
                "get": {
                    "tags": [model_name],
                    "summary": format!("Get {model_name} by ID"),
                    "responses": {
                        "200": {
                            "description": "Record found",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": format!("#/components/schemas/{model_name}")
                                    }
                                }
                            }
                        },
                        "404": {
                            "description": "Record not found"
                        }
                    }
                },
                "put": {
                    "tags": [model_name],
                    "summary": format!("Replace/Update {model_name} by ID"),
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "$ref": format!("#/components/schemas/Update{model_name}Request")
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": format!("{model_name} updated successfully"),
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": format!("#/components/schemas/{model_name}")
                                    }
                                }
                            }
                        },
                        "404": {
                            "description": "Record not found"
                        },
                        "422": {
                            "description": "Validation error",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": "#/components/schemas/ValidationError"
                                    }
                                }
                            }
                        }
                    }
                },
                "patch": {
                    "tags": [model_name],
                    "summary": format!("Update {model_name} by ID"),
                    "requestBody": {
                        "required": true,
                        "content": {
                            "application/json": {
                                "schema": {
                                    "$ref": format!("#/components/schemas/Update{model_name}Request")
                                }
                            }
                        }
                    },
                    "responses": {
                        "200": {
                            "description": format!("{model_name} updated successfully"),
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": format!("#/components/schemas/{model_name}")
                                    }
                                }
                            }
                        },
                        "404": {
                            "description": "Record not found"
                        },
                        "422": {
                            "description": "Validation error",
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "$ref": "#/components/schemas/ValidationError"
                                    }
                                }
                            }
                        }
                    }
                },
                "delete": {
                    "tags": [model_name],
                    "summary": format!("Delete {model_name} by ID"),
                    "responses": {
                        "204": {
                            "description": format!("{model_name} deleted successfully")
                        },
                        "404": {
                            "description": "Record not found"
                        }
                    }
                }
            }),
        );
    }

    // Common ValidationError schema matching syathir-validation runtime envelope
    schemas_map.insert(
        "ValidationError".to_string(),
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
        }),
    );

    json!({
        "openapi": "3.1.0",
        "info": {
            "title": title,
            "version": version,
            "description": "Syathir Enterprise Application API — precision in motion."
        },
        "paths": paths_map,
        "components": {
            "schemas": schemas_map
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

    // Directives
    if let Some(min) = field.min_val {
        match field.field_type {
            ResolvedType::String(_) | ResolvedType::Text => {
                obj.insert("minLength".to_string(), json!(min as u64));
            }
            _ => {
                obj.insert("minimum".to_string(), json!(min));
            }
        }
    }

    if let Some(max) = field.max_len {
        match field.field_type {
            ResolvedType::String(_) | ResolvedType::Text => {
                obj.insert("maxLength".to_string(), json!(max as u64));
            }
            _ => {
                obj.insert("maximum".to_string(), json!(max));
            }
        }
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
        props.insert(f.name.clone(), field_to_json_schema(f));
    }

    json!({
        "type": "object",
        "description": format!("Request body payload to partially update a `{}`", model.name),
        "properties": props
    })
}
