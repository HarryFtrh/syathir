use std::collections::HashMap;
use std::sync::{Arc, RwLock};

use async_trait::async_trait;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;
use syathir_core::{Result, SyathirError};

type HmacSha256 = Hmac<Sha256>;

const MAX_MEMORY_DEVICE_SESSIONS: usize = 20_000;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeviceSession {
    pub session_id: String,
    pub user_id: i64,
    pub ip_address: Option<String>,
    pub user_agent: Option<String>,
    pub scopes: Vec<String>,
    pub created_at: chrono::DateTime<chrono::Utc>,
    pub last_used_at: chrono::DateTime<chrono::Utc>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub expires_at: Option<chrono::DateTime<chrono::Utc>>,
}

#[async_trait]
pub trait SessionRegistryStore: Send + Sync {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession>;
    async fn touch_session(&self, session_id: &str) -> Result<bool>;
    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>>;
    async fn revoke_session(&self, session_id: &str) -> Result<bool>;
    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize>;
    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize>;
    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        let _ = session_id;
        Ok(false)
    }
    async fn prune_expired(&self) -> Result<usize>;
}

#[derive(Clone, Default)]
pub struct MemorySessionRegistryStore {
    sessions: Arc<RwLock<HashMap<String, DeviceSession>>>,
    revoked: Arc<RwLock<HashMap<String, chrono::DateTime<chrono::Utc>>>>,
}

impl MemorySessionRegistryStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn revoked_retention() -> chrono::Duration {
        let days = syathir_core::env_parse("AUTH_SESSION_REVOKED_RETENTION_DAYS", 30i64)
            .unwrap_or(30)
            .max(1);
        chrono::Duration::days(days)
    }

    fn prune_locked(map: &mut HashMap<String, DeviceSession>, now: chrono::DateTime<chrono::Utc>) -> usize {
        let before = map.len();
        map.retain(|_, s| s.expires_at.map_or(true, |exp| exp > now));
        let mut removed = before - map.len();
        while map.len() >= MAX_MEMORY_DEVICE_SESSIONS {
            if let Some(oldest_key) = map
                .iter()
                .min_by_key(|(_, s)| s.last_used_at)
                .map(|(k, _)| k.clone())
            {
                map.remove(&oldest_key);
                removed += 1;
            } else {
                break;
            }
        }
        removed
    }

    pub fn register_sync(&self, rec: DeviceSession) -> DeviceSession {
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        let now = chrono::Utc::now();
        if map.len() >= MAX_MEMORY_DEVICE_SESSIONS {
            Self::prune_locked(&mut map, now);
        }
        self.revoked
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&rec.session_id);
        map.insert(rec.session_id.clone(), rec.clone());
        rec
    }

    pub fn touch_sync(&self, session_id: &str) -> bool {
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        let now = chrono::Utc::now();
        if let Some(s) = map.get_mut(session_id) {
            if s.expires_at.is_some_and(|exp| exp <= now) {
                map.remove(session_id);
                return false;
            }
            s.last_used_at = now;
            true
        } else {
            false
        }
    }

    pub fn list_for_user_sync(&self, user_id: i64) -> Vec<DeviceSession> {
        let now = chrono::Utc::now();
        self.sessions
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .values()
            .filter(|s| s.user_id == user_id && s.expires_at.map_or(true, |exp| exp > now))
            .cloned()
            .collect()
    }

    pub fn revoke_sync(&self, session_id: &str) -> bool {
        let removed = self
            .sessions
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .remove(session_id)
            .is_some();
        if removed {
            self.revoked
                .write()
                .unwrap_or_else(|e| e.into_inner())
                .insert(
                    session_id.to_string(),
                    chrono::Utc::now() + Self::revoked_retention(),
                );
        }
        removed
    }

    pub fn revoke_others_sync(&self, user_id: i64, keep_session_id: &str) -> usize {
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        let to_revoke: Vec<String> = map
            .iter()
            .filter(|(id, s)| s.user_id == user_id && id.as_str() != keep_session_id)
            .map(|(id, _)| id.clone())
            .collect();
        let exp = chrono::Utc::now() + Self::revoked_retention();
        let mut rev = self.revoked.write().unwrap_or_else(|e| e.into_inner());
        for id in &to_revoke {
            map.remove(id);
            rev.insert(id.clone(), exp);
        }
        to_revoke.len()
    }

    pub fn revoke_all_sync(&self, user_id: i64) -> usize {
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        let to_revoke: Vec<String> = map
            .iter()
            .filter(|(_, s)| s.user_id == user_id)
            .map(|(id, _)| id.clone())
            .collect();
        let exp = chrono::Utc::now() + Self::revoked_retention();
        let mut rev = self.revoked.write().unwrap_or_else(|e| e.into_inner());
        for id in &to_revoke {
            map.remove(id);
            rev.insert(id.clone(), exp);
        }
        to_revoke.len()
    }
}

