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
    pub resource_owner_id: Option<i64>,
    pub attributes: std::collections::BTreeMap<String, serde_json::Value>,
}

impl AbacContext {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_user_id(mut self, user_id: i64) -> Self {
        self.user_id = Some(user_id);
        self
    }

    pub fn with_owner_id(mut self, owner_id: i64) -> Self {
        self.resource_owner_id = Some(owner_id);
        self
    }

    pub fn with_attr(mut self, key: impl Into<String>, value: serde_json::Value) -> Self {
        self.attributes.insert(key.into(), value);
        self
    }

    pub fn with_str_attr(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.attributes
            .insert(key.into(), serde_json::Value::String(value.into()));
        self
    }

    pub fn with_num_attr(mut self, key: impl Into<String>, value: f64) -> Self {
        self.attributes.insert(
            key.into(),
            serde_json::Number::from_f64(value)
                .map(serde_json::Value::Number)
                .unwrap_or(serde_json::Value::Null),
        );
        self
    }

    pub fn str_attr(&self, key: &str) -> Option<&str> {
        self.attributes.get(key).and_then(|v| v.as_str())
    }

    pub fn num_attr(&self, key: &str) -> Option<f64> {
        self.attributes.get(key).and_then(|v| v.as_f64())
    }
}

#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct AbacRule {
    pub permission: String,
    #[serde(default)]
    pub max_numeric: std::collections::BTreeMap<String, f64>,
    #[serde(default)]
    pub allowed_values: std::collections::BTreeMap<String, Vec<String>>,
    #[serde(default)]
    pub require_owner_match: bool,
}

impl AbacRule {
    pub fn for_permission(permission: impl Into<String>) -> Self {
        Self {
            permission: permission.into(),
            max_numeric: std::collections::BTreeMap::new(),
            allowed_values: std::collections::BTreeMap::new(),
            require_owner_match: false,
        }
    }

    pub fn with_max_numeric(mut self, key: impl Into<String>, max: f64) -> Self {
        self.max_numeric.insert(key.into(), max);
        self
    }

    pub fn with_allowed_values<I, S>(mut self, key: impl Into<String>, vals: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.allowed_values
            .insert(key.into(), vals.into_iter().map(Into::into).collect());
        self
    }

    pub fn require_owner(mut self) -> Self {
        self.require_owner_match = true;
        self
    }

    pub fn matches(&self, ctx: &AbacContext) -> bool {
        for (key, max) in &self.max_numeric {
            match ctx.num_attr(key) {
                Some(v) if v <= *max => {}
                _ => return false,
            }
        }
        for (key, allowed) in &self.allowed_values {
            if allowed.is_empty() {
                continue;
            }
            let Some(val) = ctx.str_attr(key) else {
                return false;
            };
            if !allowed.iter().any(|a| a.eq_ignore_ascii_case(val)) {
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
        self.export_casl_rules_with(role_code, granted_permissions, &CaslMappingConfig::default())
    }

    /// Export CASL-compatible `{ action, subject }` rules with custom prefix/action mappings.
    pub fn export_casl_rules_with<S: AsRef<str>>(
        &self,
        role_code: &str,
        granted_permissions: &[S],
        cfg: &CaslMappingConfig,
    ) -> Vec<CaslRule> {
        if self.is_super_role(role_code) {
            return vec![CaslRule {
                action: cfg.super_action.clone(),
                subject: cfg.super_subject.clone(),
                inverted: false,
            }];
        }
        let mut rules = Vec::new();
        for perm in granted_permissions {
            let raw = perm.as_ref().trim();
            let (inverted, p) = match raw.strip_prefix('!') {
                Some(rest) => (true, rest.trim()),
                None => (false, raw),
            };
            if p == "*" {
                if inverted {
                    rules.push(CaslRule {
                        action: cfg.super_action.clone(),
                        subject: cfg.super_subject.clone(),
                        inverted: true,
                    });
                    continue;
                }
                return vec![CaslRule {
                    action: cfg.super_action.clone(),
                    subject: cfg.super_subject.clone(),
                    inverted: false,
                }];
            }
            if let Some(subject) = cfg.read_prefixes.iter().find_map(|pfx| p.strip_prefix(pfx.as_str())) {
                if !subject.is_empty() {
                    rules.push(CaslRule {
                        action: cfg.read_action.clone(),
                        subject: subject.to_string(),
                        inverted,
                    });
                }
            } else if let Some((subject, action)) = p.split_once(':') {
                if !subject.is_empty() && !action.is_empty() {
                    if action == cfg.write_suffix {
                        for act in &cfg.write_actions {
                            rules.push(CaslRule {
                                action: act.clone(),
                                subject: subject.to_string(),
                                inverted,
                            });
                        }
                    } else {
                        rules.push(CaslRule {
                            action: action.to_string(),
                            subject: subject.to_string(),
                            inverted,
                        });
                    }
                }
            }
        }
        rules
    }
}

/// Configurable mapping rules for converting permission strings into CASL abilities.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaslMappingConfig {
    pub read_prefixes: Vec<String>,
    pub read_action: String,
    pub write_suffix: String,
    pub write_actions: Vec<String>,
    pub super_action: String,
    pub super_subject: String,
}

impl Default for CaslMappingConfig {
    fn default() -> Self {
        Self {
            read_prefixes: vec!["menu:".to_string()],
            read_action: "read".to_string(),
            write_suffix: "write".to_string(),
            write_actions: vec![
                "create".to_string(),
                "edit".to_string(),
                "update".to_string(),
                "delete".to_string(),
            ],
            super_action: "manage".to_string(),
            super_subject: "all".to_string(),
        }
    }
}

/// CASL-compatible ability rule exported from Backend RBAC to Frontend `useAbility()`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct CaslRule {
    pub action: String,
    pub subject: String,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub inverted: bool,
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
    version_stamp: (u64, u64),
}

