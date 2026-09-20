//! Multi-tenant context extractors enforcing PostgreSQL Fail-Closed isolation.
//!
//! Under fail-closed isolation, requests lacking a valid tenant identifier
//! are blocked immediately before reaching domain queries.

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
        // 0. Check authenticated session context (Extension<TenantId> or Extension<TenantContext>)
        let injected_tenant = parts
            .extensions
            .get::<syathir_core::TenantId>()
            .map(|t| t.to_string())
            .or_else(|| parts.extensions.get::<TenantContext>().map(|c| c.0.clone()));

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
            .get::<syathir_core::TenantId>()
            .map(|t| t.to_string())
            .or_else(|| parts.extensions.get::<TenantContext>().map(|c| c.0.clone()))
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
        // 0. Check authenticated session context (Extension<LocationId> or Extension<LocationContext>)
        let injected_location = parts
            .extensions
            .get::<syathir_core::LocationId>()
            .map(|l| l.to_string())
            .or_else(|| parts.extensions.get::<LocationContext>().map(|c| c.0.clone()));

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
            .get::<syathir_core::LocationId>()
            .map(|l| l.to_string())
            .or_else(|| parts.extensions.get::<LocationContext>().map(|c| c.0.clone()))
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