#[async_trait]
impl SessionRegistryStore for MemorySessionRegistryStore {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession> {
        Ok(self.register_sync(session))
    }

    async fn touch_session(&self, session_id: &str) -> Result<bool> {
        Ok(self.touch_sync(session_id))
    }

    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        Ok(self.list_for_user_sync(user_id))
    }

    async fn revoke_session(&self, session_id: &str) -> Result<bool> {
        Ok(self.revoke_sync(session_id))
    }

    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        Ok(self.revoke_others_sync(user_id, keep_session_id))
    }

    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize> {
        Ok(self.revoke_all_sync(user_id))
    }

    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        let now = chrono::Utc::now();
        let mut rev = self.revoked.write().unwrap_or_else(|e| e.into_inner());
        rev.retain(|_, exp| *exp > now);
        Ok(rev.contains_key(session_id))
    }

    async fn prune_expired(&self) -> Result<usize> {
        let now = chrono::Utc::now();
        self.revoked
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|_, exp| *exp > now);
        let mut map = self.sessions.write().unwrap_or_else(|e| e.into_inner());
        Ok(Self::prune_locked(&mut map, now))
    }
}

#[cfg(feature = "database")]
use syathir_orm::SqlExt;

#[cfg(feature = "database")]
pub const DEFAULT_DEVICE_SESSIONS_TABLE: &str = "auth_device_sessions";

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
                    scopes_json TEXT NOT NULL DEFAULT '[]', \
                    created_at_ms BIGINT NOT NULL, \
                    last_used_at_ms BIGINT NOT NULL, \
                    expires_at_ms BIGINT, \
                    revoked_at_ms BIGINT, \
                    INDEX idx_{table}_user_exp (user_id, expires_at_ms)\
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
                    revoked_at_ms BIGINT\
                )"
            )
        };
        self.db
            .exec(&sql, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table}: {e}")))?;
        let probe_sql = format!("SELECT revoked_at_ms FROM {table} WHERE 1 = 0");
        if self.db.query_one(&probe_sql, syathir_orm::params![]).await.is_err() {
            let alter_sql = match backend {
                syathir_orm::Backend::Postgres => {
                    format!("ALTER TABLE {table} ADD COLUMN IF NOT EXISTS revoked_at_ms BIGINT")
                }
                _ => format!("ALTER TABLE {table} ADD COLUMN revoked_at_ms BIGINT"),
            };
            let _ = self.db.exec(&alter_sql, syathir_orm::params![]).await;
        }

        if backend != syathir_orm::Backend::MySql {
            let idx_sql = format!(
                "CREATE INDEX IF NOT EXISTS idx_{table}_user_exp ON {table} (user_id, expires_at_ms)"
            );
            self.db
                .exec(&idx_sql, syathir_orm::params![])
                .await
                .map_err(|e| {
                    SyathirError::Database(format!(
                        "Failed to create index on {table}: {e}"
                    ))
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
        let ph = |i: usize| syathir_orm::sql_placeholder(backend, i);
        let vals_placeholders = (1..=8).map(ph).collect::<Vec<_>>().join(", ");
        let sql = match backend {
            syathir_orm::Backend::MySql => format!(
                "INSERT INTO {table} (session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms, revoked_at_ms) \
                 VALUES ({vals_placeholders}, NULL) \
                 ON DUPLICATE KEY UPDATE ip_address = VALUES(ip_address), user_agent = VALUES(user_agent), scopes_json = VALUES(scopes_json), last_used_at_ms = VALUES(last_used_at_ms), expires_at_ms = VALUES(expires_at_ms), revoked_at_ms = NULL"
            ),
            _ => format!(
                "INSERT INTO {table} (session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms, revoked_at_ms) \
                 VALUES ({vals_placeholders}, NULL) \
                 ON CONFLICT (session_id) DO UPDATE SET ip_address = EXCLUDED.ip_address, user_agent = EXCLUDED.user_agent, scopes_json = EXCLUDED.scopes_json, last_used_at_ms = EXCLUDED.last_used_at_ms, expires_at_ms = EXCLUDED.expires_at_ms, revoked_at_ms = NULL"
            ),
        };
        self.db
            .exec(
                &sql,
                syathir_orm::params![
                    session.session_id.clone(),
                    session.user_id,
                    session.ip_address.clone().unwrap_or_default(),
                    session.user_agent.clone().unwrap_or_default(),
                    scopes_json,
                    created_ms,
                    last_used_ms,
                    expires_ms,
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
        let sql = format!(
            "UPDATE {table} SET last_used_at_ms = {} WHERE session_id = {} AND revoked_at_ms IS NULL AND (expires_at_ms IS NULL OR expires_at_ms > {})",
            syathir_orm::sql_placeholder(backend, 1),
            syathir_orm::sql_placeholder(backend, 2),
            syathir_orm::sql_placeholder(backend, 3),
        );
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, session_id.to_string(), now_ms])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let sql = format!(
            "SELECT session_id, user_id, ip_address, user_agent, scopes_json, created_at_ms, last_used_at_ms, expires_at_ms \
             FROM {table} WHERE user_id = {} AND revoked_at_ms IS NULL AND (expires_at_ms IS NULL OR expires_at_ms > {}) ORDER BY last_used_at_ms DESC",
            syathir_orm::sql_placeholder(backend, 1),
            syathir_orm::sql_placeholder(backend, 2),
        );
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
        let sql = format!(
            "UPDATE {table} SET revoked_at_ms = {} WHERE session_id = {} AND revoked_at_ms IS NULL",
            syathir_orm::sql_placeholder(backend, 1),
            syathir_orm::sql_placeholder(backend, 2),
        );
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, session_id.to_string()])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected > 0)
    }

    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let sql = format!(
            "UPDATE {table} SET revoked_at_ms = {} WHERE user_id = {} AND session_id <> {} AND revoked_at_ms IS NULL",
            syathir_orm::sql_placeholder(backend, 1),
            syathir_orm::sql_placeholder(backend, 2),
            syathir_orm::sql_placeholder(backend, 3),
        );
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now_ms, user_id, keep_session_id.to_string()])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected as usize)
    }

    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now_ms = chrono::Utc::now().timestamp_millis();
        let sql = format!(
            "UPDATE {table} SET revoked_at_ms = {} WHERE user_id = {} AND revoked_at_ms IS NULL",
            syathir_orm::sql_placeholder(backend, 1),
            syathir_orm::sql_placeholder(backend, 2),
        );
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
            .query_one(&sql, syathir_orm::params![session_id.to_string()])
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

