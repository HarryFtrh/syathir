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
///
/// Implements [`std::ops::Deref`] to [`User`], so handlers can access `user.id`,
/// `user.email`, `user.has_role(...)`, or `user.ensure_role("admin")?` directly.
pub struct AuthUser(pub User);

impl std::ops::Deref for AuthUser {
    type Target = User;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AuthUser {
    /// Consume the wrapper and return the inner [`User`].
    pub fn into_inner(self) -> User {
        self.0
    }

    /// Ensure the authenticated user account is active (`403 Forbidden` if suspended).
    pub fn ensure_active(&self) -> syathir_core::Result<()> {
        if self.0.is_active {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    /// Ensure the authenticated user has verified their email (`403 Forbidden` otherwise).
    pub fn ensure_verified(&self) -> syathir_core::Result<()> {
        if self.0.email_verified_at.is_some() {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    /// Ensure the user holds `role` (`403 Forbidden` otherwise).
    pub fn ensure_role(&self, role: &str) -> syathir_core::Result<()> {
        if crate::Authorizable::has_role(&self.0, role) {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    /// Ensure the user holds at least one of `roles` (`403 Forbidden` otherwise).
    pub fn ensure_any_role(&self, roles: &[&str]) -> syathir_core::Result<()> {
        if crate::Authorizable::has_any_role(&self.0, roles) {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    /// Ensure the user holds `permission` (supports exact match, `prefix:*`, and `*`).
    pub fn ensure_permission(&self, permission: &str) -> syathir_core::Result<()> {
        if crate::Authorizable::has_permission(&self.0, permission)
            || crate::RbacPolicy::default().allows(&self.0.role, &self.0.permissions, permission)
        {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }
}

/// Marker trait for declarative role-guarded handlers via [`RequireRole`].
///
/// ```ignore
/// struct Admin;
/// impl RoleSpec for Admin { const ROLE: &'static str = "admin"; }
///
/// async fn dashboard(user: RequireRole<Admin>) -> ApiResult { ok(user.email.clone()) }
/// ```
pub trait RoleSpec: Send + Sync + 'static {
    const ROLE: &'static str;
}

/// Declarative extractor that requires an authenticated user with role `R::ROLE`
/// (`401 Unauthorized` if guest, `403 Forbidden` if role is missing).
pub struct RequireRole<R: RoleSpec>(pub User, std::marker::PhantomData<R>);

impl<R: RoleSpec> std::ops::Deref for RequireRole<R> {
    type Target = User;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<R: RoleSpec> RequireRole<R> {
    pub fn into_inner(self) -> User {
        self.0
    }
}

impl<S, R> FromRequestParts<S> for RequireRole<R>
where
    S: Send + Sync,
    R: RoleSpec,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Some(CurrentUser(Some(user))) = parts.extensions.get::<CurrentUser>() else {
            return Err(unauthorized_response());
        };
        if !crate::Authorizable::has_role(user, R::ROLE) {
            return Err(forbidden_response());
        }
        Ok(RequireRole(user.clone(), std::marker::PhantomData))
    }
}

/// Marker trait for declarative permission-guarded handlers via [`RequirePermission`].
///
/// ```ignore
/// struct OrdersWrite;
/// impl PermissionSpec for OrdersWrite { const PERMISSION: &'static str = "orders:write"; }
///
/// async fn create_order(user: RequirePermission<OrdersWrite>) -> ApiResult { ... }
/// ```
pub trait PermissionSpec: Send + Sync + 'static {
    const PERMISSION: &'static str;
}

/// Declarative extractor that requires an authenticated user with permission `P::PERMISSION`
/// (`401 Unauthorized` if guest, `403 Forbidden` if permission is missing).
pub struct RequirePermission<P: PermissionSpec>(pub User, std::marker::PhantomData<P>);

impl<P: PermissionSpec> std::ops::Deref for RequirePermission<P> {
    type Target = User;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<P: PermissionSpec> RequirePermission<P> {
    pub fn into_inner(self) -> User {
        self.0
    }
}

impl<S, P> FromRequestParts<S> for RequirePermission<P>
where
    S: Send + Sync,
    P: PermissionSpec,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Some(CurrentUser(Some(user))) = parts.extensions.get::<CurrentUser>() else {
            return Err(unauthorized_response());
        };
        let allowed = crate::Authorizable::has_permission(user, P::PERMISSION)
            || crate::RbacPolicy::default().allows(&user.role, &user.permissions, P::PERMISSION);
        if !allowed {
            return Err(forbidden_response());
        }
        Ok(RequirePermission(user.clone(), std::marker::PhantomData))
    }
}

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

fn forbidden_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        axum::Json(json!({ "success": false, "message": "forbidden" })),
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

/// Route-group middleware that requires an authenticated AND active user
/// (`401 Unauthorized` if guest, `403 Forbidden` if suspended/inactive).
pub async fn require_active_user(req: Request, next: Next) -> Response {
    match req.extensions().get::<CurrentUser>() {
        Some(CurrentUser(Some(u))) if u.is_active => next.run(req).await,
        Some(CurrentUser(Some(_))) => forbidden_response(),
        _ => unauthorized_response(),
    }
}

/// Route-group middleware that requires an authenticated user with verified email
/// (`401 Unauthorized` if guest, `403 Forbidden` if unverified).
pub async fn require_verified_email(req: Request, next: Next) -> Response {
    match req.extensions().get::<CurrentUser>() {
        Some(CurrentUser(Some(u))) if u.email_verified_at.is_some() => next.run(req).await,
        Some(CurrentUser(Some(_))) => forbidden_response(),
        _ => unauthorized_response(),
    }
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

#[cfg(test)]
mod tests {
    use super::*;
    use axum::http::Request as HttpRequest;

    struct AdminRole;
    impl RoleSpec for AdminRole {
        const ROLE: &'static str = "admin";
    }

    struct OrdersWritePerm;
    impl PermissionSpec for OrdersWritePerm {
        const PERMISSION: &'static str = "orders:write";
    }

    #[tokio::test]
    async fn auth_user_deref_and_ensure_guards() {
        let user = User::new(7, "a@b.com", "Alice")
            .with_role("manager")
            .with_permission("orders:*")
            .with_active(true);
        let auth_user = AuthUser(user);

        assert_eq!(auth_user.id, 7);
        assert_eq!(auth_user.email, "a@b.com");
        assert!(auth_user.ensure_active().is_ok());
        assert!(auth_user.ensure_role("manager").is_ok());
        assert!(auth_user.ensure_role("admin").is_err());
        assert!(auth_user.ensure_any_role(&["admin", "manager"]).is_ok());
        assert!(auth_user.ensure_permission("orders:write").is_ok());
        assert!(auth_user.ensure_permission("billing:write").is_err());
    }

    #[tokio::test]
    async fn require_role_and_permission_extractors_enforce_401_and_403() {
        // Guest -> 401
        let (mut parts, _) = HttpRequest::builder().uri("/").body(()).unwrap().into_parts();
        let err = RequireRole::<AdminRole>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap();
        assert_eq!(err.status(), StatusCode::UNAUTHORIZED);

        // Authenticated without role -> 403
        let staff = User::new(2, "staff@b.com", "Staff")
            .with_role("staff")
            .with_permission("orders:write");
        parts.extensions.insert(CurrentUser(Some(staff)));
        let err = RequireRole::<AdminRole>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap();
        assert_eq!(err.status(), StatusCode::FORBIDDEN);

        // Same user HAS orders:write permission -> OK
        let perm = RequirePermission::<OrdersWritePerm>::from_request_parts(&mut parts, &())
            .await
            .expect("should allow matching permission");
        assert_eq!(perm.id, 2);

        // Admin user -> OK
        let admin = User::new(1, "admin@b.com", "Admin").with_role("admin");
        parts.extensions.insert(CurrentUser(Some(admin)));
        let extracted = RequireRole::<AdminRole>::from_request_parts(&mut parts, &())
            .await
            .expect("should allow matching role");
        assert_eq!(extracted.email, "admin@b.com");
    }
}
