//! Authenticatable [`User`] principal and [`Authorizable`] role/permission helpers.

use std::collections::HashMap;
use serde::{Deserialize, Serialize};
use crate::gate::Gate;

fn default_role() -> String {
    String::new()
}

fn default_true() -> bool {
    true
}

/// Authenticatable principal for Syathir applications.
///
/// Apps map this from their own database models; the token layer stores [`User::id`]
/// as a subject string via [`crate::TokenStore`].
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct User {
    pub id: i64,
    pub email: String,
    pub name: String,
    #[serde(default = "default_role")]
    pub role: String,
    #[serde(default)]
    pub roles: Vec<String>,
    #[serde(default)]
    pub permissions: Vec<String>,
    #[serde(default = "default_true")]
    pub is_active: bool,
    #[serde(default)]
    pub email_verified_at: Option<chrono::DateTime<chrono::Utc>>,
    #[serde(default)]
    pub scopes: HashMap<String, String>,
}

impl Default for User {
    fn default() -> Self {
        Self::new(0, "", "")
    }
}

impl User {
    /// Create a new user with empty default role (`role = ""`, `is_active = true`).
    pub fn new(id: i64, email: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id,
            email: email.into(),
            name: name.into(),
            role: default_role(),
            roles: Vec::new(),
            permissions: Vec::new(),
            is_active: true,
            email_verified_at: None,
            scopes: HashMap::new(),
        }
    }

    pub fn with_scope(
        mut self,
        scope_name: impl Into<String>,
        scope_id: impl Into<String>,
    ) -> Self {
        self.scopes.insert(scope_name.into(), scope_id.into());
        self
    }

    pub fn with_role(mut self, role: impl Into<String>) -> Self {
        let r = role.into();
        self.role = r.clone();
        if !self.roles.contains(&r) {
            self.roles.push(r);
        }
        self
    }

    pub fn with_roles(mut self, roles: Vec<String>) -> Self {
        for r in roles {
            if !self.roles.contains(&r) {
                self.roles.push(r);
            }
        }
        self
    }

    pub fn with_permission(mut self, permission: impl Into<String>) -> Self {
        let p = permission.into();
        if !self.permissions.contains(&p) {
            self.permissions.push(p);
        }
        self
    }

    pub fn with_permissions(mut self, permissions: Vec<String>) -> Self {
        for p in permissions {
            if !self.permissions.contains(&p) {
                self.permissions.push(p);
            }
        }
        self
    }

    pub fn with_active(mut self, is_active: bool) -> Self {
        self.is_active = is_active;
        self
    }

    pub fn with_verified(mut self, verified_at: Option<chrono::DateTime<chrono::Utc>>) -> Self {
        self.email_verified_at = verified_at;
        self
    }

    /// Stable token subject (`id` as decimal string).
    pub fn subject(&self) -> String {
        self.id.to_string()
    }
}

/// Trait providing role-based and ability-based authorization checks.
pub trait Authorizable {
    fn can(&self, gate: &Gate, ability: &str) -> bool;
    fn cannot(&self, gate: &Gate, ability: &str) -> bool {
        !self.can(gate, ability)
    }
    fn has_role(&self, role: &str) -> bool;
    fn has_any_role(&self, roles: &[&str]) -> bool;
    fn has_all_roles(&self, roles: &[&str]) -> bool;
    fn has_permission(&self, permission: &str) -> bool;
}

impl Authorizable for User {
    fn can(&self, gate: &Gate, ability: &str) -> bool {
        gate.allows(ability, Some(self))
    }

    fn has_role(&self, role: &str) -> bool {
        self.role == role || self.roles.iter().any(|r| r == role)
    }

    fn has_any_role(&self, roles: &[&str]) -> bool {
        roles.iter().any(|r| self.has_role(r))
    }

    fn has_all_roles(&self, roles: &[&str]) -> bool {
        roles.iter().all(|r| self.has_role(r))
    }

    fn has_permission(&self, permission: &str) -> bool {
        self.permissions.iter().any(|p| p == permission)
    }
}
