//! Marker traits and built-in scope domains.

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
