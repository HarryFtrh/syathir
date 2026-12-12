#[derive(Debug, Clone, Default)]
pub struct RbacPolicy {
    super_roles: Vec<String>,
}

fn permission_matches(pattern: &str, required: &str) -> bool {
    let g = pattern.trim();
    if g == "*" || g == required {
        return true;
    }
    if let Some(prefix) = g.strip_suffix(":*") {
        if !prefix.is_empty() {
            if let Some(rest) = required.strip_prefix(prefix) {
                return rest.starts_with(':') && rest.len() > 1;
            }
        }
    }
    false
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct AbacContext {
    pub user_id: Option<i64>,
    pub department: Option<String>,
    pub amount: Option<f64>,
    pub resource_owner_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AbacRule {
    pub permission: String,
    pub max_amount: Option<f64>,
    pub allowed_departments: Vec<String>,
    pub require_owner_match: bool,
}

impl AbacRule {
    pub fn for_permission(permission: impl Into<String>) -> Self {
        Self {
            permission: permission.into(),
            max_amount: None,
            allowed_departments: Vec::new(),
            require_owner_match: false,
        }
    }

    pub fn max_amount(mut self, amount: f64) -> Self {
        self.max_amount = Some(amount);
        self
    }

    pub fn allow_departments<I, S>(mut self, depts: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_departments = depts.into_iter().map(Into::into).collect();
        self
    }

    pub fn require_owner(mut self) -> Self {
        self.require_owner_match = true;
        self
    }

    pub fn matches(&self, ctx: &AbacContext) -> bool {
        if let Some(max) = self.max_amount {
            match ctx.amount {
                Some(amt) if amt <= max => {}
                _ => return false,
            }
        }
        if !self.allowed_departments.is_empty() {
            let Some(ref dept) = ctx.department else {
                return false;
            };
            if !self
                .allowed_departments
                .iter()
                .any(|d| d.eq_ignore_ascii_case(dept))
            {
                return false;
            }
        }
        if self.require_owner_match {
            match (ctx.user_id, ctx.resource_owner_id) {
                (Some(u), Some(owner)) if u == owner => {}
                _ => return false,
            }
        }
        true
    }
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
        self.allows_multi(&[role_code], granted_permissions, required)
    }

    pub fn allows_multi<R: AsRef<str>, S: AsRef<str>>(
        &self,
        role_codes: &[R],
        granted_permissions: &[S],
        required: &str,
    ) -> bool {
        let req = required.trim();
        if req.is_empty() {
            return false;
        }
        for p in granted_permissions {
            let raw = p.as_ref().trim();
            if let Some(denied) = raw.strip_prefix('!') {
                if permission_matches(denied, req) {
                    return false;
                }
            }
        }
        if role_codes.iter().any(|r| self.is_super_role(r.as_ref())) {
            return true;
        }
        granted_permissions.iter().any(|p| {
            let g = p.as_ref().trim();
            !g.starts_with('!') && permission_matches(g, req)
        })
    }

    pub fn allows_abac<R: AsRef<str>, S: AsRef<str>>(
        &self,
        role_codes: &[R],
        granted_permissions: &[S],
        required: &str,
        abac_rules: &[AbacRule],
        ctx: &AbacContext,
    ) -> bool {
        if !self.allows_multi(role_codes, granted_permissions, required) {
            return false;
        }
        if role_codes.iter().any(|r| self.is_super_role(r.as_ref())) {
            return true;
        }
        let matching_rules: Vec<&AbacRule> = abac_rules
            .iter()
            .filter(|rule| permission_matches(&rule.permission, required))
            .collect();
        if matching_rules.is_empty() {
            return true;
        }
        matching_rules.iter().any(|rule| rule.matches(ctx))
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

    /// Export CASL-compatible `{ action, subject }` rules for frontend `useAbility()` consumption.
    /// Super-admin roles receive `{ action: "manage", subject: "all" }`.
    pub fn export_casl_rules<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
    ) -> Vec<CaslRule> {
        if self.is_super_role(role_code) {
            return vec![CaslRule {
                action: "manage".to_string(),
                subject: "all".to_string(),
            }];
        }
        let mut rules = Vec::new();
        for perm in granted_permissions {
            let p = perm.as_ref().trim();
            if p == "*" {
                return vec![CaslRule {
                    action: "manage".to_string(),
                    subject: "all".to_string(),
                }];
            }
            if let Some(subject) = p.strip_prefix("menu:") {
                if !subject.is_empty() {
                    rules.push(CaslRule {
                        action: "read".to_string(),
                        subject: subject.to_string(),
                    });
                }
            } else if let Some((subject, action)) = p.split_once(':') {
                if !subject.is_empty() && !action.is_empty() {
                    if action == "write" {
                        for act in ["create", "edit", "update", "delete"] {
                            rules.push(CaslRule {
                                action: act.to_string(),
                                subject: subject.to_string(),
                            });
                        }
                    } else {
                        rules.push(CaslRule {
                            action: action.to_string(),
                            subject: subject.to_string(),
                        });
                    }
                }
            }
        }
        rules
    }
}

/// CASL-compatible ability rule exported from Backend RBAC to Frontend `useAbility()`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaslRule {
    pub action: String,
    pub subject: String,
}

