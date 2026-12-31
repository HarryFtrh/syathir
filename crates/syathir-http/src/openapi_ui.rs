use std::collections::BTreeMap;

use axum::http::{header, StatusCode};
use axum::response::Html;
use axum::routing::get;
use axum::Router;
use serde_json::{json, Map, Value};

/// Trait for DTOs that can describe their OpenAPI 3.1 JSON Schema for auto-OpenAPI routes.
/// Can be derived with `#[derive(OpenApiSchema)]` from `syathir-macros` or implemented manually.
pub trait OpenApiSchema {
    fn schema_name() -> &'static str;
    fn json_schema() -> Value;
}

/// Enumeration of `OpenApiParamIn` variants for openapi ui.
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

/// `OpenApiParam` type for openapi ui.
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

/// Response or result type `OpenApiResponse` for openapi ui.
#[derive(Debug, Clone)]
pub struct OpenApiResponse {
    pub status: u16,
    pub description: String,
    pub json_schema: Option<Value>,
}

/// `OpenApiOperation` type for openapi ui.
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

    pub fn bearer_secured(mut self) -> Self {
        self.bearer_auth = true;
        self
    }

    pub fn param(mut self, param: OpenApiParam) -> Self {
        self.params.push(param);
        self
    }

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

    pub fn json_body_schema(mut self, schema: Value) -> Self {
        self.request_body_schema = Some(schema);
        self
    }

    pub fn json_body_ref(mut self, schema_name: impl AsRef<str>) -> Self {
        self.request_body_schema = Some(json!({
            "$ref": format!("#/components/schemas/{}", schema_name.as_ref())
        }));
        self
    }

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

/// Builder for constructing `OpenApiBuilder` in openapi ui.
#[derive(Debug, Clone)]
pub struct OpenApiBuilder {
    title: String,
    version: String,
    description: Option<String>,
    servers: Vec<Value>,
    paths: BTreeMap<String, Map<String, Value>>,
    schemas: BTreeMap<String, Value>,
    security_schemes: BTreeMap<String, Value>,
    scalar_integrity: Option<String>,
    swagger_css_integrity: Option<String>,
    swagger_bundle_integrity: Option<String>,
    swagger_preset_integrity: Option<String>,
}

