//! Request context extractor for Inertia.js.

use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::Method;

use super::config::InertiaConfig;
use super::headers::{
    X_INERTIA, X_INERTIA_PARTIAL_COMPONENT, X_INERTIA_PARTIAL_DATA, X_INERTIA_PARTIAL_EXCEPT,
    X_INERTIA_RESET, X_INERTIA_VERSION,
};

/// Shared page properties passed to all Inertia page renders across the request.
#[derive(Debug, Clone, Default)]
pub struct InertiaSharedProps {
    props: serde_json::Map<String, serde_json::Value>,
}

impl InertiaSharedProps {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn insert(&mut self, key: impl Into<String>, value: impl serde::Serialize) {
        if let Ok(v) = serde_json::to_value(value) {
            self.props.insert(key.into(), v);
        }
    }

    pub fn with(mut self, key: impl Into<String>, value: impl serde::Serialize) -> Self {
        self.insert(key, value);
        self
    }

    pub fn inner(&self) -> &serde_json::Map<String, serde_json::Value> {
        &self.props
    }
}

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
    /// Target component name for partial reloads (`X-Inertia-Partial-Component`).
    pub partial_component: Option<String>,
    /// Requested prop keys for partial reloads (`X-Inertia-Partial-Data`).
    pub partial_data: Vec<String>,
    /// Excluded prop keys for partial reloads (`X-Inertia-Partial-Except`, Inertia v2).
    pub partial_except: Vec<String>,
    /// Prop keys to reset rather than merge (`X-Inertia-Reset`, Inertia v2).
    pub reset_props: Vec<String>,
    /// Global server-side Inertia configuration.
    pub config: Arc<InertiaConfig>,
    /// Shared props collected from middleware or shared dynamically during the request.
    pub shared_props: serde_json::Map<String, serde_json::Value>,
}

impl Default for Inertia {
    fn default() -> Self {
        Self {
            is_inertia: false,
            url: "/".to_string(),
            request_version: None,
            method: Method::GET,
            partial_component: None,
            partial_data: Vec::new(),
            partial_except: Vec::new(),
            reset_props: Vec::new(),
            config: Arc::new(InertiaConfig::default()),
            shared_props: serde_json::Map::new(),
        }
    }
}

impl Inertia {
    /// Share a key-value prop across this request's Inertia responses.
    pub fn share(&mut self, key: impl Into<String>, value: impl serde::Serialize) {
        if let Ok(v) = serde_json::to_value(value) {
            self.shared_props.insert(key.into(), v);
        }
    }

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

        let partial_component = parts
            .headers
            .get(&X_INERTIA_PARTIAL_COMPONENT)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        let partial_data = parts
            .headers
            .get(&X_INERTIA_PARTIAL_DATA)
            .and_then(|v| v.to_str().ok())
            .map(|s| {
                s.split(',')
                    .map(|k| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let partial_except = parts
            .headers
            .get(&X_INERTIA_PARTIAL_EXCEPT)
            .and_then(|v| v.to_str().ok())
            .map(|s| {
                s.split(',')
                    .map(|k| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let reset_props = parts
            .headers
            .get(&X_INERTIA_RESET)
            .and_then(|v| v.to_str().ok())
            .map(|s| {
                s.split(',')
                    .map(|k| k.trim().to_string())
                    .filter(|k| !k.is_empty())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        let config = parts
            .extensions
            .get::<Arc<InertiaConfig>>()
            .cloned()
            .unwrap_or_else(|| Arc::new(InertiaConfig::default()));

        let shared_props = parts
            .extensions
            .get::<InertiaSharedProps>()
            .map(|s| s.inner().clone())
            .unwrap_or_default();

        Ok(Inertia {
            is_inertia,
            url,
            request_version,
            method,
            partial_component,
            partial_data,
            partial_except,
            reset_props,
            config,
            shared_props,
        })
    }
}
