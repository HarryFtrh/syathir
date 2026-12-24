use super::*;

#[cfg(feature = "database")]
#[derive(Clone)]
struct CachedEffective {
    value: EffectivePermissions,
    expires_at: std::time::Instant,
    version_stamp: (u64, u64, u64),
}

#[cfg(feature = "database")]
type EffectiveCache = std::collections::HashMap<(i64, Option<(String, String)>), CachedEffective>;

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
            role_permissions: syathir_core::env_or(
                "RBAC_ROLE_PERMISSIONS_TABLE",
                "role_permissions",
            ),
            user_roles: syathir_core::env_or("RBAC_USER_ROLES_TABLE", "user_roles"),
            user_permissions: syathir_core::env_or(
                "RBAC_USER_PERMISSIONS_TABLE",
                "user_permissions",
            ),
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
    local_generation: std::sync::Arc<std::sync::atomic::AtomicU64>,
    cache_ttl: std::time::Duration,
    cache_max_entries: usize,
    #[cfg(feature = "redis")]
    redis: Option<syathir_redis::SharedRedisConn>,
    #[cfg(feature = "redis")]
    redis_prefix: String,
}

#[cfg(feature = "database")]
impl DatabaseRbacStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        let cache_ttl_secs = syathir_core::env_parse("AUTH_RBAC_CACHE_TTL_SECS", 60u64)
            .unwrap_or(60)
            .max(1);
        let cache_max_entries = syathir_core::env_parse(
            "AUTH_RBAC_CACHE_MAX_ENTRIES",
            DEFAULT_RBAC_CACHE_MAX_ENTRIES,
        )
        .unwrap_or(DEFAULT_RBAC_CACHE_MAX_ENTRIES)
        .max(1);
        Self {
            db: db.clone(),
            tables: RbacTables::default(),
            cache: std::sync::Arc::new(tokio::sync::RwLock::new(std::collections::HashMap::new())),
            local_generation: std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0)),
            cache_ttl: std::time::Duration::from_secs(cache_ttl_secs),
            cache_max_entries,
            #[cfg(feature = "redis")]
            redis: None,
            #[cfg(feature = "redis")]
            redis_prefix: syathir_core::env_or("AUTH_RBAC_REDIS_PREFIX", "syathir:rbac"),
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
        let client = redis::Client::open(redis_url).map_err(|e| {
            syathir_core::SyathirError::Config(format!("Invalid Redis RBAC URL: {e}"))
        })?;
        self.redis = Some(syathir_redis::SharedRedisConn::new(client));
        Ok(self)
    }

    #[cfg(feature = "redis")]
    pub fn with_redis_client(mut self, client: redis::Client) -> Self {
        self.redis = Some(syathir_redis::SharedRedisConn::new(client));
        self
    }

    async fn current_version_stamp(&self, user_id: i64) -> Option<(u64, u64, u64)> {
        let local_gen = self
            .local_generation
            .load(std::sync::atomic::Ordering::Acquire);
        #[cfg(feature = "redis")]
        if let Some(ref redis) = self.redis {
            if let Ok(mut conn) = redis.get().await {
                let gkey = format!("{}:v:global", self.redis_prefix);
                let ukey = format!("{}:v:user:{user_id}", self.redis_prefix);
                let res: std::result::Result<(Option<u64>, Option<u64>), _> = redis::cmd("MGET")
                    .arg(&gkey)
                    .arg(&ukey)
                    .query_async(&mut conn)
                    .await;
                match res {
                    Ok((gv, uv)) => {
                        return Some((gv.unwrap_or(0), uv.unwrap_or(0), local_gen));
                    }
                    Err(_) => {
                        redis.invalidate().await;
                        // Return None so local cache is bypassed and never populated on Redis outage
                        return None;
                    }
                }
            }
            return None;
        }
        let _ = user_id;
        Some((0, 0, local_gen))
    }

    async fn bump_global_version(&self) {
        #[cfg(feature = "redis")]
        if let Some(ref redis) = self.redis {
            if let Ok(mut conn) = redis.get().await {
                let gkey = format!("{}:v:global", self.redis_prefix);
                if let Err(e) = redis::cmd("INCR")
                    .arg(&gkey)
                    .query_async::<u64>(&mut conn)
                    .await
                {
                    redis.invalidate().await;
                    tracing::warn!(error = %e, "Failed to bump global RBAC cache version in Redis");
                }
            }
        }
    }

    async fn bump_user_version(&self, user_id: i64) {
        #[cfg(feature = "redis")]
        if let Some(ref redis) = self.redis {
            if let Ok(mut conn) = redis.get().await {
                let ukey = format!("{}:v:user:{user_id}", self.redis_prefix);
                if let Err(e) = redis::cmd("INCR")
                    .arg(&ukey)
                    .query_async::<u64>(&mut conn)
                    .await
                {
                    redis.invalidate().await;
                    tracing::warn!(user_id, error = %e, "Failed to bump user RBAC cache version in Redis");
                }
            }
        }
        let _ = user_id;
    }

    pub async fn invalidate_all(&self) {
        self.local_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.cache.write().await.clear();
        self.bump_global_version().await;
    }

    pub async fn invalidate_user(&self, user_id: i64) {
        self.local_generation
            .fetch_add(1, std::sync::atomic::Ordering::AcqRel);
        self.cache
            .write()
            .await
            .retain(|(uid, _), _| *uid != user_id);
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
            .ok_or_else(|| {
                syathir_core::SyathirError::Database("Upserted role not found".into())
            })?;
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
            .filter_map(|r| {
                Some((
                    r.i64("id")?,
                    r.str("code")?,
                    r.str("module").unwrap_or_default(),
                ))
            })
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

    pub async fn load_role_permissions(
        &self,
        role_code: &str,
    ) -> syathir_core::Result<Vec<String>> {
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

    pub async fn get_role_permissions_by_id(
        &self,
        role_id: i64,
    ) -> syathir_core::Result<Vec<String>> {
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

    pub async fn set_role_permissions(
        &self,
        role_id: i64,
        codes: &[String],
    ) -> syathir_core::Result<()> {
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

        let upsert_perm_sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT IGNORE INTO {} (code, module, description) VALUES ({p1}, {p2}, '')",
                t.permissions
            ),
            _ => format!(
                "INSERT INTO {} (code, module, description) VALUES ({p1}, {p2}, '') ON CONFLICT (code) DO NOTHING",
                t.permissions
            ),
        };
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
            let module = code
                .trim_start_matches('!')
                .split('.')
                .next()
                .unwrap_or("general")
                .to_string();
            tx.exec(&upsert_perm_sql, syathir_orm::params![code.clone(), module])
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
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
        if let Some(stamp) = version_stamp {
            if !self.cache_ttl.is_zero() {
                let guard = self.cache.read().await;
                if let Some(entry) = guard.get(&cache_key) {
                    if std::time::Instant::now() < entry.expires_at && entry.version_stamp == stamp
                    {
                        return Ok(entry.value.clone());
                    }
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
        if let Some(stamp) = version_stamp {
            if !self.cache_ttl.is_zero() {
                let mut cache = self.cache.write().await;
                let current_local = self
                    .local_generation
                    .load(std::sync::atomic::Ordering::Acquire);
                if current_local == stamp.2 {
                    if cache.len() >= self.cache_max_entries {
                        let now = std::time::Instant::now();
                        cache.retain(|_, v| v.expires_at > now);
                        if cache.len() >= self.cache_max_entries {
                            cache.clear();
                        }
                    }
                    let now = std::time::Instant::now();
                    if let Some(expires_at) = now.checked_add(self.cache_ttl) {
                        cache.insert(
                            cache_key,
                            CachedEffective {
                                value: result.clone(),
                                expires_at,
                                version_stamp: stamp,
                            },
                        );
                    }
                }
            }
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
            let eff = self
                .effective_user_permissions(user_id, Some((k, v)))
                .await?;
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
