//! Fail-closed and optional scope context extractors.

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};

use super::marker::{LocationScope, ScopeMarker, TenantScope};
use crate::response::ApiError;
pub use syathir_core::scope::IsolationScopes;

/// Fail-closed scope context extractor.
///
/// Reads **only from request extensions** — scope must have been injected by a
/// trusted middleware layer (auth/session, subdomain resolver, or gateway headers)
/// before this extractor runs.
///
/// Returns **HTTP 401** if no `ScopeContext<M>` is present in extensions.
///
/// # Example
///
/// ```rust,ignore
/// async fn handler(
///     tenant: ScopeContext<TenantScope>,
///     location: ScopeContext<LocationScope>,
/// ) -> impl IntoResponse {
///     format!("tenant={}, location={}", tenant.id(), location.id())
/// }
/// ```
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
    /// Construct a `ScopeContext` directly.
    pub fn new(id: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            _marker: std::marker::PhantomData,
        }
    }

    /// Return the raw scope ID.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Return the scope domain name (e.g. `"tenant"`).
    pub fn scope_name(&self) -> &'static str {
        M::SCOPE_NAME
    }

    /// Verify the extracted scope ID matches an expected value.
    ///
    /// Returns `Err(ApiError::forbidden())` on mismatch.
    pub fn verify_owner(&self, expected_id: impl AsRef<str>) -> std::result::Result<(), ApiError> {
        let expected = expected_id.as_ref().trim();
        if self.id.trim() != expected {
            return Err(ApiError::new(
                axum::http::StatusCode::FORBIDDEN,
                format!(
                    "Access denied: you do not have permission to access this {}.",
                    M::SCOPE_NAME
                ),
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

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        // 1. Direct typed ScopeContext<M>
        if let Some(ctx) = parts.extensions.get::<ScopeContext<M>>() {
            return Ok(ctx.clone());
        }

        // 2. Extracted from request-scoped IsolationScopes (e.g. from session, subdomain, or trusted headers)
        if let Some(iso) = parts.extensions.get::<IsolationScopes>() {
            if let Some(val) = iso.get(M::SCOPE_NAME) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok(ScopeContext::new(trimmed));
                }
            }
        }

        // Fail-closed: reject with 401 (scope must be injected into extensions via auth/subdomain/gateway)
        Err(ApiError::unauthorized_with(format!(
            "Missing {} scope. Ensure auth, subdomain, or trusted gateway middleware injected \
             ScopeContext<{}> into request extensions.",
            M::SCOPE_NAME,
            M::SCOPE_NAME,
        ))
        .into_response())
    }
}

// ─── OptionalScopeContext<M> ─────────────────────────────────────────────────

/// Optional scope context extractor — never rejects, yields `None` when absent.
///
/// Checks in order:
/// 1. Direct `ScopeContext<M>` extension
/// 2. `IsolationScopes` extension
#[derive(Debug, PartialEq, Eq)]
pub struct OptionalScopeContext<M: ScopeMarker>(pub Option<String>, std::marker::PhantomData<M>);

impl<M: ScopeMarker> Clone for OptionalScopeContext<M> {
    fn clone(&self) -> Self {
        Self(self.0.clone(), std::marker::PhantomData)
    }
}

impl<M: ScopeMarker> OptionalScopeContext<M> {
    /// Return the scope ID if present.
    pub fn id(&self) -> Option<&str> {
        self.0.as_deref()
    }
}

impl<M: ScopeMarker, S> FromRequestParts<S> for OptionalScopeContext<M>
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        // 1. Direct ScopeContext<M> extension
        if let Some(ctx) = parts.extensions.get::<ScopeContext<M>>() {
            return Ok(OptionalScopeContext(
                Some(ctx.id.clone()),
                std::marker::PhantomData,
            ));
        }

        // 2. IsolationScopes
        if let Some(iso) = parts.extensions.get::<IsolationScopes>() {
            if let Some(val) = iso.get(M::SCOPE_NAME) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok(OptionalScopeContext(
                        Some(trimmed.to_string()),
                        std::marker::PhantomData,
                    ));
                }
            }
        }

        Ok(OptionalScopeContext(None, std::marker::PhantomData))
    }
}

// ─── Backward-compat type aliases ────────────────────────────────────────────

/// Type alias for `ScopeContext<TenantScope>`.
pub type TenantContext = ScopeContext<TenantScope>;

/// Type alias for `OptionalScopeContext<TenantScope>`.
pub type OptionalTenantContext = OptionalScopeContext<TenantScope>;

/// Type alias for `ScopeContext<LocationScope>`.
pub type LocationContext = ScopeContext<LocationScope>;

/// Type alias for `OptionalScopeContext<LocationScope>`.
pub type OptionalLocationContext = OptionalScopeContext<LocationScope>;
