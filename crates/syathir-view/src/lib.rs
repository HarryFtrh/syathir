//! View & Template layer for Syathir.
//!
//! Provides:
//! - Full-stack Inertia.js protocol adapter (re-exported from [`syathir_inertia`])
//! - HTML view renderer supporting template interpolation and custom layouts.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::{Arc, RwLock};

pub use syathir_inertia as inertia;
pub use syathir_inertia::{
    Inertia, InertiaConfig, InertiaError, InertiaPage, InertiaResponse,
    X_INERTIA, X_INERTIA_LOCATION, X_INERTIA_PARTIAL_COMPONENT, X_INERTIA_PARTIAL_DATA,
    X_INERTIA_VERSION,
};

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

    /// Register a template string by name.
    pub fn register(&self, name: impl Into<String>, content: impl Into<String>) {
        if let Ok(mut lock) = self.templates.write() {
            lock.insert(name.into(), content.into());
        }
    }

    /// Render a registered template with serializable data.
    pub fn render<T: Serialize>(&self, name: &str, data: &T) -> Result<String> {
        let lock = self
            .templates
            .read()
            .map_err(|e| SyathirError::Config(e.to_string()))?;

        let template = lock.get(name).ok_or_else(|| {
            SyathirError::NotFound(format!("View template '{name}' not found in registry"))
        })?;

        let val = serde_json::to_value(data).map_err(|e| SyathirError::Config(e.to_string()))?;

        Ok(render_template(template, &val))
    }
}

/// Render a named view using the default ViewEngine.
pub fn render<T: Serialize>(name: &str, data: &T) -> Result<String> {
    let engine = ViewEngine::default();
    engine.render(name, data)
}

/// Render a raw template string with JSON value interpolation.
pub fn render_template(template: &str, data: &serde_json::Value) -> String {
    let mut out = template.to_string();
    if let serde_json::Value::Object(map) = data {
        for (key, val) in map {
            let placeholder_double = format!("{{{{ {key} }}}}");
            let placeholder_single = format!("{{{{{key}}}}}");
            let val_str = match val {
                serde_json::Value::String(s) => s.clone(),
                _ => val.to_string(),
            };
            out = out.replace(&placeholder_double, &val_str);
            out = out.replace(&placeholder_single, &val_str);
        }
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
        engine.register("alert", r#"<div class="alert alert-{{ type }}">{{ message }}</div>"#);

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
}
