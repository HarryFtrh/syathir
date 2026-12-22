use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::response::{IntoResponse, Response};

use super::marker::{LocationScope, ScopeMarker, TenantScope};
use crate::response::ApiError;
pub use syathir_core::scope::IsolationScopes;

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
        if let Some(iso) = parts.extensions.get::<IsolationScopes>() {
            if let Some(val) = iso.get(M::SCOPE_NAME) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok(ScopeContext::new(trimmed));
                }
            }
        }

        if let Some(ctx) = parts.extensions.get::<ScopeContext<M>>() {
            return Ok(ctx.clone());
        }

        Err(ApiError::unauthorized_with(format!(
            "Missing {} scope. Ensure auth, subdomain, or trusted gateway middleware injected \
             ScopeContext<{}> into request extensions.",
            M::SCOPE_NAME,
            M::SCOPE_NAME,
        ))
        .into_response())
    }
}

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

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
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

        if let Some(ctx) = parts.extensions.get::<ScopeContext<M>>() {
            return Ok(OptionalScopeContext(
                Some(ctx.id.clone()),
                std::marker::PhantomData,
            ));
        }

        Ok(OptionalScopeContext(None, std::marker::PhantomData))
    }
}

pub type TenantContext = ScopeContext<TenantScope>;

pub type OptionalTenantContext = OptionalScopeContext<TenantScope>;

pub type LocationContext = ScopeContext<LocationScope>;

pub type OptionalLocationContext = OptionalScopeContext<LocationScope>;

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request;

    #[tokio::test]
    async fn isolation_scopes_takes_precedence_over_stale_scope_context() {
        let mut req = Request::builder().uri("/").body(()).unwrap();
        req.extensions_mut()
            .insert(ScopeContext::<TenantScope>::new("victim"));
        let mut iso = IsolationScopes::default();
        iso.push("tenant", "auth_tenant");
        req.extensions_mut().insert(iso);
        let (mut parts, _) = req.into_parts();

        let extracted = ScopeContext::<TenantScope>::from_request_parts(&mut parts, &())
            .await
            .expect("should extract tenant scope");
        assert_eq!(extracted.id(), "auth_tenant");

        let opt = OptionalScopeContext::<TenantScope>::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert_eq!(opt.id(), Some("auth_tenant"));
    }
}
