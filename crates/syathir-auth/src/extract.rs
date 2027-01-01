use axum::extract::FromRequestParts;
use axum::extract::Request;
use axum::http::request::Parts;
use axum::http::{header, StatusCode};
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};
use serde_json::json;

use crate::{Auth, User};

/// `CurrentUser` type for extract.
#[derive(Clone, Debug, Default)]
pub struct CurrentUser(pub Option<User>);

/// `AuthUser` type for extract.
pub struct AuthUser(pub User);

impl std::ops::Deref for AuthUser {
    type Target = User;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl AuthUser {
    pub fn into_inner(self) -> User {
        self.0
    }

    pub fn ensure_active(&self) -> syathir_core::Result<()> {
        if self.0.is_active {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    pub fn ensure_verified(&self) -> syathir_core::Result<()> {
        if self.0.email_verified_at.is_some() {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    pub fn ensure_role(&self, role: &str) -> syathir_core::Result<()> {
        if crate::Authorizable::has_role(&self.0, role) {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    pub fn ensure_any_role(&self, roles: &[&str]) -> syathir_core::Result<()> {
        if crate::Authorizable::has_any_role(&self.0, roles) {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    pub fn ensure_permission(&self, permission: &str) -> syathir_core::Result<()> {
        self.ensure_permission_with(&crate::RbacPolicy::default(), permission)
    }

    pub fn ensure_permission_with(
        &self,
        policy: &crate::RbacPolicy,
        permission: &str,
    ) -> syathir_core::Result<()> {
        let mut roles = self.0.roles.clone();
        if !self.0.role.trim().is_empty() && !roles.contains(&self.0.role) {
            roles.push(self.0.role.clone());
        }
        if policy.allows_multi(&roles, &self.0.permissions, permission) {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }

    #[cfg(feature = "database")]
    pub async fn ensure_permission_in_db(
        &self,
        store: &crate::rbac::DatabaseRbacStore,
        policy: &crate::RbacPolicy,
        scopes: &[(&str, &str)],
        permission: &str,
    ) -> syathir_core::Result<()> {
        let eff = store.effective_for_scopes(self.0.id, scopes).await?;
        if policy.allows_multi(&eff.roles, &eff.permissions, permission) {
            Ok(())
        } else {
            Err(syathir_core::SyathirError::Forbidden)
        }
    }
}

/// Trait defining `RoleSpec` behavior for extract.
pub trait RoleSpec: Send + Sync + 'static {
    const ROLE: &'static str;
}

/// `RequireRole` type for extract.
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
        if !user.is_active {
            return Err(forbidden_response());
        }
        #[cfg(feature = "database")]
        if let Some(store) = parts.extensions.get::<crate::rbac::DatabaseRbacStore>() {
            let scopes: Vec<(&str, &str)> = parts
                .extensions
                .get::<syathir_core::scope::IsolationScopes>()
                .map(|iso| iso.as_slice())
                .unwrap_or_default();
            match store.effective_for_scopes(user.id, &scopes).await {
                Ok(eff) => {
                    if eff.roles.iter().any(|r| r.eq_ignore_ascii_case(R::ROLE)) {
                        return Ok(Self(user.clone(), std::marker::PhantomData));
                    }
                    return Err(forbidden_response());
                }
                Err(_) => return Err(forbidden_response()),
            }
        }
        if !crate::Authorizable::has_role(user, R::ROLE) {
            return Err(forbidden_response());
        }
        Ok(Self(user.clone(), std::marker::PhantomData))
    }
}

/// Trait defining `PermissionSpec` behavior for extract.
pub trait PermissionSpec: Send + Sync + 'static {
    const PERMISSION: &'static str;
}

/// `RequirePermission` type for extract.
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

async fn hydrate_user_from_rbac_store(
    extensions: &axum::http::Extensions,
    user: &User,
) -> std::result::Result<Option<User>, ()> {
    #[cfg(feature = "database")]
    if let Some(store) = extensions.get::<crate::rbac::DatabaseRbacStore>() {
        let scopes: Vec<(&str, &str)> = extensions
            .get::<syathir_core::scope::IsolationScopes>()
            .map(|iso| iso.as_slice())
            .unwrap_or_default();
        return match store.effective_for_scopes(user.id, &scopes).await {
            Ok(eff) => {
                let mut hydrated = user.clone();
                hydrated.role = eff.roles.first().cloned().unwrap_or_default();
                hydrated.roles = eff.roles;
                hydrated.permissions = eff.permissions;
                Ok(Some(hydrated))
            }
            Err(err) => {
                tracing::error!(error = %err, user_id = user.id, "DatabaseRbacStore hydration failed — failing closed");
                Err(())
            }
        };
    }
    let _ = (extensions, user);
    Ok(None)
}

async fn check_permission_with_extensions(
    extensions: &axum::http::Extensions,
    user: &User,
    permission: &str,
) -> bool {
    let policy = extensions
        .get::<crate::rbac::RbacPolicy>()
        .cloned()
        .unwrap_or_default();

    #[cfg(feature = "database")]
    if let Some(store) = extensions.get::<crate::rbac::DatabaseRbacStore>() {
        let scopes: Vec<(&str, &str)> = extensions
            .get::<syathir_core::scope::IsolationScopes>()
            .map(|iso| iso.as_slice())
            .unwrap_or_default();
        return match store.effective_for_scopes(user.id, &scopes).await {
            Ok(eff) => policy.allows_multi(&eff.roles, &eff.permissions, permission),
            Err(err) => {
                tracing::error!(error = %err, user_id = user.id, "DatabaseRbacStore lookup failed — failing closed");
                false
            }
        };
    }

    let mut roles = user.roles.clone();
    if !user.role.trim().is_empty() && !roles.contains(&user.role) {
        roles.push(user.role.clone());
    }
    policy.allows_multi(&roles, &user.permissions, permission)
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
        if !user.is_active {
            return Err(forbidden_response());
        }
        if !check_permission_with_extensions(&parts.extensions, user, P::PERMISSION).await {
            return Err(forbidden_response());
        }
        Ok(Self(user.clone(), std::marker::PhantomData))
    }
}

/// Trait defining `PolicyRule` behavior for extract.
pub trait PolicyRule: Send + Sync + 'static {
    fn check(user: &User) -> bool;
}

#[macro_export]
macro_rules! define_policy {
    ($name:ident, |$user:ident| $body:expr) => {
        pub struct $name;
        impl $crate::PolicyRule for $name {
            fn check($user: &$crate::User) -> bool {
                $body
            }
        }
    };
}

/// `Authorized` type for extract.
pub struct Authorized<P: PolicyRule>(pub User, std::marker::PhantomData<P>);

impl<P: PolicyRule> Authorized<P> {
    pub fn user(&self) -> &User {
        &self.0
    }
}

impl<S, P> FromRequestParts<S> for Authorized<P>
where
    S: Send + Sync,
    P: PolicyRule,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Some(CurrentUser(Some(user))) = parts.extensions.get::<CurrentUser>() else {
            return Err(unauthorized_response());
        };
        if !user.is_active {
            return Err(forbidden_response());
        }
        let effective_user = match hydrate_user_from_rbac_store(&parts.extensions, user).await {
            Ok(Some(u)) => u,
            Ok(None) => user.clone(),
            Err(()) => return Err(forbidden_response()),
        };
        if !effective_user.is_active || !P::check(&effective_user) {
            return Err(forbidden_response());
        }
        Ok(Self(effective_user, std::marker::PhantomData))
    }
}

/// `MaybeUser` type for extract.
pub struct MaybeUser(pub Option<User>);

impl<S> FromRequestParts<S> for AuthUser
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> Result<Self, Self::Rejection> {
        let Some(CurrentUser(Some(user))) = parts.extensions.get::<CurrentUser>() else {
            return Err(unauthorized_response());
        };
        if !user.is_active {
            return Err(forbidden_response());
        }
        Ok(Self(user.clone()))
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
        Ok(Self(user))
    }
}

fn unauthorized_response() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/problem+json"),
        )],
        axum::Json(json!({
            "type": syathir_core::problem_type_uri("unauthorized"),
            "title": "Unauthorized",
            "status": 401,
            "detail": "Authentication is required to access this resource",
            "success": false,
            "message": "unauthorized"
        })),
    )
        .into_response()
}