#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisSessionRegistryStore {
    client: redis::Client,
    prefix: String,
    default_ttl_secs: u64,
}

#[cfg(feature = "redis")]
impl RedisSessionRegistryStore {
    pub fn from_url(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis session registry URL: {e}")))?;
        Ok(Self {
            client,
            prefix: "syathir:sess_reg".to_string(),
            default_ttl_secs: syathir_core::config::AuthConfig::default()
                .token_ttl_secs
                .unwrap_or(syathir_core::DEFAULT_TOKEN_TTL_SECS),
        })
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_default_ttl_secs(mut self, ttl_secs: u64) -> Self {
        self.default_ttl_secs = ttl_secs.max(1);
        self
    }

    fn sess_key(&self, session_id: &str) -> String {
        format!("{}:s:{session_id}", self.prefix)
    }

    fn user_key(&self, user_id: i64) -> String {
        format!("{}:u:{user_id}", self.prefix)
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl SessionRegistryStore for RedisSessionRegistryStore {
    async fn register_session(&self, session: DeviceSession) -> Result<DeviceSession> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session registry error: {e}")))?;
        let ttl_secs = session
            .expires_at
            .map(|exp| (exp.timestamp() - chrono::Utc::now().timestamp()).max(1) as u64)
            .unwrap_or(self.default_ttl_secs);
        let payload = serde_json::to_string(&session)
            .map_err(|e| SyathirError::Internal(format!("Serialize session error: {e}")))?;
        let sk = self.sess_key(&session.session_id);
        let uk = self.user_key(session.user_id);
        let _: () = redis::pipe()
            .set_ex(&sk, payload, ttl_secs)
            .sadd(&uk, &session.session_id)
            .expire(&uk, ttl_secs as i64)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session register error: {e}")))?;
        Ok(session)
    }

    async fn touch_session(&self, session_id: &str) -> Result<bool> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session registry error: {e}")))?;
        let sk = self.sess_key(session_id);
        let raw: Option<String> = redis::cmd("GET")
            .arg(&sk)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session get error: {e}")))?;
        let Some(json_str) = raw else {
            return Ok(false);
        };
        let Ok(mut sess) = serde_json::from_str::<DeviceSession>(&json_str) else {
            return Ok(false);
        };
        let now = chrono::Utc::now();
        if sess.expires_at.is_some_and(|exp| exp <= now) {
            let _: () = redis::cmd("DEL").arg(&sk).query_async(&mut conn).await.unwrap_or(());
            return Ok(false);
        }
        sess.last_used_at = now;
        let ttl_secs = sess
            .expires_at
            .map(|exp| (exp.timestamp() - now.timestamp()).max(1) as u64)
            .unwrap_or(self.default_ttl_secs);
        let updated = serde_json::to_string(&sess)
            .map_err(|e| SyathirError::Internal(format!("Serialize session error: {e}")))?;
        let _: () = redis::cmd("SETEX")
            .arg(&sk)
            .arg(ttl_secs)
            .arg(updated)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session touch error: {e}")))?;
        Ok(true)
    }

    async fn list_user_sessions(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session registry error: {e}")))?;
        let uk = self.user_key(user_id);
        let ids: Vec<String> = redis::cmd("SMEMBERS")
            .arg(&uk)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session smembers error: {e}")))?;
        if ids.is_empty() {
            return Ok(Vec::new());
        }
        let keys: Vec<String> = ids.iter().map(|id| self.sess_key(id)).collect();
        let raws: Vec<Option<String>> = redis::cmd("MGET")
            .arg(&keys)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session mget error: {e}")))?;
        let now = chrono::Utc::now();
        let mut out = Vec::new();
        let mut stale = Vec::new();
        for (id, raw) in ids.into_iter().zip(raws.into_iter()) {
            match raw.and_then(|s| serde_json::from_str::<DeviceSession>(&s).ok()) {
                Some(s) if s.expires_at.map_or(true, |exp| exp > now) => out.push(s),
                _ => stale.push(id),
            }
        }
        if !stale.is_empty() {
            let _: std::result::Result<(), _> = redis::cmd("SREM").arg(&uk).arg(&stale).query_async(&mut conn).await;
        }
        out.sort_by(|a, b| b.last_used_at.cmp(&a.last_used_at));
        Ok(out)
    }

    async fn revoke_session(&self, session_id: &str) -> Result<bool> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session registry error: {e}")))?;
        let sk = self.sess_key(session_id);
        let rev_key = format!("{}:rev:{session_id}", self.prefix);
        let raw: Option<String> = redis::cmd("GET").arg(&sk).query_async(&mut conn).await.unwrap_or(None);
        let del: i64 = redis::cmd("DEL")
            .arg(&sk)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session del error: {e}")))?;
        if let Err(e) = redis::cmd("SETEX")
            .arg(&rev_key)
            .arg(self.default_ttl_secs)
            .arg("1")
            .query_async::<()>(&mut conn)
            .await
        {
            tracing::warn!(session_id, error = %e, "Failed to write Redis session revocation marker");
        }
        if let Some(sess) = raw.and_then(|s| serde_json::from_str::<DeviceSession>(&s).ok()) {
            if let Err(e) = redis::cmd("SREM")
                .arg(self.user_key(sess.user_id))
                .arg(session_id)
                .query_async::<()>(&mut conn)
                .await
            {
                tracing::warn!(session_id, user_id = sess.user_id, error = %e, "Failed to remove revoked session from Redis user set");
            }
        }
        Ok(del > 0)
    }

