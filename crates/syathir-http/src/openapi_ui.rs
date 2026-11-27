//! Interactive OpenAPI UI & Programmatic OpenAPI v3.1 Builder.
//!
//! Provides:
//! - Fluent [`OpenApiBuilder`] for documenting custom manual routes & merging `.syathir` specs
//! - One-liner mounting of Scalar & Swagger UI directly into Syathir applications.

use std::collections::BTreeMap;

use axum::http::{header, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use axum::routing::get;
use axum::Router;
use serde_json::{json, Map, Value};

/// Location of an OpenAPI operation parameter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenApiParamIn {
    Path,
    Query,
    Header,
}

impl OpenApiParamIn {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Path => "path",
            Self::Query => "query",
            Self::Header => "header",
        }
    }
}

/// Parameter descriptor for an [`OpenApiOperation`].
#[derive(Debug, Clone)]
pub struct OpenApiParam {
    pub name: String,
    pub location: OpenApiParamIn,
    pub required: bool,
    pub schema_type: String,
    pub description: Option<String>,
}

impl OpenApiParam {
    pub fn to_json(&self) -> Value {
        let mut obj = Map::new();
        obj.insert("name".to_string(), json!(self.name));
        obj.insert("in".to_string(), json!(self.location.as_str()));
        obj.insert("required".to_string(), json!(self.required));
        obj.insert("schema".to_string(), json!({ "type": self.schema_type }));
        if let Some(desc) = &self.description {
            obj.insert("description".to_string(), json!(desc));
        }
        Value::Object(obj)
    }
}

/// Response descriptor for an [`OpenApiOperation`].
#[derive(Debug, Clone)]
pub struct OpenApiResponse {
    pub status: u16,
    pub description: String,
    pub json_schema: Option<Value>,
}

/// Fluent descriptor for a single HTTP route operation in OpenAPI 3.1.
#[derive(Debug, Clone, Default)]
pub struct OpenApiOperation {
    pub summary: String,
    pub description: Option<String>,
    pub operation_id: Option<String>,
    pub tags: Vec<String>,
    pub params: Vec<OpenApiParam>,
    pub request_body_schema: Option<Value>,
    pub responses: Vec<OpenApiResponse>,
    pub bearer_auth: bool,
}

impl OpenApiOperation {
    /// Create a new OpenAPI operation with a short summary.
    pub fn new(summary: impl Into<String>) -> Self {
        Self {
            summary: summary.into(),
            ..Self::default()
        }
    }

    pub fn description(mut self, desc: impl Into<String>) -> Self {
        self.description = Some(desc.into());
        self
    }

    pub fn operation_id(mut self, id: impl Into<String>) -> Self {
        self.operation_id = Some(id.into());
        self
    }

    pub fn tag(mut self, tag: impl Into<String>) -> Self {
        self.tags.push(tag.into());
        self
    }

    /// Mark this operation as requiring `bearerAuth`.
    pub fn bearer_secured(mut self) -> Self {
        self.bearer_auth = true;
        self
    }

    pub fn param(mut self, param: OpenApiParam) -> Self {
        self.params.push(param);
        self
    }

    /// Add a required URL path parameter (e.g. `id` of type `"string"` or `"integer"`).
    pub fn path_param(
        self,
        name: impl Into<String>,
        schema_type: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        self.param(OpenApiParam {
            name: name.into(),
            location: OpenApiParamIn::Path,
            required: true,
            schema_type: schema_type.into(),
            description: Some(description.into()),
        })
    }

    /// Add a query string parameter.
    pub fn query_param(
        self,
        name: impl Into<String>,
        schema_type: impl Into<String>,
        required: bool,
        description: impl Into<String>,
    ) -> Self {
        self.param(OpenApiParam {
            name: name.into(),
            location: OpenApiParamIn::Query,
            required,
            schema_type: schema_type.into(),
            description: Some(description.into()),
        })
    }

    /// Set an inline JSON Schema for `application/json` request body.
    pub fn json_body_schema(mut self, schema: Value) -> Self {
        self.request_body_schema = Some(schema);
        self
    }

