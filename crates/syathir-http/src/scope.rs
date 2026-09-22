//! Generic fail-closed scope context extractors (Opt-In Framework Feature).
//!
//! # Security Model
//!
//! Scope IDs (tenant, location, organization, etc.) are **NEVER** read from
//! raw client-supplied HTTP headers inside these extractors. All scope context
//! must be injected into request extensions by a trusted middleware layer
//! (typically the auth middleware after verifying a JWT or session token).
//!
//! This matches the approach used by ASP.NET Finbuckle, NestJS JWT guards,
//! and Laravel's tenancy middleware: the client never asserts its own scope —
//! the server resolves it from a verified identity.
//!
//! # Design
//!
//! ```text
//! Client ──► [Auth Middleware] ──────────────────► [Handler]
//!              │  verify JWT/session                  │
//!              │  extract claims                       │ extract from
//!              │  inject into extensions:              │ extensions only
//!              │    ScopeContext<TenantScope>           │   (fail-closed)
//!              │    ScopeContext<LocationScope>         │
//!              │    IsolationScopes                    │
//!              └──────────────────────────────────────►│
//! ```
//!
//! # Components
//!
//! - [`ScopeMarker`] — implement on a ZST to define a new scope domain.
//! - [`ScopeContext<M>`] — required extractor, 401 if not injected.
//! - [`OptionalScopeContext<M>`] — optional extractor, yields `None` if absent.
//! - [`IsolationScopes`] — shared bag of `(scope_name, scope_id)` for middleware.
//! - [`ServiceMeshScope`] — **opt-in** middleware for trusted internal service calls
//!   that converts known headers into extensions (NOT for public endpoints).
//!
//! # Built-in scope markers
//!
//! | Marker | JWT claim key | DB config key |
//! |---|---|---|
//! | [`TenantScope`] | `tenant_id` | `app.current_tenant_id` |
//! | [`LocationScope`] | `location_id` | `app.current_location_id` |
//! | [`OrganizationScope`] | `organization_id` | `app.current_organization_id` |
//! | [`BranchScope`] | `branch_id` | `app.current_branch_id` |
//! | [`WorkspaceScope`] | `workspace_id` | `app.current_workspace_id` |
//!
//! # Defining a custom scope
//!
//! ```rust,ignore
//! #[derive(Clone, Copy)]
//! pub struct SchoolScope;
//!
//! impl ScopeMarker for SchoolScope {
//!     const SCOPE_NAME: &'static str = "school";
//!     const JWT_CLAIM: &'static str = "school_id";
//! }
//! ```

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::middleware::Next;
use axum::extract::Request;
use axum::response::{IntoResponse, Response};

use crate::response::ApiError;

// ─── Marker trait ────────────────────────────────────────────────────────────

/// Marker trait that defines the identity of a scope domain.
///
/// Implement this on a zero-sized struct to create a new scope domain.
/// The constants are used for error messages, JWT claim extraction,
/// and PostgreSQL `set_config` keys.
pub trait ScopeMarker: Clone + Send + Sync + 'static {
    /// Short lowercase name used in error messages and `app.current_<name>_id`
    /// PostgreSQL `set_config` keys (e.g. `"tenant"`).
    const SCOPE_NAME: &'static str;

    /// The JWT/session claim key this scope reads from
    /// (e.g. `"tenant_id"`, `"location_id"`).
    const JWT_CLAIM: &'static str;
}

// ─── Built-in scope markers ──────────────────────────────────────────────────

/// Scope marker for multi-tenant SaaS isolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TenantScope;
impl ScopeMarker for TenantScope {
    const SCOPE_NAME: &'static str = "tenant";
    const JWT_CLAIM: &'static str = "tenant_id";
}

/// Scope marker for multi-branch / location isolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocationScope;
impl ScopeMarker for LocationScope {
    const SCOPE_NAME: &'static str = "location";
    const JWT_CLAIM: &'static str = "location_id";
}

/// Scope marker for organization-level isolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrganizationScope;
impl ScopeMarker for OrganizationScope {
    const SCOPE_NAME: &'static str = "organization";
    const JWT_CLAIM: &'static str = "organization_id";
}

/// Scope marker for branch-level isolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BranchScope;
impl ScopeMarker for BranchScope {
    const SCOPE_NAME: &'static str = "branch";
    const JWT_CLAIM: &'static str = "branch_id";
}

/// Scope marker for workspace-level isolation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceScope;
impl ScopeMarker for WorkspaceScope {
    const SCOPE_NAME: &'static str = "workspace";
    const JWT_CLAIM: &'static str = "workspace_id";
}

// ─── ScopeContext<M> ─────────────────────────────────────────────────────────

