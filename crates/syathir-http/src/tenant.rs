//! Multi-tenant and multi-branch context extractors (Opt-In Framework Feature).
//!
//! Syathir is a domain-agnostic web application framework. Multi-tenancy and
//! multi-branch isolation are **strictly opt-in** and never forced upon standard
//! single-tenant applications, standard routes, or default models.
//!
//! When an enterprise SaaS or multi-branch application needs strict tenant isolation,
//! Syathir prepares these ready-to-use extractors (`TenantContext`, `LocationContext`)
//! to enforce fail-closed security at the HTTP layer, integrating seamlessly with
//! PostgreSQL Row-Level Security (RLS).

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};

use crate::response::ApiError;

/// Required tenant context extractor (Fail-Closed).
///
/// If `X-Tenant-ID` header (or `tenant_id` query param) is absent or empty,
/// this extractor rejects the request with HTTP 401 Unauthorized, ensuring
/// that no database queries are ever run with an unauthenticated/unscoped tenant.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TenantContext(pub String);

impl TenantContext {
    pub fn id(&self) -> &str {
        &self.0
    }

    /// Verifies that the tenant extracted from the request context matches the authenticated user's tenant.
    /// Returns `Err(ApiError::forbidden())` if the tenant ID does not match, preventing cross-tenant access.
    pub fn verify_owner(&self, expected_tenant_id: impl AsRef<str>) -> std::result::Result<(), ApiError> {
        let expected = expected_tenant_id.as_ref().trim();
        if self.0.trim() != expected {
            return Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                "Access denied: you do not have permission to access this tenant organization.",
            ));
        }
        Ok(())
    }
}

impl<S> FromRequestParts<S> for TenantContext
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        // 0. Check authenticated session context (Extension<TenantContext>)
        let injected_tenant = parts
            .extensions
            .get::<TenantContext>()
            .map(|c| c.0.clone());

        if let Some(session_tenant) = injected_tenant {
            // Anti-spoofing: if client passes an explicit X-Tenant-ID header, it MUST match the authenticated tenant
            if let Some(val) = parts.headers.get("X-Tenant-ID").and_then(|v| v.to_str().ok()) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && trimmed != session_tenant {
                    return Err(ApiError::new(
                        axum::http::StatusCode::FORBIDDEN,
                        "Access denied: X-Tenant-ID does not match authenticated tenant session.",
                    )
                    .into_response());
                }
            }
            return Ok(TenantContext(session_tenant));
        }

        // 1. Check header: X-Tenant-ID
        if let Some(val) = parts.headers.get("X-Tenant-ID") {
            if let Ok(str_val) = val.to_str() {
                let trimmed = str_val.trim();
                if !trimmed.is_empty() {
                    return Ok(TenantContext(trimmed.to_string()));
                }
            }
        }

        // 2. Fallback check: query param ?tenant_id=
        if let Some(query) = parts.uri.query() {
            for param in query.split('&') {
                if let Some((k, v)) = param.split_once('=') {
                    if k == "tenant_id" && !v.trim().is_empty() {
                        return Ok(TenantContext(v.trim().to_string()));
                    }
                }
            }
        }

        // Fail-Closed: Never allow tenant-less requests to proceed into tenant domains
        Err(ApiError::unauthorized_with(
            "Missing or empty X-Tenant-ID header. Fail-closed multi-tenancy blocked access.",
        )
        .into_response())
    }
}

/// Optional tenant context extractor for public or hybrid endpoints.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionalTenantContext(pub Option<String>);

impl<S> FromRequestParts<S> for OptionalTenantContext
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        let tenant = parts
            .extensions
            .get::<TenantContext>()
            .map(|c| c.0.clone())
            .or_else(|| {
                parts
                    .headers
                    .get("X-Tenant-ID")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        Ok(OptionalTenantContext(tenant))
    }
}

/// Required branch / location context extractor for multi-branch applications.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocationContext(pub String);

impl LocationContext {
    pub fn id(&self) -> &str {
        &self.0
    }
}

impl<S> FromRequestParts<S> for LocationContext
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        // 0. Check authenticated session context (Extension<LocationContext>)
        let injected_location = parts
            .extensions
            .get::<LocationContext>()
            .map(|c| c.0.clone());

        if let Some(session_loc) = injected_location {
            if let Some(val) = parts.headers.get("X-Location-ID").and_then(|v| v.to_str().ok()) {
                let trimmed = val.trim();
                if !trimmed.is_empty() && trimmed != session_loc {
                    return Err(ApiError::new(
                        axum::http::StatusCode::FORBIDDEN,
                        "Access denied: X-Location-ID does not match authenticated location session.",
                    )
                    .into_response());
                }
            }
            return Ok(LocationContext(session_loc));
        }

        // 1. Check header: X-Location-ID
        if let Some(val) = parts.headers.get("X-Location-ID") {
            if let Ok(str_val) = val.to_str() {
                let trimmed = str_val.trim();
                if !trimmed.is_empty() {
                    return Ok(LocationContext(trimmed.to_string()));
                }
            }
        }

        // 2. Fallback check: query param ?location_id=
        if let Some(query) = parts.uri.query() {
            for param in query.split('&') {
                if let Some((k, v)) = param.split_once('=') {
                    if k == "location_id" && !v.trim().is_empty() {
                        return Ok(LocationContext(v.trim().to_string()));
                    }
                }
            }
        }

        Err(ApiError::unauthorized_with(
            "Missing or empty X-Location-ID header. Multi-branch isolation blocked access.",
        )
        .into_response())
    }
}

