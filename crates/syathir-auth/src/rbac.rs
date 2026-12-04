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
    /// Supports exact match (`orders:write`), prefix wildcard (`orders:*`), and global wildcard (`*`).
    pub fn allows<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
        required: &str,
    ) -> bool {
        if self.is_super_role(role_code) {
            return true;
        }
        let req = required.trim();
        if req.is_empty() {
            return true;
        }
        let req_prefix = req.split(':').next().unwrap_or("");
        granted_permissions.iter().any(|p| {
            let g = p.as_ref().trim();
            g == "*"
                || g == req
                || (g.ends_with(":*") && g.trim_end_matches(":*") == req_prefix)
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
}
