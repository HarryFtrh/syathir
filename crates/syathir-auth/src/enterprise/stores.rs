use super::*;

#[cfg(feature = "database")]
pub const DEFAULT_DEVICE_SESSIONS_TABLE: &str = "auth_device_sessions";

/// Storage or driver implementation `DatabaseSessionRegistryStore` for stores.
#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseSessionRegistryStore {
    db: syathir_orm::Db,
    table_name: String,
}

#[cfg(feature = "database")]
impl DatabaseSessionRegistryStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            table_name: DEFAULT_DEVICE_SESSIONS_TABLE.to_string(),
        }
    }

    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db: syathir_orm::Db { conn: db },
            table_name: DEFAULT_DEVICE_SESSIONS_TABLE.to_string(),
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let sql = if backend == syathir_orm::Backend::MySql {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (\
                    session_id VARCHAR(128) PRIMARY KEY, \
                    user_id BIGINT NOT NULL, \
                    ip_address TEXT, \
                    user_agent TEXT, \
                    scopes_json TEXT NOT NULL, \
                    created_at_ms BIGINT NOT NULL, \
                    last_used_at_ms BIGINT NOT NULL, \
                    expires_at_ms BIGINT, \
                    revoked_at_ms BIGINT, \
                    refresh_family_id VARCHAR(128), \
                    INDEX idx_{table}_user_exp (user_id, expires_at_ms), \
                    INDEX idx_{table}_expires (expires_at_ms)\
                )"
            )
        } else {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (\
                    session_id VARCHAR(128) PRIMARY KEY, \
                    user_id BIGINT NOT NULL, \
                    ip_address TEXT, \
                    user_agent TEXT, \
                    scopes_json TEXT NOT NULL DEFAULT '[]', \
                    created_at_ms BIGINT NOT NULL, \
                    last_used_at_ms BIGINT NOT NULL, \
                    expires_at_ms BIGINT, \
                    revoked_at_ms BIGINT, \
                    refresh_family_id VARCHAR(128)\
                )"
            )
        };
        self.db
            .exec(&sql, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table}: {e}")))?;
        let probe_sql = format!("SELECT revoked_at_ms FROM {table} WHERE 1 = 0");
        if self
            .db
            .query_one(&probe_sql, syathir_orm::params![])
            .await
            .is_err()
        {
            let alter_sql = match backend {
                syathir_orm::Backend::Postgres => {
                    format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS revoked_at_ms BIGINT")
                }
                _ => format!("ALTER TABLE {table} ADD COLUMN revoked_at_ms BIGINT"),
            };
            let _ = self.db.exec(&alter_sql, syathir_orm::params![]).await;
        }
        let probe_fam = format!("SELECT refresh_family_id FROM {table} WHERE 1 = 0");
        if self
            .db
            .query_one(&probe_fam, syathir_orm::params![])
            .await
            .is_err()
        {
            let alter_fam = match backend {
                syathir_orm::Backend::Postgres => {
                    format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS refresh_family_id VARCHAR(128)")
                }
                _ => format!("ALTER TABLE {table} ADD COLUMN refresh_family_id VARCHAR(128)"),
            };
            let _ = self.db.exec(&alter_fam, syathir_orm::params![]).await;
        }

        if backend != syathir_orm::Backend::MySql {
            let idx_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_user_exp ON {table} (user_id, expires_at_ms)"
            );
            self.db
                .exec(&idx_sql, syathir_orm::params![])
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create index on {table}: {e}"))
                })?;
            let exp_idx_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_expires ON {table} (expires_at_ms)"
            );
            self.db
                .exec(&exp_idx_sql, syathir_orm::params![])
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create index on {table}: {e}"))
                })?;
        }
        Ok(())
    }

    fn row_to_session(row: &syathir_orm::Row) -> Option<DeviceSession> {
        use syathir_orm::RowExt;
        let session_id = row.str("session_id")?;
        let user_id = row.i64("user_id")?;
        let ip_address = row.str("ip_address").filter(|s| !s.is_empty());
        let user_agent = row.str("user_agent").filter(|s| !s.is_empty());
        let scopes: Vec<String> = row
            .str("scopes_json")
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let created_ms = row.i64_or("created_at_ms", 0);
        let last_used_ms = row.i64_or("last_used_at_ms", created_ms);
        let expires_at = row
            .i64("expires_at_ms")
            .filter(|&ms| ms > 0)
            .and_then(chrono::DateTime::from_timestamp_millis);
        let refresh_family_id = row.str("refresh_family_id").filter(|s| !s.is_empty());
        Some(DeviceSession {
            session_id,
            user_id,
            ip_address,
            user_agent,
            scopes,
            created_at: chrono::DateTime::from_timestamp_millis(created_ms)
                .unwrap_or_else(chrono::Utc::now),
            last_used_at: chrono::DateTime::from_timestamp_millis(last_used_ms)
                .unwrap_or_else(chrono::Utc::now),
            expires_at,
            refresh_family_id,
        })
    }
}

