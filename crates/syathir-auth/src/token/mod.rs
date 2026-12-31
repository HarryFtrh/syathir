mod refresh;
pub use refresh::{
    RefreshTokenStore, TokenPair, DEFAULT_ACCESS_TOKEN_TTL_SECS, DEFAULT_REFRESH_TOKEN_TTL_SECS,
};

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use sha2::{Digest, Sha256};
use syathir_core::Result;
use tokio::sync::RwLock;

/// Number of CSPRNG random bytes sampled per bearer/refresh token (64 bytes = 512-bit entropy = 128 hex chars).
pub const SECURE_TOKEN_BYTES: usize = 64;

pub fn try_generate_secure_token() -> Result<String> {
    let mut bytes = [0u8; SECURE_TOKEN_BYTES];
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

/// Trait defining `TokenStore` behavior for token.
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

/// Storage or driver implementation `MemoryTokenStore` for token.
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
        let ttl = syathir_core::config::AuthConfig::from_env()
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
        let now = Instant::now();
        let expires_at = effective_ttl.map(|d| {
            now.checked_add(d)
                .or_else(|| now.checked_add(Duration::from_secs(86_400 * 3650)))
                .unwrap_or(now)
        });

        let mut map = self.inner.write().await;

        if map.len() > MAX_TOKEN_CACHE_SIZE {
            let now = Instant::now();
            let hard_cap_hit = map.len() >= MAX_TOKEN_CACHE_SIZE * 2;
            let should_prune = hard_cap_hit || {
                let last = *self.last_pruned.read().await;
                now.duration_since(last) >= Duration::from_secs(10)
            };
            if should_prune {
                *self.last_pruned.write().await = now;
                map.retain(|_, entry| entry.expires_at.is_none_or(|exp| exp > now));
                if map.len() > MAX_TOKEN_CACHE_SIZE {
                    let evict_count = (map.len() - MAX_TOKEN_CACHE_SIZE).max(1_000).min(map.len());
                    let mut by_exp: Vec<(String, Option<Instant>)> =
                        map.iter().map(|(k, v)| (k.clone(), v.expires_at)).collect();
                    by_exp.sort_by_key(|(_, exp)| {
                        exp.unwrap_or_else(|| {
                            now.checked_add(Duration::from_secs(86_400 * 3650))
                                .unwrap_or(now)
                        })
                    });
                    for (k, _) in by_exp.into_iter().take(evict_count) {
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

/// Storage or driver implementation `DatabaseTokenStore` for token.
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
            syathir_orm::DatabaseBackend::MySql => vec![format!(
                "CREATE TABLE IF NOT EXISTS {table} (
                        token_hash VARCHAR(64) PRIMARY KEY,
                        subject VARCHAR(255) NOT NULL,
                        created_at BIGINT NOT NULL,
                        expires_at BIGINT,
                        INDEX idx_{table}_subject (subject),
                        INDEX idx_{table}_expires (expires_at)
                    )"
            )],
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
        let raw = format!(
            "INSERT INTO {table} (token_hash, subject, created_at, expires_at) VALUES (?, ?, ?, ?)"
        );
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);

        let values = [
            hashed.into(),
            subject.to_string().into(),
            now_ms.into(),
            expires_at_ms.into(),
        ];

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                values,
            ))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!(
                    "Failed to persist token in database: {e}"
                ))
            })?;

        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        use syathir_orm::{ConnectionTrait, Statement};
        let hashed = hash_token(token);
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let raw = format!("SELECT subject, expires_at FROM {table} WHERE token_hash = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);

        let row = self
            .db
            .query_one(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [hashed.clone().into()],
            ))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!(
                    "Failed to lookup token in database: {e}"
                ))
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
        let raw = format!("DELETE FROM {table} WHERE token_hash = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
                [hashed.into()],
            ))
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!(
                    "Failed to revoke token in database: {e}"
                ))
            })?;

        Ok(())
    }

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        use syathir_orm::{ConnectionTrait, Statement};
        let backend = self.db.get_database_backend();
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let raw = format!("DELETE FROM {table} WHERE subject = ?");
        let sql = syathir_orm::rewrite_placeholders(backend, &raw);

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                sql.as_ref(),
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

/// Storage or driver implementation `RedisTokenStore` for token.
#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisTokenStore {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
    ttl: Duration,
}

#[cfg(feature = "redis")]
impl RedisTokenStore {
    pub fn connect(redis_url: &str) -> Result<Self> {
        Self::new(redis_url)
    }

