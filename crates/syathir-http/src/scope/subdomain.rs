//! Subdomain-based multi-tenancy resolution without JWT.
//!
//! Extracts tenant identifiers from HTTP `Host` or `X-Forwarded-Host` headers
//! and injects [`ScopeContext<TenantScope>`] and [`IsolationScopes`] into request extensions.

use axum::extract::Request;
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::context::ScopeContext;
use super::marker::{ScopeMarker, TenantScope};
use crate::response::ApiError;
use syathir_core::scope::IsolationScopes;

/// Configuration for subdomain-based multi-tenancy.
#[derive(Clone, Debug)]
pub struct SubdomainTenancyConfig {
    /// Base apex domain, e.g. `"example.com"` or `"localhost"`.
    pub base_domain: String,
    /// Subdomains that should never be interpreted as tenant identifiers.
    pub reserved_subdomains: Vec<String>,
    /// Whether requests without a valid tenant subdomain must fail immediately (HTTP 400).
    pub require_subdomain: bool,
}

impl SubdomainTenancyConfig {
    /// Load subdomain configuration inspecting `APP_DOMAIN` environment variable.
    /// Fails fast if `APP_DOMAIN` is not defined.
    pub fn try_from_env() -> syathir_core::Result<Self> {
        let domain = syathir_core::env_required("APP_DOMAIN")?;
        Ok(Self::new(domain))
    }

    /// Create a new subdomain configuration for a base apex domain.
    pub fn new(base_domain: impl Into<String>) -> Self {
        let base = base_domain
            .into()
            .trim()
            .trim_start_matches('.')
            .to_lowercase();
        let mut reserved = vec![
            "www".to_string(),
            "api".to_string(),
            "admin".to_string(),
            "app".to_string(),
            "auth".to_string(),
            "staging".to_string(),
            "mail".to_string(),
            "static".to_string(),
            "assets".to_string(),
            "cdn".to_string(),
        ];
        if let Ok(env_reserved) = std::env::var("RESERVED_SUBDOMAINS") {
            for item in env_reserved.split(',') {
                let trimmed = item.trim().to_lowercase();
                if !trimmed.is_empty() && !reserved.contains(&trimmed) {
                    reserved.push(trimmed);
                }
            }
        }

        Self {
            base_domain: base,
            reserved_subdomains: reserved,
            require_subdomain: false,
        }
    }

    /// Set custom list of reserved subdomains.
    pub fn with_reserved(mut self, reserved: Vec<String>) -> Self {
        self.reserved_subdomains = reserved;
        self
    }

    /// Require a valid subdomain on every request (returns HTTP 400 if missing or reserved).
    pub fn with_required(mut self, required: bool) -> Self {
        self.require_subdomain = required;
        self
    }

    /// Extract the tenant slug from an HTTP host string (e.g. `"acme.example.com:443"` -> `Some("acme")`).
    pub fn extract_subdomain(&self, host: &str) -> Option<String> {
        let host_trimmed = host.trim();
        let host_no_port = if let Some(rest) = host_trimmed.strip_prefix('[') {
            // IPv6 literal host (e.g. "[::1]:8080") cannot carry a subdomain
            let _ = rest.split(']').next()?;
            return None;
        } else {
            host_trimmed.split(':').next()?.trim()
        };
        let host_clean = host_no_port.trim_end_matches('.').to_lowercase();

        let suffix = format!(".{}", self.base_domain);
        if !host_clean.ends_with(&suffix) {
            return None;
        }

        let prefix = &host_clean[..host_clean.len() - suffix.len()];
        if prefix.is_empty() {
            return None;
        }

        // Validate all labels in prefix: reject empty labels or any label in `reserved_subdomains`
        for label in prefix.split('.') {
            let label = label.trim();
            if label.is_empty() {
                return None;
            }
            if self
                .reserved_subdomains
                .iter()
                .any(|r| r.eq_ignore_ascii_case(label))
            {
                return None;
            }
        }

        let subdomain = prefix.split('.').next()?.trim();
        if subdomain.is_empty() {
            return None;
        }

        Some(subdomain.to_string())
    }
}

/// Middleware that resolves subdomain multi-tenancy from `Host` or `X-Forwarded-Host`.
pub async fn subdomain_scope_middleware(
    mut req: Request,
    next: Next,
    config: SubdomainTenancyConfig,
) -> Response {
    let peer_ip = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());

    let trusted_proxies = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.config.trusted_proxies.as_slice())
        .unwrap_or(&[]);

    // Only inspect X-Forwarded-Host if peer connection originates from a verified trusted proxy.
    // In production, missing peer connection info fails closed (false).
    let is_peer_trusted = peer_ip
        .as_ref()
        .map(|ip| syathir_core::is_trusted_proxy(ip, trusted_proxies))
        .unwrap_or_else(|| !syathir_core::is_production());

    let host = if is_peer_trusted {
        req.headers()
            .get("x-forwarded-host")
            .or_else(|| req.headers().get(header::HOST))
            .and_then(|h| h.to_str().ok())
    } else {
        req.headers()
            .get(header::HOST)
            .and_then(|h| h.to_str().ok())
    };

    let tenant = host.and_then(|h| config.extract_subdomain(h));

    match tenant {
        Some(tenant_id) => {
            req.extensions_mut()
                .insert(ScopeContext::<TenantScope>::new(&tenant_id));

            let mut iso = req
                .extensions()
                .get::<IsolationScopes>()
                .cloned()
                .unwrap_or_default();
            iso.push(TenantScope::SCOPE_NAME, &tenant_id);
            req.extensions_mut().insert(iso);

            next.run(req).await
        }
        None => {
            if config.require_subdomain {
                ApiError::bad_request("Missing or invalid tenant subdomain").into_response()
            } else {
                next.run(req).await
            }
        }
    }
}

/// Helper struct for explicit subdomain scope resolution.
pub struct SubdomainScope;

impl SubdomainScope {
    /// Injects `TenantScope` and `IsolationScopes` into the request based on subdomain.
    pub async fn inject(req: Request, next: Next, config: SubdomainTenancyConfig) -> Response {
        subdomain_scope_middleware(req, next, config).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_extract_subdomain_edge_cases() {
        let cfg = SubdomainTenancyConfig::new("example.com");
        assert_eq!(cfg.extract_subdomain("acme.example.com:443").as_deref(), Some("acme"));
        assert_eq!(cfg.extract_subdomain("www.example.com"), None);
        assert_eq!(cfg.extract_subdomain("www.acme.example.com"), None);
        assert_eq!(cfg.extract_subdomain("..example.com"), None);
        assert_eq!(cfg.extract_subdomain("[::1]:8080"), None);
        assert_eq!(cfg.extract_subdomain("example.com"), None);
    }
}
