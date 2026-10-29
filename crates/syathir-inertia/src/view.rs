//! Lightweight HTML view renderer & Inertia.js shell layer for Syathir.
//!
//! Provides:
//! - Full-stack Inertia.js protocol adapter (re-exported from [`syathir_inertia`])
//! - Fast, zero-overhead HTML view renderer supporting template interpolation (`{{ key }}`),
//!   safe HTML escaping, template inclusion (`@include('header')`), and layout rendering.
//!
//! # Architecture & Scope
//! This crate is intentionally a deterministic, fast HTML layout and shell renderer designed for
//! server-rendered base pages (e.g. `app.html` root template for Inertia, login shells, error pages,
//! and transactional emails). For complex dynamic user interfaces, Syathir recommends using the
//! first-class Inertia.js adapter ([`syathir_inertia`]) with Svelte 5, Vue 3, or React TSX.

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use serde::Serialize;
use syathir_core::{Result, SyathirError};

/// Registry of HTML templates for server-rendered views.
#[derive(Debug, Clone)]
pub struct ViewEngine {
    templates: Arc<RwLock<HashMap<String, String>>>,
}

impl Default for ViewEngine {
    fn default() -> Self {
        let engine = Self::new();
        engine.register("app", include_str!("templates/app.html"));
        engine.register("welcome", include_str!("templates/welcome.html"));
        engine.register("404", include_str!("templates/404.html"));
        engine.register("errors/404", include_str!("templates/404.html"));
        engine.register("errors.404", include_str!("templates/404.html"));
        engine.register("500", include_str!("templates/500.html"));
        engine.register("errors/500", include_str!("templates/500.html"));
        engine.register("errors.500", include_str!("templates/500.html"));
        engine.register("login", include_str!("templates/login.html"));
        engine.register("auth/login", include_str!("templates/login.html"));
        engine.register("auth.login", include_str!("templates/login.html"));
        engine.load_directory("views");
        engine.load_directory("resources/views");
        engine
    }
}