    async fn revoke_other_sessions(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session registry error: {e}")))?;
        let uk = self.user_key(user_id);
        let ids: Vec<String> = redis::cmd("SMEMBERS")
            .arg(&uk)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session smembers error: {e}")))?;
        let to_del: Vec<String> = ids.into_iter().filter(|id| id != keep_session_id).collect();
        if to_del.is_empty() {
            return Ok(0);
        }
        let keys: Vec<String> = to_del.iter().map(|id| self.sess_key(id)).collect();
        let removed: i64 = redis::cmd("DEL")
            .arg(&keys)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session revoke_others error: {e}")))?;
        let mut pipe = redis::pipe();
        for id in &to_del {
            pipe.set_ex(format!("{}:rev:{id}", self.prefix), "1", self.default_ttl_secs);
        }
        if let Err(e) = pipe.query_async::<()>(&mut conn).await {
            tracing::warn!(user_id, error = %e, "Failed to write Redis batch session revocation markers");
        }
        if let Err(e) = redis::cmd("SREM").arg(&uk).arg(&to_del).query_async::<()>(&mut conn).await {
            tracing::warn!(user_id, error = %e, "Failed to prune revoked sessions from Redis user set");
        }
        Ok(removed.max(0) as usize)
    }

    async fn revoke_all_user_sessions(&self, user_id: i64) -> Result<usize> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session registry error: {e}")))?;
        let uk = self.user_key(user_id);
        let ids: Vec<String> = redis::cmd("SMEMBERS")
            .arg(&uk)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session smembers error: {e}")))?;
        if ids.is_empty() {
            return Ok(0);
        }
        let keys: Vec<String> = ids.iter().map(|id| self.sess_key(id)).collect();
        let removed: i64 = redis::cmd("DEL")
            .arg(&keys)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session revoke_all error: {e}")))?;
        let mut pipe = redis::pipe();
        for id in &ids {
            pipe.set_ex(format!("{}:rev:{id}", self.prefix), "1", self.default_ttl_secs);
        }
        if let Err(e) = pipe.query_async::<()>(&mut conn).await {
            tracing::warn!(user_id, error = %e, "Failed to write Redis session revocation markers on revoke_all");
        }
        if let Err(e) = redis::cmd("DEL").arg(&uk).query_async::<()>(&mut conn).await {
            tracing::warn!(user_id, error = %e, "Failed to delete Redis user session set on revoke_all");
        }
        Ok(removed.max(0) as usize)
    }

    async fn is_session_revoked(&self, session_id: &str) -> Result<bool> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session revocation connection error: {e}")))?;
        let rev_key = format!("{}:rev:{session_id}", self.prefix);
        let exists: i64 = redis::cmd("EXISTS")
            .arg(&rev_key)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Database(format!("Redis session revocation EXISTS error: {e}")))?;
        Ok(exists == 1)
    }

    async fn prune_expired(&self) -> Result<usize> {
        Ok(0)
    }
}