fn forbidden_response() -> Response {
    (
        StatusCode::FORBIDDEN,
        [(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/problem+json"),
        )],
        axum::Json(json!({
            "type": syathir_core::problem_type_uri("forbidden"),
            "title": "Forbidden",
            "status": 403,
            "detail": "You do not have permission to perform this action",
            "success": false,
            "message": "forbidden"
        })),
    )
        .into_response()
}

pub async fn require_auth(req: Request, next: Next) -> Response {
    if matches!(
        req.extensions().get::<CurrentUser>(),
        Some(CurrentUser(Some(_)))
    ) {
        return next.run(req).await;
    }
    unauthorized_response()
}

pub async fn require_active_user(req: Request, next: Next) -> Response {
    match req.extensions().get::<CurrentUser>() {
        Some(CurrentUser(Some(u))) if u.is_active => next.run(req).await,
        Some(CurrentUser(Some(_))) => forbidden_response(),
        _ => unauthorized_response(),
    }
}

pub async fn require_verified_email(req: Request, next: Next) -> Response {
    match req.extensions().get::<CurrentUser>() {
        Some(CurrentUser(Some(u))) if u.email_verified_at.is_some() => next.run(req).await,
        Some(CurrentUser(Some(_))) => forbidden_response(),
        _ => unauthorized_response(),
    }
}

