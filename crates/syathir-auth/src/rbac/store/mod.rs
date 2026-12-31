use super::*;

#[cfg(feature = "database")]
mod mutations;
#[cfg(feature = "database")]
mod queries;

#[cfg(feature = "database")]
#[derive(Clone)]
struct CachedEffective {
    value: EffectivePermissions,
    expires_at: std::time::Instant,
    version_stamp: (u64, u64, u64),
}

#[cfg(feature = "database")]
type EffectiveCache = std::collections::HashMap<(i64, Option<(String, String)>), CachedEffective>;

/// `RbacTables` type for store.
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

/// Storage or driver implementation `DatabaseRbacStore` for store.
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
            let gkey = format!("{}:v:global", self.redis_prefix);
            let ukey = format!("{}:v:user:{user_id}", self.redis_prefix);
            let res: std::result::Result<(Option<u64>, Option<u64>), _> = redis
                .exec_with_retry(|mut conn| {
                    let gkey = gkey.clone();
                    let ukey = ukey.clone();
                    async move {
                        redis::cmd("MGET")
                            .arg(&gkey)
                            .arg(&ukey)
                            .query_async(&mut conn)
                            .await
                    }
                })
                .await;
            return match res {
                Ok((gv, uv)) => Some((gv.unwrap_or(0), uv.unwrap_or(0), local_gen)),
                // Return None so local cache is bypassed and never populated on Redis outage
                Err(_) => None,
            };
        }
        let _ = user_id;
        Some((0, 0, local_gen))
    }

    async fn bump_global_version(&self) {
        #[cfg(feature = "redis")]
        if let Some(ref redis) = self.redis {
            let gkey = format!("{}:v:global", self.redis_prefix);
            if let Err(e) = redis
                .exec_with_retry(|mut conn| {
                    let gkey = gkey.clone();
                    async move {
                        redis::cmd("INCR")
                            .arg(&gkey)
                            .query_async::<u64>(&mut conn)
                            .await
                    }
                })
                .await
            {
                tracing::warn!(error = %e, "Failed to bump global RBAC cache version in Redis");
            }
        }
    }

    async fn bump_user_version(&self, user_id: i64) {
        #[cfg(feature = "redis")]
        if let Some(ref redis) = self.redis {
            let ukey = format!("{}:v:user:{user_id}", self.redis_prefix);
            if let Err(e) = redis
                .exec_with_retry(|mut conn| {
                    let ukey = ukey.clone();
                    async move {
                        redis::cmd("INCR")
                            .arg(&ukey)
                            .query_async::<u64>(&mut conn)
                            .await
                    }
                })
                .await
            {
                tracing::warn!(user_id, error = %e, "Failed to bump user RBAC cache version in Redis");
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
        let ur_sql = if self.db.backend() == syathir_orm::Backend::MySql {
            format!(
                "CREATE TABLE IF NOT EXISTS {} (\
                    user_id BIGINT NOT NULL, \
                    role_id BIGINT NOT NULL, \
                    scope_type VARCHAR(64) NOT NULL DEFAULT '', \
                    scope_id VARCHAR(128) NOT NULL DEFAULT '', \
                    PRIMARY KEY (user_id, role_id, scope_type, scope_id), \
                    INDEX idx_{}_role_id (role_id)\
                )",
                t.user_roles, t.user_roles
            )
        } else {
            format!(
                "CREATE TABLE IF NOT EXISTS {} (\
                    user_id BIGINT NOT NULL, \
                    role_id BIGINT NOT NULL, \
                    scope_type VARCHAR(64) NOT NULL DEFAULT '', \
                    scope_id VARCHAR(128) NOT NULL DEFAULT '', \
                    PRIMARY KEY (user_id, role_id, scope_type, scope_id)\
                )",
                t.user_roles
            )
        };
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
        if self.db.backend() != syathir_orm::Backend::MySql {
            let ur_idx_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{}_role_id ON {} (role_id)",
                t.user_roles, t.user_roles
            );
            self.db
                .exec(&ur_idx_sql, syathir_orm::params![])
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        Ok(())
    }
}
