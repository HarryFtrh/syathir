//! First-class API versioning middleware.
//!
//! Supports Header versioning (`X-API-Version`, `Accept-Version`),
//! URL prefixing (`/v1/...`), and Query parameter (`?v=1`).

use axum::extract::Request;
use axum::http::{HeaderName, HeaderValue, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde::{Deserialize, Serialize};

/// Requested or negotiated API version injected into Request extensions.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct ApiVersion(pub String);

impl ApiVersion {
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Strategy for extracting client API version.
#[derive(Debug, Clone)]
pub enum ApiVersionStrategy {
    /// Extract version from an HTTP request header (e.g. `X-API-Version` or `Accept-Version`).
    Header(String),
    /// Extract version from URL query string parameter (e.g. `?v=1`).
    Query(String),
    /// URL segment prefix (e.g. `/v1/users`).
    UrlPrefix,
}

/// Configuration for API versioning negotiation.
#[derive(Debug, Clone)]
pub struct ApiVersionConfig {
    pub strategy: ApiVersionStrategy,
    pub default_version: String,
    pub supported_versions: Vec<String>,
    pub response_header: Option<String>,
}

impl Default for ApiVersionConfig {
    fn default() -> Self {
        Self {
            strategy: ApiVersionStrategy::Header("X-API-Version".to_string()),
            default_version: "v1".to_string(),
            supported_versions: vec!["v1".to_string()],
            response_header: Some("X-API-Version".to_string()),
        }
    }
}

impl ApiVersionConfig {
    pub fn new(default_version: impl Into<String>) -> Self {
        let def = default_version.into();
        Self {
            strategy: ApiVersionStrategy::Header("X-API-Version".to_string()),
            supported_versions: vec![def.clone()],
            default_version: def,
            response_header: Some("X-API-Version".to_string()),
        }
    }

    pub fn with_supported(mut self, versions: Vec<String>) -> Self {
        self.supported_versions = versions;
        self
    }

    pub fn with_strategy(mut self, strategy: ApiVersionStrategy) -> Self {
        self.strategy = strategy;
        self
    }

    pub fn with_header(mut self, header_name: impl Into<String>) -> Self {
        self.strategy = ApiVersionStrategy::Header(header_name.into());
        self
    }
}

/// Middleware that extracts, validates, and injects [`ApiVersion`] into request extensions.
pub async fn api_version_middleware(
    axum::extract::State(config): axum::extract::State<ApiVersionConfig>,
    mut req: Request,
    next: Next,
) -> Response {
    let resolved_version = match &config.strategy {
        ApiVersionStrategy::Header(h_name) => req
            .headers()
            .get(h_name.as_str())
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| config.default_version.clone()),
        ApiVersionStrategy::Query(q_param) => {
            let uri = req.uri();
            let query = uri.query().unwrap_or_default();
            let mut found = None;
            for pair in query.split('&') {
                if let Some((k, v)) = pair.split_once('=') {
                    if k == q_param {
                        found = Some(v.to_string());
                        break;
                    }
                }
            }
            found.unwrap_or_else(|| config.default_version.clone())
        }
        ApiVersionStrategy::UrlPrefix => {
            let path = req.uri().path();
            let mut segments = path.trim_start_matches('/').split('/');
            let first = segments.next().unwrap_or_default();
            if first.starts_with('v')
                && !first[1..].is_empty()
                && first[1..].chars().all(|c| c.is_ascii_digit())
            {
                first.to_string()
            } else {
                config.default_version.clone()
            }
        }
    };

    // Validate supported version
    if !config.supported_versions.is_empty()
        && !config.supported_versions.contains(&resolved_version)
    {
        return (
            StatusCode::BAD_REQUEST,
            axum::Json(serde_json::json!({
                "error": "Unsupported API Version",
                "requested": resolved_version,
                "supported": config.supported_versions
            })),
        )
            .into_response();
    }

    req.extensions_mut()
        .insert(ApiVersion(resolved_version.clone()));

    let mut response = next.run(req).await;

    if let Some(ref resp_header) = config.response_header {
        if let (Ok(h_name), Ok(h_val)) = (
            HeaderName::from_bytes(resp_header.as_bytes()),
            HeaderValue::from_str(&resolved_version),
        ) {
            response.headers_mut().insert(h_name, h_val);
        }
    }

    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::body::Body;
    use axum::extract::Extension;
    use axum::http::Request;
    use axum::middleware::from_fn_with_state;
    use axum::routing::get;
    use axum::Router;
    use tower::ServiceExt;

    #[tokio::test]
    async fn test_header_versioning_and_validation() {
        let config = ApiVersionConfig::new("v1")
            .with_supported(vec!["v1".to_string(), "v2".to_string()]);

        let app = Router::new()
            .route(
                "/api/test",
                get(|Extension(ver): Extension<ApiVersion>| async move { ver.0 }),
            )
            .layer(from_fn_with_state(config.clone(), api_version_middleware));

        // 1. Default when header is absent
        let req = Request::builder().uri("/api/test").body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers().get("X-API-Version").unwrap(), "v1");

        // 2. Client passes supported v2
        let req2 = Request::builder()
            .uri("/api/test")
            .header("X-API-Version", "v2")
            .body(Body::empty())
            .unwrap();
        let res2 = app.clone().oneshot(req2).await.unwrap();
        assert_eq!(res2.status(), StatusCode::OK);
        assert_eq!(res2.headers().get("X-API-Version").unwrap(), "v2");

        // 3. Client passes unsupported v99
        let req3 = Request::builder()
            .uri("/api/test")
            .header("X-API-Version", "v99")
            .body(Body::empty())
            .unwrap();
        let res3 = app.oneshot(req3).await.unwrap();
        assert_eq!(res3.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn test_url_prefix_versioning_ignores_bare_v_segment() {
        let config = ApiVersionConfig::new("v1")
            .with_supported(vec!["v1".to_string(), "v2".to_string()])
            .with_strategy(ApiVersionStrategy::UrlPrefix);

        let app = Router::new()
            .route(
                "/v/users",
                get(|Extension(ver): Extension<ApiVersion>| async move { ver.0 }),
            )
            .route(
                "/v2/users",
                get(|Extension(ver): Extension<ApiVersion>| async move { ver.0 }),
            )
            .layer(from_fn_with_state(config, api_version_middleware));

        // "/v/users" must fall back to default "v1" rather than misparsing as "v"
        let req = Request::builder().uri("/v/users").body(Body::empty()).unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        assert_eq!(res.headers().get("X-API-Version").unwrap(), "v1");

        // "/v2/users" resolves to "v2"
        let req2 = Request::builder().uri("/v2/users").body(Body::empty()).unwrap();
        let res2 = app.oneshot(req2).await.unwrap();
        assert_eq!(res2.status(), StatusCode::OK);
        assert_eq!(res2.headers().get("X-API-Version").unwrap(), "v2");
    }
}