    pub fn new(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| syathir_core::SyathirError::Config(format!("Invalid Redis URL: {e}")))?;
        Ok(Self {
            conn: syathir_redis::SharedRedisConn::new(client),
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
}

#[cfg(feature = "redis")]
#[async_trait]
impl TokenStore for RedisTokenStore {
    async fn issue_with_ttl(&self, subject: &str, ttl: Option<Duration>) -> Result<String> {
        use redis::AsyncCommands;
        let token = try_generate_secure_token()?;
        let hashed = hash_token(&token);
        let ttl_secs = ttl.unwrap_or(self.ttl).as_secs().max(1);
        let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
        let tok_key = format!("{}:t:{hashed}", self.prefix);
        let subj_key = format!("{}:s:{subject}", self.prefix);
        let subject_owned = subject.to_string();
        let prefix = self.prefix.clone();
        self.conn
            .exec_with_retry(|mut conn| {
                let tok_key = tok_key.clone();
                let subj_key = subj_key.clone();
                let hashed = hashed.clone();
                let subject_owned = subject_owned.clone();
                let prefix = prefix.clone();
                async move {
                    conn.set_ex::<_, _, ()>(&tok_key, &subject_owned, ttl_secs)
                        .await?;
                    conn.sadd::<_, _, ()>(&subj_key, &hashed).await?;
                    let current_ttl: i64 = conn.ttl(&subj_key).await.unwrap_or(-1);
                    if current_ttl < ttl_i64 {
                        conn.expire::<_, ()>(&subj_key, ttl_i64).await?;
                    }
                    let card: usize = conn.scard(&subj_key).await.unwrap_or(0);
                    if card > 32 {
                        if let Ok(members) = conn.smembers::<_, Vec<String>>(&subj_key).await {
                            if !members.is_empty() {
                                let mut pipe = redis::pipe();
                                for m in &members {
                                    pipe.cmd("EXISTS").arg(format!("{prefix}:t:{m}"));
                                }
                                if let Ok(flags) = pipe.query_async::<Vec<i64>>(&mut conn).await {
                                    let stale: Vec<String> = members
                                        .into_iter()
                                        .zip(flags)
                                        .filter_map(|(m, exists)| (exists == 0).then_some(m))
                                        .collect();
                                    if !stale.is_empty() {
                                        let _: () =
                                            conn.srem(&subj_key, &stale).await.unwrap_or(());
                                    }
                                }
                            }
                        }
                    }
                    Ok(())
                }
            })
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
        Ok(token)
    }

    async fn subject(&self, token: &str) -> Result<Option<String>> {
        use redis::AsyncCommands;
        let hashed = hash_token(token);
        let tok_key = format!("{}:t:{hashed}", self.prefix);
        self.conn
            .exec_with_retry(|mut conn| {
                let tok_key = tok_key.clone();
                async move { conn.get(&tok_key).await }
            })
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    async fn revoke(&self, token: &str) -> Result<()> {
        use redis::AsyncCommands;
        let hashed = hash_token(token);
        let tok_key = format!("{}:t:{hashed}", self.prefix);
        let subj: Option<String> = self
            .conn
            .exec_with_retry(|mut conn| {
                let tok_key = tok_key.clone();
                async move { conn.get(&tok_key).await }
            })
            .await
            .ok()
            .flatten();
        let prefix = self.prefix.clone();
        self.conn
            .exec_with_retry(|mut conn| {
                let tok_key = tok_key.clone();
                let subj = subj.clone();
                let hashed = hashed.clone();
                let prefix = prefix.clone();
                async move {
                    let _: () = conn.del(&tok_key).await?;
                    if let Some(ref s) = subj {
                        let subj_key = format!("{prefix}:s:{s}");
                        let _: () = conn.srem(&subj_key, &hashed).await.unwrap_or(());
                    }
                    Ok(())
                }
            })
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
    }

    async fn revoke_all_for_subject(&self, subject: &str) -> Result<usize> {
        use redis::AsyncCommands;
        let subj_key = format!("{}:s:{subject}", self.prefix);
        let prefix = self.prefix.clone();
        self.conn
            .exec_with_retry(|mut conn| {
                let subj_key = subj_key.clone();
                let prefix = prefix.clone();
                async move {
                    let hashes: Vec<String> = conn.smembers(&subj_key).await?;
                    let token_keys: Vec<String> =
                        hashes.iter().map(|h| format!("{prefix}:t:{h}")).collect();
                    let mut deleted = 0usize;
                    if !token_keys.is_empty() {
                        let mut pipe = redis::pipe();
                        for chunk in token_keys.chunks(500) {
                            pipe.cmd("DEL").arg(chunk);
                        }
                        let counts: Vec<i64> = pipe.query_async(&mut conn).await?;
                        for n in counts {
                            deleted += n.max(0) as usize;
                        }
                    }
                    let _: () = conn.del(&subj_key).await.unwrap_or(());
                    Ok(deleted)
                }
            })
            .await
            .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))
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

        assert_eq!(
            store.subject(&tok1).await.unwrap().as_deref(),
            Some("user-100")
        );
        assert_eq!(
            store.subject(&tok2).await.unwrap().as_deref(),
            Some("user-100")
        );
        assert_eq!(
            store.subject(&tok3).await.unwrap().as_deref(),
            Some("user-200")
        );

        store.revoke(&tok1).await.unwrap();
        assert!(store.subject(&tok1).await.unwrap().is_none());
        assert_eq!(
            store.subject(&tok2).await.unwrap().as_deref(),
            Some("user-100")
        );

        let count = store.revoke_all_for_subject("user-100").await.unwrap();
        assert_eq!(count, 1);
        assert!(store.subject(&tok2).await.unwrap().is_none());
        assert_eq!(
            store.subject(&tok3).await.unwrap().as_deref(),
            Some("user-200")
        );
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

        let replay = refresh_store
            .rotate(&access_store, &pair1.refresh_token)
            .await;
        assert!(replay.is_err());

        let after_compromise = refresh_store
            .rotate(&access_store, &pair2.refresh_token)
            .await;
        assert!(after_compromise.is_err());
    }

    #[tokio::test]
    async fn memory_token_store_caps_overflowing_ttl_to_bounded_instant() {
        let store = MemoryTokenStore::with_ttl(Duration::MAX);
        let before = Instant::now();
        let token = store.issue("overflow-user").await.unwrap();
        let after = Instant::now();

        let hashed = hash_token(&token);
        let exp = {
            let map = store.inner.read().await;
            map.get(&hashed).unwrap().expires_at
        };
        let exp = exp.expect("overflowing TTL must cap to a bounded instant, not None");
        let max_cap = after
            .checked_add(Duration::from_secs(86_400 * 3650))
            .unwrap_or(after);
        assert!(exp >= before);
        assert!(exp <= max_cap);
        assert_eq!(
            store.subject(&token).await.unwrap().as_deref(),
            Some("overflow-user")
        );
    }
}
