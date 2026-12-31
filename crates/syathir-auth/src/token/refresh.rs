use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use syathir_core::Result;
use tokio::sync::RwLock;

use super::{hash_token, TokenStore, MAX_TOKEN_CACHE_SIZE};

/// `TokenPair` type for refresh.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct TokenPair {
    pub access_token: String,
    pub refresh_token: String,
    pub token_type: String,
    pub expires_in: u64,
}

impl std::fmt::Debug for TokenPair {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TokenPair")
            .field("access_token", &"[REDACTED]")
            .field("refresh_token", &"[REDACTED]")
            .field("token_type", &self.token_type)
            .field("expires_in", &self.expires_in)
            .finish()
    }
}

#[cfg(feature = "redis")]
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct PersistedRefreshRecord {
    subject: String,
    family_id: String,
    expires_at_ms: i64,
    used: bool,
}

#[derive(Clone)]
struct RefreshRecord {
    subject: String,
    family_id: String,
    expires_at: Instant,
    used: bool,
}

#[derive(Clone)]
enum RefreshBackend {
    Memory(Arc<RwLock<HashMap<String, RefreshRecord>>>),
    #[cfg(feature = "database")]
    Database {
        db: Arc<syathir_orm::DatabaseConnection>,
        table_name: String,
    },
    #[cfg(feature = "redis")]
    Redis {
        conn: syathir_redis::SharedRedisConn,
        prefix: String,
    },
}

/// Storage or driver implementation `RefreshTokenStore` for refresh.
#[derive(Clone)]
pub struct RefreshTokenStore {
    access_ttl: Duration,
    refresh_ttl: Duration,
    backend: RefreshBackend,
}

pub const DEFAULT_ACCESS_TOKEN_TTL_SECS: u64 = 900;
pub const DEFAULT_REFRESH_TOKEN_TTL_SECS: u64 = 30 * 86_400;

impl Default for RefreshTokenStore {
    fn default() -> Self {
        Self::from_env()
    }
}

impl RefreshTokenStore {
    pub fn from_env() -> Self {
        let access_secs =
            syathir_core::env_parse("AUTH_ACCESS_TOKEN_TTL_SECS", DEFAULT_ACCESS_TOKEN_TTL_SECS)
                .unwrap_or(DEFAULT_ACCESS_TOKEN_TTL_SECS)
                .max(60);
        let refresh_secs = syathir_core::env_parse(
            "AUTH_REFRESH_TOKEN_TTL_SECS",
            DEFAULT_REFRESH_TOKEN_TTL_SECS,
        )
        .unwrap_or(DEFAULT_REFRESH_TOKEN_TTL_SECS)
        .max(access_secs);
        Self::new(
            Duration::from_secs(access_secs),
            Duration::from_secs(refresh_secs),
        )
    }

    pub fn new(access_ttl: Duration, refresh_ttl: Duration) -> Self {
        Self {
            access_ttl,
            refresh_ttl,
            backend: RefreshBackend::Memory(Arc::new(RwLock::new(HashMap::new()))),
        }
    }

    /// Create a multi-node database-backed refresh token store (auto-ensures `auth_refresh_tokens`).
    #[cfg(feature = "database")]
    pub async fn database(db: Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        Self::database_with_options(db, true).await
    }

    /// Create a multi-node database-backed refresh token store, optionally running DDL to ensure
    /// `auth_refresh_tokens`.
    #[cfg(feature = "database")]
    pub async fn database_with_options(
        db: Arc<syathir_orm::DatabaseConnection>,
        ensure_table: bool,
    ) -> Result<Self> {
        let base = Self::from_env();
        let store = Self {
            access_ttl: base.access_ttl,
            refresh_ttl: base.refresh_ttl,
            backend: RefreshBackend::Database {
                db,
                table_name: syathir_core::env_or(
                    "AUTH_REFRESH_TOKENS_TABLE",
                    "auth_refresh_tokens",
                ),
            },
        };
        if ensure_table {
            store.ensure_table().await?;
        }
        Ok(store)
    }

