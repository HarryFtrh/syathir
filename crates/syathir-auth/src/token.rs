use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::Result;
use tokio::sync::RwLock;

pub fn try_generate_secure_token() -> Result<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| {
        syathir_core::SyathirError::Internal(format!(
            "Failed to sample OS CSPRNG entropy for bearer token: {e}"
        ))
    })?;
    Ok(hex::encode(bytes))
}

pub fn generate_secure_token() -> String {
    try_generate_secure_token().expect("Failed to sample OS CSPRNG entropy for bearer token")
}

pub fn hash_token(raw: &str) -> String {
    let mut hasher = Sha256::new();
    hasher.update(raw.as_bytes());
    hex::encode(hasher.finalize())
}

#[async_trait]
pub trait TokenStore: Send + Sync {

    async fn issue(&self, subject: &str) -> Result<String> {
        self.issue_with_ttl(subject, None).await
    }

    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String>;

    async fn subject(&self, token: &str) -> Result<Option<String>>;

    async fn revoke(&self, token: &str) -> Result<()>;

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize>;
}

struct Entry {
    subject: String,
    expires_at: Option<Instant>,
}

#[derive(Clone)]
pub struct MemoryTokenStore {
    inner: Arc<RwLock<HashMap<String, Entry>>>,
    ttl: Option<Duration>,
    explicit_ttl: bool,
    last_pruned: Arc<RwLock<Instant>>,
}

pub const DEFAULT_TOKEN_LIFETIME: Duration =
    Duration::from_secs(syathir_core::config::DEFAULT_SESSION_TTL_SECS);

pub const MAX_TOKEN_CACHE_SIZE: usize = 10_000;

impl Default for MemoryTokenStore {
    fn default() -> Self {
        let ttl = syathir_core::config::AuthConfig::default()
            .token_ttl_secs
            .map(Duration::from_secs);
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
            ttl,
            explicit_ttl: false,
            last_pruned: Arc::new(RwLock::new(Instant::now())),
        }
    }
}

impl MemoryTokenStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn with_ttl(ttl: Duration) -> Self {
        Self {
            inner: Arc::new(RwLock::new(HashMap::new())),
            ttl: Some(ttl),
            explicit_ttl: true,
            last_pruned: Arc::new(RwLock::new(Instant::now())),
        }
    }

    pub async fn contains_hash(&self, hashed: &str) -> bool {
        self.inner.read().await.contains_key(hashed)
    }
}

#[async_trait]
impl TokenStore for MemoryTokenStore {
    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String> {
        let token = try_generate_secure_token()?;
        let hashed = hash_token(&token);
        let effective_ttl = if self.explicit_ttl {
            match (ttl, self.ttl) {
                (Some(a), Some(b)) => Some(a.min(b)),
                (a, b) => a.or(b),
            }
        } else {
            ttl.or(self.ttl)
        };
        let expires_at = effective_ttl.map(|d| Instant::now() + d);

        let mut map = self.inner.write().await;

        if map.len() > MAX_TOKEN_CACHE_SIZE {
            let now = Instant::now();
            let should_prune = {
                let last = *self.last_pruned.read().await;
                now.duration_since(last) >= Duration::from_secs(10)
            };
            if should_prune {
                *self.last_pruned.write().await = now;
                map.retain(|_, entry| entry.expires_at.map(|exp| exp > now).unwrap_or(true));
                if map.len() > MAX_TOKEN_CACHE_SIZE {
                    let evict_count = (map.len() - MAX_TOKEN_CACHE_SIZE).max(1_000).min(map.len());
                    let keys_to_remove: Vec<String> =
                        map.keys().take(evict_count).cloned().collect();
                    for k in keys_to_remove {
                        map.remove(&k);
                    }
                }
            }
        }

        map.insert(
            hashed,
            Entry {
                subject: subject.to_string(),
                expires_at,
            },
        );
        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        let hashed = hash_token(token);
        let (subject, is_expired) = {
            let map = self.inner.read().await;
            let Some(entry) = map.get(&hashed) else {
                return Ok(None);
            };
            if let Some(exp) = entry.expires_at {
                if Instant::now() >= exp {
                    (None, true)
                } else {
                    (Some(entry.subject.clone()), false)
                }
            } else {
                (Some(entry.subject.clone()), false)
            }
        };

        if is_expired {
            self.inner.write().await.remove(&hashed);
            return Ok(None);
        }

        Ok(subject)
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        let hashed = hash_token(token);
        self.inner.write().await.remove(&hashed);
        Ok(())
    }

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        let mut map = self.inner.write().await;
        let before = map.len();
        map.retain(|_, entry| entry.subject != subject);
        let revoked = before - map.len();
        Ok(revoked)
    }
}