    /// Reference a named component schema (`#/components/schemas/<name>`) for the JSON request body.
    pub fn json_body_ref(mut self, schema_name: impl AsRef<str>) -> Self {
        self.request_body_schema = Some(json!({
            "$ref": format!("#/components/schemas/{}", schema_name.as_ref())
        }));
        self
    }

    /// Add a documented HTTP status response with optional JSON body schema.
    pub fn response(
        mut self,
        status: u16,
        description: impl Into<String>,
        json_schema: Option<Value>,
    ) -> Self {
        self.responses.push(OpenApiResponse {
            status,
            description: description.into(),
            json_schema,
        });
        self
    }

    /// Add a documented HTTP status response referencing `#/components/schemas/<name>`.
    pub fn response_ref(
        self,
        status: u16,
        description: impl Into<String>,
        schema_name: impl AsRef<str>,
    ) -> Self {
        self.response(
            status,
            description,
            Some(json!({
                "$ref": format!("#/components/schemas/{}", schema_name.as_ref())
            })),
        )
    }

    pub fn to_json(&self) -> Value {
        let mut op = Map::new();
        op.insert("summary".to_string(), json!(self.summary));
        if let Some(desc) = &self.description {
            op.insert("description".to_string(), json!(desc));
        }
        if let Some(op_id) = &self.operation_id {
            op.insert("operationId".to_string(), json!(op_id));
        }
        if !self.tags.is_empty() {
            op.insert("tags".to_string(), json!(self.tags));
        }
        if !self.params.is_empty() {
            let params: Vec<Value> = self.params.iter().map(OpenApiParam::to_json).collect();
            op.insert("parameters".to_string(), Value::Array(params));
        }
        if let Some(schema) = &self.request_body_schema {
            op.insert(
                "requestBody".to_string(),
                json!({
                    "required": true,
                    "content": {
                        "application/json": {
                            "schema": schema
                        }
                    }
                }),
            );
        }
        if self.bearer_auth {
            op.insert("security".to_string(), json!([{ "bearerAuth": [] }]));
        }

        let mut responses = Map::new();
        if self.responses.is_empty() {
            responses.insert(
                "200".to_string(),
                json!({ "description": "Successful response" }),
            );
        } else {
            for r in &self.responses {
                let mut r_obj = Map::new();
                r_obj.insert("description".to_string(), json!(r.description));
                if let Some(schema) = &r.json_schema {
                    r_obj.insert(
                        "content".to_string(),
                        json!({
                            "application/json": {
                                "schema": schema
                            }
                        }),
                    );
                }
                responses.insert(r.status.to_string(), Value::Object(r_obj));
            }
        }
        op.insert("responses".to_string(), Value::Object(responses));
        Value::Object(op)
    }
}

/// Programmatic OpenAPI v3.1 specification builder for custom Syathir routes.
///
/// Can be used standalone or merged with specs generated from `schema.syathir` via [`OpenApiBuilder::merge_spec`].
#[derive(Debug, Clone)]
pub struct OpenApiBuilder {
    title: String,
    version: String,
    description: Option<String>,
    servers: Vec<Value>,
    paths: BTreeMap<String, Map<String, Value>>,
    schemas: BTreeMap<String, Value>,
    security_schemes: BTreeMap<String, Value>,
}

