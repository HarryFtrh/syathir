//! Trusted gateway & service-to-service header scope injection without JWT.
//!
//! # Security Warning
//! Only mount these middlewares behind a trusted reverse proxy, API gateway (Kong, Traefik,
//! Caddy, Envoy), or inside private VPC / service mesh networks where client spoofing is blocked.

use axum::extract::Request;
use axum::middleware::Next;
use axum::response::Response;

use super::context::ScopeContext;
use super::marker::{
    BranchScope, LocationScope, OrganizationScope, ScopeMarker, TenantScope, WorkspaceScope,
};
use syathir_core::scope::IsolationScopes;

/// **Internal service-to-service scope injection middleware.**
///
/// Explicit opt-in escape hatch for trusted internal networks. Reads a single header
/// and injects it as `ScopeContext<M>`.
pub struct ServiceMeshScope;

impl ServiceMeshScope {
    /// Inject a scope from a request header into extensions as `ScopeContext<M>`.
    pub async fn inject<M: ScopeMarker>(
        mut req: Request,
        next: Next,
        header_name: &'static str,
    ) -> Response {
        let peer_ip = req
            .extensions()
            .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
            .map(|ci| ci.0.ip());

        let default_proxies = syathir_core::default_trusted_proxies();
        let app_proxies = req
            .extensions()
            .get::<std::sync::Arc<syathir_core::AppState>>()
            .map(|s| s.config.trusted_proxies.clone());

        let trusted_proxies = app_proxies
            .as_deref()
            .unwrap_or(&default_proxies);

        let is_peer_trusted = peer_ip
            .as_ref()
            .map(|ip| syathir_core::is_trusted_proxy(ip, trusted_proxies))
            .unwrap_or_else(|| !syathir_core::is_production());

        if !is_peer_trusted {
            return next.run(req).await;
        }

        let id = req
            .headers()
            .get(header_name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if let Some(scope_id) = id {
            req.extensions_mut()
                .insert(ScopeContext::<M>::new(&scope_id));

            let mut iso = req
                .extensions()
                .get::<IsolationScopes>()
                .cloned()
                .unwrap_or_default();
            iso.push(M::SCOPE_NAME, &scope_id);
            req.extensions_mut().insert(iso);
        }

        next.run(req).await
    }
}

/// Mapping configuration for trusted reverse proxy / API gateway headers.
#[derive(Clone, Debug, Default)]
pub struct TrustedScopeHeaders {
    /// Pairs of `(header_name, scope_domain_name)`
    pub mappings: Vec<(String, String)>,
    /// Optional explicit list of trusted reverse proxy IP addresses / CIDRs.
    pub trusted_proxies: Option<Vec<String>>,
}

impl TrustedScopeHeaders {
    /// Create an empty mapping.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a mapping from an HTTP header to a scope domain name.
    pub fn add(mut self, header_name: impl Into<String>, scope_name: impl Into<String>) -> Self {
        self.mappings.push((header_name.into(), scope_name.into()));
        self
    }

    /// Set explicit trusted proxies for this middleware.
    pub fn with_trusted_proxies(mut self, proxies: Vec<String>) -> Self {
        self.trusted_proxies = Some(proxies);
        self
    }

    /// Create mappings from pairs of static strings.
    pub fn from_pairs(pairs: &[(&str, &str)]) -> Self {
        let mappings = pairs
            .iter()
            .map(|(h, s)| (h.to_string(), s.to_string()))
            .collect();
        Self {
            mappings,
            trusted_proxies: None,
        }
    }

    /// Standard gateway headers convention:
    /// - `X-Tenant-ID` -> `"tenant"`
    /// - `X-Location-ID` -> `"location"`
    /// - `X-Organization-ID` -> `"organization"`
    /// - `X-Branch-ID` -> `"branch"`
    /// - `X-Workspace-ID` -> `"workspace"`
    pub fn default_gateway_headers() -> Self {
        Self::from_pairs(&[
            ("X-Tenant-ID", "tenant"),
            ("X-Location-ID", "location"),
            ("X-Organization-ID", "organization"),
            ("X-Branch-ID", "branch"),
            ("X-Workspace-ID", "workspace"),
        ])
    }
}

/// Middleware that inspects trusted gateway headers and injects matching scope contexts.
pub async fn trusted_headers_scope_middleware(
    mut req: Request,
    next: Next,
    config: TrustedScopeHeaders,
) -> Response {
    let peer_ip = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());

    let default_proxies = syathir_core::default_trusted_proxies();
    let app_proxies = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.config.trusted_proxies.clone());

    let trusted_proxies = config
        .trusted_proxies
        .as_ref()
        .or(app_proxies.as_ref())
        .map(|p| p.as_slice())
        .unwrap_or(&default_proxies);

    let is_peer_trusted = peer_ip
        .as_ref()
        .map(|ip| syathir_core::is_trusted_proxy(ip, trusted_proxies))
        .unwrap_or_else(|| !syathir_core::is_production());

    if !is_peer_trusted {
        return next.run(req).await;
    }

    let mut iso = req
        .extensions()
        .get::<IsolationScopes>()
        .cloned()
        .unwrap_or_default();

    let matched: Vec<(String, String)> = config
        .mappings
        .iter()
        .filter_map(|(header_name, scope_name)| {
            req.headers()
                .get(header_name.as_str())
                .and_then(|v| v.to_str().ok())
                .map(|s| s.trim())
                .filter(|s| !s.is_empty())
                .map(|val| (scope_name.clone(), val.to_string()))
        })
        .collect();

    for (scope_name, val) in &matched {
        iso.push(scope_name, val);

        match scope_name.as_str() {
            TenantScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<TenantScope>::new(val));
            }
            LocationScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<LocationScope>::new(val));
            }
            OrganizationScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<OrganizationScope>::new(val));
            }
            BranchScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<BranchScope>::new(val));
            }
            WorkspaceScope::SCOPE_NAME => {
                req.extensions_mut()
                    .insert(ScopeContext::<WorkspaceScope>::new(val));
            }
            _ => {}
        }
    }

    req.extensions_mut().insert(iso);
    next.run(req).await
}