#[cfg(feature = "database")]
#[async_trait]
impl SessionRegistryStore for DatabaseSessionRegistryStore {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let scopes_json = serde_json::to_string(&session.scopes).unwrap_or_else(|_| "[]".into());
        let created_ms = session.created_at.timestamp_millis();
        let last_used_ms = session.last_used_at.timestamp_millis();
        let expires_ms: Option<i64> = session.expires_at.map(|dt| dt.timestamp_millis());

        let backend = self.db.backend();
        let raw_sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {table} (session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms, refresh_family_id, revoked_at_ms) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL) \
                 ON DUPLICATE KEY UPDATE ip_address = IF(revoked_at_ms IS NULL, VALUES(ip_address), ip_address), user_agent = IF(revoked_at_ms IS NULL, VALUES(user_agent), user_agent), scopes_json = IF(revoked_at_ms IS NULL, VALUES(scopes_json), scopes_json), last_used_at_ms = IF(revoked_at_ms IS NULL, VALUES(last_used_at_ms), last_used_at_ms), expires_at_ms = IF(revoked_at_ms IS NULL, VALUES(expires_at_ms), expires_at_ms), refresh_family_id = IF(revoked_at_ms IS NULL, COALESCE(VALUES(refresh_family_id), refresh_family_id), refresh_family_id)"
            ),
            _ => format!(
                "INSERT INTO {table} (session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms, refresh_family_id, revoked_at_ms) \
                 VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, NULL) \
                 ON CONFLICT (session_id) DO UPDATE SET ip_address = EXCLUDED.ip_address, user_agent = EXCLUDED.user_agent, scopes_json = EXCLUDED.scopes_json, last_used_at_ms = EXCLUDED.last_used_at_ms, expires_at_ms = EXCLUDED.expires_at_ms, refresh_family_id = COALESCE(EXCLUDED.refresh_family_id, {table}.refresh_family_id) WHERE {table}.revoked_at_ms IS NULL"
            ),
        };
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    session.session_id.as_str(),
                    session.user_id,
                    session.ip_address.as_deref().unwrap_or_default(),
                    session.user_agent.as_deref().unwrap_or_default(),
                    scopes_json,
                    created_ms,
                    last_used_ms,
                    expires_ms,
                    session.refresh_family_id.as_deref(),
                ],
            )
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(session)
    }

    async fn touch_session(&self, session_id: &str) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let raw = format!(
            "UPDATE {table} SET last_used_at_ms = ? WHERE session_id = ? AND revoked_at_ms IS NULL AND (expires_at_ms IS NULL OR expires_at_ms > ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, session_id, now_ms])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    async fn get_session(&self, session_id: &str) -> Result<Option<DeviceSession>> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let raw = format!(
            "SELECT session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms, refresh_family_id \
             FROM {table} WHERE session_id = ? AND revoked_at_ms IS NULL AND (expires_at_ms IS NULL OR expires_at_ms > ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let row = self
            .db
            .query_one(&sql, syathir_orm::params![session_id, now_ms])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(row.as_ref().and_then(Self::row_to_session))
    }

    async fn attach_refresh_family(&self, session_id: &str, family_id: &str) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let raw = format!(
            "UPDATE {table} SET refresh_family_id = ? WHERE session_id = ? AND revoked_at_ms IS NULL"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![family_id, session_id])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let raw = format!(
            "SELECT session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms, refresh_family_id \
             FROM {table} WHERE user_id = ? AND revoked_at_ms IS NULL AND (expires_at_ms IS NULL OR expires_at_ms > ?) ORDER BY last_used_at_ms DESC"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let rows = self
            .db
            .query_all(&sql, syathir_orm::params![user_id, now_ms])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(rows.iter().filter_map(Self::row_to_session).collect())
    }

    async fn revoke_session(&self, session_id: &str) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let raw = format!(
            "UPDATE {table} SET revoked_at_ms = ? WHERE session_id = ? AND revoked_at_ms IS NULL"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, session_id])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let raw = format!(
            "UPDATE {table} SET revoked_at_ms = ? WHERE user_id = ? AND session_id <> ? AND revoked_at_ms IS NULL"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, user_id, keep_session_id])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected as usize)
    }

    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let raw = format!(
            "UPDATE {table} SET revoked_at_ms = ? WHERE user_id = ? AND revoked_at_ms IS NULL"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, user_id])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected as usize)
    }

    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        use syathir_orm::RowExt;
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let sql = format!(
            "SELECT revoked_at_ms FROM {table} WHERE session_id = {}",
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let Some(row) = self
            .db
            .query_one(&sql, syathir_orm::params![session_id])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?
        else {
            return Ok(false);
        };
        Ok(row.i64("revoked_at_ms").is_some_and(|v| v > 0))
    }

    async fn prune_expired(&self) -> Result<usize> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let now_ms = chrono::Utc::now().timestamp_millis();
        let sql = format!(
            "DELETE FROM {table} WHERE expires_at_ms IS NOT NULL AND expires_at_ms <= {}",
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected as usize)
    }
}

