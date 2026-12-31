use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;

use serde_json::Value;

fn ref_name(r: &str) -> String {
    r.rsplit('/').next().unwrap_or(r).to_string()
}

fn ident(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            if upper {
                out.push(ch.to_ascii_uppercase());
                upper = false;
            } else {
                out.push(ch);
            }
        } else {
            upper = true;
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'T');
    }
    out
}

fn param_ident(name: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '$' {
            if upper {
                out.push(ch.to_ascii_uppercase());
                upper = false;
            } else {
                out.push(ch);
            }
        } else if !out.is_empty() {
            upper = true;
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, 'p');
    }
    if matches!(
        out.as_str(),
        "break"
            | "case"
            | "catch"
            | "class"
            | "const"
            | "continue"
            | "debugger"
            | "default"
            | "delete"
            | "do"
            | "else"
            | "enum"
            | "export"
            | "extends"
            | "false"
            | "finally"
            | "for"
            | "function"
            | "if"
            | "import"
            | "in"
            | "instanceof"
            | "new"
            | "null"
            | "return"
            | "super"
            | "switch"
            | "this"
            | "throw"
            | "true"
            | "try"
            | "typeof"
            | "var"
            | "void"
            | "while"
            | "with"
            | "yield"
            | "let"
            | "static"
            | "implements"
            | "interface"
            | "package"
            | "private"
            | "protected"
            | "public"
            | "await"
            | "async"
    ) {
        out.push('_');
    }
    out
}

fn escape_ts_template_literal(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('`', "\\`")
        .replace("${", "\\${")
}

fn prop_key(name: &str) -> String {
    let valid = !name.is_empty()
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
        && !name.starts_with(|c: char| c.is_ascii_digit());
    if valid {
        name.to_string()
    } else {
        format!("{name:?}")
    }
}

pub fn ts_type(schema: &Value) -> String {
    ts_type_inner(schema, 0)
}

fn ts_type_inner(schema: &Value, depth: usize) -> String {
    const MAX_TS_TYPE_DEPTH: usize = 64;
    if depth >= MAX_TS_TYPE_DEPTH {
        return "unknown".to_string();
    }
    let nullable = schema
        .get("nullable")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let wrap_nullable = |rendered: String| -> String {
        if nullable && rendered != "null" && !rendered.ends_with("| null") {
            format!("{rendered} | null")
        } else {
            rendered
        }
    };
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        return wrap_nullable(ident(&ref_name(r)));
    }
    if let Some(variants) = schema.get("enum").and_then(Value::as_array) {
        let parts: Vec<String> = variants
            .iter()
            .map(|v| serde_json::to_string(v).unwrap_or_else(|_| "unknown".into()))
            .collect();
        if !parts.is_empty() {
            return wrap_nullable(parts.join(" | "));
        }
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(list) = schema.get(key).and_then(Value::as_array) {
            if list.is_empty() {
                return wrap_nullable("unknown".to_string());
            }
            return wrap_nullable(
                list.iter()
                    .map(|s| ts_type_inner(s, depth + 1))
                    .collect::<Vec<_>>()
                    .join(" | "),
            );
        }
    }
    if let Some(list) = schema.get("allOf").and_then(Value::as_array) {
        if list.is_empty() {
            return wrap_nullable("unknown".to_string());
        }
        return wrap_nullable(
            list.iter()
                .map(|s| ts_type_inner(s, depth + 1))
                .collect::<Vec<_>>()
                .join(" & "),
        );
    }
    let (base, type_null) = match schema.get("type") {
        Some(Value::Array(types)) => {
            let names: Vec<&str> = types.iter().filter_map(Value::as_str).collect();
            let has_null = names.contains(&"null");
            let first = names
                .iter()
                .find(|t| **t != "null")
                .copied()
                .unwrap_or("null");
            (first.to_string(), has_null)
        }
        Some(Value::String(t)) => (t.clone(), false),
        _ => (String::new(), false),
    };
    let rendered = match base.as_str() {
        "string" => "string".to_string(),
        "integer" | "number" => "number".to_string(),
        "boolean" => "boolean".to_string(),
        "null" => "null".to_string(),
        "array" => {
            let inner = schema
                .get("items")
                .map_or_else(|| "unknown".into(), |s| ts_type_inner(s, depth + 1));
            if inner.contains(' ') {
                format!("Array<{inner}>")
            } else {
                format!("{inner}[]")
            }
        }
        "object" | "" if schema.get("properties").is_some() => object_literal(schema, depth),
        "object" => match schema.get("additionalProperties") {
            Some(v) if v.is_object() => {
                format!("Record<string, {}>", ts_type_inner(v, depth + 1))
            }
            _ => "Record<string, unknown>".to_string(),
        },
        _ => "unknown".to_string(),
    };
    if (nullable || type_null) && rendered != "null" {
        format!("{rendered} | null")
    } else {
        rendered
    }
}

