//! Multi-tenant & multi-branch isolation and fail-closed scope context extractors.
//!
//! # Architecture & Methods for Scoping
//!
//! Syathir supports five distinct methods for scope resolution — **with or without JWT**:
//!
//! 1. **Cookie Session Auth (Stateful, No JWT)**:
//!    The user logs in and receives a `_syathir_session` cookie. The session stores
//!    the user's scope assignments (`tenant_id`, `location_id`, etc.). [`syathir_auth::bearer_auth`]
//!    automatically extracts the session, injects [`CurrentUser`], and populates
//!    [`IsolationScopes`], allowing [`ScopeContext<M>`] to resolve seamlessly.
//!
//! 2. **Subdomain-based Tenancy (SaaS / Custom Domains, No JWT)**:
//!    Public-facing SaaS portals (e.g. `acme.velora.co.id`) identify the tenant from
//!    the HTTP `Host` or `X-Forwarded-Host` header via [`SubdomainScope`] or
//!    [`App::with_subdomain_tenancy`]. Handlers and database transactions receive
//!    [`ScopeContext<TenantScope>`] before the user is even authenticated.
//!
//! 3. **Trusted API Gateway / Reverse Proxy Headers (No JWT)**:
//!    When behind an edge gateway (Kong, Traefik, Caddy, Envoy, Cloudflare), the gateway
//!    authenticates the client via API key or mTLS and forwards trusted headers
//!    (`X-Tenant-ID`, `X-Location-ID`). Configure via [`App::with_trusted_scope_headers`]
//!    or [`TrustedScopeHeaders`].
//!
//! 4. **Query Parameter Scoping (Webhooks / Dev, No JWT)**:
//!    External webhooks (e.g. Stripe, payment gateways) sending `?tenant_id=...` can
//!    use [`QueryScope::inject`] or [`App::with_query_param_scope`].
//!
//! 5. **JWT Claims Auth (Stateless)**:
//!    Standard stateless bearer tokens containing claims (`tenant_id`, `location_id`),
//!    verified by auth middleware and injected into request extensions.
//!
//! # Security Model
//!
//! Scope IDs are **NEVER** read from raw untrusted client headers on unprotected endpoints.
//! All scope context must be injected into request extensions by a trusted middleware layer.
//! The extractor [`ScopeContext<M>`] is strictly **fail-closed (HTTP 401)** if absent.

pub mod context;
pub mod headers;
pub mod marker;
pub mod query;
pub mod subdomain;

pub use context::{
    IsolationScopes, LocationContext, OptionalLocationContext, OptionalScopeContext,
    OptionalTenantContext, ScopeContext, TenantContext,
};
pub use headers::{
    trusted_headers_scope_middleware, ServiceMeshScope, TrustedScopeHeaders,
};
pub use marker::{
    BranchScope, LocationScope, OrganizationScope, ScopeMarker, TenantScope, WorkspaceScope,
};
pub use query::{query_scope_middleware, QueryScope};
pub use subdomain::{
    subdomain_scope_middleware, SubdomainScope, SubdomainTenancyConfig,
};