pub fn require_permission(
    permission: &'static str,
) -> impl Fn(Request, Next) -> std::pin::Pin<Box<dyn std::future::Future<Output = Response> + Send>>
       + Clone
       + Send
       + Sync
       + 'static {
    move |req: Request, next: Next| {
        Box::pin(async move {
            let Some(CurrentUser(Some(user))) = req.extensions().get::<CurrentUser>().cloned()
            else {
                return unauthorized_response();
            };
            if !user.is_active {
                return forbidden_response();
            }

            if check_permission_with_extensions(req.extensions(), &user, permission).await {
                next.run(req).await
            } else {
                forbidden_response()
            }
        })
    }
}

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
        .filter(|s| !s.is_empty())
        .or_else(|| {
            let cookie_name = auth_opt.as_ref().map_or(
                crate::session::SESSION_COOKIE_NAME,
                super::Auth::cookie_name,
            );
            crate::session::extract_session_token_with_name(req.headers(), cookie_name)
        });

    let injected = req
        .extensions()
        .get::<CurrentUser>()
        .and_then(|c| c.0.clone());

    let user = if let Some(token) = token {
        if let Some(ref auth) = auth_opt {
            let revoked_by_session = if let Some(reg) = auth.session_registry() {
                let sid = crate::enterprise::SessionRegistry::derive_session_id(&token);
                match reg.is_revoked_async(&sid).await {
                    Ok(revoked) => revoked,
                    Err(err) => {
                        tracing::warn!(error = %err, "Session revocation check failed; rejecting token fail-closed");
                        true
                    }
                }
            } else {
                false
            };
            if revoked_by_session {
                let _ = auth.tokens().revoke(&token).await;
                None
            } else {
                match auth.user_from_token_skip_revocation_check(&token).await {
                    Ok(Some(u)) => {
                        if let Some(reg) = auth.session_registry() {
                            let sid = crate::enterprise::SessionRegistry::derive_session_id(&token);
                            let _ = reg.touch_async(&sid).await;
                        }
                        Some(u)
                    }
                    Ok(None) => None,
                    Err(err) => {
                        tracing::warn!(error = %err, "Auth token lookup failed");
                        None
                    }
                }
            }
        } else {
            injected
        }
    } else {
        injected
    };

    req.extensions_mut().insert(syathir_core::AuthEvaluated);
    if let Some(ref u) = user {
        let prefix = auth_opt
            .as_ref()
            .map_or_else(crate::default_identity_prefix, |a| {
                a.identity_prefix().to_string()
            });
        req.extensions_mut()
            .insert(syathir_core::VerifiedIdentity(format!("{prefix}{}", u.id)));
        syathir_core::set_correlation_user(u.id.to_string());
        if !u.scopes.is_empty() {
            let mut iso = req
                .extensions()
                .get::<syathir_core::scope::IsolationScopes>()
                .cloned()
                .unwrap_or_else(syathir_core::scope::IsolationScopes::new);
            for (k, v) in &u.scopes {
                iso.push(k, v);
            }
            let scope_summary: Vec<String> =
                iso.0.iter().map(|(k, v)| format!("{k}={v}")).collect();
            if !scope_summary.is_empty() {
                syathir_core::set_correlation_tenant_scope(scope_summary.join(","));
            }
            req.extensions_mut().insert(iso);
        }
    } else {
        req.extensions_mut()
            .remove::<syathir_core::VerifiedIdentity>();
    }

    req.extensions_mut().insert(CurrentUser(user));

    next.run(req).await
}

