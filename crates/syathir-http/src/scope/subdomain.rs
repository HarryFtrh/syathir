use axum::extract::Request;
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use super::context::ScopeContext;
use super::marker::{ScopeMarker, TenantScope};
use crate::response::ApiError;
use syathir_core::scope::IsolationScopes;

#[derive(Clone, Debug)]
pub struct SubdomainTenancyConfig {
    pub base_domain: String,

    pub reserved_subdomains: Vec<String>,

    pub require_subdomain: bool,
}

impl SubdomainTenancyConfig {
    pub fn try_from_env() -> syathir_core::Result<Self> {
        let domain = syathir_core::env_required("APP_DOMAIN")?;
        Ok(Self::new(domain))
    }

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

    pub fn with_reserved(mut self, reserved: Vec<String>) -> Self {
        self.reserved_subdomains = reserved;
        self
    }

    pub fn with_required(mut self, required: bool) -> Self {
        self.require_subdomain = required;
        self
    }

    pub fn extract_subdomain(&self, host: &str) -> Option<String> {
        let host_trimmed = host.trim();
        let host_no_port = if let Some(rest) = host_trimmed.strip_prefix('[') {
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

pub async fn subdomain_scope_middleware(
    req: Request,
    next: Next,
    config: SubdomainTenancyConfig,
) -> Response {
    subdomain_scope_middleware_for::<TenantScope>(req, next, config).await
}

pub async fn subdomain_scope_middleware_for<M: ScopeMarker>(
    mut req: Request,
    next: Next,
    config: SubdomainTenancyConfig,
) -> Response {
    let is_peer_trusted = super::is_trusted_scope_peer(&req, None);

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

    let scope_val = host.and_then(|h| config.extract_subdomain(h));

    match scope_val {
        Some(val) => {
            let already_scoped = req.extensions().get::<ScopeContext<M>>().is_some()
                || req
                    .extensions()
                    .get::<IsolationScopes>()
                    .is_some_and(|iso| iso.get(M::SCOPE_NAME).is_some());
            if !already_scoped {
                req.extensions_mut().insert(ScopeContext::<M>::new(&val));

                let mut iso = req
                    .extensions()
                    .get::<IsolationScopes>()
                    .cloned()
                    .unwrap_or_default();
                iso.push(M::SCOPE_NAME, &val);
                req.extensions_mut().insert(iso);
            }

            next.run(req).await
        }
        None => {
            if config.require_subdomain {
                ApiError::bad_request("Missing or invalid scope subdomain").into_response()
            } else {
                next.run(req).await
            }
        }
    }
}

pub struct SubdomainScope;

impl SubdomainScope {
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
        assert_eq!(
            cfg.extract_subdomain("acme.example.com:443").as_deref(),
            Some("acme")
        );
        assert_eq!(cfg.extract_subdomain("www.example.com"), None);
        assert_eq!(cfg.extract_subdomain("www.acme.example.com"), None);
        assert_eq!(cfg.extract_subdomain("..example.com"), None);
        assert_eq!(cfg.extract_subdomain("[::1]:8080"), None);
        assert_eq!(cfg.extract_subdomain("example.com"), None);
    }
}
