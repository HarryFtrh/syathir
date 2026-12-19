use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Map, Value};
use syathir_core::{Result, SyathirError};

pub use super::{
    Inertia, InertiaConfig, InertiaError, InertiaPage, InertiaResponse, InertiaSharedProps,
    X_INERTIA, X_INERTIA_LOCATION, X_INERTIA_PARTIAL_COMPONENT, X_INERTIA_PARTIAL_DATA,
    X_INERTIA_PARTIAL_EXCEPT, X_INERTIA_RESET, X_INERTIA_VERSION,
};

#[derive(Debug, Clone)]
pub struct View {
    name: String,
    data: Map<String, Value>,
    status: StatusCode,
    headers: Vec<(header::HeaderName, HeaderValue)>,
}

impl View {

    pub fn make(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            data: Map::new(),
            status: StatusCode::OK,
            headers: Vec::new(),
        }
    }

    pub fn with(mut self, key: impl Into<String>, value: impl Serialize) -> Self {
        if let Ok(v) = serde_json::to_value(value) {
            self.data.insert(key.into(), v);
        }
        self
    }

    pub fn with_data<T: Serialize>(mut self, data: &T) -> Self {
        if let Ok(Value::Object(map)) = serde_json::to_value(data) {
            self.data.extend(map);
        }
        self
    }

    pub fn status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }

    pub fn with_header(
        mut self,
        name: header::HeaderName,
        value: HeaderValue,
    ) -> Self {
        self.headers.push((name, value));
        self
    }
}

impl IntoResponse for View {
    fn into_response(self) -> Response {
        let val = Value::Object(self.data);
        match render(&self.name, &val) {
            Ok(html) => {
                let mut res = (self.status, html).into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/html; charset=utf-8"),
                );
                for (k, v) in self.headers {
                    res.headers_mut().insert(k, v);
                }
                res
            }
            Err(e) => {
                let env = syathir_core::env_or("APP_ENV", "local").to_ascii_lowercase();
                let is_prod_like =
                    syathir_core::is_production() || matches!(env.as_str(), "staging" | "stage");
                let body = if is_prod_like {
                    tracing::error!(error = %e, "View rendering error");
                    "Internal Server Error".to_string()
                } else {
                    format!("View rendering error: {e}")
                };
                let mut res = (StatusCode::INTERNAL_SERVER_ERROR, body).into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/plain; charset=utf-8"),
                );
                res
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ViewEngine {
    templates: Arc<RwLock<HashMap<String, String>>>,
}

impl Default for ViewEngine {
    fn default() -> Self {
        let engine = Self::new();
        engine.register("app", include_str!("../templates/app.html"));
        if let Ok(raw) = std::env::var("VIEW_DIRS") {
            for dir in raw.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                engine.load_directory(dir);
            }
        } else {
            engine.load_directory("views");
            engine.load_directory("resources/views");
        }
        engine
    }
}

impl ViewEngine {