fn object_literal(schema: &Value, depth: usize) -> String {
    const MAX_TS_TYPE_DEPTH: usize = 64;
    if depth >= MAX_TS_TYPE_DEPTH {
        return "Record<string, unknown>".to_string();
    }
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|r| r.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let pad = "  ".repeat(depth + 1);
    let mut out = String::from("{\n");
    if let Some(props) = schema.get("properties").and_then(Value::as_object) {
        for (name, prop) in props {
            let opt = if required.contains(&name.as_str()) {
                ""
            } else {
                "?"
            };
            let _ = writeln!(
                out,
                "{pad}{}{opt}: {};",
                prop_key(name),
                ts_type_inner(prop, depth + 1)
            );
        }
    }
    out.push_str(&"  ".repeat(depth));
    out.push('}');
    out
}

#[derive(Debug, Clone)]
struct Operation {
    name: String,
    method: String,
    path: String,
    path_params: Vec<String>,
    has_query: bool,
    body: Option<String>,
    response: String,
}

fn operation_name(method: &str, path: &str, op: &Value) -> String {
    if let Some(id) = op.get("operationId").and_then(Value::as_str) {
        let id = ident(id);
        let mut chars = id.chars();
        return match chars.next() {
            Some(c) => c.to_ascii_lowercase().to_string() + chars.as_str(),
            None => "op".into(),
        };
    }
    let mut name = method.to_ascii_lowercase();
    for seg in path.split('/').filter(|s| !s.is_empty()) {
        let seg = seg.trim_start_matches('{').trim_end_matches('}');
        let prefix = if path.contains(&format!("{{{seg}}}")) {
            "By"
        } else {
            ""
        };
        name.push_str(prefix);
        name.push_str(&ident(seg));
    }
    name
}

fn json_schema_of(content: Option<&Value>) -> Option<&Value> {
    let content = content?.as_object()?;
    content
        .get("application/json")
        .or_else(|| content.values().next())
        .and_then(|c| c.get("schema"))
}

fn collect_operations(spec: &Value) -> Vec<Operation> {
    let mut ops = Vec::new();
    let Some(paths) = spec.get("paths").and_then(Value::as_object) else {
        return ops;
    };
    for (path, item) in paths {
        let Some(item) = item.as_object() else {
            continue;
        };
        for method in ["get", "post", "put", "patch", "delete"] {
            let Some(op) = item.get(method) else { continue };
            let params: Vec<&Value> = item
                .get("parameters")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .chain(
                    op.get("parameters")
                        .and_then(Value::as_array)
                        .into_iter()
                        .flatten(),
                )
                .collect();
            let mut path_params: Vec<String> = Vec::new();
            for s in path.split('/') {
                if let Some(name) = s.strip_prefix('{').and_then(|rest| rest.strip_suffix('}')) {
                    if !name.is_empty() && !path_params.iter().any(|p| p == name) {
                        path_params.push(name.to_string());
                    }
                }
            }
            let has_query = params
                .iter()
                .any(|p| p.get("in").and_then(Value::as_str) == Some("query"));
            let body = json_schema_of(op.pointer("/requestBody/content")).map(ts_type);
            let responses = op.get("responses").and_then(Value::as_object);
            let response = responses
                .and_then(|r| {
                    r.iter()
                        .find(|(code, _)| code.starts_with('2'))
                        .map(|(_, v)| v)
                })
                .and_then(|r| json_schema_of(r.get("content")))
                .map_or_else(|| "void".into(), ts_type);
            ops.push(Operation {
                name: operation_name(method, path, op),
                method: method.to_ascii_uppercase(),
                path: path.clone(),
                path_params,
                has_query,
                body,
                response,
            });
        }
    }
    let mut seen: BTreeMap<String, usize> = BTreeMap::new();
    for op in &mut ops {
        let n = seen.entry(op.name.clone()).or_insert(0);
        *n += 1;
        if *n > 1 {
            op.name = format!("{}{}", op.name, n);
        }
    }
    ops
}

