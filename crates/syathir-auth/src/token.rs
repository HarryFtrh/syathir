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
            let hard_cap_hit = map.len() >= MAX_TOKEN_CACHE_SIZE * 2;
            let should_prune = hard_cap_hit || {
                let last = *self.last_pruned.read().await;
                now.duration_since(last) >= Duration::from_secs(10)
            };
            if should_prune {
                *self.last_pruned.write().await = now;
                map.retain(|_, entry| entry.expires_at.map(|exp| exp > now).unwrap_or(true));
                if map.len() > MAX_TOKEN_CACHE_SIZE {
                    let evict_count = (map.len() - MAX_TOKEN_CACHE_SIZE).max(1_000).min(map.len());
                    let mut by_exp: Vec<(String, Option<Instant>)> = map
                        .iter()
                        .map(|(k, v)| (k.clone(), v.expires_at))
                        .collect();
                    by_exp.sort_by_key(|(_, exp)| exp.unwrap_or_else(|| now + Duration::from_secs(86_400 * 3650)));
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
    pub fn connect(redis_url: &str) -> Result<Self> {
        Self::new(redis_url)
    }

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
                conn = self.conn().await?;
                let _: () = conn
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
        client: redis::Client,
        conn: Arc<tokio::sync::Mutex<Option<redis::aio::MultiplexedConnection>>>,
        prefix: String,
    },
}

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
            backend: RefreshBackend::Memory(Arc::new(RwLock::new(HashMap::new()))),
        }
    }

    /// Create a multi-node database-backed refresh token store (auto-ensures `auth_refresh_tokens`).
    #[cfg(feature = "database")]
    pub async fn database(db: Arc<syathir_orm::DatabaseConnection>) -> Result<Self> {
        let base = Self::from_env();
        let store = Self {
            access_ttl: base.access_ttl,
            refresh_ttl: base.refresh_ttl,
            backend: RefreshBackend::Database {
                db,
                table_name: "auth_refresh_tokens".to_string(),
            },
        };
        store.ensure_table().await?;
        Ok(store)
    }

    /// Create a multi-node Redis-backed refresh token store.
    #[cfg(feature = "redis")]
    pub fn redis(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| syathir_core::SyathirError::Config(format!("Invalid Redis URL for RefreshTokenStore: {e}")))?;
        let base = Self::from_env();
        let prefix = syathir_core::env_or("AUTH_REFRESH_REDIS_PREFIX", "syathir:auth:refresh");
        Ok(Self {
            access_ttl: base.access_ttl,
            refresh_ttl: base.refresh_ttl,
            backend: RefreshBackend::Redis {
                client,
                conn: Arc::new(tokio::sync::Mutex::new(None)),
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

    #[cfg(feature = "redis")]
    async fn redis_conn(
        client: &redis::Client,
        conn: &Arc<tokio::sync::Mutex<Option<redis::aio::MultiplexedConnection>>>,
    ) -> Result<redis::aio::MultiplexedConnection> {
        let mut guard = conn.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let fresh = client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| syathir_core::SyathirError::Internal(format!("Redis refresh store connection error: {e}")))?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    async fn save_record(&self, hash: String, subject: String, family_id: String) -> Result<()> {
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let mut map = records.write().await;
                if map.len() >= MAX_TOKEN_CACHE_SIZE {
                    let now = Instant::now();
                    map.retain(|_, r| r.expires_at > now);
                    if map.len() >= MAX_TOKEN_CACHE_SIZE {
                        let excess = map.len() - MAX_TOKEN_CACHE_SIZE + 1;
                        let mut by_exp: Vec<(String, Instant)> =
                            map.iter().map(|(k, v)| (k.clone(), v.expires_at)).collect();
                        by_exp.sort_by_key(|(_, exp)| *exp);
                        for (k, _) in by_exp.into_iter().take(excess) {
                            map.remove(&k);
                        }
                    }
                }
                map.insert(
                    hash,
                    RefreshRecord {
                        subject,
                        family_id,
                        expires_at: Instant::now() + self.refresh_ttl,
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
                let (p1, p2, p3, p4) = if backend == syathir_orm::DatabaseBackend::Postgres {
                    ("$1", "$2", "$3", "$4")
                } else {
                    ("?", "?", "?", "?")
                };
                let sql = format!(
                    "INSERT INTO {tbl} (token_hash, subject, family_id, expires_at_ms, used) \
                     VALUES ({p1}, {p2}, {p3}, {p4}, 0)"
                );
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
            RefreshBackend::Redis { client, conn, prefix } => {
                use redis::AsyncCommands;
                let ttl_secs = self.refresh_ttl.as_secs().max(1);
                let now_ms = chrono::Utc::now().timestamp_millis();
                let exp_ms = now_ms.saturating_add(i64::try_from(self.refresh_ttl.as_millis()).unwrap_or(i64::MAX));
                let rec = PersistedRefreshRecord {
                    subject: subject.clone(),
                    family_id: family_id.clone(),
                    expires_at_ms: exp_ms,
                    used: false,
                };
                let payload = serde_json::to_string(&rec)
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                let mut c = Self::redis_conn(client, conn).await?;
                let rk = format!("{prefix}:rt:{hash}");
                let sk = format!("{prefix}:subj:{subject}");
                let fk = format!("{prefix}:fam:{family_id}");
                let _: () = c.set_ex(&rk, payload, ttl_secs).await
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                let _: () = c.sadd(&sk, &hash).await
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                let _: () = c.expire(&sk, ttl_secs as i64).await
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                let _: () = c.sadd(&fk, &hash).await
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                let _: () = c.expire(&fk, ttl_secs as i64).await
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
        self.issue_in_family(access_store, subject, &family_id).await
    }

    /// Issue a refresh token in a new family without minting a redundant access token (fallible CSPRNG).
    pub async fn try_issue_refresh_only(&self, subject: &str) -> Result<String> {
        let family_id = uuid::Uuid::new_v4().to_string();
        let refresh_token = try_generate_secure_token()?;
        let hash = hash_token(&refresh_token);
        self.save_record(hash, subject.to_string(), family_id).await?;
        Ok(refresh_token)
    }

    /// Issue a refresh token in a new family without minting a redundant access token.
    pub async fn issue_refresh_only(&self, subject: &str) -> String {
        let family_id = uuid::Uuid::new_v4().to_string();
        let refresh_token = generate_secure_token();
        let hash = hash_token(&refresh_token);
        let _ = self.save_record(hash, subject.to_string(), family_id).await;
        refresh_token
    }

    /// Revoke all refresh tokens belonging to `subject` (call on logout_all, password reset/change, suspension).
    pub async fn revoke_all_for_subject(&self, subject: &str) -> usize {
        match &self.backend {
            RefreshBackend::Memory(records) => {
                let mut map = records.write().await;
                let before = map.len();
                map.retain(|_, r| r.subject != subject);
                before.saturating_sub(map.len())
            }
            #[cfg(feature = "database")]
            RefreshBackend::Database { db, table_name } => {
                use syathir_orm::{ConnectionTrait, Statement};
                let Ok(tbl) = syathir_orm::validate_sql_ident(table_name) else {
                    return 0;
                };
                let backend = db.get_database_backend();
                let p1 = if backend == syathir_orm::DatabaseBackend::Postgres { "$1" } else { "?" };
                let sql = format!("DELETE FROM {tbl} WHERE subject = {p1}");
                db.execute(Statement::from_sql_and_values(
                    backend,
                    sql,
                    vec![subject.to_string().into()],
                ))
                .await
                .map(|r| r.rows_affected() as usize)
                .unwrap_or(0)
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { client, conn, prefix } => {
                use redis::AsyncCommands;
                let Ok(mut c) = Self::redis_conn(client, conn).await else {
                    return 0;
                };
                let sk = format!("{prefix}:subj:{subject}");
                let hashes: Vec<String> = c.smembers(&sk).await.unwrap_or_default();
                let count = hashes.len();
                for h in hashes {
                    let _: std::result::Result<(), _> = c.del(format!("{prefix}:rt:{h}")).await;
                }
                let _: std::result::Result<(), _> = c.del(&sk).await;
                count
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
                let p1 = if backend == syathir_orm::DatabaseBackend::Postgres { "$1" } else { "?" };
                let p2 = if backend == syathir_orm::DatabaseBackend::Postgres { "$2" } else { "?" };
                let now_ms = chrono::Utc::now().timestamp_millis();
                let sql = format!(
                    "SELECT subject FROM {tbl} WHERE token_hash = {p1} AND used = 0 AND expires_at_ms > {p2}"
                );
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
            RefreshBackend::Redis { client, conn, prefix } => {
                use redis::AsyncCommands;
                let mut c = Self::redis_conn(client, conn).await.ok()?;
                let raw: Option<String> = c.get(format!("{prefix}:rt:{hash}")).await.ok()?;
                let rec: PersistedRefreshRecord = serde_json::from_str(&raw?).ok()?;
                if rec.used || chrono::Utc::now().timestamp_millis() >= rec.expires_at_ms {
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
        let refresh_token = try_generate_secure_token()?;
        let hash = hash_token(&refresh_token);
        self.save_record(hash, subject.to_string(), family_id.to_string())
            .await?;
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
                let p1 = if backend == syathir_orm::DatabaseBackend::Postgres { "$1" } else { "?" };
                let sel_sql = format!(
                    "SELECT subject, family_id, expires_at_ms, used FROM {tbl} WHERE token_hash = {p1}"
                );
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
                let subj: String = row.try_get("", "subject")
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                let fam: String = row.try_get("", "family_id")
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                let exp_ms: i64 = row.try_get("", "expires_at_ms")
                    .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                let used_i: i32 = row.try_get::<i32>("", "used")
                    .or_else(|_| row.try_get::<i64>("", "used").map(|v| v as i32))
                    .or_else(|_| row.try_get::<bool>("", "used").map(|b| if b { 1 } else { 0 }))
                    .unwrap_or(0);
                let now_ms = chrono::Utc::now().timestamp_millis();
                if used_i != 0 {
                    let del_fam = format!("DELETE FROM {tbl} WHERE family_id = {p1}");
                    let _ = db
                        .execute(Statement::from_sql_and_values(backend, del_fam, vec![fam.into()]))
                        .await;
                    reused_subject = Some(subj);
                    None
                } else if now_ms >= exp_ms {
                    let del_tok = format!("DELETE FROM {tbl} WHERE token_hash = {p1}");
                    let _ = db
                        .execute(Statement::from_sql_and_values(backend, del_tok, vec![hash.into()]))
                        .await;
                    return Err(syathir_core::SyathirError::Unauthorized);
                } else {
                    let mark_sql = format!("UPDATE {tbl} SET used = 1 WHERE token_hash = {p1} AND used = 0");
                    let res = db
                        .execute(Statement::from_sql_and_values(backend, mark_sql, vec![hash.into()]))
                        .await
                        .map_err(|e| syathir_core::SyathirError::Database(e.to_string()))?;
                    if res.rows_affected() == 0 {
                        let del_fam = format!("DELETE FROM {tbl} WHERE family_id = {p1}");
                        let _ = db
                            .execute(Statement::from_sql_and_values(backend, del_fam, vec![fam.into()]))
                            .await;
                        reused_subject = Some(subj);
                        None
                    } else {
                        Some((subj, fam))
                    }
                }
            }
            #[cfg(feature = "redis")]
            RefreshBackend::Redis { client, conn, prefix } => {
                const ROTATE_LUA: &str = r#"
local raw = redis.call('GET', KEYS[1])
if not raw then return {'MISSING'} end
local ok, rec = pcall(cjson.decode, raw)
if not ok or type(rec) ~= 'table' then return {'MISSING'} end
local now_ms = tonumber(ARGV[1])
local exp_ms = tonumber(rec.expires_at_ms) or 0
if rec.used == true then
    local fk = ARGV[2] .. ':fam:' .. tostring(rec.family_id or '')
    local hashes = redis.call('SMEMBERS', fk)
    for _, h in ipairs(hashes) do
        redis.call('DEL', ARGV[2] .. ':rt:' .. h)
    end
    redis.call('DEL', fk)
    return {'REUSED', tostring(rec.subject or '')}
end
if now_ms >= exp_ms then
    redis.call('DEL', KEYS[1])
    return {'EXPIRED'}
end
rec.used = true
local rem = math.floor((exp_ms - now_ms) / 1000)
if rem < 1 then rem = 1 end
redis.call('SET', KEYS[1], cjson.encode(rec), 'EX', rem)
return {'OK', tostring(rec.subject or ''), tostring(rec.family_id or '')}
"#;
                let mut c = Self::redis_conn(client, conn).await?;
                let rk = format!("{prefix}:rt:{hash}");
                let now_ms = chrono::Utc::now().timestamp_millis();
                let script = redis::Script::new(ROTATE_LUA);
                let reply: Vec<String> = script
                    .key(&rk)
                    .arg(now_ms)
                    .arg(prefix)
                    .invoke_async(&mut c)
                    .await
                    .map_err(|e| syathir_core::SyathirError::Internal(e.to_string()))?;
                match reply.first().map(String::as_str) {
                    Some("OK") if reply.len() >= 3 => {
                        Some((reply[1].clone(), reply[2].clone()))
                    }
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
