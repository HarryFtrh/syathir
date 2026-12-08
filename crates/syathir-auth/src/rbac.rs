#[derive(Debug, Clone, Default)]
pub struct RbacPolicy {
    super_roles: Vec<String>,
}

impl RbacPolicy {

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

    pub fn with_super_role(mut self, role_code: impl Into<String>) -> Self {
        let norm = role_code.into().trim().to_ascii_uppercase();
        if !norm.is_empty() && !self.super_roles.contains(&norm) {
            self.super_roles.push(norm);
        }
        self
    }

    pub fn is_super_role(&self, role_code: &str) -> bool {
        let norm = role_code.trim().to_ascii_uppercase();
        self.super_roles.iter().any(|r| r == &norm)
    }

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

                if !prefix.is_empty() {
                    if let Some(rest) = req.strip_prefix(prefix) {
                        return rest.starts_with(':') && rest.len() > 1;
                    }
                }
            }
            false
        })
    }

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

#[cfg(feature = "database")]
use syathir_orm::{RowExt, SqlExt};

#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseRbacStore {
    db: syathir_orm::Db,
}

#[cfg(feature = "database")]
impl DatabaseRbacStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self { db: db.clone() }
    }

    pub async fn ensure_tables(&self) -> syathir_core::Result<()> {
        let id_col = match self.db.backend() {
            syathir_orm::Backend::Postgres => "BIGSERIAL PRIMARY KEY",
            syathir_orm::Backend::MySql => "BIGINT AUTO_INCREMENT PRIMARY KEY",
            syathir_orm::Backend::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
        };
        let roles_sql = format!(
            "CREATE TABLE IF NOT EXISTS roles (\
                id {id_col}, \
                code VARCHAR(64) NOT NULL UNIQUE, \
                name VARCHAR(120) NOT NULL, \
                description TEXT, \
                is_system BOOLEAN NOT NULL DEFAULT FALSE\
            )"
        );
        let perms_sql = format!(
            "CREATE TABLE IF NOT EXISTS permissions (\
                id {id_col}, \
                code VARCHAR(120) NOT NULL UNIQUE, \
                module VARCHAR(80) NOT NULL DEFAULT 'general', \
                description TEXT\
            )"
        );
        let rp_sql = "CREATE TABLE IF NOT EXISTS role_permissions (\
                role_id BIGINT NOT NULL, \
                permission_id BIGINT NOT NULL, \
                PRIMARY KEY (role_id, permission_id)\
            )";
        for sql in [roles_sql.as_str(), perms_sql.as_str(), rp_sql] {
            self.db
                .exec(sql, syathir_orm::params![])
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }

    pub async fn role_code_by_id(&self, role_id: i64) -> syathir_core::Result<Option<String>> {
        self.db
            .query_str("SELECT code FROM roles WHERE id = $1", "code", syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    pub async fn role_code_by_user_id(&self, user_id: i64) -> syathir_core::Result<Option<String>> {
        self.db
            .query_str(
                "SELECT r.code FROM users u LEFT JOIN roles r ON r.id = u.role_id WHERE u.id = $1",
                "code",
                syathir_orm::params![user_id],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    pub async fn load_role_permissions(&self, role_code: &str) -> syathir_core::Result<Vec<String>> {
        let rows = self
            .db
            .query_all(
                "SELECT p.code FROM role_permissions rp \
                 JOIN roles r ON r.id = rp.role_id \
                 JOIN permissions p ON p.id = rp.permission_id \
                 WHERE r.code = $1 ORDER BY p.id ASC",
                syathir_orm::params![role_code.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(|r| r.str("code")).collect())
    }

    pub async fn get_role_permissions_by_id(&self, role_id: i64) -> syathir_core::Result<Vec<String>> {
        let rows = self
            .db
            .query_all(
                "SELECT p.code FROM role_permissions rp \
                 JOIN permissions p ON p.id = rp.permission_id \
                 WHERE rp.role_id = $1 ORDER BY p.id ASC",
                syathir_orm::params![role_id],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(|r| r.str("code")).collect())
    }

    pub async fn set_role_permissions(&self, role_id: i64, codes: &[String]) -> syathir_core::Result<()> {
        self.db
            .exec("DELETE FROM role_permissions WHERE role_id = $1", syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        for code in codes {
            let _ = self
                .db
                .exec(
                    "INSERT INTO role_permissions (role_id, permission_id) \
                     SELECT $1, id FROM permissions WHERE code = $2 ON CONFLICT DO NOTHING",
                    syathir_orm::params![role_id, code.clone()],
                )
                .await;
        }
        Ok(())
    }

    pub async fn delete_role_permissions(&self, role_id: i64) -> syathir_core::Result<()> {
        self.db
            .exec("DELETE FROM role_permissions WHERE role_id = $1", syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn seed_permissions(&self, defs: &[(&str, &str, &str)]) -> syathir_core::Result<()> {
        for (code, module, description) in defs {
            let _ = self
                .db
                .exec(
                    "INSERT INTO permissions (code, module, description) VALUES ($1, $2, $3) ON CONFLICT (code) DO NOTHING",
                    syathir_orm::params![(*code).to_string(), (*module).to_string(), (*description).to_string()],
                )
                .await;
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

        assert!(policy
            .check_permission_grant("DIRECTOR", &[] as &[&str], "SALES", &["accounting:write"])
            .is_ok());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "DIRECTOR", &["menu:customers"])
            .is_err());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "HR_GA", &["menu:customers"])
            .is_err());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "SALES", &["accounting:write"])
            .is_err());

        assert!(policy
            .check_permission_grant("HR_GA", &hr_perms, "SALES", &["menu:customers", "customers:write"])
            .is_ok());
    }
}