#[cfg(feature = "database")]
pub const DEFAULT_TOKEN_TABLE: &str = "_syathir_auth_tokens";

#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseTokenStore {
    db: Arc<syathir_orm::DatabaseConnection>,
    table_name: String,
    ttl: Option<Duration>,
}

#[cfg(feature = "database")]
impl DatabaseTokenStore {
    pub fn new(db: Arc<syathir_orm::DatabaseConnection>) -> Self {
        Self {
            db,
            table_name: DEFAULT_TOKEN_TABLE.to_string(),
            ttl: Some(DEFAULT_TOKEN_LIFETIME),
        }
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(Arc::new(db.conn.clone()))
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = Some(ttl);
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;

        let statements: Vec<String> = match backend {
            syathir_orm::DatabaseBackend::MySql => vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        token_hash VARCHAR(64) PRIMARY KEY,
                        subject VARCHAR(255) NOT NULL,
                        created_at BIGINT NOT NULL,
                        expires_at BIGINT,
                        INDEX idx_{table}_subject (subject),
                        INDEX idx_{table}_expires (expires_at)
                    )"
                ),
            ],
            _ => vec![
                format!(
                    "CREATE TABLE IF NOT EXISTS {table} (
                        token_hash VARCHAR(64) PRIMARY KEY,
                        subject VARCHAR(255) NOT NULL,
                        created_at BIGINT NOT NULL,
                        expires_at BIGINT
                    )"
                ),
                format!("CREATE INDEX IF NOT EXISTS idx_{table}_subject ON {table} (subject)"),
                format!("CREATE INDEX IF NOT EXISTS idx_{table}_expires ON {table} (expires_at)"),
            ],
        };

        for ddl in statements {
            self.db
                .execute(Statement::from_string(backend, ddl))
                .await
                .map_err(|e| {
                    syathir_core::SyathirError::Database(format!(
                        "Failed to create auth token table '{table}': {e}"
                    ))
                })?;
        }

        Ok(())
    }
}

#[cfg(feature = "database")]
#[async_trait]
impl TokenStore for DatabaseTokenStore {
    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String> {
        use syathir_orm::{ConnectionTrait, Statement};
        let token = try_generate_secure_token()?;
        let hashed = hash_token(&token);
        let now_ms = chrono::Utc::now().timestamp_millis();
        let effective_ttl = ttl.or(self.ttl);
        let expires_at_ms = effective_ttl.map(|d| {
            let add_ms = i64::try_from(d.as_millis()).unwrap_or(i64::MAX);
            now_ms.saturating_add(add_ms)
        });

        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;
        let (p1, p2, p3, p4) = if pg { ("$1", "$2", "$3", "$4") } else { ("?", "?", "?", "?") };
        let sql = format!(
            "INSERT INTO {table} (token_hash, subject, created_at, expires_at) VALUES ({p1}, {p2}, {p3}, {p4})"
        );

        let values = [
            hashed.into(),
            subject.to_string().into(),
            now_ms.into(),
            expires_at_ms.into(),
        ];

        self.db
            .execute(Statement::from_sql_and_values(backend, &sql, values))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Failed to persist token in database: {e}"))
            })?;

        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let hashed = hash_token(token);
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let p1 = if backend == syathir_orm::DatabaseBackend::Postgres { "$1" } else { "?" };
        let sql = format!("SELECT subject, expires_at FROM {table} WHERE token_hash = {p1}");

        let row = self
            .db
            .query_one(Statement::from_sql_and_values(backend, &sql, [hashed.clone().into()]))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Failed to lookup token in database: {e}"))
            })?;

        let Some(row) = row else {
            return Ok(None);
        };

        let expires_at: Option<i64> = row
            .try_get("", "expires_at")
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        if let Some(exp) = expires_at {
            let now_ms = chrono::Utc::now().timestamp_millis();
            if exp <= now_ms {
                let _ = self.revoke(token).await;
                return Ok(None);
            }
        }

        let subject: String = row
            .try_get("", "subject")
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;

        Ok(Some(subject))
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let hashed = hash_token(token);
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let p1 = if backend == syathir_orm::DatabaseBackend::Postgres { "$1" } else { "?" };
        let sql = format!("DELETE FROM {table} WHERE token_hash = {p1}");

        self.db
            .execute(Statement::from_sql_and_values(backend, &sql, [hashed.into()]))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Failed to revoke token in database: {e}"))
            })?;

        Ok(())
    }

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let p1 = if backend == syathir_orm::DatabaseBackend::Postgres { "$1" } else { "?" };
        let sql = format!("DELETE FROM {table} WHERE subject = {p1}");

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &sql,
                [subject.to_string().into()],
            ))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!(
                    "Failed to revoke subject tokens in database: {e}"
                ))
            })?;

        Ok(res.rows_affected() as usize)
    }
}