#[cfg(feature = "database")]
type EffectiveCache =
    std::collections::HashMap<(i64, Option<(String, String)>), CachedEffective>;

#[cfg(feature = "database")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RbacTables {
    pub roles: String,
    pub permissions: String,
    pub role_permissions: String,
    pub user_roles: String,
    pub user_permissions: String,
    pub users: String,
    pub users_id_col: String,
    pub users_role_id_col: String,
}

#[cfg(feature = "database")]
impl Default for RbacTables {
    fn default() -> Self {
        Self {
            roles: syathir_core::env_or("RBAC_ROLES_TABLE", "roles"),
            permissions: syathir_core::env_or("RBAC_PERMISSIONS_TABLE", "permissions"),
            role_permissions: syathir_core::env_or("RBAC_ROLE_PERMISSIONS_TABLE", "role_permissions"),
            user_roles: syathir_core::env_or("RBAC_USER_ROLES_TABLE", "user_roles"),
            user_permissions: syathir_core::env_or("RBAC_USER_PERMISSIONS_TABLE", "user_permissions"),
            users: syathir_core::env_or("RBAC_USERS_TABLE", "users"),
            users_id_col: syathir_core::env_or("RBAC_USERS_ID_COL", "id"),
            users_role_id_col: syathir_core::env_or("RBAC_USERS_ROLE_ID_COL", "role_id"),
        }
    }
}

#[cfg(feature = "database")]
fn row_bool_flag(row: &syathir_orm::Row, col: &str) -> bool {
    use syathir_orm::RowExt;
    row.bool(col)
        .unwrap_or_else(|| row.i64(col).is_some_and(|v| v != 0))
}

#[cfg(feature = "database")]
impl RbacTables {
    fn validate(&self) -> syathir_core::Result<()> {
        for ident in [
            &self.roles,
            &self.permissions,
            &self.role_permissions,
            &self.user_roles,
            &self.user_permissions,
            &self.users,
            &self.users_id_col,
            &self.users_role_id_col,
        ] {
            syathir_orm::validate_sql_ident(ident)?;
        }
        Ok(())
    }
}

#[cfg(feature = "database")]
pub const DEFAULT_RBAC_CACHE_MAX_ENTRIES: usize = 10_000;

#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseRbacStore {
    db: syathir_orm::Db,
    tables: RbacTables,
    cache: std::sync::Arc<tokio::sync::RwLock<EffectiveCache>>,
    cache_ttl: std::time::Duration,
    cache_max_entries: usize,
    #[cfg(feature = "redis")]
    redis_client: Option<redis::Client>,
    #[cfg(feature = "redis")]
    redis_prefix: String,
}