/// Storage or driver implementation `RedisSessionRegistryStore` for stores.
#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisSessionRegistryStore {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
    default_ttl_secs: u64,
}

#[cfg(feature = "redis")]
impl RedisSessionRegistryStore {
    pub fn from_url(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url).map_err(|e| {
            SyathirError::Config(format!("Invalid Redis session registry URL: {e}"))
        })?;
        Ok(Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix: "syathir:sess_reg".to_string(),
            default_ttl_secs: syathir_core::config::AuthConfig::from_env()
                .token_ttl_secs
                .unwrap_or(syathir_core::DEFAULT_TOKEN_TTL_SECS),
        })
    }

    async fn with_redis_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = std::result::Result<T, redis::RedisError>>,
    {
        self.conn
            .exec_with_retry(op)
            .await
            .map_err(|e| SyathirError::Database(format!("{context}: {e}")))
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_default_ttl_secs(mut self, ttl_secs: u64) -> Self {
        self.default_ttl_secs = ttl_secs.max(1);
        self
    }

    fn hash_tag(session_id: &str) -> String {
        let tag: String = session_id
            .chars()
            .filter(|&c| c != '{' && c != '}')
            .collect();
        if tag.is_empty() {
            "_".to_string()
        } else {
            tag
        }
    }

    fn sess_key(&self, session_id: &str) -> String {
        let tag = Self::hash_tag(session_id);
        format!("{}:{{{tag}}}:s:{session_id}", self.prefix)
    }

    fn rev_key(&self, session_id: &str) -> String {
        let tag = Self::hash_tag(session_id);
        format!("{}:{{{tag}}}:rev:{session_id}", self.prefix)
    }

    fn user_key(&self, user_id: i64) -> String {
        format!("{}:u:{user_id}", self.prefix)
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl SessionRegistryStore for RedisSessionRegistryStore {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession> {
        let ttl_secs = session.expires_at.map_or(self.default_ttl_secs, |exp| {
            (exp.timestamp() - chrono::Utc::now().timestamp()).max(1) as u64
        });
        let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
        let payload = serde_json::to_string(&session)
            .map_err(|e| SyathirError::Internal(format!("Serialize session error: {e}")))?;
        let sk = self.sess_key(&session.session_id);
        let uk = self.user_key(session.user_id);
        let sk_ref = sk.as_str();
        let uk_ref = uk.as_str();
        let payload_ref = payload.as_str();
        let session_id = session.session_id.as_str();
        let prefix_ref = self.prefix.as_str();
        self.with_redis_retry("Redis session register error", |mut conn| async move {
            let _: () = redis::pipe()
                .set_ex(sk_ref, payload_ref, ttl_secs)
                .sadd(uk_ref, session_id)
                .query_async(&mut conn)
                .await?;
            let current_ttl: i64 = redis::cmd("TTL")
                .arg(uk_ref)
                .query_async(&mut conn)
                .await
                .unwrap_or(-1);
            if current_ttl < ttl_i64 {
                let _: () = redis::cmd("EXPIRE")
                    .arg(uk_ref)
                    .arg(ttl_i64)
                    .query_async(&mut conn)
                    .await
                    .unwrap_or(());
            }
            let card: usize = redis::cmd("SCARD")
                .arg(uk_ref)
                .query_async(&mut conn)
                .await
                .unwrap_or(0);
            if card > 32 {
                if let Ok(members) = redis::cmd("SMEMBERS")
                    .arg(uk_ref)
                    .query_async::<Vec<String>>(&mut conn)
                    .await
                {
                    if !members.is_empty() {
                        let mut pipe = redis::pipe();
                        for m in &members {
                            let tag = Self::hash_tag(m);
                            pipe.cmd("EXISTS")
                                .arg(format!("{prefix_ref}:{{{tag}}}:s:{m}"));
                        }
                        if let Ok(flags) = pipe.query_async::<Vec<i64>>(&mut conn).await {
                            let stale: Vec<String> = members
                                .into_iter()
                                .zip(flags)
                                .filter_map(|(m, exists)| (exists == 0).then_some(m))
                                .collect();
                            if !stale.is_empty() {
                                let _: () = redis::cmd("SREM")
                                    .arg(uk_ref)
                                    .arg(&stale)
                                    .query_async(&mut conn)
                                    .await
                                    .unwrap_or(());
                            }
                        }
                    }
                }
            }
            Ok(())
        })
        .await?;
        Ok(session)
    }

    async fn touch_session(&self, session_id: &str) -> Result<bool> {
        let sk = self.sess_key(session_id);
        let rev_key = self.rev_key(session_id);
        let sk_ref = sk.as_str();
        let rev_key_ref = rev_key.as_str();
        let (is_rev, raw): (i64, Option<String>) = self
            .with_redis_retry("Redis session get error", |mut conn| async move {
                let is_rev: i64 = redis::cmd("EXISTS")
                    .arg(rev_key_ref)
                    .query_async(&mut conn)
                    .await?;
                if is_rev > 0 {
                    return Ok((is_rev, None));
                }
                let raw: Option<String> =
                    redis::cmd("GET").arg(sk_ref).query_async(&mut conn).await?;
                Ok((0, raw))
            })
            .await?;
        if is_rev > 0 {
            return Ok(false);
        }
        let Some(json_str) = raw else {
            return Ok(false);
        };
        let Ok(mut sess) = serde_json::from_str::<DeviceSession>(&json_str) else {
            return Ok(false);
        };
        let now = chrono::Utc::now();
        if sess.expires_at.is_some_and(|exp| exp <= now) {
            let _ = self
                .with_redis_retry("Redis session del error", |mut conn| async move {
                    redis::cmd("DEL")
                        .arg(sk_ref)
                        .query_async::<()>(&mut conn)
                        .await
                })
                .await;
            return Ok(false);
        }
        sess.last_used_at = now;
        let ttl_secs = sess.expires_at.map_or(self.default_ttl_secs, |exp| {
            (exp.timestamp() - now.timestamp()).max(1) as u64
        });
        let updated = serde_json::to_string(&sess)
            .map_err(|e| SyathirError::Internal(format!("Serialize session error: {e}")))?;
        let updated_ref = updated.as_str();
        // Atomic Lua update: never resurrect a session that was concurrently revoked or deleted.
        const TOUCH_LUA: &str = r"
            if redis.call('EXISTS', KEYS[2]) == 1 then return 0 end
            if redis.call('EXISTS', KEYS[1]) == 0 then return 0 end
            redis.call('SETEX', KEYS[1], tonumber(ARGV[1]), ARGV[2])
            return 1
        ";
        let written: i64 = self
            .with_redis_retry("Redis session touch error", |mut conn| async move {
                redis::Script::new(TOUCH_LUA)
                    .key(sk_ref)
                    .key(rev_key_ref)
                    .arg(ttl_secs)
                    .arg(updated_ref)
                    .invoke_async(&mut conn)
                    .await
            })
            .await?;
        Ok(written == 1)
    }

    async fn get_session(&self, session_id: &str) -> Result<Option<DeviceSession>> {
        let sk = self.sess_key(session_id);
        let rev_key = self.rev_key(session_id);
        let sk_ref = sk.as_str();
        let rev_key_ref = rev_key.as_str();
        let (is_rev, raw): (i64, Option<String>) = self
            .with_redis_retry("Redis session get error", |mut conn| async move {
                let is_rev: i64 = redis::cmd("EXISTS")
                    .arg(rev_key_ref)
                    .query_async(&mut conn)
                    .await?;
                if is_rev > 0 {
                    return Ok((is_rev, None));
                }
                let raw: Option<String> =
                    redis::cmd("GET").arg(sk_ref).query_async(&mut conn).await?;
                Ok((0, raw))
            })
            .await?;
        if is_rev > 0 {
            return Ok(None);
        }
        let now = chrono::Utc::now();
        Ok(raw
            .and_then(|s| serde_json::from_str::<DeviceSession>(&s).ok())
            .filter(|s| s.expires_at.is_none_or(|exp| exp > now)))
    }

    async fn attach_refresh_family(&self, session_id: &str, family_id: &str) -> Result<bool> {
        let sk = self.sess_key(session_id);
        let rev_key = self.rev_key(session_id);
        let sk_ref = sk.as_str();
        let rev_key_ref = rev_key.as_str();
        let (is_rev, raw): (i64, Option<String>) = self
            .with_redis_retry("Redis session get error", |mut conn| async move {
                let is_rev: i64 = redis::cmd("EXISTS")
                    .arg(rev_key_ref)
                    .query_async(&mut conn)
                    .await?;
                if is_rev > 0 {
                    return Ok((is_rev, None));
                }
                let raw: Option<String> =
                    redis::cmd("GET").arg(sk_ref).query_async(&mut conn).await?;
                Ok((0, raw))
            })
            .await?;
        if is_rev > 0 {
            return Ok(false);
        }
        let Some(json_str) = raw else {
            return Ok(false);
        };
        let Ok(mut sess) = serde_json::from_str::<DeviceSession>(&json_str) else {
            return Ok(false);
        };
        let now = chrono::Utc::now();
        if sess.expires_at.is_some_and(|exp| exp <= now) {
            return Ok(false);
        }
        sess.refresh_family_id = Some(family_id.to_string());
        let ttl_secs = sess.expires_at.map_or(self.default_ttl_secs, |exp| {
            (exp.timestamp() - now.timestamp()).max(1) as u64
        });
        let updated = serde_json::to_string(&sess)
            .map_err(|e| SyathirError::Internal(format!("Serialize session error: {e}")))?;
        let updated_ref = updated.as_str();
        const ATTACH_LUA: &str = r"
            if redis.call('EXISTS', KEYS[2]) == 1 then return 0 end
            if redis.call('EXISTS', KEYS[1]) == 0 then return 0 end
            redis.call('SETEX', KEYS[1], tonumber(ARGV[1]), ARGV[2])
            return 1
        ";
        let written: i64 = self
            .with_redis_retry("Redis session attach family error", |mut conn| async move {
                redis::Script::new(ATTACH_LUA)
                    .key(sk_ref)
                    .key(rev_key_ref)
                    .arg(ttl_secs)
                    .arg(updated_ref)
                    .invoke_async(&mut conn)
                    .await
            })
            .await?;
        Ok(written == 1)
    }

    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        let uk = self.user_key(user_id);
        let uk_ref = uk.as_str();
        let ids: Vec<String> = self
            .with_redis_retry("Redis session smembers error", |mut conn| async move {
                redis::cmd("SMEMBERS")
                    .arg(uk_ref)
                    .query_async(&mut conn)
                    .await
            })
            .await?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<String> = ids.iter().map(|id| self.sess_key(id)).collect();
        let keys_ref = &keys;
        let raws: Vec<Option<String>> = self
            .with_redis_retry("Redis session mget error", |mut conn| async move {
                let mut pipe = redis::pipe();
                for k in keys_ref {
                    pipe.cmd("GET").arg(k);
                }
                pipe.query_async(&mut conn).await
            })
            .await?;
        let now = chrono::Utc::now();
        let mut out = Vec::new();
        let mut stale = Vec::new();
        for (id, raw) in ids.into_iter().zip(raws) {
            match raw.and_then(|s| serde_json::from_str::<DeviceSession>(&s).ok()) {
                Some(s) if s.expires_at.is_none_or(|exp| exp > now) => out.push(s),
                _ => stale.push(id),
            }
        }
        if !stale.is_empty() {
            let stale_ref = &stale;
            let _ = self
                .with_redis_retry("Redis session srem error", |mut conn| async move {
                    redis::cmd("SREM")
                        .arg(uk_ref)
                        .arg(stale_ref)
                        .query_async::<()>(&mut conn)
                        .await
                })
                .await;
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.last_used_at));
        Ok(out)
    }

    async fn revoke_session(&self, session_id: &str) -> Result<bool> {
        let sk = self.sess_key(session_id);
        let rev_key = self.rev_key(session_id);
        let sk_ref = sk.as_str();
        let rev_key_ref = rev_key.as_str();
        let raw: Option<String> = self
            .with_redis_retry("Redis session get error", |mut conn| async move {
                redis::cmd("GET").arg(sk_ref).query_async(&mut conn).await
            })
            .await
            .ok()
            .flatten();
        let sess_opt = raw.and_then(|s| serde_json::from_str::<DeviceSession>(&s).ok());
        let now_ts = chrono::Utc::now().timestamp();
        let rev_ttl_secs = match sess_opt.as_ref().and_then(|s| s.expires_at) {
            Some(exp) => ((exp.timestamp() - now_ts).max(1) as u64).max(self.default_ttl_secs),
            None => self.default_ttl_secs.max(30 * 86_400),
        };
        self.with_redis_retry(
            "Redis session revocation marker error",
            |mut conn| async move {
                redis::cmd("SETEX")
                    .arg(rev_key_ref)
                    .arg(rev_ttl_secs)
                    .arg("1")
                    .query_async::<()>(&mut conn)
                    .await
            },
        )
        .await?;
        let del: i64 = self
            .with_redis_retry("Redis session del error", |mut conn| async move {
                redis::cmd("DEL").arg(sk_ref).query_async(&mut conn).await
            })
            .await?;
        if let Some(sess) = sess_opt {
            let uk = self.user_key(sess.user_id);
            let uk_ref = uk.as_str();
            if let Err(e) = self
                .with_redis_retry("Redis session srem error", |mut conn| async move {
                    redis::cmd("SREM")
                        .arg(uk_ref)
                        .arg(session_id)
                        .query_async::<()>(&mut conn)
                        .await
                })
                .await
            {
                tracing::warn!(session_id, user_id = sess.user_id, error = %e, "Failed to remove revoked session from Redis user set");
            }
        }
        Ok(del > 0)
    }

    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        let uk = self.user_key(user_id);
        let uk_ref = uk.as_str();
        let ids: Vec<String> = self
            .with_redis_retry("Redis session smembers error", |mut conn| async move {
                redis::cmd("SMEMBERS")
                    .arg(uk_ref)
                    .query_async(&mut conn)
                    .await
            })
            .await?;
        let to_del: Vec<String> = ids.into_iter().filter(|id| id != keep_session_id).collect();
        if to_del.is_empty() {
            return Ok(0);
        }
        let keys: Vec<String> = to_del.iter().map(|id| self.sess_key(id)).collect();
        let keys_ref = &keys;
        let raws: Vec<Option<String>> = self
            .with_redis_retry("Redis session mget error", |mut conn| async move {
                let mut pipe = redis::pipe();
                for k in keys_ref {
                    pipe.cmd("GET").arg(k);
                }
                pipe.query_async(&mut conn).await
            })
            .await
            .unwrap_or_default();
        let now_ts = chrono::Utc::now().timestamp();
        let markers: Vec<(String, u64)> = to_del
            .iter()
            .enumerate()
            .map(|(idx, id)| {
                let sess_exp = raws
                    .get(idx)
                    .and_then(|o| o.as_deref())
                    .and_then(|s| serde_json::from_str::<DeviceSession>(s).ok())
                    .and_then(|s| s.expires_at);
                let rev_ttl_secs = match sess_exp {
                    Some(exp) => {
                        ((exp.timestamp() - now_ts).max(1) as u64).max(self.default_ttl_secs)
                    }
                    None => self.default_ttl_secs.max(30 * 86_400),
                };
                (self.rev_key(id), rev_ttl_secs)
            })
            .collect();
        let markers_ref = &markers;
        if let Err(e) = self
            .with_redis_retry(
                "Failed to write Redis batch session revocation markers",
                |mut conn| async move {
                    let mut pipe = redis::pipe();
                    for (key, ttl) in markers_ref {
                        pipe.set_ex(key, "1", *ttl);
                    }
                    pipe.query_async::<()>(&mut conn).await
                },
            )
            .await
        {
            tracing::error!(user_id, error = %e, "Failed to write Redis batch session revocation markers");
            return Err(e);
        }
        let del_counts: Vec<i64> = self
            .with_redis_retry("Redis session revoke_others error", |mut conn| async move {
                let mut pipe = redis::pipe();
                for k in keys_ref {
                    pipe.cmd("DEL").arg(k);
                }
                pipe.query_async(&mut conn).await
            })
            .await?;
        let removed: i64 = del_counts.into_iter().sum();
        let to_del_ref = &to_del;
        if let Err(e) = self
            .with_redis_retry("Redis session srem error", |mut conn| async move {
                redis::cmd("SREM")
                    .arg(uk_ref)
                    .arg(to_del_ref)
                    .query_async::<()>(&mut conn)
                    .await
            })
            .await
        {
            tracing::warn!(user_id, error = %e, "Failed to prune revoked sessions from Redis user set");
        }
        Ok(removed.max(0) as usize)
    }

    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize> {
        let uk = self.user_key(user_id);
        let uk_ref = uk.as_str();
        let ids: Vec<String> = self
            .with_redis_retry("Redis session smembers error", |mut conn| async move {
                redis::cmd("SMEMBERS")
                    .arg(uk_ref)
                    .query_async(&mut conn)
                    .await
            })
            .await?;
        if ids.is_empty() {
            return Ok(0);
        }
        let keys: Vec<String> = ids.iter().map(|id| self.sess_key(id)).collect();
        let keys_ref = &keys;
        let raws: Vec<Option<String>> = self
            .with_redis_retry("Redis session mget error", |mut conn| async move {
                redis::cmd("MGET")
                    .arg(keys_ref)
                    .query_async(&mut conn)
                    .await
            })
            .await
            .unwrap_or_default();
        let now_ts = chrono::Utc::now().timestamp();
        let markers: Vec<(String, u64)> = ids
            .iter()
            .enumerate()
            .map(|(idx, id)| {
                let sess_exp = raws
                    .get(idx)
                    .and_then(|o| o.as_deref())
                    .and_then(|s| serde_json::from_str::<DeviceSession>(s).ok())
                    .and_then(|s| s.expires_at);
                let rev_ttl_secs = match sess_exp {
                    Some(exp) => {
                        ((exp.timestamp() - now_ts).max(1) as u64).max(self.default_ttl_secs)
                    }
                    None => self.default_ttl_secs.max(30 * 86_400),
                };
                (self.rev_key(id), rev_ttl_secs)
            })
            .collect();
        let markers_ref = &markers;
        if let Err(e) = self
            .with_redis_retry(
                "Failed to write Redis session revocation markers on revoke_all",
                |mut conn| async move {
                    let mut pipe = redis::pipe();
                    for (key, ttl) in markers_ref {
                        pipe.set_ex(key, "1", *ttl);
                    }
                    pipe.query_async::<()>(&mut conn).await
                },
            )
            .await
        {
            tracing::error!(user_id, error = %e, "Failed to write Redis session revocation markers on revoke_all");
            return Err(e);
        }
        let removed: i64 = self
            .with_redis_retry("Redis session revoke_all error", |mut conn| async move {
                redis::cmd("DEL").arg(keys_ref).query_async(&mut conn).await
            })
            .await?;
        // Use SREM for only the fetched IDs instead of DEL uk so concurrently registered
        // sessions are not orphaned from the user's session set.
        let ids_ref = &ids;
        if let Err(e) = self
            .with_redis_retry("Redis session srem user set error", |mut conn| async move {
                redis::cmd("SREM")
                    .arg(uk_ref)
                    .arg(ids_ref)
                    .query_async::<()>(&mut conn)
                    .await
            })
            .await
        {
            tracing::warn!(user_id, error = %e, "Failed to prune Redis user session set on revoke_all");
        }
        Ok(removed.max(0) as usize)
    }

    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        let rev_key = self.rev_key(session_id);
        let rev_key_ref = rev_key.as_str();
        let exists: i64 = self
            .with_redis_retry(
                "Redis session revocation EXISTS error",
                |mut conn| async move {
                    redis::cmd("EXISTS")
                        .arg(rev_key_ref)
                        .query_async(&mut conn)
                        .await
                },
            )
            .await?;
        Ok(exists == 1)
    }

    async fn prune_expired(&self) -> Result<usize> {
        Ok(0)
    }
}
