//! Axum extractors + bearer middleware.

use axum::extract::FromRequestParts;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::{Auth, User};

/// Request-scoped current user (set by [`bearer_auth`] or tests).
#[derive(Clone, Debug, Default)]
pub struct CurrentUser(pub Option<User>);

/// Required authenticated user — 401 if guest.
pub struct AuthUser(pub User);

/// Optional user — `None` if guest.
pub struct MaybeUser(pub Option<User>);

impl<S> FromRequestParts<S> for AuthUser
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        if let Some(CurrentUser(Some(user))) = parts.extensions.get::<CurrentUser>() {
            return Ok(AuthUser(user.clone()));
        }
        Err(unauthorized_response())
    }
}

impl<S> FromRequestParts<S> for MaybeUser
where
    S: Send + Sync,
{
    type Rejection = std::convert::Infallible;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let user = parts
            .extensions
            .get::<CurrentUser>()
            .and_then(|c| c.0.clone());
        Ok(MaybeUser(user))
    }
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        axum::Json(json!({ "success": false, "message": "unauthorized" })),
    )
        .into_response()
}

/// Route-group middleware that rejects unauthenticated requests with HTTP 401 Unauthorized.
///
/// Apply to any Axum `Router` (e.g. `.layer(axum::middleware::from_fn(require_auth))`)
/// to protect all nested routes in one line without adding `AuthUser` to every handler.
pub async fn require_auth(req: Request, next: Next) -> Response {
    if matches!(
        req.extensions().get::<CurrentUser>(),
        Some(CurrentUser(Some(_)))
    ) {
        return next.run(req).await;
    }
    unauthorized_response()
}

/// Resolve `Authorization: Bearer <token>` or `_syathir_session` cookie into [`CurrentUser`].
///
/// Requires `Extension<Auth>` on the router (outer layer).
pub async fn bearer_auth(mut req: Request, next: Next) -> Response {
    let auth_opt = req.extensions().get::<Auth>().cloned();
    if let Some(ref auth) = auth_opt {
        req.extensions_mut().insert(auth.config().clone());
    }
    let token = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| {
            v.strip_prefix("Bearer ")
                .or_else(|| v.strip_prefix("bearer "))
        })
        .map(|s| s.trim().to_string())
        .or_else(|| {
            let cookie_name = auth_opt
                .as_ref()
                .map(|a| a.cookie_name())
                .unwrap_or(crate::session::SESSION_COOKIE_NAME);
            crate::session::extract_session_token_with_name(req.headers(), cookie_name)
        });

    let injected = req
        .extensions()
        .get::<CurrentUser>()
        .and_then(|c| c.0.clone());

    let user = if let Some(token) = token {
        if let Some(ref auth) = auth_opt {
            match auth.user_from_token(&token).await {
                Ok(u) => u,
                Err(err) => {
                    tracing::warn!(error = %err, "Auth token lookup failed");
                    None
                }
            }
        } else {
            injected
        }
    } else {
        injected
    };

    if let Some(ref u) = user {
        if !u.scopes.is_empty() {
            let mut iso = req
                .extensions()
                .get::<syathir_core::scope::IsolationScopes>()
                .cloned()
                .unwrap_or_else(syathir_core::scope::IsolationScopes::new);
            for (k, v) in &u.scopes {
                iso.push(k, v);
            }
            req.extensions_mut().insert(iso);
        }
    }

    req.extensions_mut().insert(CurrentUser(user));
    // NOTE: If your application uses multi-tenant or multi-scope isolation,
    // inject ScopeContext<M> and IsolationScopes here after verifying the
    // JWT claims — e.g.:
    //   let tenant_id = claims.tenant_id;
    //   req.extensions_mut().insert(ScopeContext::<TenantScope>::new(&tenant_id));
    //   let mut iso = IsolationScopes::default();
    //   iso.push(TenantScope::SCOPE_NAME, &tenant_id);
    //   req.extensions_mut().insert(iso);
    next.run(req).await
}

impl<S: Send + Sync> FromRequestParts<S> for crate::Auth {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<crate::Auth>().cloned().ok_or((
            StatusCode::INTERNAL_SERVER_ERROR,
            "Auth extension missing — call app.with_auth(auth)",
        ))
    }
}
