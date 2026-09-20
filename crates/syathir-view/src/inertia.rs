//! Inertia.js protocol implementation for Axum and Syathir.
//!
//! Follows the Inertia.js protocol specification:
//! - Full page requests return standard HTML with a `<div id="app" data-page="...">` element.
//! - Subsequent navigation sends `X-Inertia: true` and receives a JSON response with `X-Inertia: true` header.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{Html, IntoResponse, Response};
use serde::{Deserialize, Serialize};

/// Inertia page contract matching standard Inertia.js payload.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct InertiaPage {
    pub component: String,
    pub props: serde_json::Value,
    pub url: String,
    pub version: String,
}

/// Extractor and renderer for Inertia.js requests.
#[derive(Debug, Clone)]
pub struct Inertia {
    pub is_inertia: bool,
    pub url: String,
    pub version: String,
}

impl Default for Inertia {
    fn default() -> Self {
        Self {
            is_inertia: false,
            url: "/".to_string(),
            version: "1.0".to_string(),
        }
    }
}

impl<S> FromRequestParts<S> for Inertia
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let is_inertia = parts
            .headers
            .get("X-Inertia")
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        let url = parts.uri.path_and_query().map(|pq| pq.as_str()).unwrap_or("/").to_string();

        let version = parts
            .headers
            .get("X-Inertia-Version")
            .and_then(|v| v.to_str().ok())
            .unwrap_or("1.0")
            .to_string();

        Ok(Inertia {
            is_inertia,
            url,
            version,
        })
    }
}

impl Inertia {
    /// Render an Inertia component with props.
    pub fn render<T: Serialize>(&self, component: &str, props: T) -> InertiaResponse {
        let props_val = serde_json::to_value(props).unwrap_or(serde_json::Value::Null);
        let page = InertiaPage {
            component: component.to_string(),
            props: props_val,
            url: self.url.clone(),
            version: self.version.clone(),
        };

        InertiaResponse {
            page,
            is_inertia: self.is_inertia,
            root_template: None,
        }
    }

    /// Create a standalone InertiaPage directly.
    pub fn page<T: Serialize>(component: &str, url: &str, props: T) -> InertiaPage {
        let props_val = serde_json::to_value(props).unwrap_or(serde_json::Value::Null);
        InertiaPage {
            component: component.to_string(),
            props: props_val,
            url: url.to_string(),
            version: "1.0".to_string(),
        }
    }
}

/// Response returned by Inertia rendering.
#[derive(Debug, Clone)]
pub struct InertiaResponse {
    pub page: InertiaPage,
    pub is_inertia: bool,
    pub root_template: Option<String>,
}

impl InertiaResponse {
    /// Override the root HTML template for full-page renders.
    pub fn with_template(mut self, template: impl Into<String>) -> Self {
        self.root_template = Some(template.into());
        self
    }
}

impl IntoResponse for InertiaResponse {
    fn into_response(self) -> Response {
        let json_str = serde_json::to_string(&self.page).unwrap_or_else(|_| "{}".to_string());

        if self.is_inertia {
            // Subsequent Inertia request: return JSON with X-Inertia header
            let mut res = Response::builder()
                .status(StatusCode::OK)
                .header(header::CONTENT_TYPE, "application/json")
                .header("X-Inertia", "true")
                .header(header::VARY, "X-Inertia")
                .body(axum::body::Body::from(json_str))
                .unwrap_or_else(|_| StatusCode::INTERNAL_SERVER_ERROR.into_response());

            res.headers_mut().insert("X-Inertia", HeaderValue::from_static("true"));
            res
        } else {
            // Initial browser request: return HTML page containing app container
            let html_content = if let Some(template) = self.root_template {
                template.replace("@inertia", &format!(r#"<div id="app" data-page="{}"></div>"#, html_escape(&json_str)))
            } else {
                default_html_template(&json_str)
            };

            Html(html_content).into_response()
        }
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

fn default_html_template(json_page: &str) -> String {
    let escaped = html_escape(json_page);
    format!(
        r#"<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="utf-8">
    <meta name="viewport" content="width=device-width, initial-scale=1">
    <title>Syathir App</title>
</head>
<body class="font-sans antialiased bg-gray-50 text-gray-900">
    <div id="app" data-page="{escaped}"></div>
</body>
</html>"#
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    #[tokio::test]
    async fn test_inertia_extractor_detects_header() {
        let req = Request::builder()
            .uri("/orders?page=2")
            .header("X-Inertia", "true")
            .header("X-Inertia-Version", "2.1")
            .body(())
            .unwrap();

        let (mut parts, _) = req.into_parts();
        let inertia = Inertia::from_request_parts(&mut parts, &()).await.unwrap();

        assert!(inertia.is_inertia);
        assert_eq!(inertia.url, "/orders?page=2");
        assert_eq!(inertia.version, "2.1");
    }

    #[tokio::test]
    async fn test_inertia_extractor_browser_request() {
        let req = Request::builder()
            .uri("/orders")
            .body(())
            .unwrap();

        let (mut parts, _) = req.into_parts();
        let inertia = Inertia::from_request_parts(&mut parts, &()).await.unwrap();

        assert!(!inertia.is_inertia);
        assert_eq!(inertia.url, "/orders");
    }

    #[test]
    fn test_inertia_response_inertia_header() {
        let inertia = Inertia {
            is_inertia: true,
            url: "/orders".into(),
            version: "1.0".into(),
        };

        let resp = inertia.render("Order/Index", serde_json::json!({ "count": 42 }));
        let axum_resp = resp.into_response();

        assert_eq!(axum_resp.status(), StatusCode::OK);
        assert_eq!(axum_resp.headers().get("X-Inertia").unwrap(), "true");
        assert_eq!(
            axum_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/json"
        );
    }

    #[test]
    fn test_inertia_response_html_bootstrap() {
        let inertia = Inertia {
            is_inertia: false,
            url: "/orders".into(),
            version: "1.0".into(),
        };

        let resp = inertia.render("Order/Index", serde_json::json!({ "title": "Orders" }));
        let axum_resp = resp.into_response();

        assert_eq!(axum_resp.status(), StatusCode::OK);
        assert_eq!(
            axum_resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/html; charset=utf-8"
        );
    }
}