impl OpenApiBuilder {
    /// Start a new OpenAPI 3.1 document.
    pub fn new(title: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            version: version.into(),
            description: None,
            servers: Vec::new(),
            paths: BTreeMap::new(),
            schemas: BTreeMap::new(),
            security_schemes: BTreeMap::new(),
        }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }

    pub fn server(mut self, url: impl Into<String>, description: impl Into<String>) -> Self {
        self.servers.push(json!({
            "url": url.into(),
            "description": description.into(),
        }));
        self
    }

    /// Enable standard HTTP Bearer (JWT / API token) security scheme (`bearerAuth`).
    pub fn bearer_auth(mut self) -> Self {
        self.security_schemes.insert(
            "bearerAuth".to_string(),
            json!({
                "type": "http",
                "scheme": "bearer",
                "bearerFormat": "JWT"
            }),
        );
        self
    }

    /// Enable custom API key header security scheme (`apiKeyAuth`).
    pub fn api_key_header(mut self, header_name: impl Into<String>) -> Self {
        self.security_schemes.insert(
            "apiKeyAuth".to_string(),
            json!({
                "type": "apiKey",
                "in": "header",
                "name": header_name.into()
            }),
        );
        self
    }

    /// Register a reusable component JSON schema (`#/components/schemas/<name>`).
    pub fn schema(mut self, name: impl Into<String>, schema: Value) -> Self {
        self.schemas.insert(name.into(), schema);
        self
    }

    /// Merge paths and component schemas from an existing OpenAPI JSON document
    /// (for example, generated from `schema.syathir`), allowing custom manual routes to augment it.
    pub fn merge_spec(mut self, spec: &Value) -> Self {
        if let Some(paths) = spec.get("paths").and_then(Value::as_object) {
            for (path, methods_val) in paths {
                if let Some(methods) = methods_val.as_object() {
                    let entry = self.paths.entry(path.clone()).or_default();
                    for (method, op) in methods {
                        entry.insert(method.to_lowercase(), op.clone());
                    }
                }
            }
        }
        if let Some(components) = spec.get("components").and_then(Value::as_object) {
            if let Some(schemas) = components.get("schemas").and_then(Value::as_object) {
                for (name, schema) in schemas {
                    self.schemas.insert(name.clone(), schema.clone());
                }
            }
            if let Some(sec) = components.get("securitySchemes").and_then(Value::as_object) {
                for (name, scheme) in sec {
                    self.security_schemes.insert(name.clone(), scheme.clone());
                }
            }
        }
        self
    }

    /// Register an operation for an arbitrary HTTP method and route path.
    ///
    /// Axum-style `:id` segments are automatically normalized to OpenAPI `{id}` syntax.
    pub fn route(
        mut self,
        method: &str,
        path: impl AsRef<str>,
        operation: OpenApiOperation,
    ) -> Self {
        let normalized_path = normalize_openapi_path(path.as_ref());
        let entry = self.paths.entry(normalized_path).or_default();
        entry.insert(method.to_ascii_lowercase(), operation.to_json());
        self
    }

    pub fn get(self, path: impl AsRef<str>, operation: OpenApiOperation) -> Self {
        self.route("get", path, operation)
    }

    pub fn post(self, path: impl AsRef<str>, operation: OpenApiOperation) -> Self {
        self.route("post", path, operation)
    }

    pub fn put(self, path: impl AsRef<str>, operation: OpenApiOperation) -> Self {
        self.route("put", path, operation)
    }

    pub fn patch(self, path: impl AsRef<str>, operation: OpenApiOperation) -> Self {
        self.route("patch", path, operation)
    }

    pub fn delete(self, path: impl AsRef<str>, operation: OpenApiOperation) -> Self {
        self.route("delete", path, operation)
    }

    /// Build the OpenAPI 3.1 JSON [`Value`].
    pub fn build(&self) -> Value {
        let mut info = Map::new();
        info.insert("title".to_string(), json!(self.title));
        info.insert("version".to_string(), json!(self.version));
        if let Some(desc) = &self.description {
            info.insert("description".to_string(), json!(desc));
        }

        let mut paths = Map::new();
        for (p, methods) in &self.paths {
            paths.insert(p.clone(), Value::Object(methods.clone()));
        }

        let mut doc = Map::new();
        doc.insert("openapi".to_string(), json!("3.1.0"));
        doc.insert("info".to_string(), Value::Object(info));
        if !self.servers.is_empty() {
            doc.insert("servers".to_string(), Value::Array(self.servers.clone()));
        }
        doc.insert("paths".to_string(), Value::Object(paths));

        if !self.schemas.is_empty() || !self.security_schemes.is_empty() {
            let mut components = Map::new();
            if !self.schemas.is_empty() {
                let schemas: Map<String, Value> = self
                    .schemas
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                components.insert("schemas".to_string(), Value::Object(schemas));
            }
            if !self.security_schemes.is_empty() {
                let sec: Map<String, Value> = self
                    .security_schemes
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect();
                components.insert("securitySchemes".to_string(), Value::Object(sec));
            }
            doc.insert("components".to_string(), Value::Object(components));
        }

        Value::Object(doc)
    }

    /// Render the OpenAPI 3.1 specification as a pretty JSON string.
    pub fn to_json_string(&self) -> String {
        serde_json::to_string_pretty(&self.build()).unwrap_or_else(|_| "{}".to_string())
    }

    /// Build an Axum [`Router`] serving:
    /// - OpenAPI JSON spec at `spec_path` (e.g. `"/openapi.json"`)
    /// - Interactive Scalar UI at `docs_path` (e.g. `"/docs"`)
    /// - Swagger UI at `"{docs_path}/swagger"` (e.g. `"/docs/swagger"`)
    pub fn into_router(self, docs_path: &str, spec_path: &str) -> Router {
        let spec_json = self.to_json_string();
        let scalar_html = render_scalar_html(spec_path, &self.title);
        let swagger_html = render_swagger_html(spec_path, &self.title);
        let swagger_path = format!("{}/swagger", docs_path.trim_end_matches('/'));

        Router::new()
            .route(
                spec_path,
                get(move || {
                    let body = spec_json.clone();
                    async move {
                        (
                            StatusCode::OK,
                            [(header::CONTENT_TYPE, "application/json; charset=utf-8")],
                            body,
                        )
                    }
                }),
            )
            .route(
                docs_path,
                get(move || {
                    let html = scalar_html.clone();
                    async move { Html(html) }
                }),
            )
            .route(
                &swagger_path,
                get(move || {
                    let html = swagger_html.clone();
                    async move { Html(html) }
                }),
            )
    }
}