#[derive(Clone)]
pub struct SessionRegistry {
    mem_fallback: Arc<MemorySessionRegistryStore>,
    store: Arc<dyn SessionRegistryStore>,
}

impl Default for SessionRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionRegistry {
    pub fn new() -> Self {
        let mem = Arc::new(MemorySessionRegistryStore::new());
        Self {
            mem_fallback: mem.clone(),
            store: mem,
        }
    }

    pub fn with_store(store: Arc<dyn SessionRegistryStore>) -> Self {
        Self {
            mem_fallback: Arc::new(MemorySessionRegistryStore::new()),
            store,
        }
    }

    #[cfg(feature = "database")]
    pub fn database(db: syathir_orm::Db) -> Self {
        Self::with_store(Arc::new(DatabaseSessionRegistryStore::from_db(&db)))
    }

    #[cfg(feature = "database")]
    pub async fn database_ready(db: &syathir_orm::Db) -> Result<Self> {
        let store = DatabaseSessionRegistryStore::from_db(db);
        store.ensure_table().await?;
        Ok(Self::with_store(Arc::new(store)))
    }

    #[cfg(feature = "redis")]
    pub fn redis(redis_url: &str) -> Result<Self> {
        Ok(Self::with_store(Arc::new(RedisSessionRegistryStore::from_url(
            redis_url,
        )?)))
    }

