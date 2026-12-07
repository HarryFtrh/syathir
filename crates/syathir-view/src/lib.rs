//! Lightweight HTML view renderer & Inertia.js shell layer for Syathir.

#![forbid(unsafe_code)]

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use serde::Serialize;
use serde_json::{Map, Value};

pub use syathir_inertia as inertia;
pub use syathir_inertia::{
    escape_html, render, render_template, view, Inertia, InertiaConfig, InertiaError, InertiaPage,
    InertiaResponse, InertiaSharedProps, ViewEngine, X_INERTIA, X_INERTIA_LOCATION,
    X_INERTIA_PARTIAL_COMPONENT, X_INERTIA_PARTIAL_DATA, X_INERTIA_PARTIAL_EXCEPT, X_INERTIA_RESET,
    X_INERTIA_VERSION,
};

/// A server-rendered HTML view response with fluent builder.
///
/// Implements `IntoResponse`, so it can be returned directly from HTTP handlers:
///
/// ```rust,no_run
/// use syathir_view::View;
///
/// async fn home() -> View {
///     View::make("welcome").with("title", "Welcome to Syathir")
/// }
/// ```
#[derive(Debug, Clone)]
pub struct View {
    name: String,
    data: Map<String, Value>,
    status: StatusCode,
    headers: Vec<(header::HeaderName, HeaderValue)>,
}

impl View {
    /// Create a new server-rendered view response for the named template.
    pub fn make(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            data: Map::new(),
            status: StatusCode::OK,
            headers: Vec::new(),
        }
    }

    /// Bind a single key-value parameter into the view context.
    pub fn with(mut self, key: impl Into<String>, value: impl Serialize) -> Self {
        if let Ok(v) = serde_json::to_value(value) {
            self.data.insert(key.into(), v);
        }
        self
    }

    /// Merge a serializable struct or map into the view context.
    pub fn with_data<T: Serialize>(mut self, data: &T) -> Self {
        if let Ok(Value::Object(map)) = serde_json::to_value(data) {
            self.data.extend(map);
        }
        self
    }

    /// Set a custom HTTP status code (default: 200 OK).
    pub fn status(mut self, status: StatusCode) -> Self {
        self.status = status;
        self
    }

    /// Attach a custom HTTP response header (e.g. `Cache-Control`).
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
        match syathir_inertia::render(&self.name, &val) {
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
                let mut res = (
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("View rendering error: {e}"),
                )
                    .into_response();
                res.headers_mut().insert(
                    header::CONTENT_TYPE,
                    HeaderValue::from_static("text/plain; charset=utf-8"),
                );
                res
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Serialize)]
    struct PageMeta {
        title: &'static str,
        version: u32,
    }

    #[test]
    fn test_view_fluent_builder_and_data_binding() {
        let view = View::make("welcome")
            .with("name", "Alice")
            .with("count", 42)
            .with_data(&PageMeta {
                title: "Home",
                version: 2,
            })
            .with_header(header::CACHE_CONTROL, HeaderValue::from_static("no-store"))
            .status(StatusCode::CREATED);

        assert_eq!(view.name, "welcome");
        assert_eq!(view.status, StatusCode::CREATED);
        assert_eq!(view.data.get("name").unwrap(), "Alice");
        assert_eq!(view.data.get("count").unwrap(), 42);
        assert_eq!(view.data.get("title").unwrap(), "Home");
        assert_eq!(view.data.get("version").unwrap(), 2);
        assert_eq!(view.headers.len(), 1);
    }

    #[test]
    fn test_view_missing_template_returns_500_plain_text() {
        let res = View::make("__nonexistent_template_xyz__").into_response();
        assert_eq!(res.status(), StatusCode::INTERNAL_SERVER_ERROR);
        assert_eq!(
            res.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/plain; charset=utf-8"
        );
    }

    #[test]
    fn test_render_template_and_html_escaping() {
        let rendered = render_template(
            "<h1>{{ title }}</h1>",
            &serde_json::json!({ "title": "<script>alert(1)</script>" }),
        );
        assert!(!rendered.contains("<script>"));
        assert!(rendered.contains("&lt;script&gt;"));
    }
}