/// Optional branch / location context extractor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OptionalLocationContext(pub Option<String>);

impl<S> FromRequestParts<S> for OptionalLocationContext
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        let location = parts
            .extensions
            .get::<LocationContext>()
            .map(|c| c.0.clone())
            .or_else(|| {
                parts
                    .headers
                    .get("X-Location-ID")
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        Ok(OptionalLocationContext(location))
    }
}

/// Generic scope marker trait for application-defined domains (e.g. Tenant, Organization, School, Branch).
pub trait ScopeMarker: Clone + Send + Sync + 'static {
    const SCOPE_NAME: &'static str;
    const HEADER_NAME: &'static str;
    const QUERY_PARAM: &'static str;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TenantScope;
impl ScopeMarker for TenantScope {
    const SCOPE_NAME: &'static str = "tenant";
    const HEADER_NAME: &'static str = "X-Tenant-ID";
    const QUERY_PARAM: &'static str = "tenant_id";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocationScope;
impl ScopeMarker for LocationScope {
    const SCOPE_NAME: &'static str = "location";
    const HEADER_NAME: &'static str = "X-Location-ID";
    const QUERY_PARAM: &'static str = "location_id";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrganizationScope;
impl ScopeMarker for OrganizationScope {
    const SCOPE_NAME: &'static str = "organization";
    const HEADER_NAME: &'static str = "X-Organization-ID";
    const QUERY_PARAM: &'static str = "organization_id";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BranchScope;
impl ScopeMarker for BranchScope {
    const SCOPE_NAME: &'static str = "branch";
    const HEADER_NAME: &'static str = "X-Branch-ID";
    const QUERY_PARAM: &'static str = "branch_id";
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceScope;
impl ScopeMarker for WorkspaceScope {
    const SCOPE_NAME: &'static str = "workspace";
    const HEADER_NAME: &'static str = "X-Workspace-ID";
    const QUERY_PARAM: &'static str = "workspace_id";
}

/// Generic fail-closed scope context extractor for any user-defined domain scope.
#[derive(Debug, PartialEq, Eq)]
pub struct ScopeContext<M: ScopeMarker> {
    pub id: String,
    _marker: std::marker::PhantomData<M>,
}

impl<M: ScopeMarker> Clone for ScopeContext<M> {
    fn clone(&self) -> Self {
        Self {
            id: self.id.clone(),
            _marker: std::marker::PhantomData,
        }
    }
}

impl<M: ScopeMarker> ScopeContext<M> {
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            _marker: std::marker::PhantomData,
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn scope_name(&self) -> &'static str {
        M::SCOPE_NAME
    }

    pub fn verify_owner(&self, expected_id: impl AsRef<str>) -> std::result::Result<(), ApiError> {
        let expected = expected_id.as_ref().trim();
        if self.id.trim() != expected {
            return Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                format!("Access denied: you do not have permission to access this {}.", M::SCOPE_NAME),
            ));
        }
        Ok(())
    }
}

impl<M: ScopeMarker, S> FromRequestParts<S> for ScopeContext<M>
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        // 0. Session context
        if let Some(ctx) = parts.extensions.get::<ScopeContext<M>>() {
            return Ok(ctx.clone());
        }

        // 1. Primary Header (e.g. X-Organization-ID)
        if let Some(val) = parts.headers.get(M::HEADER_NAME).and_then(|v| v.to_str().ok()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(ScopeContext::new(trimmed));
            }
        }

        // 2. Generic Header fallback (e.g. X-Scope-Organization)
        let alt_header = format!("X-Scope-{}", M::SCOPE_NAME);
        if let Some(val) = parts.headers.get(&alt_header).and_then(|v| v.to_str().ok()) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(ScopeContext::new(trimmed));
            }
        }

        // 3. Query param fallback (?organization_id=)
        if let Some(query) = parts.uri.query() {
            for param in query.split('&') {
                if let Some((k, v)) = param.split_once('=') {
                    if k == M::QUERY_PARAM && !v.trim().is_empty() {
                        return Ok(ScopeContext::new(v.trim()));
                    }
                }
            }
        }

        Err(ApiError::unauthorized_with(format!(
            "Missing or empty {} header. Fail-closed {} isolation blocked access.",
            M::HEADER_NAME,
            M::SCOPE_NAME
        ))
        .into_response())
    }
}

/// Optional scope context extractor for public or hybrid endpoints.
#[derive(Debug, PartialEq, Eq)]
pub struct OptionalScopeContext<M: ScopeMarker>(pub Option<String>, std::marker::PhantomData<M>);

impl<M: ScopeMarker> Clone for OptionalScopeContext<M> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}

impl<M: ScopeMarker> OptionalScopeContext<M> {
    pub fn id(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

impl<M: ScopeMarker, S> FromRequestParts<S> for OptionalScopeContext<M>
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
        let extracted = parts
            .extensions
            .get::<ScopeContext<M>>()
            .map(|c| c.id.clone())
            .or_else(|| {
                parts
                    .headers
                    .get(M::HEADER_NAME)
                    .and_then(|v| v.to_str().ok())
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
            });

        Ok(OptionalScopeContext(extracted, std::marker::PhantomData))
    }
}
