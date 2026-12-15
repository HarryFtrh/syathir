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

        let mut role_ids: BTreeMap<String, i64> = BTreeMap::new();
        for role in &self.roles {
            let id = store
                .upsert_role(
                    &role.code,
                    &role.name,
                    role.description.as_deref(),
                    role.is_system,
                )
                .await?;
            role_ids.insert(role.code.clone(), id);
            report.roles_synced += 1;
        }

        for perm in &self.permissions {
            store
                .upsert_permission(&perm.code, &perm.module, perm.description.as_deref())
                .await?;
            report.permissions_synced += 1;
        }

        for (role_code, perm_codes) in &self.grants {
            let role_id = if let Some(&id) = role_ids.get(role_code) {
                id
            } else {
                store.upsert_role(role_code, role_code, None, false).await?
            };
            store.set_role_permissions(role_id, perm_codes).await?;
            report.role_grants_synced += perm_codes.len();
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
