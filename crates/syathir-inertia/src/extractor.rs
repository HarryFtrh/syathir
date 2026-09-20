//! Request context extractor for Inertia.js.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::Method;

use super::config::InertiaConfig;
use super::headers::{X_INERTIA, X_INERTIA_VERSION};

/// Axum extractor providing typed Inertia request context.
#[derive(Debug, Clone)]
pub struct Inertia {
    /// Whether the incoming request is an Inertia SPA visit (`X-Inertia: true`).
    pub is_inertia: bool,
    /// Current request path and query string.
    pub url: String,
    /// Client asset version sent via `X-Inertia-Version`.
    pub request_version: Option<String>,
    /// Request HTTP method (GET, POST, etc.).
    pub method: Method,
    /// Global server-side Inertia configuration.
    pub config: Arc<InertiaConfig>,
}

impl Default for Inertia {
    fn default() -> Self {
        Self {
            is_inertia: false,
            url: "/".to_string(),
            request_version: None,
            method: Method::GET,
            config: Arc::new(InertiaConfig::default()),
        }
    }
}

impl Inertia {
    /// Determine whether the request contains an asset version mismatch.
    ///
    /// Per the Inertia specification:
    /// - Only evaluated on `GET` requests with `X-Inertia: true`.
    /// - If client sent an `X-Inertia-Version` that differs from the server asset version,
    ///   the server MUST return HTTP 409 Conflict with an `X-Inertia-Location` header.
    pub fn is_version_mismatch(&self) -> bool {
        if !self.is_inertia || self.method != Method::GET {
            return false;
        }

        if let Some(req_ver) = &self.request_version {
            req_ver != &self.config.version
        } else {
            false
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
            .get(&X_INERTIA)
            .and_then(|v| v.to_str().ok())
            .map(|v| v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);

        let request_version = parts
            .headers
            .get(&X_INERTIA_VERSION)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.to_string());

        let url = parts
            .uri
            .path_and_query()
            .map(|pq| pq.as_str())
            .unwrap_or("/")
            .to_string();

        let method = parts.method.clone();

        let config = parts
            .extensions
            .get::<Arc<InertiaConfig>>()
            .cloned()
            .unwrap_or_else(|| Arc::new(InertiaConfig::default()));

        Ok(Inertia {
            is_inertia,
            url,
            request_version,
            method,
            config,
        })
    }
}
