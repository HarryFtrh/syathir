//! Inertia response builder and conversion to Axum Response.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::Serialize;

use super::error::InertiaError;
use super::extractor::Inertia;
use super::headers::{X_INERTIA, X_INERTIA_LOCATION, X_INERTIA_VERSION};
use super::page::InertiaPage;

/// Inertia response representation satisfying the full protocol specification.
#[derive(Debug, Clone)]
pub struct InertiaResponse {
    pub page: InertiaPage,
    pub is_inertia: bool,
    pub is_version_mismatch: bool,
    pub root_template: String,
}

impl InertiaResponse {
    /// Construct a 409 Conflict version mismatch response.
    pub fn version_mismatch(url: &str, version: &str) -> Self {
        Self {
            page: InertiaPage::new("", serde_json::Value::Null, url, version),
            is_inertia: true,
            is_version_mismatch: true,
            root_template: String::new(),
        }
    }

    /// Override the root HTML template for full-page renders.
    pub fn with_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = template.into();
        self
    }
}

impl Inertia {
    /// Render an Inertia component with props.
    ///
    /// - Evaluates asset version mismatch on `GET` requests; if mismatched, returns HTTP 409 Conflict.
    /// - Propagates serialization errors explicitly via `Result<..., InertiaError>` (no silent nulls).
    pub fn render<T: Serialize>(&self, component: &str, props: T) -> Result<InertiaResponse, InertiaError> {
        if self.is_version_mismatch() {
            return Ok(InertiaResponse::version_mismatch(
                &self.url,
                &self.config.version,
            ));
        }

        let mut props_val = serde_json::to_value(props).map_err(InertiaError::SerializeProps)?;
        if self.is_inertia
            && !self.partial_data.is_empty()
            && self.partial_component.as_deref() == Some(component)
        {
            if let serde_json::Value::Object(ref mut map) = props_val {
                map.retain(|k, _| self.partial_data.iter().any(|d| d == k));
            }
        }

        let page = InertiaPage::new(component, props_val, &self.url, &self.config.version);

        Ok(InertiaResponse {
            page,
            is_inertia: self.is_inertia,
            is_version_mismatch: false,
            root_template: self.config.root_template.clone(),
        })
    }
}

impl IntoResponse for InertiaResponse {
    fn into_response(self) -> Response {
        // 1. Asset Version Mismatch: 409 Conflict with X-Inertia-Location header
        if self.is_version_mismatch {
            let mut res = Response::builder()
                .status(StatusCode::CONFLICT)
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::empty())
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            res.headers_mut().insert(&X_INERTIA, HeaderValue::from_static("true"));
            if let Ok(loc_val) = HeaderValue::try_from(&self.page.url) {
                res.headers_mut().insert(&X_INERTIA_LOCATION, loc_val);
            }
            return res;
        }

        let json_str = match serde_json::to_string(&self.page) {
            Ok(s) => s,
            Err(e) => return InertiaError::SerializePage(e).into_response(),
        };

        // 2. Subsequent Inertia SPA request: return JSON + X-Inertia + X-Inertia-Version
        if self.is_inertia {
            let mut res = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::from(json_str))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            res.headers_mut().insert(&X_INERTIA, HeaderValue::from_static("true"));
            if let Ok(ver_val) = HeaderValue::try_from(&self.page.version) {
                res.headers_mut().insert(&X_INERTIA_VERSION, ver_val);
            }
            res
        } else {
            // 3. Initial browser cold request: return HTML page containing app container
            let app_element = format!(r#"<div id="app" data-page='{}'></div>"#, escape_html_attribute(&json_str));
            let html_content = if self.root_template.contains("@inertia") {
                self.root_template.replace("@inertia", &app_element)
            } else {
                format!("{}\n{}", self.root_template, app_element)
            };

            Html(html_content).into_response()
        }
    }
}

/// Escape text for safe placement inside single-quoted HTML attributes.
fn escape_html_attribute(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('\'', "&#x27;")
}