const CLIENT_RUNTIME: &str = r#"export class ApiError extends Error {
  constructor(public status: number, public problem: unknown) {
    super(`HTTP ${status}`);
  }
}

export interface ApiClientOptions {
  baseUrl?: string;
  headers?: Record<string, string>;
  csrfCookie?: string;
  csrfHeader?: string;
  fetch?: typeof fetch;
}

function readCookie(name: string): string | undefined {
  if (typeof document === "undefined") return undefined;
  const hit = document.cookie.split("; ").find((c) => c.startsWith(`${name}=`));
  return hit ? decodeURIComponent(hit.slice(name.length + 1)) : undefined;
}

export function createApiClient(options: ApiClientOptions = {}) {
  const baseUrl = (options.baseUrl ?? "").replace(/\/$/, "");
  const doFetch = options.fetch ?? fetch;
  const csrfCookie = options.csrfCookie ?? "_syathir_csrf";
  const csrfHeader = options.csrfHeader ?? "CSRF-Token";

  async function request<T>(method: string, path: string, query?: Record<string, unknown>, body?: unknown): Promise<T> {
    const qs = new URLSearchParams();
    for (const [k, v] of Object.entries(query ?? {})) {
      if (v !== undefined && v !== null) qs.append(k, String(v));
    }
    const url = `${baseUrl}${path}${qs.toString() ? `?${qs}` : ""}`;
    const headers: Record<string, string> = { Accept: "application/json", ...(options.headers ?? {}) };
    const isForm = typeof FormData !== "undefined" && body instanceof FormData;
    if (body !== undefined && !isForm) headers["Content-Type"] = "application/json";
    if (method !== "GET") {
      const token = readCookie(csrfCookie);
      if (token) headers[csrfHeader] = token;
    }
    const res = await doFetch(url, {
      method,
      headers,
      credentials: "include",
      body: body === undefined ? undefined : isForm ? body : JSON.stringify(body),
    });
    const text = await res.text();
    const ct = res.headers.get("content-type") ?? "";
    const data = text ? (ct.includes("json") ? JSON.parse(text) : text) : undefined;
    if (!res.ok) throw new ApiError(res.status, data);
    return data as T;
  }

  return {
    request,
"#;

pub fn generate_ts_from_openapi(spec: &Value) -> String {
    let mut out = String::from("/* Generated by syathir schema ts. Do not edit. */\n\n");

    if let Some(schemas) = spec
        .pointer("/components/schemas")
        .and_then(Value::as_object)
    {
        for (name, schema) in schemas {
            let ty = ident(name);
            if schema.get("properties").is_some() && schema.get("allOf").is_none() {
                let _ = writeln!(out, "export interface {ty} {}\n", object_literal(schema, 0));
            } else {
                let _ = writeln!(out, "export type {ty} = {};\n", ts_type(schema));
            }
        }
    }

    let ops = collect_operations(spec);
    out.push_str("export interface ApiPaths {\n");
    for op in &ops {
        let _ = writeln!(
            out,
            "  {:?}: {{ method: {:?}; body: {}; response: {} }};",
            format!("{} {}", op.method, op.path),
            op.method,
            op.body.clone().unwrap_or_else(|| "never".into()),
            op.response
        );
    }
    out.push_str("}\n\n");

    out.push_str(CLIENT_RUNTIME);
    for op in &ops {
        let mut args = Vec::new();
        let mut param_idents: BTreeMap<String, String> = BTreeMap::new();
        let mut used_idents: BTreeSet<String> = BTreeSet::new();
        if op.body.is_some() {
            used_idents.insert("body".to_string());
        }
        if op.has_query || op.method == "GET" {
            used_idents.insert("query".to_string());
        }
        for p in &op.path_params {
            let base = param_ident(p);
            let mut candidate = base.clone();
            let mut suffix = 2usize;
            while !used_idents.insert(candidate.clone()) {
                candidate = format!("{base}{suffix}");
                suffix += 1;
            }
            args.push(format!("{candidate}: string | number"));
            param_idents.insert(p.clone(), candidate);
        }
        if let Some(body) = &op.body {
            args.push(format!("body: {body}"));
        }
        if op.has_query || op.method == "GET" {
            args.push("query?: Record<string, unknown>".into());
        }
        let path_expr = op
            .path
            .split('/')
            .map(|seg| {
                if let Some(raw) = seg
                    .strip_prefix('{')
                    .and_then(|rest| rest.strip_suffix('}'))
                {
                    if let Some(ident_name) = param_idents.get(raw) {
                        return format!("${{encodeURIComponent(String({ident_name}))}}");
                    }
                }
                escape_ts_template_literal(seg)
            })
            .collect::<Vec<_>>()
            .join("/");
        let query_arg = if op.has_query || op.method == "GET" {
            "query"
        } else {
            "undefined"
        };
        let body_arg = if op.body.is_some() { ", body" } else { "" };
        let _ = writeln!(
            out,
            "    {}: ({}) => request<{}>({:?}, `{}`, {query_arg}{body_arg}),",
            op.name,
            args.join(", "),
            op.response,
            op.method,
            path_expr
        );
    }
    out.push_str("  };\n}\n\nexport type ApiClient = ReturnType<typeof createApiClient>;\n");
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn generates_interfaces_and_typed_client() {
        let spec = json!({
            "openapi": "3.1.0",
            "components": { "schemas": {
                "Product": {
                    "type": "object",
                    "required": ["id", "name"],
                    "properties": {
                        "id": { "type": "integer" },
                        "name": { "type": "string" },
                        "status": { "type": "string", "enum": ["draft", "active"] },
                        "note": { "type": ["string", "null"] }
                    }
                }
            }},
            "paths": {
                "/api/products": {
                    "get": { "responses": { "200": { "content": { "application/json": {
                        "schema": { "type": "array", "items": { "$ref": "#/components/schemas/Product" } }
                    }}}}},
                    "post": {
                        "requestBody": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Product" } } } },
                        "responses": { "201": { "content": { "application/json": { "schema": { "$ref": "#/components/schemas/Product" } } } } }
                    }
                },
                "/api/products/{id}": {
                    "delete": { "responses": { "204": {} } }
                }
            }
        });
        let ts = generate_ts_from_openapi(&spec);
        assert!(ts.contains("export interface Product {"));
        assert!(ts.contains("  id: number;"));
        assert!(ts.contains("  status?: \"draft\" | \"active\";"));
        assert!(ts.contains("  note?: string | null;"));
        assert!(ts.contains("getApiProducts: (query?: Record<string, unknown>) => request<Product[]>(\"GET\", `/api/products`, query),"));
        assert!(ts.contains("postApiProducts: (body: Product) => request<Product>(\"POST\", `/api/products`, undefined, body),"));
        assert!(ts.contains("deleteApiProductsById: (id: string | number) => request<void>(\"DELETE\", `/api/products/${encodeURIComponent(String(id))}`, undefined),"));
        assert!(ts.contains("credentials: \"include\""));
        assert!(ts.contains("_syathir_csrf"));
    }

    #[test]
    fn sanitizes_hyphenated_params_and_escapes_template_literals() {
        let spec = json!({
            "openapi": "3.1.0",
            "paths": {
                "/api/`raw`/${inject}/{order-id}/items/{class}/{order-id}": {
                    "get": { "responses": { "200": {} } }
                }
            }
        });
        let ts = generate_ts_from_openapi(&spec);
        assert!(ts.contains(
            "(orderId: string | number, class_: string | number, query?: Record<string, unknown>)"
        ));
        assert!(ts.contains(r"`/api/\`raw\`/\${inject}/${encodeURIComponent(String(orderId))}/items/${encodeURIComponent(String(class_))}/${encodeURIComponent(String(orderId))}`"));
    }
}
