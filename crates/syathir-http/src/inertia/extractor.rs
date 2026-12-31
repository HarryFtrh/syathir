use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::Method;

use super::config::InertiaConfig;
use super::headers::{
    X_INERTIA, X_INERTIA_PARTIAL_COMPONENT, X_INERTIA_PARTIAL_DATA, X_INERTIA_PARTIAL_EXCEPT,
    X_INERTIA_RESET, X_INERTIA_VERSION,
};

/// `InertiaSharedProps` type for extractor.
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

/// `Inertia` type for extractor.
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

    /// Set to `true` when an incoming signed flash cookie was consumed on this request,
    /// instructing `InertiaResponse` to emit a clear cookie header (`Max-Age=0`).
    pub has_consumed_flash: bool,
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
            has_consumed_flash: false,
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
            .is_some_and(|v| v.eq_ignore_ascii_case("true"));

        let request_version = parts
            .headers
            .get(&X_INERTIA_VERSION)
            .and_then(|v| v.to_str().ok())
            .map(std::string::ToString::to_string);

        let url = parts
            .uri
            .path_and_query()
            .map_or("/", axum::http::uri::PathAndQuery::as_str)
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

        let mut shared_props = parts
            .extensions
            .get::<InertiaSharedProps>()
            .map(|s| s.inner().clone())
            .unwrap_or_default();

        let mut has_consumed_flash = false;
        if let Some(key_ring) = super::flash::resolve_flash_key_ring() {
            if let Some(flash) =
                super::flash::decode_flash_cookie_with_ring(&parts.headers, &key_ring)
            {
                has_consumed_flash = true;
                if !flash.messages.is_empty() {
                    if let Ok(val) = serde_json::to_value(&flash.messages) {
                        shared_props.insert("flash".to_string(), val);
                    }
                }
                if !flash.errors.is_empty() {
                    if let Ok(val) = serde_json::to_value(&flash.errors) {
                        shared_props.insert("errors".to_string(), val);
                    }
                }
            }
        }

        Ok(Self {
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
            has_consumed_flash,
        })
    }
}