#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisTokenStore {
    client: redis::Client,
    conn: Arc<tokio::sync::Mutex<Option<redis::aio::MultiplexedConnection>>>,
    prefix: String,
    ttl: Duration,
}

#[cfg(feature = "redis")]
impl RedisTokenStore {
    pub fn new(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| syathir_core::SyathirError::Config(format!("Invalid Redis URL: {e}")))?;
        Ok(Self {
            client,
            conn: Arc::new(tokio::sync::Mutex::new(None)),
            prefix: "syathir:auth:tok".to_string(),
            ttl: DEFAULT_TOKEN_LIFETIME,
        })
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_ttl(mut self, ttl: Duration) -> Self {
        self.ttl = ttl;
        self
    }

    async fn conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        let mut guard = self.conn.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let fresh = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Redis token connection error: {e}"))
            })?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    async fn reset_conn(&self) {
        *self.conn.lock().await = None;
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl TokenStore for RedisTokenStore {
    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String> {
        use redis::AsyncCommands;
        let token = try_generate_secure_token()?;
        let hashed = hash_token(&token);
        let ttl_secs = ttl.unwrap_or(self.ttl).as_secs().max(1);
        let mut conn = self.conn().await?;
        let tok_key = format!("{}:t:{hashed}", self.prefix);
        let subj_key = format!("{}:s:{subject}", self.prefix);
        let _: () = conn
            .set_ex(&tok_key, subject, ttl_secs)
            .await
            .map_err(|e| {
                let msg = e.to_string();
                syathir_core::SyathirError::Database(msg)
            })?;
        let _: () = conn
            .sadd(&subj_key, &hashed)
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        let current_ttl: i64 = conn.ttl(&subj_key).await.unwrap_or(-1);
        if current_ttl < ttl_secs as i64 {
            let _: () = conn
                .expire(&subj_key, ttl_secs as i64)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        use redis::AsyncCommands;
        let hashed = hash_token(token);
        let tok_key = format!("{}:t:{hashed}", self.prefix);
        let mut conn = self.conn().await?;
        let res: std::result::Result<Option<String>, redis::RedisError> = conn.get(&tok_key).await;
        match res {
            Ok(subj) => Ok(subj),
            Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                self.reset_conn().await;
                let mut fresh = self.conn().await?;
                fresh
                    .get(&tok_key)
                    .await
                    .map_err(|err| syathir_core::SyathirError::Database(err.to_string()))
            }
            Err(e) => Err(syathir_core::SyathirError::Database(e.to_string())),
        }
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        use redis::AsyncCommands;
        let hashed = hash_token(token);
        let tok_key = format!("{}:t:{hashed}", self.prefix);
        let mut conn = self.conn().await?;
        let subj: Option<String> = conn.get(&tok_key).await.ok().flatten();
        match conn.del::<_, ()>(&tok_key).await {
            Ok(()) => {}
            Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                self.reset_conn().await;
                let mut fresh = self.conn().await?;
                let _: () = fresh
                    .del(&tok_key)
                    .await
                    .map_err(|err| syathir_core::SyathirError::Database(err.to_string()))?;
            }
            Err(e) => return Err(syathir_core::SyathirError::Database(e.to_string())),
        }
        if let Some(s) = subj {
            let subj_key = format!("{}:s:{s}", self.prefix);
            let _: () = conn.srem(&subj_key, &hashed).await.unwrap_or(());
        }
        Ok(())
    }

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        use redis::AsyncCommands;
        let subj_key = format!("{}:s:{subject}", self.prefix);
        let mut conn = self.conn().await?;
        let hashes: Vec<String> = match conn.smembers(&subj_key).await {
            Ok(h) => h,
            Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                self.reset_conn().await;
                conn = self.conn().await?;
                conn.smembers(&subj_key)
                    .await
                    .map_err(|err| syathir_core::SyathirError::Database(err.to_string()))?
            }
            Err(e) => return Err(syathir_core::SyathirError::Database(e.to_string())),
        };
        let count = hashes.len();
        if !hashes.is_empty() {
            let keys: Vec<String> = hashes
                .iter()
                .map(|h| format!("{}:t:{h}", self.prefix))
                .collect();
            let _: () = conn
                .del(keys)
                .await
                .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        }
        let _: () = conn.del(&subj_key).await.unwrap_or(());
        Ok(count)
    }
}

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