    pub fn derive_session_id(raw_token: &str) -> String {
        let digest = Sha256::digest(raw_token.as_bytes());
        format!("sess_{}", hex::encode(&digest[..16]))
    }

    pub fn register(
        &self,
        session_id: impl Into<String>,
        user_id: i64,
        ip_address: Option<String>,
        user_agent: Option<String>,
        scopes: Vec<String>,
    ) -> DeviceSession {
        let now = chrono::Utc::now();
        let rec = DeviceSession {
            session_id: session_id.into(),
            user_id,
            ip_address,
            user_agent,
            scopes,
            created_at: now,
            last_used_at: now,
            expires_at: None,
        };
        self.mem_fallback.register_sync(rec)
    }

    pub fn touch(&self, session_id: &str) -> bool {
        self.mem_fallback.touch_sync(session_id)
    }

    pub fn list_for_user(&self, user_id: i64) -> Vec<DeviceSession> {
        self.mem_fallback.list_for_user_sync(user_id)
    }

    pub fn revoke(&self, session_id: &str) -> bool {
        self.mem_fallback.revoke_sync(session_id)
    }

    pub fn revoke_others(&self, user_id: i64, keep_session_id: &str) -> usize {
        self.mem_fallback.revoke_others_sync(user_id, keep_session_id)
    }

    pub async fn register_async(
        &self,
        session_id: impl Into<String>,
        user_id: i64,
        ip_address: Option<String>,
        user_agent: Option<String>,
        scopes: Vec<String>,
        ttl: Option<std::time::Duration>,
    ) -> Result<DeviceSession> {
        let now = chrono::Utc::now();
        let expires_at = ttl
            .and_then(|d| chrono::Duration::from_std(d).ok())
            .map(|d| now + d);
        let rec = DeviceSession {
            session_id: session_id.into(),
            user_id,
            ip_address,
            user_agent,
            scopes,
            created_at: now,
            last_used_at: now,
            expires_at,
        };
        self.store.register_session(rec).await
    }

    pub async fn touch_async(&self, session_id: &str) -> Result<bool> {
        self.store.touch_session(session_id).await
    }

    pub async fn list_for_user_async(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        self.store.list_user_sessions(user_id).await
    }

    pub async fn revoke_async(&self, session_id: &str) -> Result<bool> {
        self.store.revoke_session(session_id).await
    }

    pub async fn revoke_others_async(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        self.store.revoke_other_sessions(user_id, keep_session_id).await
    }

    pub async fn revoke_all_for_user_async(&self, user_id: i64) -> Result<usize> {
        self.store.revoke_all_user_sessions(user_id).await
    }

    pub async fn is_revoked_async(&self, session_id: &str) -> Result<bool> {
        self.store.is_session_revoked(session_id).await
    }