impl<S: Send + Sync> FromRequestParts<S> for crate::Auth {
    type Rejection = (StatusCode, &'static str);

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        parts.extensions.get::<Self>().cloned().ok_or((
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
        let (mut parts, _) = HttpRequest::builder()
            .uri("/")
            .body(())
            .unwrap()
            .into_parts();
        let err = RequireRole::<AdminRole>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap();
        assert_eq!(err.status(), StatusCode::UNAUTHORIZED);

        let staff = User::new(2, "staff@b.com", "Staff")
            .with_role("staff")
            .with_permission("orders:write");
        parts.extensions.insert(CurrentUser(Some(staff)));
        let err = RequireRole::<AdminRole>::from_request_parts(&mut parts, &())
            .await
            .err()
            .unwrap();
        assert_eq!(err.status(), StatusCode::FORBIDDEN);

        let perm = RequirePermission::<OrdersWritePerm>::from_request_parts(&mut parts, &())
            .await
            .expect("should allow matching permission");
        assert_eq!(perm.id, 2);

        let admin = User::new(1, "admin@b.com", "Admin").with_role("admin");
        parts.extensions.insert(CurrentUser(Some(admin)));
        let extracted = RequireRole::<AdminRole>::from_request_parts(&mut parts, &())
            .await
            .expect("should allow matching role");
        assert_eq!(extracted.email, "admin@b.com");
    }

    #[tokio::test]
    async fn auth_user_returns_401_without_identity_and_200_with_identity() {
        use axum::body::Body;
        use axum::routing::get;
        use axum::Router;
        use tower::ServiceExt;

        async fn protected(AuthUser(user): AuthUser) -> String {
            user.email
        }

        let app = Router::new().route("/me", get(protected));

        // Without CurrentUser extension -> 401
        let res = app
            .clone()
            .oneshot(
                HttpRequest::builder()
                    .uri("/me")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // With CurrentUser(None) -> 401
        let mut req_none = HttpRequest::builder()
            .uri("/me")
            .body(Body::empty())
            .unwrap();
        req_none.extensions_mut().insert(CurrentUser(None));
        let res = app.clone().oneshot(req_none).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED);

        // With CurrentUser(Some(inactive_user)) -> 403
        let mut req_inactive = HttpRequest::builder()
            .uri("/me")
            .body(Body::empty())
            .unwrap();
        req_inactive.extensions_mut().insert(CurrentUser(Some(
            User::new(11, "inactive@b.com", "Inactive").with_active(false),
        )));
        let res = app.clone().oneshot(req_inactive).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        // With CurrentUser(Some(user)) -> 200
        let mut req_some = HttpRequest::builder()
            .uri("/me")
            .body(Body::empty())
            .unwrap();
        req_some
            .extensions_mut()
            .insert(CurrentUser(Some(User::new(10, "alice@b.com", "Alice"))));
        let res = app.oneshot(req_some).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }

    #[tokio::test]
    async fn maybe_user_extracts_none_and_some() {
        let (mut parts, _) = HttpRequest::builder()
            .uri("/")
            .body(())
            .unwrap()
            .into_parts();

        // Missing extension -> None
        let MaybeUser(u) = MaybeUser::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert!(u.is_none());

        // Explicit CurrentUser(None) -> None
        parts.extensions.insert(CurrentUser(None));
        let MaybeUser(u) = MaybeUser::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        assert!(u.is_none());

        // CurrentUser(Some(user)) -> Some
        parts
            .extensions
            .insert(CurrentUser(Some(User::new(42, "bob@b.com", "Bob"))));
        let MaybeUser(u) = MaybeUser::from_request_parts(&mut parts, &())
            .await
            .unwrap();
        let user = u.expect("expected Some(User)");
        assert_eq!(user.id, 42);
        assert_eq!(user.email, "bob@b.com");
    }

    #[tokio::test]
    async fn require_role_and_permission_router_returns_403_and_200() {
        use axum::body::Body;
        use axum::routing::get;
        use axum::Router;
        use tower::ServiceExt;

        async fn admin_only(RequireRole(u, _): RequireRole<AdminRole>) -> String {
            u.email
        }
        async fn write_orders(
            RequirePermission(u, _): RequirePermission<OrdersWritePerm>,
        ) -> String {
            u.email
        }

        let app = Router::new()
            .route("/admin", get(admin_only))
            .route("/orders", get(write_orders));

        let basic_user = User::new(3, "basic@b.com", "Basic").with_role("user");

        // Missing role -> 403
        let mut req = HttpRequest::builder()
            .uri("/admin")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut()
            .insert(CurrentUser(Some(basic_user.clone())));
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        // Missing permission -> 403
        let mut req = HttpRequest::builder()
            .uri("/orders")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(CurrentUser(Some(basic_user)));
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::FORBIDDEN);

        // Matching role -> 200
        let admin = User::new(1, "admin@b.com", "Admin").with_role("admin");
        let mut req = HttpRequest::builder()
            .uri("/admin")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(CurrentUser(Some(admin)));
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);

        // Matching permission -> 200
        let writer = User::new(2, "writer@b.com", "Writer")
            .with_role("staff")
            .with_permission("orders:write");
        let mut req = HttpRequest::builder()
            .uri("/orders")
            .body(Body::empty())
            .unwrap();
        req.extensions_mut().insert(CurrentUser(Some(writer)));
        let res = app.oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
    }
}
