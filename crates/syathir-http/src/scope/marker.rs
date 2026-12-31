/// Trait defining `ScopeMarker` behavior for marker.
pub trait ScopeMarker: Clone + Send + Sync + 'static {
    const SCOPE_NAME: &'static str;

    const JWT_CLAIM: &'static str;
}

/// `TenantScope` type for marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TenantScope;
impl ScopeMarker for TenantScope {
    const SCOPE_NAME: &'static str = "tenant";
    const JWT_CLAIM: &'static str = "tenant_id";
}

/// `LocationScope` type for marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocationScope;
impl ScopeMarker for LocationScope {
    const SCOPE_NAME: &'static str = "location";
    const JWT_CLAIM: &'static str = "location_id";
}

/// `OrganizationScope` type for marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OrganizationScope;
impl ScopeMarker for OrganizationScope {
    const SCOPE_NAME: &'static str = "organization";
    const JWT_CLAIM: &'static str = "organization_id";
}

/// `BranchScope` type for marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BranchScope;
impl ScopeMarker for BranchScope {
    const SCOPE_NAME: &'static str = "branch";
    const JWT_CLAIM: &'static str = "branch_id";
}

/// `WorkspaceScope` type for marker.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorkspaceScope;
impl ScopeMarker for WorkspaceScope {
    const SCOPE_NAME: &'static str = "workspace";
    const JWT_CLAIM: &'static str = "workspace_id";
}
