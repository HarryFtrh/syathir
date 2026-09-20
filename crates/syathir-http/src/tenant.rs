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
}

impl<S> FromRequestParts<S> for TenantContext
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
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
            .headers
            .get("X-Tenant-ID")
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        Ok(OptionalTenantContext(tenant))
    }
}
