//! Interactive OpenAPI UI: Scalar & Swagger UI adapters.
//!
//! Provides one-liner mounting of modern API documentation interfaces
//! (Scalar & Swagger UI) directly into Syathir applications.

use axum::response::{Html, IntoResponse, Response};
use axum::http::{header, StatusCode};
use serde_json::Value;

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
}