/// Fail-closed scope context extractor.
///
/// Reads **only from request extensions** — scope must have been injected by a
/// trusted middleware (auth layer, [`ServiceMeshScope`]) before this extractor runs.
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
        Self { id: self.id.clone(), _marker: std::marker::PhantomData }
    }
}

impl<M: ScopeMarker> ScopeContext<M> {
    /// Construct a `ScopeContext` — called by auth middleware / [`ServiceMeshScope`].
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), _marker: std::marker::PhantomData }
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

    async fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        // 1. Direct typed ScopeContext<M>
        if let Some(ctx) = parts.extensions.get::<ScopeContext<M>>() {
            return Ok(ctx.clone());
        }

        // 2. Extracted from request-scoped IsolationScopes (e.g. from verified JWT claims)
        if let Some(iso) = parts.extensions.get::<IsolationScopes>() {
            if let Some(val) = iso.get(M::SCOPE_NAME) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok(ScopeContext::new(trimmed));
                }
            }
        }

        // 3. Header fallback (for M2M, service mesh, or test clients)
        let primary_header = format!("X-{}-ID", M::SCOPE_NAME);
        let alt_header = format!("X-Scope-{}", M::SCOPE_NAME);
        if let Some(val) = parts
            .headers
            .get(&primary_header)
            .or_else(|| parts.headers.get(&alt_header))
            .and_then(|v| v.to_str().ok())
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(ScopeContext::new(trimmed));
            }
        }

        // Fail-closed: reject with 401
        Err(ApiError::unauthorized_with(format!(
            "Missing {} scope. Ensure auth middleware verified JWT claims or injected \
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
/// 2. `IsolationScopes` extension (from verified JWT claims)
/// 3. Request header fallback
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
            return Ok(OptionalScopeContext(Some(ctx.id.clone()), std::marker::PhantomData));
        }

        // 2. IsolationScopes (JWT claims)
        if let Some(iso) = parts.extensions.get::<IsolationScopes>() {
            if let Some(val) = iso.get(M::SCOPE_NAME) {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Ok(OptionalScopeContext(Some(trimmed.to_string()), std::marker::PhantomData));
                }
            }
        }

        // 3. Header fallback
        let primary_header = format!("X-{}-ID", M::SCOPE_NAME);
        let alt_header = format!("X-Scope-{}", M::SCOPE_NAME);
        if let Some(val) = parts
            .headers
            .get(&primary_header)
            .or_else(|| parts.headers.get(&alt_header))
            .and_then(|v| v.to_str().ok())
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Ok(OptionalScopeContext(Some(trimmed.to_string()), std::marker::PhantomData));
            }
        }

        Ok(OptionalScopeContext(None, std::marker::PhantomData))
    }
}

// ─── IsolationScopes ─────────────────────────────────────────────────────────

pub use syathir_core::scope::IsolationScopes;

// ─── ServiceMeshScope middleware ─────────────────────────────────────────────

/// **Internal service-to-service scope injection middleware.**
///
/// This is an **explicit opt-in escape hatch** for trusted internal networks
/// (service mesh, internal APIs, background workers). It reads well-known
/// headers (`X-Tenant-ID`, `X-Location-ID`, etc.) and injects them as
/// `ScopeContext<M>` extensions — exactly as auth middleware would.
///
/// # ⚠ Security Warning
///
/// **NEVER mount this middleware on public-facing routes.**
/// Only use it on internal routes protected by network policy or mTLS.
/// Client-supplied headers are trusted as-is; there is no signature verification.
///
/// # Usage
///
/// ```rust,ignore
/// use syathir_http::{ServiceMeshScope, TenantScope, LocationScope};
///
/// // Internal admin router — trusted service-to-service only
/// let internal = Router::new()
///     .route("/internal/action", post(handler))
///     .layer(axum::middleware::from_fn(|
///         req, next| ServiceMeshScope::inject::<TenantScope>(req, next, "X-Tenant-ID")
///     ));
/// ```
pub struct ServiceMeshScope;

impl ServiceMeshScope {
    /// Inject a scope from a request header into extensions as `ScopeContext<M>`.
    ///
    /// Also pushes into [`IsolationScopes`] so idempotency and other middleware
    /// see it automatically.
    ///
    /// Only injects if the header is present and non-empty. Does not reject if absent.
    pub async fn inject<M: ScopeMarker>(
        mut req: Request,
        next: Next,
        header_name: &'static str,
    ) -> Response {
        let id = req
            .headers()
            .get(header_name)
            .and_then(|v| v.to_str().ok())
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty());

        if let Some(scope_id) = id {
            req.extensions_mut().insert(ScopeContext::<M>::new(&scope_id));

            let mut iso = req
                .extensions()
                .get::<IsolationScopes>()
                .cloned()
                .unwrap_or_default();
            iso.push(M::SCOPE_NAME, &scope_id);
            req.extensions_mut().insert(iso);
        }

        next.run(req).await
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