impl ViewEngine {
    /// Create a new empty ViewEngine.
    pub fn new() -> Self {
        Self {
            templates: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Automatically scan a directory and register all `.html` files as named templates.
    /// E.g. `views/welcome.html` -> registered as `"welcome"`.
    /// `views/auth/login.html` -> registered as `"auth/login"` and `"auth.login"`.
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

    /// Register a template string by name.
    pub fn register(&self, name: impl Into<String>, content: impl Into<String>) {
        self.templates
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(name.into(), content.into());
    }

    /// Check if a template is registered.
    pub fn has(&self, name: &str) -> bool {
        self.templates
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .contains_key(name)
    }

    /// Render a registered template with serializable data.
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

    /// Render an ad-hoc template string with serializable data and include/extends resolution.
    pub fn render_string<T: Serialize>(&self, template_str: &str, data: &T) -> Result<String> {
        let lock = self.templates.read().unwrap_or_else(|e| e.into_inner());
        let val = serde_json::to_value(data)
            .map_err(|e| SyathirError::Internal(format!("Failed to serialize view data: {e}")))?;
        let expanded = resolve_extends_and_includes(template_str, &lock, 0)?;
        Ok(render_template(&expanded, &val))
    }
}

const MAX_INCLUDE_DEPTH: usize = 10;

/// Parse `@section('name', 'val')` or `@section('name')...@endsection` from template.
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

        // Check if inline: @section('title', 'Inline Title')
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

        // Block form: @section('name') ... @endsection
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

/// Replace `@yield('name')` or `@yield('name', 'default')` directives in layout.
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

/// Recursively resolves `@extends('layout')` before expanding `@include`s.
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

/// Recursively expands `@include('partial')` and `@include("partial")` directives.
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

static DEFAULT_ENGINE: std::sync::LazyLock<ViewEngine> =
    std::sync::LazyLock::new(ViewEngine::default);

/// Render a named view using the default ViewEngine.
pub fn render<T: Serialize>(name: &str, data: &T) -> Result<String> {
    DEFAULT_ENGINE.render(name, data)
}

/// Convenience helper: render a named view directly into an Axum `Html<String>` response.
pub fn view<T: Serialize>(name: &str, data: &T) -> Result<axum::response::Html<String>> {
    let content = render(name, data)?;
    Ok(axum::response::Html(content))
}

/// Escape HTML special characters to prevent XSS.
pub fn escape_html(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

fn get_json_value<'a>(data: &'a serde_json::Value, path: &str) -> Option<&'a serde_json::Value> {
    if path.is_empty() {
        return None;
    }
    // Direct lookup first (for keys that contain dots)
    if let serde_json::Value::Object(map) = data {
        if let Some(val) = map.get(path) {
            return Some(val);
        }
    }
    let mut cur = data;
    for part in path.split('.') {
        match cur {
            serde_json::Value::Object(map) => {
                cur = map.get(part)?;
            }
            serde_json::Value::Array(arr) => {
                let idx = part.parse::<usize>().ok()?;
                cur = arr.get(idx)?;
            }
            _ => return None,
        }
    }
    Some(cur)
}

/// Render a raw template string with JSON value interpolation.
///
/// - `{{ key }}`: Safely HTML-escaped output (XSS-safe).
/// - `{{{ key }}}` or `{!! key !!}`: Raw unescaped HTML output.
///
/// Uses a single-pass scanner to completely prevent secondary template injection
/// (e.g. user input containing `{{ secret }}` will NEVER be evaluated).
pub fn render_template(template: &str, data: &serde_json::Value) -> String {
    let mut out = String::with_capacity(template.len());
    let mut chars = template.char_indices().peekable();

    while let Some((i, c)) = chars.next() {
        let remainder = &template[i..];

        // 1. Raw unescaped: {{{ key }}}
        if let Some(stripped) = remainder.strip_prefix("{{{") {
            if let Some(end) = stripped.find("}}}") {
                let skip_len = 3 + end + 3;
                let key = stripped[..end].trim();
                if let Some(val) = get_json_value(data, key) {
                    let s = match val {
                        serde_json::Value::String(s) => s.clone(),
                        _ => val.to_string(),
                    };
                    out.push_str(&s);
                } else {
                    out.push_str(&remainder[..skip_len]);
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

        // 2. Raw unescaped: {!! key !!}
        if let Some(stripped) = remainder.strip_prefix("{!!") {
            if let Some(end) = stripped.find("!!}") {
                let skip_len = 3 + end + 3;
                let key = stripped[..end].trim();
                if let Some(val) = get_json_value(data, key) {
                    let s = match val {
                        serde_json::Value::String(s) => s.clone(),
                        _ => val.to_string(),
                    };
                    out.push_str(&s);
                } else {
                    out.push_str(&remainder[..skip_len]);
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

        // 3. Escaped: {{ key }}
        if let Some(stripped) = remainder.strip_prefix("{{") {
            if let Some(end) = stripped.find("}}") {
                let skip_len = 2 + end + 2;
                let key = stripped[..end].trim();
                if let Some(val) = get_json_value(data, key) {
                    let s = match val {
                        serde_json::Value::String(s) => s.clone(),
                        _ => val.to_string(),
                    };
                    out.push_str(&escape_html(&s));
                } else {
                    out.push_str(&remainder[..skip_len]);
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

        out.push(c);
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn test_view_render_default_app_template() {
        let data = json!({
            "title": "Welcome to Syathir",
            "content": "Modular monolith with precision in motion."
        });

        let rendered = render("app", &data).unwrap();
        assert!(rendered.contains("<title>Welcome to Syathir</title>"));
        assert!(rendered.contains("Modular monolith with precision in motion."));
    }

    #[test]
    fn test_view_engine_custom_registration() {
        let engine = ViewEngine::new();
        engine.register(
            "alert",
            r#"<div class="alert alert-{{ type }}">{{ message }}</div>"#,
        );

        let data = json!({
            "type": "success",
            "message": "Deployment completed without error."
        });

        let rendered = engine.render("alert", &data).unwrap();
        assert_eq!(
            rendered,
            r#"<div class="alert alert-success">Deployment completed without error.</div>"#
        );
    }

    #[test]
    fn test_view_not_found_error() {
        let res = render("non_existent", &json!({}));
        assert!(res.is_err());
    }

    #[test]
    fn test_view_xss_escaping_and_raw_rendering() {
        let data = json!({
            "bio": "<script>alert('xss')</script>",
            "raw_html": "<strong>safe badge</strong>"
        });

        let template = "Escaped: {{ bio }} | Raw: {{{ raw_html }}} | Bang: {!! raw_html !!}";
        let rendered = render_template(template, &data);

        // Assert escaped
        assert!(rendered.contains("&lt;script&gt;alert(&#x27;xss&#x27;)&lt;/script&gt;"));
        assert!(!rendered.contains("<script>"));

        // Assert raw
        assert!(rendered.contains("Raw: <strong>safe badge</strong>"));
        assert!(rendered.contains("Bang: <strong>safe badge</strong>"));
    }

    #[test]
    fn test_view_secondary_template_injection_prevented() {
        let data = json!({
            "user_comment": "Malicious payload: {{ secret_token }} and {{{ admin_secret }}}",
            "secret_token": "EXPOSED_SUPER_SECRET_123",
            "admin_secret": "EXPOSED_ADMIN_456"
        });

        let template = "User says: {{ user_comment }}";
        let rendered = render_template(template, &data);

        // The template placeholders inside user_comment must NOT be evaluated or leaked!
        assert!(!rendered.contains("EXPOSED_SUPER_SECRET_123"));
        assert!(!rendered.contains("EXPOSED_ADMIN_456"));
        assert!(rendered.contains("User says: Malicious payload: {{ secret_token }} and {{{ admin_secret }}}"));
    }

    #[test]
    fn test_view_nested_dot_notation_and_arrays() {
        let data = json!({
            "user": {
                "profile": {
                    "email": "user@example.com"
                }
            },
            "items": [
                { "name": "First Item" },
                { "name": "Second Item" }
            ]
        });

        let template = "Email: {{ user.profile.email }} | Item: {{ items.0.name }}";
        let rendered = render_template(template, &data);
        assert_eq!(rendered, "Email: user@example.com | Item: First Item");
    }

    #[test]
    fn test_view_includes_and_recursion_limit() {
        let engine = ViewEngine::new();
        engine.register("nav", "<nav>Brand: {{ brand }}</nav>");
        engine.register("footer", "<footer>Copyright 2026</footer>");
        engine.register("page", "<div>@include('nav')<main>Welcome</main>@include(\"footer\")</div>");

        let res = engine.render("page", &json!({ "brand": "Syathir Enterprise" })).unwrap();
        assert_eq!(res, "<div><nav>Brand: Syathir Enterprise</nav><main>Welcome</main><footer>Copyright 2026</footer></div>");

        // Test circular recursion limit
        let circular_engine = ViewEngine::new();
        circular_engine.register("a", "@include('b')");
        circular_engine.register("b", "@include('a')");
        let err = circular_engine.render("a", &json!({})).unwrap_err();
        assert!(matches!(err, SyathirError::Internal(msg) if msg.contains("recursion depth exceeded")));
    }

    #[test]
    fn test_view_blade_layout_inheritance() {
        let engine = ViewEngine::new();
        engine.register(
            "layouts.master",
            r#"<!DOCTYPE html><html><head><title>@yield('title', 'Default Title')</title></head><body><header>Global Nav</header><main>@yield('content')</main><footer>@yield('footer', 'Default Footer')</footer></body></html>"#,
        );

        engine.register(
            "pages.home",
            r#"@extends('layouts.master')
@section('title', 'Home Page')
@section('content')
<h1>Welcome, {{ user.name }}!</h1>
<p>Your role is {{ user.role }}.</p>
@endsection
"#,
        );

        let data = json!({
            "user": {
                "name": "Sarah Connor",
                "role": "Admin"
            }
        });

        let rendered = engine.render("pages.home", &data).unwrap();
        assert!(rendered.contains("<title>Home Page</title>"));
        assert!(rendered.contains("<header>Global Nav</header>"));
        assert!(rendered.contains("<h1>Welcome, Sarah Connor!</h1>"));
        assert!(rendered.contains("<p>Your role is Admin.</p>"));
        assert!(rendered.contains("<footer>Default Footer</footer>"));
    }
}