#[cfg(feature = "database")]
impl DatabaseRbacStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            tables: RbacTables::default(),
            cache: std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            cache_ttl: std::time::Duration::from_secs(60),
            cache_max_entries: DEFAULT_RBAC_CACHE_MAX_ENTRIES,
            #[cfg(feature = "redis")]
            redis_client: None,
            #[cfg(feature = "redis")]
            redis_prefix: "syathir:rbac".to_string(),
        }
    }

    pub fn with_cache_max_entries(mut self, max: usize) -> Self {
        self.cache_max_entries = max.max(1);
        self
    }

    pub fn with_tables(mut self, tables: RbacTables) -> Self {
        self.tables = tables;
        self
    }

    #[cfg(feature = "redis")]
    pub fn with_redis_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.redis_prefix = prefix.into();
        self
    }

    pub fn with_cache_ttl(mut self, ttl: std::time::Duration) -> Self {
        self.cache_ttl = ttl;
        self
    }

    #[cfg(feature = "redis")]
    pub fn with_redis_url(mut self, redis_url: &str) -> syathir_core::Result<Self> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| syathir_core::SyathirError::Config(format!("Invalid Redis RBAC URL: {e}")))?;
        self.redis_client = Some(client);
        Ok(self)
    }

    #[cfg(feature = "redis")]
    pub fn with_redis_client(mut self, client: redis::Client) -> Self {
        self.redis_client = Some(client);
        self
    }

    async fn current_version_stamp(&self, user_id: i64) -> (u64, u64) {
        #[cfg(feature = "redis")]
        if let Some(ref client) = self.redis_client {
            if let Ok(mut conn) = client.get_multiplexed_async_connection().await {
                let gkey = format!("{}:v:global", self.redis_prefix);
                let ukey = format!("{}:v:user:{user_id}", self.redis_prefix);
                let res: std::result::Result<(Option<u64>, Option<u64>), _> =
                    redis::cmd("MGET").arg(&gkey).arg(&ukey).query_async(&mut conn).await;
                if let Ok((gv, uv)) = res {
                    return (gv.unwrap_or(0), uv.unwrap_or(0));
                }
            }
        }
        let _ = user_id;
        (0, 0)
    }

    async fn bump_global_version(&self) {
        #[cfg(feature = "redis")]
        if let Some(ref client) = self.redis_client {
            match client.get_multiplexed_async_connection().await {
                Ok(mut conn) => {
                    let gkey = format!("{}:v:global", self.redis_prefix);
                    if let Err(e) = redis::cmd("INCR").arg(&gkey).query_async::<u64>(&mut conn).await {
                        tracing::warn!(error = %e, "Failed to bump global RBAC cache version in Redis");
                    }
                }
                Err(e) => {
                    tracing::warn!(error = %e, "Failed to connect to Redis for RBAC global version bump");
                }
            }
        }
    }

    async fn bump_user_version(&self, user_id: i64) {
        #[cfg(feature = "redis")]
        if let Some(ref client) = self.redis_client {
            match client.get_multiplexed_async_connection().await {
                Ok(mut conn) => {
                    let ukey = format!("{}:v:user:{user_id}", self.redis_prefix);
                    if let Err(e) = redis::cmd("INCR").arg(&ukey).query_async::<u64>(&mut conn).await {
                        tracing::warn!(user_id, error = %e, "Failed to bump user RBAC cache version in Redis");
                    }
                }
                Err(e) => {
                    tracing::warn!(user_id, error = %e, "Failed to connect to Redis for user RBAC version bump");
                }
            }
        }
        let _ = user_id;
    }

    pub async fn invalidate_all(&self) {
        self.cache.write().await.clear();
        self.bump_global_version().await;
    }

    pub async fn invalidate_user(&self, user_id: i64) {
        self.cache.write().await.retain(|(uid, _), _| *uid != user_id);
        self.bump_user_version(user_id).await;
    }

    pub async fn ensure_tables(&self) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let id_col = match self.db.backend() {
            syathir_orm::Backend::Postgres => "BIGSERIAL PRIMARY KEY",
            syathir_orm::Backend::MySql => "BIGINT AUTO_INCREMENT PRIMARY KEY",
            syathir_orm::Backend::Sqlite => "INTEGER PRIMARY KEY AUTOINCREMENT",
        };
        let roles_sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
                id {id_col}, \
                code VARCHAR(64) NOT NULL UNIQUE, \
                name VARCHAR(120) NOT NULL, \
                description TEXT, \
                is_system BOOLEAN NOT NULL DEFAULT FALSE\
            )",
            t.roles
        );
        let perms_sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
                id {id_col}, \
                code VARCHAR(120) NOT NULL UNIQUE, \
                module VARCHAR(80) NOT NULL DEFAULT 'general', \
                description TEXT\
            )",
            t.permissions
        );
        let rp_sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
                role_id BIGINT NOT NULL, \
                permission_id BIGINT NOT NULL, \
                PRIMARY KEY (role_id, permission_id)\
            )",
            t.role_permissions
        );
        let ur_sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
                user_id BIGINT NOT NULL, \
                role_id BIGINT NOT NULL, \
                scope_type VARCHAR(64) NOT NULL DEFAULT '', \
                scope_id VARCHAR(128) NOT NULL DEFAULT '', \
                PRIMARY KEY (user_id, role_id, scope_type, scope_id)\
            )",
            t.user_roles
        );
        let up_sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
                user_id BIGINT NOT NULL, \
                permission_id BIGINT NOT NULL, \
                is_deny BOOLEAN NOT NULL DEFAULT FALSE, \
                scope_type VARCHAR(64) NOT NULL DEFAULT '', \
                scope_id VARCHAR(128) NOT NULL DEFAULT '', \
                PRIMARY KEY (user_id, permission_id, scope_type, scope_id)\
            )",
            t.user_permissions
        );
        for sql in [
            roles_sql.as_str(),
            perms_sql.as_str(),
            rp_sql.as_str(),
            ur_sql.as_str(),
            up_sql.as_str(),
        ] {
            self.db
                .exec(sql, syathir_orm::params![])
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }

    pub async fn upsert_role(
        &self,
        code: &str,
        name: &str,
        description: Option<&str>,
        is_system: bool,
    ) -> syathir_core::Result<i64> {
        self.tables.validate()?;
        let backend = self.db.backend();
        let ph = |i: usize| syathir_orm::sql_placeholder(backend, i);
        let roles_tbl = &self.tables.roles;
        let desc = description.unwrap_or("").to_string();
        let p1 = ph(1);
        let p2 = ph(2);
        let p3 = ph(3);
        let p4 = ph(4);
        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {roles_tbl} (code, name, description, is_system) VALUES ({p1}, {p2}, {p3}, {p4}) \
                 ON DUPLICATE KEY UPDATE name = VALUES(name), description = VALUES(description), is_system = VALUES(is_system)"
            ),
            _ => format!(
                "INSERT INTO {roles_tbl} (code, name, description, is_system) VALUES ({p1}, {p2}, {p3}, {p4}) \
                 ON CONFLICT (code) DO UPDATE SET name = EXCLUDED.name, description = EXCLUDED.description, is_system = EXCLUDED.is_system"
            ),
        };
        self.db
            .exec(
                &sql,
                syathir_orm::params![code.to_string(), name.to_string(), desc, is_system],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let sel_sql = format!("SELECT id FROM {roles_tbl} WHERE code = {p1}");
        let row = self
            .db
            .query_one(&sel_sql, syathir_orm::params![code.to_string()])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?
            .ok_or_else(|| syathir_core::SyathirError::Database("Upserted role not found".into()))?;
        self.invalidate_all().await;
        Ok(row.i64_or("id", 0))
    }

    pub async fn list_roles(&self) -> syathir_core::Result<Vec<(i64, String, String, bool)>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT id, code, name, is_system FROM {} ORDER BY id ASC",
            self.tables.roles
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let id = r.i64("id")?;
                let code = r.str("code")?;
                let name = r.str("name").unwrap_or_default();
                let is_system = row_bool_flag(&r, "is_system");
                Some((id, code, name, is_system))
            })
            .collect())
    }

    pub async fn delete_role(&self, code: &str) -> syathir_core::Result<u64> {
        self.tables.validate()?;
        let t = &self.tables;
        let p1 = syathir_orm::sql_placeholder(self.db.backend(), 1);
        let sel_sql = format!("SELECT id, is_system FROM {} WHERE code = {p1}", t.roles);
        let row = self
            .db
            .query_one(&sel_sql, syathir_orm::params![code.to_string()])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let Some(row) = row else {
            return Ok(0);
        };
        if row_bool_flag(&row, "is_system") {
            return Err(syathir_core::SyathirError::Forbidden);
        }
        let role_id = row.i64_or("id", 0);
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_rp = format!("DELETE FROM {} WHERE role_id = {p1}", t.role_permissions);
        tx.exec(&del_rp, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_ur = format!("DELETE FROM {} WHERE role_id = {p1}", t.user_roles);
        tx.exec(&del_ur, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_r = format!("DELETE FROM {} WHERE id = {p1}", t.roles);
        let affected = tx
            .exec(&del_r, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        tx.commit()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(affected)
    }

    pub async fn upsert_permission(
        &self,
        code: &str,
        module: &str,
        description: Option<&str>,
    ) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {} (code, module, description) VALUES ({p1}, {p2}, {p3}) \
                 ON DUPLICATE KEY UPDATE module = VALUES(module), description = VALUES(description)",
                t.permissions
            ),
            _ => format!(
                "INSERT INTO {} (code, module, description) VALUES ({p1}, {p2}, {p3}) \
                 ON CONFLICT (code) DO UPDATE SET module = EXCLUDED.module, description = EXCLUDED.description",
                t.permissions
            ),
        };
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    code.to_string(),
                    module.to_string(),
                    description.unwrap_or("").to_string()
                ],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn list_permissions(&self) -> syathir_core::Result<Vec<(i64, String, String)>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT id, code, module FROM {} ORDER BY module ASC, id ASC",
            self.tables.permissions
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| Some((r.i64("id")?, r.str("code")?, r.str("module").unwrap_or_default())))
            .collect())
    }

    pub async fn list_permissions_detailed(
        &self,
    ) -> syathir_core::Result<Vec<(i64, String, String, String)>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT id, code, module, description FROM {} ORDER BY module ASC, code ASC",
            self.tables.permissions
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some((
                    r.i64("id")?,
                    r.str("code")?,
                    r.str("module").unwrap_or_default(),
                    r.str("description").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn list_user_roles(
        &self,
    ) -> syathir_core::Result<Vec<(i64, String, String, String)>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT ur.user_id, r.code AS role_code, ur.scope_type, ur.scope_id \
             FROM {} ur JOIN {} r ON r.id = ur.role_id ORDER BY ur.user_id ASC, r.code ASC",
            t.user_roles, t.roles
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                Some((
                    r.i64("user_id")?,
                    r.str("role_code")?,
                    r.str("scope_type").unwrap_or_default(),
                    r.str("scope_id").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn list_user_permissions(
        &self,
    ) -> syathir_core::Result<Vec<(i64, String, bool, String, String)>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT up.user_id, p.code AS perm_code, up.is_deny, up.scope_type, up.scope_id \
             FROM {} up JOIN {} p ON p.id = up.permission_id ORDER BY up.user_id ASC, p.code ASC",
            t.user_permissions, t.permissions
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows
            .into_iter()
            .filter_map(|r| {
                let deny = row_bool_flag(&r, "is_deny");
                Some((
                    r.i64("user_id")?,
                    r.str("perm_code")?,
                    deny,
                    r.str("scope_type").unwrap_or_default(),
                    r.str("scope_id").unwrap_or_default(),
                ))
            })
            .collect())
    }

    pub async fn role_code_by_id(&self, role_id: i64) -> syathir_core::Result<Option<String>> {
        self.tables.validate()?;
        let sql = format!(
            "SELECT code FROM {} WHERE id = {}",
            self.tables.roles,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        self.db
            .query_str(&sql, "code", syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    pub async fn role_code_by_user_id(&self, user_id: i64) -> syathir_core::Result<Option<String>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT r.code FROM {} u LEFT JOIN {} r ON r.id = u.{} WHERE u.{} = {}",
            t.users,
            t.roles,
            t.users_role_id_col,
            t.users_id_col,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        self.db
            .query_str(&sql, "code", syathir_orm::params![user_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    pub async fn load_role_permissions(&self, role_code: &str) -> syathir_core::Result<Vec<String>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT p.code FROM {} rp \
             JOIN {} r ON r.id = rp.role_id \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE r.code = {} ORDER BY p.id ASC",
            t.role_permissions,
            t.roles,
            t.permissions,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![role_code.to_string()])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(|r| r.str("code")).collect())
    }

    pub async fn get_role_permissions_by_id(&self, role_id: i64) -> syathir_core::Result<Vec<String>> {
        self.tables.validate()?;
        let t = &self.tables;
        let sql = format!(
            "SELECT p.code FROM {} rp \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE rp.role_id = {} ORDER BY p.id ASC",
            t.role_permissions,
            t.permissions,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(|r| r.str("code")).collect())
    }

    pub async fn set_role_permissions(&self, role_id: i64, codes: &[String]) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let tx = self
            .db
            .begin()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let del_sql = format!("DELETE FROM {} WHERE role_id = {p1}", t.role_permissions);
        tx.exec(&del_sql, syathir_orm::params![role_id])
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT IGNORE INTO {} (role_id, permission_id) \
                 SELECT {p1}, id FROM {} WHERE code = {p2}",
                t.role_permissions, t.permissions
            ),
            _ => format!(
                "INSERT INTO {} (role_id, permission_id) \
                 SELECT {p1}, id FROM {} WHERE code = {p2} ON CONFLICT DO NOTHING",
                t.role_permissions, t.permissions
            ),
        };
        for code in codes {
            tx.exec(&sql, syathir_orm::params![role_id, code.clone()])
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        tx.commit()
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        self.invalidate_all().await;
        Ok(())
    }

    pub async fn delete_role_permissions(&self, role_id: i64) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let sql = format!(
            "DELETE FROM {} WHERE role_id = {}",
            self.tables.role_permissions,
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        self.db
            .exec(&sql, syathir_orm::params![role_id])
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
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let p4 = syathir_orm::sql_placeholder(backend, 4);
        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT IGNORE INTO {} (user_id, role_id, scope_type, scope_id) \
                 SELECT {p1}, id, {p2}, {p3} FROM {} WHERE code = {p4}",
                t.user_roles, t.roles
            ),
            _ => format!(
                "INSERT INTO {} (user_id, role_id, scope_type, scope_id) \
                 SELECT {p1}, id, {p2}, {p3} FROM {} WHERE code = {p4} ON CONFLICT DO NOTHING",
                t.user_roles, t.roles
            ),
        };
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    role_code.to_string()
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
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let p4 = syathir_orm::sql_placeholder(backend, 4);
        let sql = format!(
            "DELETE FROM {} WHERE user_id = {p1} AND scope_type = {p2} AND scope_id = {p3} \
             AND role_id IN (SELECT id FROM {} WHERE code = {p4})",
            t.user_roles, t.roles
        );
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
                    scope_type.to_string(),
                    scope_id.to_string(),
                    role_code.to_string()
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
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let p4 = syathir_orm::sql_placeholder(backend, 4);
        let p5 = syathir_orm::sql_placeholder(backend, 5);
        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {} (user_id, permission_id, is_deny, scope_type, scope_id) \
                 SELECT {p1}, id, {p2}, {p3}, {p4} FROM {} WHERE code = {p5} \
                 ON DUPLICATE KEY UPDATE is_deny = VALUES(is_deny)",
                t.user_permissions, t.permissions
            ),
            _ => format!(
                "INSERT INTO {} (user_id, permission_id, is_deny, scope_type, scope_id) \
                 SELECT {p1}, id, {p2}, {p3}, {p4} FROM {} WHERE code = {p5} \
                 ON CONFLICT (user_id, permission_id, scope_type, scope_id) DO UPDATE SET is_deny = EXCLUDED.is_deny",
                t.user_permissions, t.permissions
            ),
        };
        self.db
            .exec(
                &sql,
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
        self.tables.validate()?;
        let t = &self.tables;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let p4 = syathir_orm::sql_placeholder(backend, 4);
        let sql = format!(
            "DELETE FROM {} WHERE user_id = {p1} AND scope_type = {p2} AND scope_id = {p3} \
             AND permission_id IN (SELECT id FROM {} WHERE code = {p4})",
            t.user_permissions, t.permissions
        );
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    user_id,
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

    pub async fn effective_user_permissions(
        &self,
        user_id: i64,
        scope: Option<(&str, &str)>,
    ) -> syathir_core::Result<EffectivePermissions> {
        self.tables.validate()?;
        let t = &self.tables;
        let cache_key = (
            user_id,
            scope.map(|(st, si)| (st.to_string(), si.to_string())),
        );
        let version_stamp = self.current_version_stamp(user_id).await;
        if !self.cache_ttl.is_zero() {
            let guard = self.cache.read().await;
            if let Some(entry) = guard.get(&cache_key) {
                if std::time::Instant::now() < entry.expires_at
                    && entry.version_stamp == version_stamp
                {
                    return Ok(entry.value.clone());
                }
            }
        }

        let (st, si) = scope.unwrap_or(("", ""));
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let role_sql = format!(
            "SELECT DISTINCT r.code FROM {} ur \
             JOIN {} r ON r.id = ur.role_id \
             WHERE ur.user_id = {p1} \
             AND ((ur.scope_type = '' AND ur.scope_id = '') OR (ur.scope_type = {p2} AND ur.scope_id = {p3}))",
            t.user_roles, t.roles
        );
        let role_rows = self
            .db
            .query_all(
                &role_sql,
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

        let rp_sql = format!(
            "SELECT DISTINCT p.code FROM {} ur \
             JOIN {} rp ON rp.role_id = ur.role_id \
             JOIN {} p ON p.id = rp.permission_id \
             WHERE ur.user_id = {p1} \
             AND ((ur.scope_type = '' AND ur.scope_id = '') OR (ur.scope_type = {p2} AND ur.scope_id = {p3}))",
            t.user_roles, t.role_permissions, t.permissions
        );
        let rp_rows = self
            .db
            .query_all(
                &rp_sql,
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        let mut perms: Vec<String> = rp_rows.iter().filter_map(|r| r.str("code")).collect();

        if let Ok(Some(primary_code)) = self.role_code_by_user_id(user_id).await {
            if !primary_code.is_empty() {
                if !roles.contains(&primary_code) {
                    roles.push(primary_code.clone());
                }
                if let Ok(role_perms) = self.load_role_permissions(&primary_code).await {
                    for p in role_perms {
                        if !perms.contains(&p) {
                            perms.push(p);
                        }
                    }
                }
            }
        }

        let up_sql = format!(
            "SELECT p.code, up.is_deny FROM {} up \
             JOIN {} p ON p.id = up.permission_id \
             WHERE up.user_id = {p1} \
             AND ((up.scope_type = '' AND up.scope_id = '') OR (up.scope_type = {p2} AND up.scope_id = {p3}))",
            t.user_permissions, t.permissions
        );
        let up_rows = self
            .db
            .query_all(
                &up_sql,
                syathir_orm::params![user_id, st.to_string(), si.to_string()],
            )
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        for row in up_rows {
            if let Some(code) = row.str("code") {
                let deny = row_bool_flag(&row, "is_deny");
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
            let mut cache = self.cache.write().await;
            if cache.len() >= self.cache_max_entries {
                let now = std::time::Instant::now();
                cache.retain(|_, v| v.expires_at > now);
                if cache.len() >= self.cache_max_entries {
                    cache.clear();
                }
            }
            cache.insert(
                cache_key,
                CachedEffective {
                    value: result.clone(),
                    expires_at: std::time::Instant::now() + self.cache_ttl,
                    version_stamp,
                },
            );
        }
        Ok(result)
    }

    pub async fn effective_for_scopes(
        &self,
        user_id: i64,
        scopes: &[(&str, &str)],
    ) -> syathir_core::Result<EffectivePermissions> {
        if scopes.is_empty() {
            return self.effective_user_permissions(user_id, None).await;
        }
        let mut combined = EffectivePermissions::default();
        for &(k, v) in scopes {
            let eff = self.effective_user_permissions(user_id, Some((k, v))).await?;
            for r in eff.roles {
                if !combined.roles.contains(&r) {
                    combined.roles.push(r);
                }
            }
            for p in eff.permissions {
                if !combined.permissions.contains(&p) {
                    combined.permissions.push(p);
                }
            }
        }
        Ok(combined)
    }

    pub async fn seed_permissions(&self, defs: &[(&str, &str, &str)]) -> syathir_core::Result<()> {
        self.tables.validate()?;
        let perms_tbl = &self.tables.permissions;
        let backend = self.db.backend();
        let p1 = syathir_orm::sql_placeholder(backend, 1);
        let p2 = syathir_orm::sql_placeholder(backend, 2);
        let p3 = syathir_orm::sql_placeholder(backend, 3);
        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT IGNORE INTO {perms_tbl} (code, module, description) VALUES ({p1}, {p2}, {p3})"
            ),
            _ => format!(
                "INSERT INTO {perms_tbl} (code, module, description) VALUES ({p1}, {p2}, {p3}) ON CONFLICT (code) DO NOTHING"
            ),
        };
        for (code, module, description) in defs {
            self.db
                .exec(
                    &sql,
                    syathir_orm::params![
                        (*code).to_string(),
                        (*module).to_string(),
                        (*description).to_string()
                    ],
                )
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        self.invalidate_all().await;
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
                inverted: false,
            }]
        );

        let sales_rules = policy.export_casl_rules("SALES", &["menu:sales", "sales:write", "!sales:delete"]);
        assert!(sales_rules.contains(&CaslRule {
            action: "read".into(),
            subject: "sales".into(),
            inverted: false,
        }));
        assert!(sales_rules.contains(&CaslRule {
            action: "create".into(),
            subject: "sales".into(),
            inverted: false,
        }));
        assert!(sales_rules.contains(&CaslRule {
            action: "delete".into(),
            subject: "sales".into(),
            inverted: true,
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

        let rule = AbacRule::for_permission("orders:approve")
            .with_max_numeric("threshold", 50_000_000.0)
            .with_allowed_values("group", ["ops", "finance"]);
        let ok_ctx = AbacContext::new()
            .with_user_id(7)
            .with_owner_id(9)
            .with_str_attr("group", "ops")
            .with_num_attr("threshold", 10_000_000.0);
        let too_high_ctx = ok_ctx.clone().with_num_attr("threshold", 90_000_000.0);
        assert!(policy.allows_abac(&["MANAGER"], &["orders:approve"], "orders:approve", std::slice::from_ref(&rule), &ok_ctx));
        assert!(!policy.allows_abac(&["MANAGER"], &["orders:approve"], "orders:approve", &[rule], &too_high_ctx));
    }

    #[test]
    fn test_custom_casl_mapping_config() {
        let policy = RbacPolicy::default();
        let cfg = CaslMappingConfig {
            read_prefixes: vec!["nav:".to_string()],
            read_action: "view".to_string(),
            write_suffix: "manage".to_string(),
            write_actions: vec!["add".to_string(), "modify".to_string()],
            super_action: "admin".to_string(),
            super_subject: "everything".to_string(),
        };
        let rules = policy.export_casl_rules_with("USER", &["nav:reports", "reports:manage"], &cfg);
        assert!(rules.contains(&CaslRule { action: "view".into(), subject: "reports".into(), inverted: false }));
        assert!(rules.contains(&CaslRule { action: "add".into(), subject: "reports".into(), inverted: false }));
        assert!(rules.contains(&CaslRule { action: "modify".into(), subject: "reports".into(), inverted: false }));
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

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn test_database_rbac_custom_table_names() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let tables = RbacTables {
            roles: "acl_roles".to_string(),
            permissions: "acl_perms".to_string(),
            role_permissions: "acl_role_perms".to_string(),
            user_roles: "acl_user_roles".to_string(),
            user_permissions: "acl_user_perms".to_string(),
            users: "accounts".to_string(),
            users_id_col: "id".to_string(),
            users_role_id_col: "primary_role_id".to_string(),
        };
        let store = DatabaseRbacStore::from_db(&db).with_tables(tables);
        store.ensure_tables().await.unwrap();
        let rid = store.upsert_role("EDITOR", "Editor", None, false).await.unwrap();
        store.seed_permissions(&[("posts:read", "posts", "Read posts")]).await.unwrap();
        store.set_role_permissions(rid, &["posts:read".into()]).await.unwrap();
        store.assign_role(7, "EDITOR").await.unwrap();
        let eff = store.effective_user_permissions(7, None).await.unwrap();
        assert!(eff.roles.contains(&"EDITOR".to_string()));
        assert!(eff.permissions.contains(&"posts:read".to_string()));
    }
}
