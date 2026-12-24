use serde_json::{json, Map, Value};

use super::super::ir::{Field, Model, ResolvedType, Schema};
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
    let clean_prefix = {
        let p = api_prefix.trim().trim_end_matches('/');
        if p.is_empty() || p == "/" {
            String::new()
        } else if p.starts_with('/') {
            p.to_string()
        } else {
            format!("/{p}")
        }
    };
    let mut paths_map = Map::new();
    let mut schemas_map = Map::new();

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

    schemas_map.insert(
        "PaginationMeta".to_string(),
        json!({
            "type": "object",
            "properties": {
                "page": { "type": "integer" },
                "per_page": { "type": "integer" },
                "total": { "type": "integer" },
                "last_page": { "type": "integer" }
            },
            "required": ["page", "per_page", "total", "last_page"]
        }),
    );

    for model in &schema.models {
        let model_name = &model.name;
        let plural = to_snake_plural(model_name);

        let model_schema = build_model_schema(model);
        schemas_map.insert(model_name.clone(), model_schema);

        let create_req_schema = build_create_request_schema(model);
        schemas_map.insert(format!("Create{model_name}Request"), create_req_schema);

        let update_req_schema = build_update_request_schema(model);
        schemas_map.insert(format!("Update{model_name}Request"), update_req_schema);

        let collection_path = format!("{clean_prefix}/{plural}");
        paths_map.insert(
            collection_path.clone(),
            json!({
                "get": {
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
                            "content": {
                                "application/json": {
                                    "schema": {
                                        "type": "object",
                                        "properties": {
                                            "success": { "type": "boolean" },
                                            "data": {
                                                "type": "object",
                                                "properties": {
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
                                                "required": ["data", "meta"]
                                            }
                                        },
                                        "required": ["success", "data"]
                                    }
                                }
                            }
                        }
                    }
                },
                "post": {
                    "tags": [model_name],
                    "summary": format!("Create a new {model_name}"),
                    "security": [{ "bearerAuth": [] }],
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

        let pk_field = model.primary_field().or_else(|| {
            model
                .primary_keys
                .first()
                .and_then(|pk_name| model.fields.iter().find(|f| &f.name == pk_name))
        });
        let (pk_name, pk_schema) = match pk_field {
            Some(f) => (f.name.clone(), field_to_json_schema(f)),
            None => ("id".to_string(), json!({ "type": "integer" })),
        };
        let item_path = format!("{collection_path}/{{{pk_name}}}");
        paths_map.insert(
            item_path,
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
                "get": {
                    "tags": [model_name],
                    "summary": format!("Get {model_name} by ID"),
                    "security": [{ "bearerAuth": [] }],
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
                    "security": [{ "bearerAuth": [] }],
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
                    "security": [{ "bearerAuth": [] }],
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
                    "security": [{ "bearerAuth": [] }],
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