fn normalize_openapi_path(path: &str) -> String {
    let trimmed = if path.starts_with('/') {
        path.to_string()
    } else {
        format!("/{path}")
    };
    trimmed
        .split('/')
        .map(|seg| {
            if let Some(param) = seg.strip_prefix(':') {
                format!("{{{param}}}")
            } else {
                seg.to_string()
            }
        })
        .collect::<Vec<_>>()
        .join("/")
}

/// Render self-contained HTML for the modern [Scalar](https://github.com/scalar/scalar) API reference interface.
pub fn render_scalar_html(spec_url_or_json: &str, title: &str) -> String {
    // If the input is valid JSON, embed as inline data attribute; otherwise treat as spec URL
    let data_attr = if serde_json::from_str::<Value>(spec_url_or_json).is_ok() {
        format!(r#"data-spec='{}'"#, html_escape_attr(spec_url_or_json))
    } else {
        format!(r#"data-url="{}""#, html_escape(spec_url_or_json))
    };

    format!(
        r#"<!doctype html>
<html>
  <head>
    <title>{title}</title>
    <meta charset="utf-8" />
    <meta name="viewport" content="width=device-width, initial-scale=1" />
    <style>
      body {{ margin: 0; padding: 0; }}
    </style>
  </head>
  <body>
    <script
      id="api-reference"
      {data_attr}
      src="https://cdn.jsdelivr.net/npm/@scalar/api-reference"
    ></script>
  </body>
</html>"#,
        title = html_escape(title),
        data_attr = data_attr
    )
}

/// Render self-contained HTML for classic [Swagger UI](https://swagger.io/tools/swagger-ui/).
pub fn render_swagger_html(spec_url_or_json: &str, title: &str) -> String {
    let url_config = if serde_json::from_str::<Value>(spec_url_or_json).is_ok() {
        format!("spec: {},", spec_url_or_json.replace("</", "<\\/"))
    } else {
        let escaped_url = spec_url_or_json
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace("</", "<\\/");
        format!("url: '{}',", escaped_url)
    };

    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
  <meta charset="UTF-8">
  <title>{title}</title>
  <link rel="stylesheet" href="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui.css" />
  <style>
    html {{ box-sizing: border-box; overflow: -moz-scrollbars-vertical; overflow-y: scroll; }}
    *, *:before, *:after {{ box-sizing: inherit; }}
    body {{ margin:0; background: #fafafa; }}
  </style>
</head>
<body>
  <div id="swagger-ui"></div>
  <script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-bundle.js"></script>
  <script src="https://cdn.jsdelivr.net/npm/swagger-ui-dist@5/swagger-ui-standalone-preset.js"></script>
  <script>
    window.onload = function() {{
      SwaggerUIBundle({{
        {url_config}
        dom_id: '#swagger-ui',
        deepLinking: true,
        presets: [
          SwaggerUIBundle.presets.apis,
          SwaggerUIStandalonePreset
        ],
        layout: "StandaloneLayout"
      }});
    }};
  </script>
</body>
</html>"#,
        title = html_escape(title),
        url_config = url_config
    )
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#39;")
}

fn html_escape_attr(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#39;")
}

/// Handler serving Scalar UI.
pub async fn scalar_handler(
    Html(html): Html<String>,
) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

/// Handler serving Swagger UI.
pub async fn swagger_handler(
    Html(html): Html<String>,
) -> Response {
    (StatusCode::OK, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_render_scalar_with_url() {
        let html = render_scalar_html("/openapi.json", "My API Docs");
        assert!(html.contains("My API Docs"));
        assert!(html.contains(r#"data-url="/openapi.json""#));
        assert!(html.contains("@scalar/api-reference"));
    }

    #[test]
    fn test_render_scalar_with_inline_json() {
        let json = r#"{"openapi":"3.1.0","info":{"title":"Demo","version":"1.0"}}"#;
        let html = render_scalar_html(json, "Inline API Docs");
        assert!(html.contains("data-spec="));
    }

    #[test]
    fn test_render_swagger_with_url() {
        let html = render_swagger_html("/openapi.json", "Swagger API");
        assert!(html.contains("Swagger API"));
        assert!(html.contains("url: '/openapi.json'"));
        assert!(html.contains("swagger-ui-bundle.js"));
    }

    #[test]
    fn test_openapi_builder_custom_routes_and_merge() {
        let existing_schema_spec = json!({
            "openapi": "3.1.0",
            "paths": {
                "/api/posts": {
                    "get": { "summary": "List posts" }
                }
            },
            "components": {
                "schemas": {
                    "Post": {
                        "type": "object",
                        "properties": { "id": { "type": "string" } }
                    }
                }
            }
        });

        let spec = OpenApiBuilder::new("Syathir Commerce API", "1.2.0")
            .description("Unified schema + custom route OpenAPI spec")
            .server("https://api.example.com", "Production")
            .bearer_auth()
            .merge_spec(&existing_schema_spec)
            .schema(
                "CheckoutInput",
                json!({
                    "type": "object",
                    "required": ["cart_id"],
                    "properties": { "cart_id": { "type": "string" } }
                }),
            )
            .post(
                "/api/orders/:id/checkout",
                OpenApiOperation::new("Checkout order")
                    .tag("Orders")
                    .operation_id("checkoutOrder")
                    .bearer_secured()
                    .path_param("id", "string", "Order UUID")
                    .json_body_ref("CheckoutInput")
                    .response(200, "Order checked out", None)
                    .response(422, "Validation failed", None),
            )
            .build();

        assert_eq!(spec["openapi"], "3.1.0");
        assert_eq!(spec["info"]["title"], "Syathir Commerce API");
        assert_eq!(spec["paths"]["/api/posts"]["get"]["summary"], "List posts");
        assert_eq!(
            spec["paths"]["/api/orders/{id}/checkout"]["post"]["operationId"],
            "checkoutOrder"
        );
        assert_eq!(
            spec["paths"]["/api/orders/{id}/checkout"]["post"]["parameters"][0]["name"],
            "id"
        );
        assert!(spec["components"]["schemas"]["Post"].is_object());
        assert!(spec["components"]["schemas"]["CheckoutInput"].is_object());
        assert!(spec["components"]["securitySchemes"]["bearerAuth"].is_object());
    }
}
