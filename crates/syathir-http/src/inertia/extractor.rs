use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::Method;

use super::config::InertiaConfig;
use super::headers::{
    X_INERTIA, X_INERTIA_PARTIAL_COMPONENT, X_INERTIA_PARTIAL_DATA, X_INERTIA_PARTIAL_EXCEPT,
    X_INERTIA_RESET, X_INERTIA_VERSION,
};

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

#[derive(Debug, Clone)]
pub struct Inertia {

    pub is_inertia: bool,

    pub url: String,

    pub request_version: Option<String>,

    pub method: Method,

    pub partial_component: Option<String>,

    pub partial_data: Vec<String>,

    pub partial_except: Vec<String>,

    pub reset_props: Vec<String>,

    pub config: Arc<InertiaConfig>,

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

    pub fn share(&mut self, key: impl Into<String>, value: impl serde::Serialize) {
        if let Ok(v) = serde_json::to_value(value) {
            self.shared_props.insert(key.into(), v);
        }
    }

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
