//! Built-in typed RBAC seeder (`RbacSeeder`) — zero raw SQL, idempotent via `DatabaseRbacStore`.

use std::collections::BTreeMap;

use super::DatabaseRbacStore;

#[derive(Debug, Clone)]
struct RoleDef {
    code: String,
    name: String,
    description: Option<String>,
    is_system: bool,
}

#[derive(Debug, Clone)]
struct PermissionDef {
    code: String,
    module: String,
    description: Option<String>,
}

/// Summary of an idempotent [`RbacSeeder::sync`] run.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RbacSeedReport {
    pub roles_synced: usize,
    pub permissions_synced: usize,
    pub role_grants_synced: usize,
}

/// Fluent, type-safe RBAC seeder built into `syathir-auth` (zero raw SQL).
///
/// # Example
/// ```ignore
/// RbacSeeder::new()
///     .system_role("super_admin", "Super Admin")
///     .role("manager", "Branch Manager")
///     .permission("users:read", "users", "View users")
///     .permission("users:create", "users", "Create users")
///     .grant("manager", &["users:read", "users:create"])
///     .sync(&rbac)
///     .await?;
/// ```
#[derive(Debug, Clone, Default)]
pub struct RbacSeeder {
    roles: Vec<RoleDef>,
    permissions: Vec<PermissionDef>,
    grants: BTreeMap<String, Vec<String>>,
}

impl RbacSeeder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Define a system-protected role (e.g. `super_admin`).
    pub fn system_role(mut self, code: impl Into<String>, name: impl Into<String>) -> Self {
        self.roles.push(RoleDef {
            code: code.into(),
            name: name.into(),
            description: None,
            is_system: true,
        });
        self
    }

    /// Define a standard role.
    pub fn role(mut self, code: impl Into<String>, name: impl Into<String>) -> Self {
        self.roles.push(RoleDef {
            code: code.into(),
            name: name.into(),
            description: None,
            is_system: false,
        });
        self
    }

    /// Define a role with description and explicit `is_system` flag.
    pub fn role_with_description(
        mut self,
        code: impl Into<String>,
        name: impl Into<String>,
        description: impl Into<String>,
        is_system: bool,
    ) -> Self {
        self.roles.push(RoleDef {
            code: code.into(),
            name: name.into(),
            description: Some(description.into()),
            is_system,
        });
        self
    }

    /// Define a permission in the catalog.
    pub fn permission(
        mut self,
        code: impl Into<String>,
        module: impl Into<String>,
        description: impl Into<String>,
    ) -> Self {
        self.permissions.push(PermissionDef {
            code: code.into(),
            module: module.into(),
            description: Some(description.into()),
        });
        self
    }

    /// Grant a set of permission codes to a role code.
    pub fn grant<I, S>(mut self, role_code: impl Into<String>, permission_codes: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let entry = self.grants.entry(role_code.into()).or_default();
        for p in permission_codes {
            let code = p.into();
            if !entry.contains(&code) {
                entry.push(code);
            }
        }
        self
    }

    /// Idempotently sync all roles, permissions, and role-permission grants into PostgreSQL/SQLite/MySQL.
    pub async fn sync(&self, store: &DatabaseRbacStore) -> syathir_core::Result<RbacSeedReport> {
        let mut report = RbacSeedReport::default();

        let role_batch: Vec<(&str, &str, Option<&str>, bool)> = self
            .roles
            .iter()
            .map(|r| {
                (
                    r.code.as_str(),
                    r.name.as_str(),
                    r.description.as_deref(),
                    r.is_system,
                )
            })
            .collect();
        let mut role_ids = store.upsert_roles_batch(&role_batch).await?;
        report.roles_synced = self.roles.len();

        let missing_grant_roles: Vec<(&str, &str, Option<&str>, bool)> = self
            .grants
            .keys()
            .filter(|code| !role_ids.contains_key(code.as_str()))
            .map(|code| (code.as_str(), code.as_str(), None, false))
            .collect();
        if !missing_grant_roles.is_empty() {
            let extra_ids = store.upsert_roles_batch(&missing_grant_roles).await?;
            role_ids.extend(extra_ids);
        }

        let perm_batch: Vec<(&str, &str, Option<&str>)> = self
            .permissions
            .iter()
            .map(|p| (p.code.as_str(), p.module.as_str(), p.description.as_deref()))
            .collect();
        store.upsert_permissions_batch(&perm_batch).await?;
        report.permissions_synced = self.permissions.len();

        for (role_code, perm_codes) in &self.grants {
            if let Some(&role_id) = role_ids.get(role_code) {
                store.set_role_permissions(role_id, perm_codes).await?;
                report.role_grants_synced += perm_codes.len();
            }
        }

        Ok(report)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn rbac_seeder_syncs_idempotently_without_raw_sql() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let store = DatabaseRbacStore::from_db(&db);
        store.ensure_tables().await.unwrap();

        let seeder = RbacSeeder::new()
            .system_role("super_admin", "Super Admin")
            .role("manager", "Branch Manager")
            .permission("users:read", "users", "View users")
            .permission("users:create", "users", "Create users")
            .grant("manager", ["users:read", "users:create"]);

        let first = seeder.sync(&store).await.unwrap();
        assert_eq!(first.roles_synced, 2);
        assert_eq!(first.permissions_synced, 2);
        assert_eq!(first.role_grants_synced, 2);

        // Re-running must be idempotent
        let second = seeder.sync(&store).await.unwrap();
        assert_eq!(second, first);

        let roles = store.list_roles().await.unwrap();
        assert_eq!(roles.len(), 2);
        let manager_id = roles.iter().find(|(_, c, _, _)| c == "manager").unwrap().0;
        let perms = store.get_role_permissions_by_id(manager_id).await.unwrap();
        assert!(perms.contains(&"users:read".to_string()));
        assert!(perms.contains(&"users:create".to_string()));
    }
}
