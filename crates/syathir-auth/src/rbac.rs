//! Built-in RBAC Permission Matrix & Anti Privilege-Escalation Policy Engine.
//!
//! Zero hardcoded application roles: each application configures its own super-admin roles
//! via [`RbacPolicy::new`] or [`RbacPolicy::with_super_role`].

/// Reusable Role-Based Access Control (RBAC) policy evaluator.
#[derive(Debug, Clone, Default)]
pub struct RbacPolicy {
    super_roles: Vec<String>,
}

impl RbacPolicy {
    /// Creates an RBAC policy with the specified super-admin role codes (case-insensitive).
    pub fn new<I, S>(super_roles: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            super_roles: super_roles
                .into_iter()
                .map(|s| s.into().trim().to_ascii_uppercase())
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    /// Appends a super-admin role code to this policy (builder style).
    pub fn with_super_role(mut self, role_code: impl Into<String>) -> Self {
        let norm = role_code.into().trim().to_ascii_uppercase();
        if !norm.is_empty() && !self.super_roles.contains(&norm) {
            self.super_roles.push(norm);
        }
        self
    }

    /// Returns `true` if `role_code` is configured as a super-admin role.
    pub fn is_super_role(&self, role_code: &str) -> bool {
        let norm = role_code.trim().to_ascii_uppercase();
        self.super_roles.iter().any(|r| r == &norm)
    }

    /// Evaluates whether a principal with `role_code` and `granted_permissions` satisfies `required`.
    /// Supports exact match (`orders:write`), multi-segment prefix wildcard (`orders:*`, `admin:users:*`),
    /// and global wildcard (`*`). Fails closed (`false`) if `required` is empty/whitespace.
    pub fn allows<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
        required: &str,
    ) -> bool {
        let req = required.trim();
        if req.is_empty() {
            return false;
        }
        if self.is_super_role(role_code) {
            return true;
        }
        granted_permissions.iter().any(|p| {
            let g = p.as_ref().trim();
            if g == "*" || g == req {
                return true;
            }
            if let Some(prefix) = g.strip_suffix(":*") {
                // Reject bare `":*"` (empty prefix) and support multi-segment prefixes like `admin:users:*`
                if !prefix.is_empty() {
                    if let Some(rest) = req.strip_prefix(prefix) {
                        return rest.starts_with(':') && rest.len() > 1;
                    }
                }
            }
            false
        })
    }

    /// Prevents privilege escalation: returns `Err` if a non-super actor attempts to assign or
    /// modify a configured super-admin role.
    pub fn check_role_assignment(
        &self,
        actor_role: &str,
        target_role: &str,
    ) -> Result<(), &'static str> {
        if !self.is_super_role(actor_role) && self.is_super_role(target_role) {
            return Err("Privilege escalation blocked: only super-admin roles may assign or modify super-admin accounts");
        }
        Ok(())
    }

    /// Prevents privilege escalation when editing a role's permission matrix:
    /// - Super-admin roles bypass checks.
    /// - Non-super actors cannot edit a super-admin role's permissions.
    /// - Non-super actors cannot edit their own role's permissions.
    /// - Non-super actors cannot grant any permission they do not hold themselves.
    pub fn check_permission_grant<A: AsRef<str>, R: AsRef<str>>(
        &self,
        actor_role: &str,
        actor_permissions: &[A],
        target_role: &str,
        requested_permissions: &[R],
    ) -> Result<(), &'static str> {
        if self.is_super_role(actor_role) {
            return Ok(());
        }
        if self.is_super_role(target_role) {
            return Err("Privilege escalation blocked: only super-admin roles may modify super-admin permissions");
        }
        if actor_role.trim().eq_ignore_ascii_case(target_role.trim()) {
            return Err("Privilege escalation blocked: cannot modify permissions of your own role");
        }
        for req in requested_permissions {
            if !self.allows(actor_role, actor_permissions, req.as_ref()) {
                return Err("Privilege escalation blocked: cannot grant a permission you do not hold");
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_policy_has_no_hardcoded_roles() {
        let policy = RbacPolicy::default();
        assert!(!policy.is_super_role("ADMIN"));
        assert!(!policy.allows("ADMIN", &[] as &[&str], "orders:write"));
        assert!(policy.allows("ADMIN", &["*"], "orders:write"));
    }

    #[test]
    fn test_configured_super_role_and_wildcards() {
        let policy = RbacPolicy::default().with_super_role("ROOT_ADMIN");
        assert!(policy.allows("root_admin", &[] as &[&str], "billing:write"));

        let perms = vec!["menu:orders", "orders:*", "items:read"];
        assert!(policy.allows("STAFF", &perms, "menu:orders"));
        assert!(policy.allows("STAFF", &perms, "orders:write"));
        assert!(policy.allows("STAFF", &perms, "orders:cancel"));
        assert!(!policy.allows("STAFF", &perms, "items:write"));
    }

    #[test]
    fn test_privilege_escalation_blocked() {
        let policy = RbacPolicy::new(["ROOT_ADMIN"]);
        assert!(policy.check_role_assignment("MANAGER", "ROOT_ADMIN").is_err());
        assert!(policy.check_role_assignment("MANAGER", "STAFF").is_ok());
        assert!(policy.check_role_assignment("ROOT_ADMIN", "ROOT_ADMIN").is_ok());
    }

    #[test]
    fn test_permission_grant_anti_escalation() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let hr_perms = ["menu:users", "users:write", "menu:customers", "customers:write"];
        // Super-admin can grant anything
        assert!(policy
            .check_permission_grant("DIRECTOR", &[] as &[&str], "SALES", &["accounting:write"])
            .is_ok());
        // Non-super cannot modify super-admin role
        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "DIRECTOR", &["menu:customers"])
            .is_err());
        // Non-super cannot modify own role
        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "HR_GA", &["menu:customers"])
            .is_err());
        // Non-super cannot grant permission they don't hold
        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "SALES", &["accounting:write"])
            .is_err());
        // Non-super CAN grant subset of permissions they hold to another non-super role
        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "SALES", &["menu:customers", "customers:write"])
            .is_ok());
    }
}