/// Declarative route-level RBAC rule (single source of truth for HTTP middleware).
#[derive(Debug, Clone)]
pub struct RbacRouteRule {
    pub path_prefix: String,
    pub read_any: Vec<String>,
    pub write_any: Vec<String>,
}

/// Prefix-ordered route permission registry backed by `RbacPolicy`.
#[derive(Debug, Clone, Default)]
pub struct RbacRegistry {
    rules: Vec<RbacRouteRule>,
}

impl RbacRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn route(
        mut self,
        path_prefix: impl Into<String>,
        read_any: &[&str],
        write_any: &[&str],
    ) -> Self {
        self.rules.push(RbacRouteRule {
            path_prefix: path_prefix.into(),
            read_any: read_any.iter().map(|s| (*s).to_string()).collect(),
            write_any: write_any.iter().map(|s| (*s).to_string()).collect(),
        });
        self
    }

    pub fn is_allowed<S: AsRef<str>>(
        &self,
        policy: &RbacPolicy,
        is_read: bool,
        path: &str,
        role_code: &str,
        granted_permissions: &[S],
    ) -> bool {
        if policy.is_super_role(role_code) {
            return true;
        }
        let Some(rule) = self.rules.iter().find(|r| path.starts_with(&r.path_prefix)) else {
            return false;
        };
        let required = if is_read { &rule.read_any } else { &rule.write_any };
        if required.is_empty() {
            return false;
        }
        required
            .iter()
            .any(|req| policy.allows(role_code, granted_permissions, req))
    }
}

#[cfg(feature = "database")]
use syathir_orm::{RowExt, SqlExt};

#[cfg(feature = "database")]
#[derive(Debug, Clone, Default)]
pub struct EffectivePermissions {
    pub roles: Vec<String>,
    pub permissions: Vec<String>,
}

#[cfg(feature = "database")]
#[derive(Clone)]
struct CachedEffective {
    value: EffectivePermissions,
    expires_at: std::time::Instant,
}

#[cfg(feature = "database")]
type EffectiveCache =
    std::collections::HashMap<(i64, Option<(String, String)>), CachedEffective>;

#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseRbacStore {
    db: syathir_orm::Db,
    cache: std::sync::Arc<tokio::sync::RwLock<EffectiveCache>>,
    cache_ttl: std::time::Duration,
}