impl OpenApiBuilder {
    pub fn new(title: impl Into<String>, version: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            version: version.into(),
            description: None,
            servers: Vec::new(),
            paths: BTreeMap::new(),
            schemas: BTreeMap::new(),
            security_schemes: BTreeMap::new(),
            scalar_integrity: None,
            swagger_css_integrity: None,
            swagger_bundle_integrity: None,
            swagger_preset_integrity: None,
        }
    }

    pub fn scalar_integrity(mut self, integrity: impl Into<String>) -> Self {
        self.scalar_integrity = Some(integrity.into());
        self
    }

    pub fn swagger_integrity(
        mut self,
        css_integrity: impl Into<String>,
        bundle_integrity: impl Into<String>,
        preset_integrity: impl Into<String>,
    ) -> Self {
        self.swagger_css_integrity = Some(css_integrity.into());
        self.swagger_bundle_integrity = Some(bundle_integrity.into());
        self.swagger_preset_integrity = Some(preset_integrity.into());
        self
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

    pub fn schema(mut self, name: impl Into<String>, schema: Value) -> Self {
        self.schemas.insert(name.into(), schema);
        self
    }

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

    pub fn merge_route_group(mut self, group: &crate::routing::RouteGroup) -> Self {
        for (name, schema) in group.openapi_schemas() {
            self = self.schema(name, schema.clone());
        }
        for entry in group.openapi_entries() {
            let summary = entry
                .summary
                .clone()
                .unwrap_or_else(|| format!("{} {}", entry.method.to_ascii_uppercase(), entry.path));
            let mut op = OpenApiOperation::new(summary);
            if !group.is_route_public(&entry.method, &entry.path) {
                op = op.bearer_secured();
            }
            for tag in &entry.tags {
                op = op.tag(tag.clone());
            }
            for seg in entry.path.split('/') {
                if let Some(param) = seg
                    .strip_prefix('{')
                    .and_then(|s| s.strip_suffix('}'))
                    .or_else(|| seg.strip_prefix(':'))
                {
                    op = op.path_param(param, "string", format!("Path parameter {param}"));
                }
            }
            if let Some((_, _, req_s, resp_s)) = group
                .openapi_route_schemas()
                .iter()
                .find(|(m, p, _, _)| m.eq_ignore_ascii_case(&entry.method) && p == &entry.path)
            {
                if let Some(ref rs) = req_s {
                    op = op.json_body_ref(rs);
                }
                if let Some(ref resps) = resp_s {
                    op = op.response_ref(200, "Successful response", resps);
                }
            }
            self = self.route(&entry.method, &entry.path, op);
        }
        self
    }

    pub fn from_route_groups(
        title: impl Into<String>,
        version: impl Into<String>,
        groups: &[&crate::routing::RouteGroup],
    ) -> Self {
        let mut builder = Self::new(title, version).bearer_auth();
        for g in groups {
            builder = builder.merge_route_group(g);
        }
        builder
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

    pub fn to_json_string(&self) -> String {
        serde_json::to_string_pretty(&self.build()).unwrap_or_else(|_| "{}".to_string())
    }

    pub fn into_router(self, docs_path: &str, spec_path: &str) -> Router {
        let spec_json = self.to_json_string();
        let scalar_src = syathir_core::env_or("OPENAPI_SCALAR_ASSET_URL", DEFAULT_SCALAR_ASSET_URL);
        let scalar_sri = self
            .scalar_integrity
            .or_else(|| env_optional("OPENAPI_SCALAR_INTEGRITY"));
        let scalar_html = render_scalar_html_with_asset_and_integrity(
            spec_path,
            &self.title,
            &scalar_src,
            scalar_sri.as_deref(),
        );
        let css_url = syathir_core::env_or("OPENAPI_SWAGGER_CSS_URL", DEFAULT_SWAGGER_CSS_URL);
        let bundle_url =
            syathir_core::env_or("OPENAPI_SWAGGER_BUNDLE_URL", DEFAULT_SWAGGER_BUNDLE_URL);
        let preset_url =
            syathir_core::env_or("OPENAPI_SWAGGER_PRESET_URL", DEFAULT_SWAGGER_PRESET_URL);
        let css_sri = self
            .swagger_css_integrity
            .or_else(|| env_optional("OPENAPI_SWAGGER_CSS_INTEGRITY"));
        let bundle_sri = self
            .swagger_bundle_integrity
            .or_else(|| env_optional("OPENAPI_SWAGGER_BUNDLE_INTEGRITY"));
        let preset_sri = self
            .swagger_preset_integrity
            .or_else(|| env_optional("OPENAPI_SWAGGER_PRESET_INTEGRITY"));
        let swagger_html = render_swagger_html_with_assets_and_integrity(
            spec_path,
            &self.title,
            &css_url,
            &bundle_url,
            &preset_url,
            css_sri.as_deref(),
            bundle_sri.as_deref(),
            preset_sri.as_deref(),
        );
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

pub const DEFAULT_SCALAR_ASSET_URL: &str =
    "https://cdn.jsdelivr.net/npm/@scalar/api-reference@1.25.0";
pub const DEFAULT_SWAGGER_CSS_URL: &str =
    "https://cdn.jsdelivr.net/npm/swagger-ui-dist@5.18.2/swagger-ui.css";
pub const DEFAULT_SWAGGER_BUNDLE_URL: &str =
    "https://cdn.jsdelivr.net/npm/swagger-ui-dist@5.18.2/swagger-ui-bundle.js";
pub const DEFAULT_SWAGGER_PRESET_URL: &str =
    "https://cdn.jsdelivr.net/npm/swagger-ui-dist@5.18.2/swagger-ui-standalone-preset.js";

fn env_optional(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
}

fn format_integrity_attr(integrity: Option<&str>) -> String {
    match integrity.map(str::trim).filter(|s| !s.is_empty()) {
        Some(hash) => format!(r#" integrity="{}""#, crate::security::escape_html(hash)),
        None => String::new(),
    }
}

pub fn render_scalar_html(spec_url_or_json: &str, title: &str) -> String {
    let script_src = syathir_core::env_or("OPENAPI_SCALAR_ASSET_URL", DEFAULT_SCALAR_ASSET_URL);
    let integrity = env_optional("OPENAPI_SCALAR_INTEGRITY");
    render_scalar_html_with_asset_and_integrity(
        spec_url_or_json,
        title,
        &script_src,
        integrity.as_deref(),
    )
}

fn expand_placeholders(template: &str, replacements: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(pos) = rest.find("{{") {
        out.push_str(&rest[..pos]);
        let after = &rest[pos..];
        if let Some((placeholder, value)) = replacements
            .iter()
            .find(|(placeholder, _)| after.starts_with(placeholder))
        {
            out.push_str(value);
            rest = &after[placeholder.len()..];
        } else {
            out.push_str("{{");
            rest = &after[2..];
        }
    }
    out.push_str(rest);
    out
}

pub fn render_scalar_html_with_asset(
    spec_url_or_json: &str,
    title: &str,
    script_src: &str,
) -> String {
    render_scalar_html_with_asset_and_integrity(spec_url_or_json, title, script_src, None)
}

pub fn render_scalar_html_with_asset_and_integrity(
    spec_url_or_json: &str,
    title: &str,
    script_src: &str,
    integrity: Option<&str>,
) -> String {
    let data_attr = if serde_json::from_str::<Value>(spec_url_or_json).is_ok() {
        format!(
            r"data-spec='{}'",
            crate::security::escape_html(spec_url_or_json)
        )
    } else {
        format!(
            r#"data-url="{}""#,
            crate::security::escape_html(spec_url_or_json)
        )
    };

    let escaped_title = crate::security::escape_html(title);
    let escaped_script_src = crate::security::escape_html(script_src);
    let integrity_attr = format_integrity_attr(integrity);

    expand_placeholders(
        include_str!("assets/scalar.html"),
        &[
            ("{{TITLE}}", &escaped_title),
            ("{{DATA_ATTR}}", &data_attr),
            ("{{SCRIPT_SRC}}", &escaped_script_src),
            ("{{INTEGRITY_ATTR}}", &integrity_attr),
        ],
    )
}

pub fn render_swagger_html(spec_url_or_json: &str, title: &str) -> String {
    let css_url = syathir_core::env_or("OPENAPI_SWAGGER_CSS_URL", DEFAULT_SWAGGER_CSS_URL);
    let bundle_url = syathir_core::env_or("OPENAPI_SWAGGER_BUNDLE_URL", DEFAULT_SWAGGER_BUNDLE_URL);
    let preset_url = syathir_core::env_or("OPENAPI_SWAGGER_PRESET_URL", DEFAULT_SWAGGER_PRESET_URL);
    let css_sri = env_optional("OPENAPI_SWAGGER_CSS_INTEGRITY");
    let bundle_sri = env_optional("OPENAPI_SWAGGER_BUNDLE_INTEGRITY");
    let preset_sri = env_optional("OPENAPI_SWAGGER_PRESET_INTEGRITY");
    render_swagger_html_with_assets_and_integrity(
        spec_url_or_json,
        title,
        &css_url,
        &bundle_url,
        &preset_url,
        css_sri.as_deref(),
        bundle_sri.as_deref(),
        preset_sri.as_deref(),
    )
}

pub fn render_swagger_html_with_assets(
    spec_url_or_json: &str,
    title: &str,
    css_url: &str,
    bundle_url: &str,
    preset_url: &str,
) -> String {
    render_swagger_html_with_assets_and_integrity(
        spec_url_or_json,
        title,
        css_url,
        bundle_url,
        preset_url,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn render_swagger_html_with_assets_and_integrity(
    spec_url_or_json: &str,
    title: &str,
    css_url: &str,
    bundle_url: &str,
    preset_url: &str,
    css_integrity: Option<&str>,
    bundle_integrity: Option<&str>,
    preset_integrity: Option<&str>,
) -> String {
    let url_config = if serde_json::from_str::<Value>(spec_url_or_json).is_ok() {
        format!("spec: {},", spec_url_or_json.replace("</", "<\\/"))
    } else {
        let escaped_url = spec_url_or_json
            .replace('\\', "\\\\")
            .replace('\'', "\\'")
            .replace('\n', "\\n")
            .replace('\r', "\\r")
            .replace("</", "<\\/");
        format!("url: '{escaped_url}',")
    };

    let escaped_title = crate::security::escape_html(title);
    let escaped_css_url = crate::security::escape_html(css_url);
    let css_integrity_attr = format_integrity_attr(css_integrity);
    let escaped_bundle_url = crate::security::escape_html(bundle_url);
    let bundle_integrity_attr = format_integrity_attr(bundle_integrity);
    let escaped_preset_url = crate::security::escape_html(preset_url);
    let preset_integrity_attr = format_integrity_attr(preset_integrity);

    expand_placeholders(
        include_str!("assets/swagger.html"),
        &[
            ("{{TITLE}}", &escaped_title),
            ("{{URL_CONFIG}}", &url_config),
            ("{{CSS_URL}}", &escaped_css_url),
            ("{{CSS_INTEGRITY_ATTR}}", &css_integrity_attr),
            ("{{BUNDLE_URL}}", &escaped_bundle_url),
            ("{{BUNDLE_INTEGRITY_ATTR}}", &bundle_integrity_attr),
            ("{{PRESET_URL}}", &escaped_preset_url),
            ("{{PRESET_INTEGRITY_ATTR}}", &preset_integrity_attr),
        ],
    )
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

    #[test]
    fn test_openapi_ui_custom_airgapped_assets() {
        let scalar =
            render_scalar_html_with_asset("/openapi.json", "Internal API", "/assets/scalar.js");
        assert!(scalar.contains(r#"src="/assets/scalar.js""#));

        let swagger = render_swagger_html_with_assets(
            "/openapi.json",
            "Internal API",
            "/assets/swagger-ui.css",
            "/assets/swagger-bundle.js",
            "/assets/swagger-preset.js",
        );
        assert!(swagger.contains(r#"href="/assets/swagger-ui.css""#));
        assert!(swagger.contains(r#"src="/assets/swagger-bundle.js""#));
        assert!(swagger.contains(r#"src="/assets/swagger-preset.js""#));
        assert!(scalar.contains(r#"crossorigin="anonymous""#));
        assert!(scalar.contains(r#"referrerpolicy="no-referrer""#));
        assert_eq!(swagger.matches(r#"crossorigin="anonymous""#).count(), 3);
        assert_eq!(
            swagger.matches(r#"referrerpolicy="no-referrer""#).count(),
            3
        );
    }

    #[tokio::test]
    async fn test_openapi_ui_configurable_sri_integrity() {
        use tower::ServiceExt;

        let scalar_plain =
            render_scalar_html_with_asset_and_integrity("/openapi.json", "API", "/s.js", None);
        assert!(!scalar_plain.contains("integrity="));

        let scalar_sri = render_scalar_html_with_asset_and_integrity(
            "/openapi.json",
            "API",
            "/s.js",
            Some("sha384-TESTSCALAR"),
        );
        assert!(scalar_sri.contains(r#"integrity="sha384-TESTSCALAR""#));

        let swagger_plain = render_swagger_html_with_assets_and_integrity(
            "/openapi.json",
            "API",
            "/a.css",
            "/b.js",
            "/c.js",
            Some("  "),
            None,
            None,
        );
        assert!(!swagger_plain.contains("integrity="));

        let swagger_escaped = render_swagger_html_with_assets_and_integrity(
            "/openapi.json",
            "API",
            "/a.css",
            "/b.js",
            "/c.js",
            Some("sha384-CSS"),
            Some("sha384-BUNDLE\"onclick=\"x"),
            Some("sha384-PRESET"),
        );
        assert!(swagger_escaped.contains(r#"integrity="sha384-CSS""#));
        assert!(swagger_escaped.contains(r#"integrity="sha384-BUNDLE&quot;onclick=&quot;x""#));
        assert!(swagger_escaped.contains(r#"integrity="sha384-PRESET""#));

        let app = OpenApiBuilder::new("SRI API", "1.0.0")
            .scalar_integrity("sha384-BUILDERSCALAR")
            .swagger_integrity("sha384-BCSS", "sha384-BBUNDLE", "sha384-BPRESET")
            .into_router("/docs", "/openapi.json");

        let docs_res = app
            .clone()
            .oneshot(
                axum::http::Request::builder()
                    .uri("/docs")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let docs_body = axum::body::to_bytes(docs_res.into_body(), 16 * 1024)
            .await
            .unwrap();
        let docs_html = std::str::from_utf8(&docs_body).unwrap();
        assert!(docs_html.contains(r#"integrity="sha384-BUILDERSCALAR""#));

        let swagger_res = app
            .oneshot(
                axum::http::Request::builder()
                    .uri("/docs/swagger")
                    .body(axum::body::Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        let swagger_body = axum::body::to_bytes(swagger_res.into_body(), 16 * 1024)
            .await
            .unwrap();
        let swagger_html = std::str::from_utf8(&swagger_body).unwrap();
        assert!(swagger_html.contains(r#"integrity="sha384-BCSS""#));
        assert!(swagger_html.contains(r#"integrity="sha384-BBUNDLE""#));
        assert!(swagger_html.contains(r#"integrity="sha384-BPRESET""#));
    }
}
