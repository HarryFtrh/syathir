pub mod context;
pub mod headers;
pub mod marker;
pub mod query;
pub mod subdomain;

pub use context::{
    IsolationScopes, LocationContext, OptionalLocationContext, OptionalScopeContext,
    OptionalTenantContext, ScopeContext, TenantContext,
};
pub use headers::{trusted_headers_scope_middleware, ServiceMeshScope, TrustedScopeHeaders};
pub use marker::{
    BranchScope, LocationScope, OrganizationScope, ScopeMarker, TenantScope, WorkspaceScope,
};
pub use query::{query_scope_middleware, QueryScope};
pub use subdomain::{
    subdomain_scope_middleware, subdomain_scope_middleware_for, SubdomainScope,
    SubdomainTenancyConfig,
};

pub(crate) fn is_trusted_scope_peer(
    req: &axum::extract::Request,
    explicit_proxies: Option<&[String]>,
) -> bool {
    let peer_ip = req
        .extensions()
        .get::<axum::extract::ConnectInfo<std::net::SocketAddr>>()
        .map(|ci| ci.0.ip());
    let default_proxies = syathir_core::default_trusted_proxies();
    let app_proxies = req
        .extensions()
        .get::<std::sync::Arc<syathir_core::AppState>>()
        .map(|s| s.app_config.server.trusted_proxies.clone());

    let trusted_proxies = explicit_proxies
        .or(app_proxies.as_deref())
        .unwrap_or(&default_proxies);

    peer_ip
        .as_ref()
        .map(|ip| syathir_core::is_trusted_proxy(ip, trusted_proxies))
        .unwrap_or_else(|| !syathir_core::is_production_like())
}

pub(crate) fn has_typed_scope_context(req: &axum::extract::Request, scope_name: &str) -> bool {
    match scope_name {
        TenantScope::SCOPE_NAME => req
            .extensions()
            .get::<ScopeContext<TenantScope>>()
            .is_some(),
        LocationScope::SCOPE_NAME => req
            .extensions()
            .get::<ScopeContext<LocationScope>>()
            .is_some(),
        OrganizationScope::SCOPE_NAME => req
            .extensions()
            .get::<ScopeContext<OrganizationScope>>()
            .is_some(),
        BranchScope::SCOPE_NAME => req
            .extensions()
            .get::<ScopeContext<BranchScope>>()
            .is_some(),
        WorkspaceScope::SCOPE_NAME => req
            .extensions()
            .get::<ScopeContext<WorkspaceScope>>()
            .is_some(),
        _ => false,
    }
}

pub(crate) fn insert_typed_scope_context(
    req: &mut axum::extract::Request,
    scope_name: &str,
    scope_val: &str,
) {
    if has_typed_scope_context(req, scope_name) {
        return;
    }
    match scope_name {
        TenantScope::SCOPE_NAME => {
            req.extensions_mut()
                .insert(ScopeContext::<TenantScope>::new(scope_val));
        }
        LocationScope::SCOPE_NAME => {
            req.extensions_mut()
                .insert(ScopeContext::<LocationScope>::new(scope_val));
        }
        OrganizationScope::SCOPE_NAME => {
            req.extensions_mut()
                .insert(ScopeContext::<OrganizationScope>::new(scope_val));
        }
        BranchScope::SCOPE_NAME => {
            req.extensions_mut()
                .insert(ScopeContext::<BranchScope>::new(scope_val));
        }
        WorkspaceScope::SCOPE_NAME => {
            req.extensions_mut()
                .insert(ScopeContext::<WorkspaceScope>::new(scope_val));
        }
        _ => {}
    }
}