#[cfg(feature = "database")]
impl DatabaseRbacStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            cache: std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            cache_ttl: std::time::Duration::from_secs(60),
        }
    }

    pub fn with_cache_ttl(mut self, ttl: std::time::Duration) -> Self {
        self.cache_ttl = ttl;
        self
    }

    pub async fn invalidate_all(&self) {
        self.cache.write().await.clear();
    }

    pub async fn invalidate_user(&self, user_id: i64) {
        self.cache.write().await.retain(|(uid, _), _| *uid != user_id);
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
        let ur_sql = "CREATE TABLE IF NOT EXISTS user_roles (\
                user_id BIGINT NOT NULL, \
                role_id BIGINT NOT NULL, \
                scope_type VARCHAR(64) NOT NULL DEFAULT '', \
                scope_id VARCHAR(128) NOT NULL DEFAULT '', \
                PRIMARY KEY (user_id, role_id, scope_type, scope_id)\
            )";
        let up_sql = "CREATE TABLE IF NOT EXISTS user_permissions (\
                user_id BIGINT NOT NULL, \
                permission_id BIGINT NOT NULL, \
                is_deny BOOLEAN NOT NULL DEFAULT FALSE, \
                scope_type VARCHAR(64) NOT NULL DEFAULT '', \
                scope_id VARCHAR(128) NOT NULL DEFAULT '', \
                PRIMARY KEY (user_id, permission_id, scope_type, scope_id)\
            )";
        for sql in [roles_sql.as_str(), perms_sql.as_str(), rp_sql, ur_sql, up_sql] {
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
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn delete_role_permissions(&self, role_id: i64) -> syathir_core::Result<()> {
        self.db
            .exec("DELETE FROM role_permissions WHERE role_id = $1", syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn assign_role(&self, user_id: i64, role_code: &str) -> syathir_core::Result<()> {
        self.assign_scoped_role(user_id, role_code, "", "").await
    }

    pub async fn assign_scoped_role(
        &self,
        user_id: i64,
        role_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.db
            .exec(
                "INSERT INTO user_roles (user_id, role_id, scope_type, scope_id) \
                 SELECT $1, id, $3, $4 FROM roles WHERE code = $2 ON CONFLICT DO NOTHING",
                syathir_orm::params![
                    user_id,
                    role_code.to_string(),
                    scope_type.to_string(),
                    scope_id.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn revoke_role(
        &self,
        user_id: i64,
        role_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.db
            .exec(
                "DELETE FROM user_roles WHERE user_id = $1 AND scope_type = $3 AND scope_id = $4 \
                 AND role_id IN (SELECT id FROM roles WHERE code = $2)",
                syathir_orm::params![
                    user_id,
                    role_code.to_string(),
                    scope_type.to_string(),
                    scope_id.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn give_permission_to_user(
        &self,
        user_id: i64,
        perm_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.upsert_user_permission(user_id, perm_code, false, scope_type, scope_id)
            .await
    }

    pub async fn deny_permission_for_user(
        &self,
        user_id: i64,
        perm_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.upsert_user_permission(user_id, perm_code, true, scope_type, scope_id)
            .await
    }

    async fn upsert_user_permission(
        &self,
        user_id: i64,
        perm_code: &str,
        is_deny: bool,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.db
            .exec(
                "INSERT INTO user_permissions (user_id, permission_id, is_deny, scope_type, scope_id) \
                 SELECT $1, id, $2, $3, $4 FROM permissions WHERE code = $5 \
                 ON CONFLICT (user_id, permission_id, scope_type, scope_id) DO UPDATE SET is_deny = $2",
                syathir_orm::params![
                    user_id,
                    is_deny,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    perm_code.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn revoke_user_permission(
        &self,
        user_id: i64,
        perm_code: &str,
        scope_type: &str,
        scope_id: &str,
    ) -> syathir_core::Result<()> {
        self.db
            .exec(
                "DELETE FROM user_permissions WHERE user_id = $1 AND scope_type = $3 AND scope_id = $4 \
                 AND permission_id IN (SELECT id FROM permissions WHERE code = $2)",
                syathir_orm::params![
                    user_id,
                    perm_code.to_string(),
                    scope_type.to_string(),
                    scope_id.to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_user(user_id).await;
        Ok(())
    }

    pub async fn effective_user_permissions(
        &self,
        user_id: i64,
        scope: Option<(&str, &str)>,
    ) -> syathir_core::Result<EffectivePermissions> {
        let cache_key = (
            user_id,
            scope.map(|(st, si)| (st.to_string(), si.to_string())),
        );
        if !self.cache_ttl.is_zero() {
            let guard = self.cache.read().await;
            if let Some(entry) = guard.get(&cache_key) {
                if std::time::Instant::now() < entry.expires_at {
                    return Ok(entry.value.clone());
                }
            }
        }

        let (st, si) = scope.unwrap_or(("", ""));
        let role_rows = self
            .db
            .query_all(
                "SELECT DISTINCT r.code FROM user_roles ur \
                 JOIN roles r ON r.id = ur.role_id \
                 WHERE ur.user_id = $1 \
                 AND ((ur.scope_type = '' AND ur.scope_id = '') OR (ur.scope_type = $2 AND ur.scope_id = $3))",
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let mut roles: Vec<String> = role_rows.iter().filter_map(|r| r.str("code")).collect();

        if roles.is_empty() {
            if let Ok(Some(primary_code)) = self.role_code_by_user_id(user_id).await {
                if !primary_code.is_empty() {
                    roles.push(primary_code);
                }
            }
        }

        let rp_rows = self
            .db
            .query_all(
                "SELECT DISTINCT p.code FROM user_roles ur \
                 JOIN role_permissions rp ON rp.role_id = ur.role_id \
                 JOIN permissions p ON p.id = rp.permission_id \
                 WHERE ur.user_id = $1 \
                 AND ((ur.scope_type = '' AND ur.scope_id = '') OR (ur.scope_type = $2 AND ur.scope_id = $3))",
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        let mut perms: Vec<String> = rp_rows.iter().filter_map(|r| r.str("code")).collect();

        let up_rows = self
            .db
            .query_all(
                "SELECT p.code, up.is_deny FROM user_permissions up \
                 JOIN permissions p ON p.id = up.permission_id \
                 WHERE up.user_id = $1 \
                 AND ((up.scope_type = '' AND up.scope_id = '') OR (up.scope_type = $2 AND up.scope_id = $3))",
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        for row in up_rows {
            if let Some(code) = row.str("code") {
                let deny = row.bool("is_deny").unwrap_or(false);
                if deny {
                    perms.push(format!("!{code}"));
                } else if !perms.contains(&code) {
                    perms.push(code);
                }
            }
        }

        let result = EffectivePermissions {
            roles,
            permissions: perms,
        };
        if !self.cache_ttl.is_zero() {
            self.cache.write().await.insert(
                cache_key,
                CachedEffective {
                    value: result.clone(),
                    expires_at: std::time::Instant::now() + self.cache_ttl,
                },
            );
        }
        Ok(result)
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
    fn test_casl_rules_export_and_rbac_registry() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let admin_rules = policy.export_casl_rules("DIRECTOR", &[] as &[&str]);
        assert_eq!(
            admin_rules,
            vec![CaslRule {
                action: "manage".into(),
                subject: "all".into(),
            }]
        );

        let sales_rules = policy.export_casl_rules("SALES", &["menu:sales", "sales:write"]);
        assert!(sales_rules.contains(&CaslRule {
            action: "read".into(),
            subject: "sales".into(),
        }));
        assert!(sales_rules.contains(&CaslRule {
            action: "create".into(),
            subject: "sales".into(),
        }));

        let registry = RbacRegistry::new()
            .route("/api/v1/sales/orders/approve", &["menu:sales"], &["roles:write"])
            .route("/api/v1/sales/", &["menu:sales"], &["sales:write"]);
        assert!(registry.is_allowed(&policy, true, "/api/v1/sales/orders", "SALES", &["menu:sales"]));
        assert!(registry.is_allowed(&policy, false, "/api/v1/sales/orders", "SALES", &["sales:write"]));
        assert!(!registry.is_allowed(&policy, false, "/api/v1/sales/orders/approve", "SALES", &["sales:write"]));
        assert!(registry.is_allowed(&policy, false, "/api/v1/sales/orders/approve", "DIRECTOR", &[] as &[&str]));
    }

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

    #[test]
    fn test_explicit_deny_and_abac_rules() {
        let policy = RbacPolicy::new(["DIRECTOR"]);
        let perms = vec!["sales:*", "!sales:delete"];
        assert!(policy.allows_multi(&["SALES", "CASHIER"], &perms, "sales:write"));
        assert!(!policy.allows_multi(&["SALES", "CASHIER"], &perms, "sales:delete"));
        assert!(!policy.allows("DIRECTOR", &perms, "sales:delete"));

        let rule = AbacRule::for_permission("sales:approve")
            .max_amount(50_000_000.0)
            .allow_departments(["sales", "finance"]);
        let ok_ctx = AbacContext {
            user_id: Some(7),
            department: Some("sales".into()),
            amount: Some(10_000_000.0),
            resource_owner_id: Some(9),
        };
        let too_high_ctx = AbacContext {
            amount: Some(90_000_000.0),
            ..ok_ctx.clone()
        };
        assert!(policy.allows_abac(&["MANAGER"], &["sales:approve"], "sales:approve", std::slice::from_ref(&rule), &ok_ctx));
        assert!(!policy.allows_abac(&["MANAGER"], &["sales:approve"], "sales:approve", &[rule], &too_high_ctx));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_database_rbac_multi_role_scoped_cache_and_deny() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store = DatabaseRbacStore::from_db(&db);
        store.ensure_tables().await.unwrap();

        db.exec("INSERT INTO roles (id, code, name) VALUES (1, 'SALES', 'Sales'), (2, 'AUDITOR', 'Auditor')", syathir_orm::params![])
            .await
            .unwrap();
        store
            .seed_permissions(&[
                ("sales:read", "sales", "Read sales"),
                ("sales:write", "sales", "Write sales"),
                ("audit:read", "audit", "Read audit"),
            ])
            .await
            .unwrap();
        store
            .set_role_permissions(1, &["sales:read".into(), "sales:write".into()])
            .await
            .unwrap();
        store
            .set_role_permissions(2, &["audit:read".into()])
            .await
            .unwrap();

        store.assign_role(42, "SALES").await.unwrap();
        store.assign_scoped_role(42, "AUDITOR", "branch", "JKT").await.unwrap();
        store.deny_permission_for_user(42, "sales:write", "branch", "JKT").await.unwrap();

        let global = store.effective_user_permissions(42, None).await.unwrap();
        assert_eq!(global.roles, vec!["SALES".to_string()]);
        assert!(global.permissions.contains(&"sales:write".to_string()));
        assert!(!global.permissions.contains(&"audit:read".to_string()));

        let jkt = store.effective_user_permissions(42, Some(("branch", "JKT"))).await.unwrap();
        assert!(jkt.roles.contains(&"AUDITOR".to_string()));
        assert!(jkt.permissions.contains(&"audit:read".to_string()));
        assert!(jkt.permissions.contains(&"!sales:write".to_string()));

        let policy = RbacPolicy::default();
        assert!(!policy.allows_multi(&jkt.roles, &jkt.permissions, "sales:write"));
        assert!(policy.allows_multi(&jkt.roles, &jkt.permissions, "audit:read"));
    }
}