    /// Create a multi-node Redis-backed refresh token store.
    #[cfg(feature = "redis")]
    pub fn redis(url: &str) -> Result<Self> {
        let client = redis::Client::open(url).map_err(|e| {
            syathir_core::SyathirError::Config(format!(
                "Invalid Redis URL for RefreshTokenStore: {e}"
            ))
        })?;
        let base = Self::from_env();
        let prefix = syathir_core::env_or("AUTH_REFRESH_REDIS_PREFIX", "syathir:auth:refresh");
        Ok(Self {
            access_ttl: base.access_ttl,
            refresh_ttl: base.refresh_ttl,
            backend: RefreshBackend::Redis {
                conn: syathir_redis::SharedRedisConn::new(client),
                prefix,
            },
        })
    }

    #[cfg(feature = "database")]
    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::ConnectionTrait;
        let RefreshBackend::Database { db, table_name } = &self.backend else {
            return Ok(());
        };
        let tbl = syathir_orm::validate_sql_ident(table_name)?;
        let ddl = match db.get_database_backend() {
            syathir_orm::DatabaseBackend::MySql => format!(
                "CREATE TABLE IF NOT EXISTS {tbl} (\
                    token_hash VARCHAR(128) PRIMARY KEY, \
                    subject VARCHAR(255) NOT NULL, \
                    family_id VARCHAR(128) NOT NULL, \
                    expires_at_ms BIGINT NOT NULL, \
                    used TINYINT(1) NOT NULL DEFAULT 0, \
                    INDEX idx_{tbl}_subject (subject), \
                    INDEX idx_{tbl}_family (family_id)\
                )"
            ),
            _ => format!(
                "CREATE TABLE IF NOT EXISTS {tbl} (\
                    token_hash TEXT PRIMARY KEY, \
                    subject TEXT NOT NULL, \
                    family_id TEXT NOT NULL, \
                    expires_at_ms BIGINT NOT NULL, \
                    used INTEGER NOT NULL DEFAULT 0\
                )"
            ),
        };
        db.execute_unprepared(&ddl)
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        if db.get_database_backend() != syathir_orm::DatabaseBackend::MySql {
            let _ = db
                .execute_unprepared(&format!(
                    "CREATE INDEX IF NOT EXISTS idx_{tbl}_subject ON {tbl} (subject)"
                ))
                .await;
            let _ = db
                .execute_unprepared(&format!(
                    "CREATE INDEX IF NOT EXISTS idx_{tbl}_family ON {tbl} (family_id)"
                ))
                .await;
        }
        Ok(())
    }

    async fn save_record(&self, hash: String, subject: String, family_id: String) -> Result<()> {
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let mut map = records.write().await;
                if map.len() >= MAX_TOKEN_CACHE_SIZE {
                    let now = Instant::now();
                    map.retain(|_, r| r.expires_at > now);
                    if map.len() >= MAX_TOKEN_CACHE_SIZE {
                        let excess = (map.len() - MAX_TOKEN_CACHE_SIZE + 1)
                            .max(MAX_TOKEN_CACHE_SIZE / 10)
                            .min(map.len());
                        let mut by_exp: Vec<(String, Instant)> =
                            map.iter().map(|(k, v)| (k.clone(), v.expires_at)).collect();
                        if excess < by_exp.len() {
                            by_exp.select_nth_unstable_by_key(excess, |(_, exp)| *exp);
                        }
                        for (k, _) in by_exp.into_iter().take(excess) {
                            map.remove(&k);
                        }
                    }
                }
                let now = Instant::now();
                let expires_at = now
                    .checked_add(self.refresh_ttl)
                    .or_else(|| now.checked_add(Duration::from_secs(86_400 * 365)))
                    .unwrap_or(now);
                map.insert(
                    hash,
                    RefreshRecord {
                        subject,
                        family_id,
                        expires_at,
                        used: false,
                    },
                );
                Ok(())
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name)?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let add_ms = i64::try_from(self.refresh_ttl.as_millis()).unwrap_or(i64::MAX);
                let exp_ms = now_ms.saturating_add(add_ms);
                let sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "INSERT INTO {tbl} (token_hash, subject, family_id, expires_at_ms, used) \
                         VALUES (?, ?, ?, ?, 0)"
                    ),
                )
                .into_owned();
                db.execute(Statement::from_sql_and_values(
                    backend,
                    sql,
                    vec![hash.into(), subject.into(), family_id.into(), exp_ms.into()],
                ))
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                Ok(())
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let ttl_secs = self.refresh_ttl.as_secs().max(1);
                let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
                let now_ms = chrono::Utc::now().timestamp_millis();
                let exp_ms = now_ms.saturating_add(
                    i64::try_from(self.refresh_ttl.as_millis()).unwrap_or(i64::MAX),
                );
                let rec = PersistedRefreshRecord {
                    subject: subject.clone(),
                    family_id: family_id.clone(),
                    expires_at_ms: exp_ms,
                    used: false,
                };
                let payload = serde_json::to_string(&rec)
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                let rk = format!("{prefix}:rt:{hash}");
                let sk = format!("{prefix}:subj:{subject}");
                let fk = format!("{prefix}:fam:{family_id}");
                conn.exec_with_retry(|mut c| {
                    let rk = rk.clone();
                    let sk = sk.clone();
                    let fk = fk.clone();
                    let payload = payload.clone();
                    let hash = hash.clone();
                    async move {
                        let _: () = c.set_ex(&rk, payload, ttl_secs).await?;
                        let _: () = c.sadd(&sk, &hash).await?;
                        let _: () = c.expire(&sk, ttl_i64).await?;
                        let _: () = c.sadd(&fk, &hash).await?;
                        let _: () = c.expire(&fk, ttl_i64).await?;
                        Ok(())
                    }
                })
                .await
                .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                Ok(())
            }
        }
    }

    pub async fn issue_pair(
        &self,
        access_store: &dyn TokenStore,
        subject: &str,
    ) -> Result<TokenPair> {
        let family_id = uuid::Uuid::new_v4().to_string();
        self.issue_in_family(access_store, subject, &family_id)
            .await
    }

    /// Issue a refresh token in a new family without minting a redundant access token (fallible CSPRNG).
    pub async fn try_issue_refresh_only(&self, subject: &str) -> Result<String> {
        let family_id = uuid::Uuid::new_v4().to_string();
        let refresh_token = crate::try_generate_secure_token()?;
        let hash = hash_token(&refresh_token);
        self.save_record(hash, subject.to_string(), family_id)
            .await?;
        Ok(refresh_token)
    }

    /// Issue a refresh token in a new family without minting a redundant access token.
    pub async fn issue_refresh_only(&self, subject: &str) -> Result<String> {
        self.try_issue_refresh_only(subject).await
    }

    /// Fallible variant of [`Self::revoke_all_for_subject`] that surfaces backend errors.
    pub async fn try_revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let mut map = records.write().await;
                let before = map.len();
                map.retain(|_, r| r.subject != subject);
                Ok(before.saturating_sub(map.len()))
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name)?;
                let backend = db.get_database_backend();
                let sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!("DELETE FROM {tbl} WHERE subject = ?"),
                )
                .into_owned();
                let res = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        sql,
                        vec![subject.to_string().into()],
                    ))
                    .await
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                Ok(res.rows_affected() as usize)
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let sk = format!("{prefix}:subj:{subject}");
                conn.exec_with_retry(|mut c| {
                    let sk = sk.clone();
                    let prefix = prefix.clone();
                    async move {
                        let hashes: Vec<String> = c.smembers(&sk).await?;
                        let count = hashes.len();
                        let rt_keys: Vec<String> =
                            hashes.iter().map(|h| format!("{prefix}:rt:{h}")).collect();
                        let mut families = std::collections::HashSet::new();
                        for chunk in rt_keys.chunks(500) {
                            let raws: Vec<Option<String>> =
                                redis::cmd("MGET").arg(chunk).query_async(&mut c).await?;
                            for raw in raws.into_iter().flatten() {
                                if let Ok(rec) =
                                    serde_json::from_str::<PersistedRefreshRecord>(&raw)
                                {
                                    if !rec.family_id.is_empty() {
                                        families.insert(rec.family_id);
                                    }
                                }
                            }
                        }
                        let fam_keys: Vec<String> = families
                            .into_iter()
                            .map(|fam| format!("{prefix}:fam:{fam}"))
                            .collect();
                        let mut pipe = redis::pipe();
                        for chunk in rt_keys.chunks(500) {
                            pipe.cmd("DEL").arg(chunk).ignore();
                        }
                        for chunk in fam_keys.chunks(500) {
                            pipe.cmd("DEL").arg(chunk).ignore();
                        }
                        pipe.cmd("DEL").arg(&sk).ignore();
                        let _: () = pipe.query_async(&mut c).await?;
                        Ok(count)
                    }
                })
                .await
                .map_err(|e| {
                    syathir_core::SyathirError::Internal(format!("Redis refresh revoke error: {e}"))
                })
            }
        }
    }

    /// Revoke all refresh tokens belonging to `subject` (call on logout_all, password reset/change, suspension).
    pub async fn revoke_all_for_subject(&self, subject: &str) -> usize {
        match self.try_revoke_all_for_subject(subject).await {
            Ok(n) => n,
            Err(e) => {
                tracing::error!(subject = %subject, error = %e, "Failed to revoke refresh tokens for subject");
                0
            }
        }
    }

    /// Peek the family ID of an unexpired refresh token without rotating it.
    pub async fn family_of(&self, refresh_token: &str) -> Option<String> {
        let hash = hash_token(refresh_token);
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let map = records.read().await;
                map.get(&hash)
                    .filter(|r| !r.used && Instant::now() < r.expires_at)
                    .map(|r| r.family_id.clone())
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "SELECT family_id FROM {tbl} WHERE token_hash = ? AND used = 0 AND expires_at_ms > ?"
                    ),
                )
                .into_owned();
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sql,
                        vec![hash.into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                row.try_get::<String>("", "family_id").ok()
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let rk = format!("{prefix}:rt:{hash}");
                let raw: Option<String> = conn
                    .exec_with_retry(|mut c| {
                        let rk = rk.clone();
                        async move { c.get(&rk).await }
                    })
                    .await
                    .ok()?;
                let rec: PersistedRefreshRecord = serde_json::from_str(&raw?).ok()?;
                if rec.used || chrono::Utc::now().timestamp_millis() >= rec.expires_at_ms {
                    return None;
                }
                Some(rec.family_id)
            }
        }
    }

    /// Fallible variant of [`Self::revoke_family`] that surfaces backend errors.
    pub async fn try_revoke_family(&self, family_id: &str) -> Result<usize> {
        if family_id.trim().is_empty() {
            return Ok(0);
        }
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let mut map = records.write().await;
                let before = map.len();
                map.retain(|_, r| r.family_id != family_id);
                Ok(before.saturating_sub(map.len()))
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name)?;
                let backend = db.get_database_backend();
                let sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!("DELETE FROM {tbl} WHERE family_id = ?"),
                )
                .into_owned();
                let res = db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        sql,
                        vec![family_id.to_string().into()],
                    ))
                    .await
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                Ok(res.rows_affected() as usize)
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let fk = format!("{prefix}:fam:{family_id}");
                conn.exec_with_retry(|mut c| {
                    let fk = fk.clone();
                    let prefix = prefix.clone();
                    async move {
                        let hashes: Vec<String> = c.smembers(&fk).await?;
                        let count = hashes.len();
                        let rt_keys: Vec<String> =
                            hashes.iter().map(|h| format!("{prefix}:rt:{h}")).collect();
                        let mut by_subject: std::collections::HashMap<String, Vec<String>> =
                            std::collections::HashMap::new();
                        for (h_chunk, k_chunk) in hashes.chunks(500).zip(rt_keys.chunks(500)) {
                            let raws: Vec<Option<String>> =
                                redis::cmd("MGET").arg(k_chunk).query_async(&mut c).await?;
                            for (h, raw) in h_chunk.iter().zip(raws) {
                                if let Some(raw) = raw {
                                    if let Ok(rec) =
                                        serde_json::from_str::<PersistedRefreshRecord>(&raw)
                                    {
                                        if !rec.subject.is_empty() {
                                            by_subject
                                                .entry(rec.subject)
                                                .or_default()
                                                .push(h.clone());
                                        }
                                    }
                                }
                            }
                        }
                        let mut pipe = redis::pipe();
                        for (subj, subj_hashes) in &by_subject {
                            let sk = format!("{prefix}:subj:{subj}");
                            for chunk in subj_hashes.chunks(500) {
                                pipe.cmd("SREM").arg(&sk).arg(chunk).ignore();
                            }
                        }
                        for chunk in rt_keys.chunks(500) {
                            pipe.cmd("DEL").arg(chunk).ignore();
                        }
                        pipe.cmd("DEL").arg(&fk).ignore();
                        let _: () = pipe.query_async(&mut c).await?;
                        Ok(count)
                    }
                })
                .await
                .map_err(|e| {
                    syathir_core::SyathirError::Internal(format!(
                        "Redis refresh revoke_family error: {e}"
                    ))
                })
            }
        }
    }

    /// Revoke every refresh token in the specified token `family_id`.
    pub async fn revoke_family(&self, family_id: &str) -> usize {
        match self.try_revoke_family(family_id).await {
            Ok(n) => n,
            Err(e) => {
                tracing::error!(family_id = %family_id, error = %e, "Failed to revoke refresh token family");
                0
            }
        }
    }

    /// Peek the subject of an unexpired refresh token without rotating it.
    pub async fn subject_of(&self, refresh_token: &str) -> Option<String> {
        let hash = hash_token(refresh_token);
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let map = records.read().await;
                map.get(&hash)
                    .filter(|r| !r.used && Instant::now() < r.expires_at)
                    .map(|r| r.subject.clone())
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "SELECT subject FROM {tbl} WHERE token_hash = ? AND used = 0 AND expires_at_ms > ?"
                    ),
                )
                .into_owned();
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sql,
                        vec![hash.into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                row.try_get::<String>("", "subject").ok()
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let rk = format!("{prefix}:rt:{hash}");
                let raw: Option<String> = conn
                    .exec_with_retry(|mut c| {
                        let rk = rk.clone();
                        async move { c.get(&rk).await }
                    })
                    .await
                    .ok()?;
                let rec: PersistedRefreshRecord = serde_json::from_str(&raw?).ok()?;
                if rec.used || chrono::Utc::now().timestamp_millis() >= rec.expires_at_ms {
                    return None;
                }
                Some(rec.subject)
            }
        }
    }

    /// Peek the subject of a refresh token record, including already-used tokens (for replay
    /// detection), while returning `None` for unknown or unused-and-expired tokens.
    pub async fn subject_of_any(&self, refresh_token: &str) -> Option<String> {
        let hash = hash_token(refresh_token);
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let map = records.read().await;
                map.get(&hash)
                    .filter(|r| r.used || Instant::now() < r.expires_at)
                    .map(|r| r.subject.clone())
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name).ok()?;
                let backend = db.get_database_backend();
                let now_ms = chrono::Utc::now().timestamp_millis();
                let sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "SELECT subject FROM {tbl} WHERE token_hash = ? AND (used != 0 OR expires_at_ms > ?)"
                    ),
                )
                .into_owned();
                let row = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sql,
                        vec![hash.into(), now_ms.into()],
                    ))
                    .await
                    .ok()??;
                row.try_get::<String>("", "subject").ok()
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                use redis::AsyncCommands;
                let rk = format!("{prefix}:rt:{hash}");
                let raw: Option<String> = conn
                    .exec_with_retry(|mut c| {
                        let rk = rk.clone();
                        async move { c.get(&rk).await }
                    })
                    .await
                    .ok()?;
                let rec: PersistedRefreshRecord = serde_json::from_str(&raw?).ok()?;
                if !rec.used && chrono::Utc::now().timestamp_millis() >= rec.expires_at_ms {
                    return None;
                }
                Some(rec.subject)
            }
        }
    }

    async fn issue_in_family(
        &self,
        access_store: &dyn TokenStore,
        subject: &str,
        family_id: &str,
    ) -> Result<TokenPair> {
        let access_token = access_store
            .issue_with_ttl(subject, Some(self.access_ttl))
            .await?;
        let refresh_token = match crate::try_generate_secure_token() {
            Ok(tok) => tok,
            Err(e) => {
                let _ = access_store.revoke(&access_token).await;
                return Err(e);
            }
        };
        let hash = hash_token(&refresh_token);
        if let Err(e) = self
            .save_record(hash, subject.to_string(), family_id.to_string())
            .await
        {
            let _ = access_store.revoke(&access_token).await;
            return Err(e);
        }
        Ok(TokenPair {
            access_token,
            refresh_token,
            token_type: "Bearer".to_string(),
            expires_in: self.access_ttl.as_secs(),
        })
    }

    pub async fn rotate(
        &self,
        access_store: &dyn TokenStore,
        refresh_token: &str,
    ) -> Result<TokenPair> {
        let hash = hash_token(refresh_token);
        let mut reused_subject: Option<String> = None;
        let rotated = match &self.backend {
            RefreshBackend::Memory(records) => {
                let mut map = records.write().await;
                let Some(rec) = map.get_mut(&hash) else {
                    return Err(syathir_core::SyathirError::Unauthorized);
                };
                if rec.used {
                    let fam = rec.family_id.clone();
                    let subj = rec.subject.clone();
                    map.retain(|_, r| r.family_id != fam);
                    reused_subject = Some(subj);
                    None
                } else if Instant::now() >= rec.expires_at {
                    map.remove(&hash);
                    return Err(syathir_core::SyathirError::Unauthorized);
                } else {
                    rec.used = true;
                    Some((rec.subject.clone(), rec.family_id.clone()))
                }
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let tbl = syathir_orm::validate_sql_ident(table_name)?;
                let backend = db.get_database_backend();
                let sel_sql = syathir_orm::rewrite_placeholders(
                    backend,
                    &format!(
                        "SELECT subject, family_id, expires_at_ms, used FROM {tbl} WHERE token_hash = ?"
                    ),
                )
                .into_owned();
                let Some(row) = db
                    .query_one(Statement::from_sql_and_values(
                        backend,
                        sel_sql,
                        vec![hash.clone().into()],
                    ))
                    .await
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?
                else {
                    return Err(syathir_core::SyathirError::Unauthorized);
                };
                let subj: String = row
                    .try_get("", "subject")
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                let fam: String = row
                    .try_get("", "family_id")
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                let exp_ms: i64 = row
                    .try_get("", "expires_at_ms")
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                let used_i: i32 = row
                    .try_get::<i32>("", "used")
                    .or_else(|_| row.try_get::<i64>("", "used").map(|v| v as i32))
                    .or_else(|_| row.try_get::<i16>("", "used").map(i32::from))
                    .or_else(|_| row.try_get::<i8>("", "used").map(i32::from))
                    .or_else(|_| row.try_get::<bool>("", "used").map(i32::from))
                    .map_err(|e| {
                        syathir_core::SyathirError::Database(format!(
                            "Failed to decode refresh_tokens.used column: {e}"
                        ))
                    })?;
                let now_ms = chrono::Utc::now().timestamp_millis();
                if used_i != 0 {
                    let del_fam = syathir_orm::rewrite_placeholders(
                        backend,
                        &format!("DELETE FROM {tbl} WHERE family_id = ?"),
                    )
                    .into_owned();
                    let _ = db
                        .execute(Statement::from_sql_and_values(
                            backend,
                            del_fam,
                            vec![fam.into()],
                        ))
                        .await;
                    reused_subject = Some(subj);
                    None
                } else if now_ms >= exp_ms {
                    let del_tok = syathir_orm::rewrite_placeholders(
                        backend,
                        &format!("DELETE FROM {tbl} WHERE token_hash = ?"),
                    )
                    .into_owned();
                    let _ = db
                        .execute(Statement::from_sql_and_values(
                            backend,
                            del_tok,
                            vec![hash.into()],
                        ))
                        .await;
                    return Err(syathir_core::SyathirError::Unauthorized);
                } else {
                    let mark_sql = syathir_orm::rewrite_placeholders(
                        backend,
                        &format!("UPDATE {tbl} SET used = 1 WHERE token_hash = ? AND used = 0"),
                    )
                    .into_owned();
                    let res = db
                        .execute(Statement::from_sql_and_values(
                            backend,
                            mark_sql,
                            vec![hash.into()],
                        ))
                        .await
                        .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                    if res.rows_affected() == 0 {
                        let del_fam = syathir_orm::rewrite_placeholders(
                            backend,
                            &format!("DELETE FROM {tbl} WHERE family_id = ?"),
                        )
                        .into_owned();
                        let _ = db
                            .execute(Statement::from_sql_and_values(
                                backend,
                                del_fam,
                                vec![fam.into()],
                            ))
                            .await;
                        reused_subject = Some(subj);
                        None
                    } else {
                        Some((subj, fam))
                    }
                }
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { conn, prefix } => {
                const ROTATE_LUA: &str = r"
local raw = redis.call('GET', KEYS[1])
if not raw then return {'MISSING'} end
local ok, rec = pcall(cjson.decode, raw)
if not ok or type(rec) ~= 'table' then return {'MISSING'} end
local now_ms = tonumber(ARGV[1])
local exp_ms = tonumber(rec.expires_at_ms) or 0
if rec.used == true then
    local fk = ARGV[2] .. ':fam:' .. tostring(rec.family_id or '')
    local sk = ARGV[2] .. ':subj:' .. tostring(rec.subject or '')
    local hashes = redis.call('SMEMBERS', fk)
    for _, h in ipairs(hashes) do
        redis.call('DEL', ARGV[2] .. ':rt:' .. h)
        if rec.subject and rec.subject ~= '' then
            redis.call('SREM', sk, h)
        end
    end
    redis.call('DEL', fk)
    return {'REUSED', tostring(rec.subject or '')}
end
if now_ms >= exp_ms then
    redis.call('DEL', KEYS[1])
    if rec.subject and rec.subject ~= '' then
        redis.call('SREM', ARGV[2] .. ':subj:' .. tostring(rec.subject), ARGV[3])
    end
    if rec.family_id and rec.family_id ~= '' then
        redis.call('SREM', ARGV[2] .. ':fam:' .. tostring(rec.family_id), ARGV[3])
    end
    return {'EXPIRED'}
end
rec.used = true
local rem = math.floor((exp_ms - now_ms) / 1000)
if rem < 1 then rem = 1 end
redis.call('SET', KEYS[1], cjson.encode(rec), 'EX', rem)
return {'OK', tostring(rec.subject or ''), tostring(rec.family_id or '')}
";
                let rk = format!("{prefix}:rt:{hash}");
                let now_ms = chrono::Utc::now().timestamp_millis();
                let reply: Vec<String> = conn
                    .exec_no_retry(|mut c| {
                        let rk = rk.clone();
                        let prefix = prefix.clone();
                        let hash = hash.clone();
                        async move {
                            let script = redis::Script::new(ROTATE_LUA);
                            script
                                .key(&rk)
                                .arg(now_ms)
                                .arg(&prefix)
                                .arg(&hash)
                                .invoke_async(&mut c)
                                .await
                        }
                    })
                    .await
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                match reply.first().map(String::as_str) {
                    Some("OK") if reply.len() >= 3 => Some((reply[1].clone(), reply[2].clone())),
                    Some("REUSED") if reply.len() >= 2 => {
                        reused_subject = Some(reply[1].clone());
                        None
                    }
                    _ => return Err(syathir_core::SyathirError::Unauthorized),
                }
            }
        };
        if let Some(subj) = reused_subject {
            let _ = access_store.revoke_all_for_subject(&subj).await;
            tracing::warn!(subject = %subj, "Refresh token reuse detected — revoked entire token family");
            return Err(syathir_core::SyathirError::Unauthorized);
        }
        let Some((subject, family_id)) = rotated else {
            return Err(syathir_core::SyathirError::Unauthorized);
        };
        self.issue_in_family(access_store, &subject, &family_id)
            .await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn issue_refresh_only_returns_ok_and_persists_in_memory() {
        let store = RefreshTokenStore::new(Duration::from_secs(60), Duration::from_secs(300));
        let token = store.issue_refresh_only("user-1").await.unwrap();
        assert_eq!(store.subject_of(&token).await.as_deref(), Some("user-1"));
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn issue_refresh_only_propagates_persistence_error() {
        use syathir_orm::ConnectionTrait;
        let db = Arc::new(syathir_orm::Db::memory().await.unwrap().conn);
        let store = RefreshTokenStore::database(db.clone()).await.unwrap();
        db.execute_unprepared("DROP TABLE auth_refresh_tokens")
            .await
            .unwrap();
        assert!(store.issue_refresh_only("user-1").await.is_err());
    }
}