    pub fn new() -> Self {
        Self {
            templates: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn load_directory(&self, dir_path: impl AsRef<std::path::Path>) {
        let dir = dir_path.as_ref();
        if !dir.exists() || !dir.is_dir() {
            return;
        }
        self.scan_and_register(dir, dir);
    }

    fn scan_and_register(&self, root: &std::path::Path, current: &std::path::Path) {
        let Ok(entries) = std::fs::read_dir(current) else { return; };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                self.scan_and_register(root, &path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("html") {
                if let Ok(rel) = path.strip_prefix(root) {
                    if let Some(stem_path) = rel.with_extension("").to_str() {
                        let normalized = stem_path.replace('\\', "/");
                        let dot_notated = normalized.replace('/', ".");
                        if let Ok(content) = std::fs::read_to_string(&path) {
                            self.register(normalized.clone(), content.clone());
                            if dot_notated != normalized {
                                self.register(dot_notated, content);
                            }
                        }
                    }
                }
            }
        }
    }

    pub fn register(&self, name: impl Into<String>, content: impl Into<String>) {
        self.templates
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.into(), content.into());
    }

    pub fn has(&self, name: &str) -> bool {
        self.templates
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(name)
    }

    pub fn render<T: Serialize>(&self, name: &str, data: &T) -> Result<String> {
        let lock = self.templates.read().unwrap_or_else(|e| e.into_inner());

        let template = lock.get(name).ok_or_else(|| {
            SyathirError::NotFound(format!("View template '{name}' not found in registry"))
        })?;

        let val = serde_json::to_value(data)
            .map_err(|e| SyathirError::Internal(format!("Failed to serialize view data: {e}")))?;

        let expanded = resolve_extends_and_includes(template, &lock, 0)?;
        Ok(render_template(&expanded, &val))
    }

    pub fn render_string<T: Serialize>(&self, template_str: &str, data: &T) -> Result<String> {
        let lock = self.templates.read().unwrap_or_else(|e| e.into_inner());
        let val = serde_json::to_value(data)
            .map_err(|e| SyathirError::Internal(format!("Failed to serialize view data: {e}")))?;
        let expanded = resolve_extends_and_includes(template_str, &lock, 0)?;
        Ok(render_template(&expanded, &val))
    }
}

const MAX_INCLUDE_DEPTH: usize = 10;

fn parse_sections(child: &str) -> HashMap<String, String> {
    let mut sections = HashMap::new();
    let mut rest = child;

    while let Some(start_idx) = rest.find("@section(") {
        let after = &rest[start_idx + 9..];
        let Some(first_quote) = after.chars().next().filter(|&c| c == '\'' || c == '"') else {
            rest = &rest[start_idx + 9..];
            continue;
        };
        let inner = &after[1..];
        let Some(end_quote) = inner.find(first_quote) else {
            rest = &rest[start_idx + 9..];
            continue;
        };
        let section_name = &inner[..end_quote];
        let after_name = inner[end_quote + 1..].trim_start();

        if let Some(comma_rest) = after_name.strip_prefix(',') {
            let comma_trimmed = comma_rest.trim_start();
            if let Some(val_quote) = comma_trimmed.chars().next().filter(|&c| c == '\'' || c == '"') {
                let val_inner = &comma_trimmed[1..];
                if let Some(val_end) = val_inner.find(val_quote) {
                    let inline_val = &val_inner[..val_end];
                    sections.insert(section_name.to_string(), inline_val.to_string());
                    if let Some(close_paren) = comma_trimmed.find(')') {
                        rest = &comma_trimmed[close_paren + 1..];
                        continue;
                    }
                }
            }
        }

        if let Some(close_paren) = after_name.find(')') {
            let block_content_start = &after_name[close_paren + 1..];
            if let Some(end_section_idx) = block_content_start.find("@endsection") {
                let section_body = &block_content_start[..end_section_idx];
                sections.insert(section_name.to_string(), section_body.to_string());
                rest = &block_content_start[end_section_idx + 11..];
                continue;
            }
        }

        rest = &rest[start_idx + 9..];
    }

    sections
}

fn apply_yields(layout: &str, sections: &HashMap<String, String>) -> String {
    let mut out = String::with_capacity(layout.len());
    let mut chars = layout.char_indices().peekable();

    while let Some((i, c)) = chars.next() {
        let remainder = &layout[i..];
        if let Some(after) = remainder.strip_prefix("@yield(") {
            let quote = after.chars().next();
            if quote == Some('\'') || quote == Some('"') {
                if let Some(q) = quote {
                    let inner = &after[1..];
                    if let Some(end_quote) = inner.find(q) {
                        let section_name = &inner[..end_quote];
                        let after_name = inner[end_quote + 1..].trim_start();

                        let (default_val, skip_len) = if let Some(comma_rest) = after_name.strip_prefix(',') {
                            let comma_trimmed = comma_rest.trim_start();
                            if let Some(def_quote) = comma_trimmed.chars().next().filter(|&ch| ch == '\'' || ch == '"') {
                                let def_inner = &comma_trimmed[1..];
                                if let Some(def_end) = def_inner.find(def_quote) {
                                    let def_val = &def_inner[..def_end];
                                    let close_paren_offset = remainder.find(')').unwrap_or(0);
                                    (Some(def_val), close_paren_offset + 1)
                                } else {
                                    (None, 0)
                                }
                            } else {
                                (None, 0)
                            }
                        } else if let Some(close_paren_offset) = remainder.find(')') {
                            (None, close_paren_offset + 1)
                        } else {
                            (None, 0)
                        };

                        if skip_len > 0 {
                            if let Some(content) = sections.get(section_name) {
                                out.push_str(content);
                            } else if let Some(def) = default_val {
                                out.push_str(def);
                            }

                            while let Some(&(next_idx, _)) = chars.peek() {
                                if next_idx < i + skip_len {
                                    chars.next();
                                } else {
                                    break;
                                }
                            }
                            continue;
                        }
                    }
                }
            }
        }
        out.push(c);
    }
    out
}

fn resolve_extends_and_includes(
    template: &str,
    templates: &HashMap<String, String>,
    depth: usize,
) -> Result<String> {
    if depth > MAX_INCLUDE_DEPTH {
        return Err(SyathirError::Internal(
            "Maximum view recursion depth exceeded (circular extends/includes detected)".into(),
        ));
    }

    let trimmed = template.trim_start();
    if let Some(after) = trimmed.strip_prefix("@extends(") {
        let quote = after.chars().next();
        if quote == Some('\'') || quote == Some('"') {
            if let Some(q) = quote {
                let inner = &after[1..];
                if let Some(end_quote) = inner.find(q) {
                    let layout_name = &inner[..end_quote];
                    let layout = templates.get(layout_name).ok_or_else(|| {
                        SyathirError::NotFound(format!(
                            "Extended layout template '{layout_name}' not found in registry"
                        ))
                    })?;

                    let sections = parse_sections(template);
                    let merged = apply_yields(layout, &sections);
                    let resolved_parent = resolve_extends_and_includes(&merged, templates, depth + 1)?;
                    return expand_includes(&resolved_parent, templates, depth);
                }
            }
        }
    }

    expand_includes(template, templates, depth)
}

fn expand_includes(
    template: &str,
    templates: &HashMap<String, String>,
    depth: usize,
) -> Result<String> {
    if depth > MAX_INCLUDE_DEPTH {
        return Err(SyathirError::Internal(
            "Maximum view include recursion depth exceeded (circular include detected)".into(),
        ));
    }

    let mut out = String::with_capacity(template.len());
    let mut chars = template.char_indices().peekable();

    while let Some((i, c)) = chars.next() {
        let remainder = &template[i..];
        if let Some(after) = remainder.strip_prefix("@include(") {
            let quote = after.chars().next();
            if quote == Some('\'') || quote == Some('"') {
                if let Some(q) = quote {
                    let inner = &after[1..];
                    if let Some(end_quote) = inner.find(q) {
                        let target_name = &inner[..end_quote];
                        let after_target = inner[end_quote + 1..].trim_start();
                        if after_target.starts_with(')') {
                            if let Some(close_paren_offset) = remainder.find(')') {
                                let skip_len = close_paren_offset + 1;

                                let partial = templates.get(target_name).ok_or_else(|| {
                                    SyathirError::NotFound(format!(
                                        "Included view template '{target_name}' not found in registry"
                                    ))
                                })?;

                                let expanded_partial = expand_includes(partial, templates, depth + 1)?;
                                out.push_str(&expanded_partial);

                                while let Some(&(next_idx, _)) = chars.peek() {
                                    if next_idx < i + skip_len {
                                        chars.next();
                                    } else {
                                        break;
                                    }
                                }
                                continue;
                            }
                        }
                    }
                }
            }
        }
        out.push(c);
    }

    Ok(out)
}

static DEFAULT_ENGINE: std::sync::OnceLock<ViewEngine> = std::sync::OnceLock::new();

pub fn render<T: Serialize>(name: &str, data: &T) -> Result<String> {
    DEFAULT_ENGINE
        .get_or_init(ViewEngine::default)
        .render(name, data)
}

pub fn view<T: Serialize>(name: &str, data: &T) -> Result<axum::response::Html<String>> {
    let content = render(name, data)?;
    Ok(axum::response::Html(content))
}


mod template;
pub use template::*;

#[cfg(test)]
mod tests;