#[derive(Clone)]
struct RefreshRecord {
    subject: String,
    family_id: String,
    expires_at: Instant,
    used: bool,
}

#[derive(Clone)]
pub struct RefreshTokenStore {
    access_ttl: Duration,
    refresh_ttl: Duration,
    records: Arc<RwLock<HashMap<String, RefreshRecord>>>,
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
        let access_secs = syathir_core::env_parse("AUTH_ACCESS_TOKEN_TTL_SECS", DEFAULT_ACCESS_TOKEN_TTL_SECS)
            .unwrap_or(DEFAULT_ACCESS_TOKEN_TTL_SECS)
            .max(60);
        let refresh_secs = syathir_core::env_parse("AUTH_REFRESH_TOKEN_TTL_SECS", DEFAULT_REFRESH_TOKEN_TTL_SECS)
            .unwrap_or(DEFAULT_REFRESH_TOKEN_TTL_SECS)
            .max(access_secs);
        Self::new(Duration::from_secs(access_secs), Duration::from_secs(refresh_secs))
    }
    pub fn new(access_ttl: Duration, refresh_ttl: Duration) -> Self {
        Self {
            access_ttl,
            refresh_ttl,
            records: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub async fn issue_pair(
        &self,
        access_store: &dyn TokenStore,
        subject: &str,
    ) -> Result<TokenPair> {
        let family_id = uuid::Uuid::new_v4().to_string();
        self.issue_in_family(access_store, subject, &family_id).await
    }

    /// Issue a refresh token in a new family without minting a redundant access token (fallible CSPRNG).
    pub async fn try_issue_refresh_only(&self, subject: &str) -> Result<String> {
        let family_id = uuid::Uuid::new_v4().to_string();
        let refresh_token = try_generate_secure_token()?;
        let hash = hash_token(&refresh_token);
        let mut map = self.records.write().await;
        if map.len() >= MAX_TOKEN_CACHE_SIZE {
            let now = Instant::now();
            map.retain(|_, r| r.expires_at > now);
        }
        map.insert(
            hash,
            RefreshRecord {
                subject: subject.to_string(),
                family_id,
                expires_at: Instant::now() + self.refresh_ttl,
                used: false,
            },
        );
        Ok(refresh_token)
    }

    /// Issue a refresh token in a new family without minting a redundant access token.
    pub async fn issue_refresh_only(&self, subject: &str) -> String {
        let family_id = uuid::Uuid::new_v4().to_string();
        let refresh_token = generate_secure_token();
        let hash = hash_token(&refresh_token);
        let mut map = self.records.write().await;
        if map.len() >= MAX_TOKEN_CACHE_SIZE {
            let now = Instant::now();
            map.retain(|_, r| r.expires_at > now);
        }
        map.insert(
            hash,
            RefreshRecord {
                subject: subject.to_string(),
                family_id,
                expires_at: Instant::now() + self.refresh_ttl,
                used: false,
            },
        );
        refresh_token
    }

    /// Revoke all refresh tokens belonging to `subject` (call on logout_all, password reset/change, suspension).
    pub async fn revoke_all_for_subject(&self, subject: &str) -> usize {
        let mut map = self.records.write().await;
        let before = map.len();
        map.retain(|_, r| r.subject != subject);
        before.saturating_sub(map.len())
    }

    /// Peek the subject of an unexpired refresh token without rotating it.
    pub async fn subject_of(&self, refresh_token: &str) -> Option<String> {
        let hash = hash_token(refresh_token);
        let map = self.records.read().await;
        map.get(&hash)
            .filter(|r| Instant::now() < r.expires_at)
            .map(|r| r.subject.clone())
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
        let refresh_token = try_generate_secure_token()?;
        let hash = hash_token(&refresh_token);
        let mut map = self.records.write().await;
        if map.len() >= MAX_TOKEN_CACHE_SIZE {
            let now = Instant::now();
            map.retain(|_, r| r.expires_at > now);
        }
        map.insert(
            hash,
            RefreshRecord {
                subject: subject.to_string(),
                family_id: family_id.to_string(),
                expires_at: Instant::now() + self.refresh_ttl,
                used: false,
            },
        );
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
        let rotated = {
            let mut map = self.records.write().await;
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
        };
        if let Some(subj) = reused_subject {
            let _ = access_store.revoke_all_for_subject(&subj).await;
            tracing::warn!(subject = %subj, "Refresh token reuse detected — revoked entire token family");
            return Err(syathir_core::SyathirError::Unauthorized);
        }
        let Some((subject, family_id)) = rotated else {
            return Err(syathir_core::SyathirError::Unauthorized);
        };
        self.issue_in_family(access_store, &subject, &family_id).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn tokens_are_hashed_at_rest() {
        let store = MemoryTokenStore::new();
        let token = store.issue("user-42").await.unwrap();

        assert!(!store.contains_hash(&token).await);

        let hashed = hash_token(&token);
        assert!(store.contains_hash(&hashed).await);

        assert_eq!(
            store.subject(&token).await.unwrap().as_deref(),
            Some("user-42")
        );
    }

    #[tokio::test]
    async fn revoke_all_for_subject_clears_all_user_sessions() {
        let store = MemoryTokenStore::new();
        let tok1 = store.issue("user-1").await.unwrap();
        let tok2 = store.issue("user-1").await.unwrap();
        let tok3 = store.issue("user-2").await.unwrap();

        assert_eq!(
            store.subject(&tok1).await.unwrap().as_deref(),
            Some("user-1")
        );
        assert_eq!(
            store.subject(&tok2).await.unwrap().as_deref(),
            Some("user-1")
        );
        assert_eq!(
            store.subject(&tok3).await.unwrap().as_deref(),
            Some("user-2")
        );

        let revoked = store.revoke_all_for_subject("user-1").await.unwrap();
        assert_eq!(revoked, 2);

        assert!(store.subject(&tok1).await.unwrap().is_none());
        assert!(store.subject(&tok2).await.unwrap().is_none());
        assert_eq!(
            store.subject(&tok3).await.unwrap().as_deref(),
            Some("user-2")
        );
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_token_store_lifecycle() {
        let db = Arc::new(syathir_orm::Db::memory().await.unwrap().conn);
        let store = DatabaseTokenStore::new(db);
        store.ensure_table().await.unwrap();

        let tok1 = store.issue("user-100").await.unwrap();
        let tok2 = store.issue("user-100").await.unwrap();
        let tok3 = store.issue("user-200").await.unwrap();

        assert_eq!(store.subject(&tok1).await.unwrap().as_deref(), Some("user-100"));
        assert_eq!(store.subject(&tok2).await.unwrap().as_deref(), Some("user-100"));
        assert_eq!(store.subject(&tok3).await.unwrap().as_deref(), Some("user-200"));

        store.revoke(&tok1).await.unwrap();
        assert!(store.subject(&tok1).await.unwrap().is_none());
        assert_eq!(store.subject(&tok2).await.unwrap().as_deref(), Some("user-100"));

        let count = store.revoke_all_for_subject("user-100").await.unwrap();
        assert_eq!(count, 1);
        assert!(store.subject(&tok2).await.unwrap().is_none());
        assert_eq!(store.subject(&tok3).await.unwrap().as_deref(), Some("user-200"));
    }

    #[tokio::test]
    async fn refresh_token_rotation_detects_replay_and_revokes_family() {
        let access_store = MemoryTokenStore::new();
        let refresh_store = RefreshTokenStore::default();
        let pair1 = refresh_store.issue_pair(&access_store, "42").await.unwrap();
        let pair2 = refresh_store
            .rotate(&access_store, &pair1.refresh_token)
            .await
            .unwrap();
        assert_ne!(pair1.refresh_token, pair2.refresh_token);

        let replay = refresh_store.rotate(&access_store, &pair1.refresh_token).await;
        assert!(replay.is_err());

        let after_compromise = refresh_store.rotate(&access_store, &pair2.refresh_token).await;
        assert!(after_compromise.is_err());
    }
}