    pub async fn prune_expired_async(&self) -> Result<usize> {
        self.store.prune_expired().await
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpersonationContext {
    pub actor_user_id: i64,
    pub target_user_id: i64,
    pub reason: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpersonationAuditEvent {
    pub action: String,
    pub actor_user_id: i64,
    pub target_user_id: i64,
    pub reason: String,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

impl ImpersonationContext {
    pub fn start(actor_user_id: i64, target_user_id: i64, reason: impl Into<String>) -> (Self, ImpersonationAuditEvent) {
        let now = chrono::Utc::now();
        let reason_str = reason.into();
        let ctx = Self {
            actor_user_id,
            target_user_id,
            reason: reason_str.clone(),
            started_at: now,
        };
        let event = ImpersonationAuditEvent {
            action: "impersonation.started".to_string(),
            actor_user_id,
            target_user_id,
            reason: reason_str,
            timestamp: now,
        };
        (ctx, event)
    }

    pub fn stop(&self) -> ImpersonationAuditEvent {
        ImpersonationAuditEvent {
            action: "impersonation.stopped".to_string(),
            actor_user_id: self.actor_user_id,
            target_user_id: self.target_user_id,
            reason: self.reason.clone(),
            timestamp: chrono::Utc::now(),
        }
    }
}

fn sign_purpose_token(purpose: &str, subject: &str, ttl_secs: u64, secret: &str) -> Result<String> {
    if secret.len() < 16 {
        return Err(SyathirError::Config(
            "Signing secret must be at least 16 bytes".into(),
        ));
    }
    let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
    let exp = chrono::Utc::now().timestamp().saturating_add(ttl_i64);
    let encoded_subject = URL_SAFE_NO_PAD.encode(subject.as_bytes());
    let payload = format!("{purpose}|{encoded_subject}|{exp}");
    let encoded_payload = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| SyathirError::Config("Invalid signing secret".into()))?;
    mac.update(encoded_payload.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{encoded_payload}.{sig}"))
}

fn verify_purpose_token(purpose: &str, token: &str, secret: &str) -> Result<String> {
    if secret.len() < 16 {
        return Err(SyathirError::Config(
            "Signing secret must be at least 16 bytes".into(),
        ));
    }
    let (encoded_payload, encoded_sig) = token
        .split_once('.')
        .ok_or(SyathirError::Unauthorized)?;
    let provided_sig = URL_SAFE_NO_PAD
        .decode(encoded_sig)
        .map_err(|_| SyathirError::Unauthorized)?;
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| SyathirError::Config("Invalid signing secret".into()))?;
    mac.update(encoded_payload.as_bytes());
    let expected_sig = mac.finalize().into_bytes();
    if provided_sig.len() != expected_sig.len()
        || !bool::from(provided_sig.ct_eq(expected_sig.as_slice()))
    {
        return Err(SyathirError::Unauthorized);
    }

    let raw = URL_SAFE_NO_PAD
        .decode(encoded_payload)
        .map_err(|_| SyathirError::Unauthorized)?;
    let payload = String::from_utf8(raw).map_err(|_| SyathirError::Unauthorized)?;
    let mut parts = payload.splitn(3, '|');
    let tok_purpose = parts.next().ok_or(SyathirError::Unauthorized)?;
    let encoded_subject = parts.next().ok_or(SyathirError::Unauthorized)?;
    let exp: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(SyathirError::Unauthorized)?;

    if tok_purpose != purpose || chrono::Utc::now().timestamp() > exp {
        return Err(SyathirError::Unauthorized);
    }
    let subject_bytes = URL_SAFE_NO_PAD
        .decode(encoded_subject)
        .map_err(|_| SyathirError::Unauthorized)?;
    String::from_utf8(subject_bytes).map_err(|_| SyathirError::Unauthorized)
}

pub fn generate_magic_link_token(email: &str, ttl_secs: u64, secret: &str) -> Result<String> {
    sign_purpose_token("magic_link", email, ttl_secs, secret)
}

pub fn verify_magic_link_token(token: &str, secret: &str) -> Result<String> {
    verify_purpose_token("magic_link", token, secret)
}

pub fn generate_email_verification_token(
    email: &str,
    ttl_secs: u64,
    secret: &str,
) -> Result<String> {
    sign_purpose_token("email_verify", email, ttl_secs, secret)
}

pub fn verify_email_verification_token(token: &str, secret: &str) -> Result<String> {
    verify_purpose_token("email_verify", token, secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_session_registry_tracks_and_revokes_other_devices() {
        let reg = SessionRegistry::new();
        reg.register("sess-1", 42, Some("10.0.0.1".into()), Some("Chrome".into()), vec!["read".into()]);
        reg.register("sess-2", 42, Some("10.0.0.2".into()), Some("Safari".into()), vec!["read".into(), "write".into()]);
        reg.register("sess-3", 99, None, None, vec![]);

        assert_eq!(reg.list_for_user(42).len(), 2);
        assert!(reg.touch("sess-1"));
        assert_eq!(reg.revoke_others(42, "sess-1"), 1);
        assert_eq!(reg.list_for_user(42).len(), 1);
        assert_eq!(reg.list_for_user(99).len(), 1);
        assert!(reg.revoke("sess-1"));
        assert!(reg.list_for_user(42).is_empty());
    }

    #[test]
    fn impersonation_emits_start_and_stop_audit_events() {
        let (ctx, start_ev) = ImpersonationContext::start(1, 77, "Support ticket #1042");
        assert_eq!(start_ev.action, "impersonation.started");
        assert_eq!(start_ev.actor_user_id, 1);
        assert_eq!(start_ev.target_user_id, 77);

        let stop_ev = ctx.stop();
        assert_eq!(stop_ev.action, "impersonation.stopped");
        assert_eq!(stop_ev.reason, "Support ticket #1042");
    }

    #[test]
    fn magic_link_and_email_verification_tokens_are_purpose_isolated() {
        let secret = "super-secret-32-byte-signing-key-for-tests";
        let magic = generate_magic_link_token("alice@example.com", 300, secret).unwrap();
        assert_eq!(verify_magic_link_token(&magic, secret).unwrap(), "alice@example.com");

        assert!(verify_email_verification_token(&magic, secret).is_err());

        let verify = generate_email_verification_token("bob@example.com", 300, secret).unwrap();
        assert_eq!(verify_email_verification_token(&verify, secret).unwrap(), "bob@example.com");
        assert!(verify_magic_link_token(&verify, secret).is_err());
        assert!(verify_email_verification_token(&verify, "wrong-secret").is_err());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_device_session_registry_persists_across_instances() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store1 = DatabaseSessionRegistryStore::from_db(&db);
        store1.ensure_table().await.unwrap();
        let reg1 = SessionRegistry::with_store(Arc::new(store1));
        reg1.register_async(
            "sess-a",
            10,
            Some("127.0.0.1".into()),
            Some("Firefox".into()),
            vec!["tenant:1".into()],
            Some(std::time::Duration::from_secs(3600)),
        )
        .await
        .unwrap();
        reg1.register_async(
            "sess-b",
            10,
            Some("10.0.0.5".into()),
            Some("Chrome".into()),
            vec![],
            Some(std::time::Duration::from_secs(3600)),
        )
        .await
        .unwrap();

        // New registry instance connected to the same DB must see both sessions.
        let reg2 = SessionRegistry::database(db);
        assert_eq!(reg2.list_for_user_async(10).await.unwrap().len(), 2);
        assert!(reg2.touch_async("sess-a").await.unwrap());
        assert_eq!(reg2.revoke_others_async(10, "sess-a").await.unwrap(), 1);
        assert_eq!(reg2.list_for_user_async(10).await.unwrap().len(), 1);
        assert!(reg2.revoke_async("sess-a").await.unwrap());
        assert!(reg2.list_for_user_async(10).await.unwrap().is_empty());
    }
}
