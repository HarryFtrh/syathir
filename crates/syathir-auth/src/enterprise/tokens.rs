use super::*;

/// `SessionRegistry` type for tokens.
#[derive(Clone)]
pub struct SessionRegistry {
    mem_fallback: Arc<MemorySessionRegistryStore>,
    store: Arc<dyn SessionRegistryStore>,
    external_store: bool,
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
            external_store: false,
        }
    }

    pub fn with_store(store: Arc<dyn SessionRegistryStore>) -> Self {
        Self {
            mem_fallback: Arc::new(MemorySessionRegistryStore::new()),
            store,
            external_store: true,
        }
    }

    fn warn_if_external(&self, method: &str) {
        if self.external_store {
            tracing::warn!(
                method,
                "Sync SessionRegistry::{method}() only mutates the in-memory fallback and bypasses the configured database/redis store; use the *_async() method instead"
            );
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
        Ok(Self::with_store(Arc::new(
            RedisSessionRegistryStore::from_url(redis_url)?,
        )))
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
        self.warn_if_external("register");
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
            refresh_family_id: None,
        };
        self.mem_fallback.register_sync(rec)
    }

    pub fn touch(&self, session_id: &str) -> bool {
        self.warn_if_external("touch");
        self.mem_fallback.touch_sync(session_id)
    }

    pub fn list_for_user(&self, user_id: i64) -> Vec<DeviceSession> {
        self.warn_if_external("list_for_user");
        self.mem_fallback.list_for_user_sync(user_id)
    }

    pub fn revoke(&self, session_id: &str) -> bool {
        self.warn_if_external("revoke");
        self.mem_fallback.revoke_sync(session_id)
    }

    pub fn revoke_others(&self, user_id: i64, keep_session_id: &str) -> usize {
        self.warn_if_external("revoke_others");
        self.mem_fallback
            .revoke_others_sync(user_id, keep_session_id)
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
        let expires_at = ttl.map(|d| {
            chrono::Duration::from_std(d)
                .ok()
                .and_then(|cd| now.checked_add_signed(cd))
                .or_else(|| now.checked_add_signed(chrono::Duration::days(365)))
                .unwrap_or(now)
        });
        let rec = DeviceSession {
            session_id: session_id.into(),
            user_id,
            ip_address,
            user_agent,
            scopes,
            created_at: now,
            last_used_at: now,
            expires_at,
            refresh_family_id: None,
        };
        self.store.register_session(rec).await
    }

    pub async fn touch_async(&self, session_id: &str) -> Result<bool> {
        self.store.touch_session(session_id).await
    }

    pub async fn get_async(&self, session_id: &str) -> Result<Option<DeviceSession>> {
        self.store.get_session(session_id).await
    }

    pub async fn attach_refresh_family_async(
        &self,
        session_id: &str,
        family_id: &str,
    ) -> Result<bool> {
        self.store
            .attach_refresh_family(session_id, family_id)
            .await
    }

    pub async fn list_for_user_async(&self, user_id: i64) -> Result<Vec<DeviceSession>> {
        self.store.list_user_sessions(user_id).await
    }

    pub async fn revoke_async(&self, session_id: &str) -> Result<bool> {
        self.store.revoke_session(session_id).await
    }

    pub async fn revoke_others_async(&self, user_id: i64, keep_session_id: &str) -> Result<usize> {
        self.store
            .revoke_other_sessions(user_id, keep_session_id)
            .await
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

/// `ImpersonationContext` type for tokens.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpersonationContext {
    pub actor_user_id: i64,
    pub target_user_id: i64,
    pub reason: String,
    pub started_at: chrono::DateTime<chrono::Utc>,
}

/// Event or record entry `ImpersonationAuditEvent` for tokens.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ImpersonationAuditEvent {
    pub action: String,
    pub actor_user_id: i64,
    pub target_user_id: i64,
    pub reason: String,
    pub timestamp: chrono::DateTime<chrono::Utc>,
}

impl ImpersonationContext {
    pub fn start(
        actor_user_id: i64,
        target_user_id: i64,
        reason: impl Into<String>,
    ) -> (Self, ImpersonationAuditEvent) {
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

const MAX_CONSUMED_PURPOSE_JTIS: usize = 50_000;

static CONSUMED_PURPOSE_JTIS: std::sync::OnceLock<
    std::sync::Mutex<std::collections::HashMap<String, i64>>,
> = std::sync::OnceLock::new();

fn consumed_purpose_jtis() -> &'static std::sync::Mutex<std::collections::HashMap<String, i64>> {
    CONSUMED_PURPOSE_JTIS.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn sign_purpose_token(purpose: &str, subject: &str, ttl_secs: u64, secret: &str) -> Result<String> {
    if secret.len() < 16 {
        return Err(SyathirError::Config(
            "Signing secret must be at least 16 bytes".into(),
        ));
    }
    let ttl_i64 = i64::try_from(ttl_secs).unwrap_or(i64::MAX);
    let exp = chrono::Utc::now().timestamp().saturating_add(ttl_i64);
    let mut jti_bytes = [0u8; 16];
    getrandom::fill(&mut jti_bytes).map_err(|e| {
        SyathirError::Internal(format!("OS CSPRNG error generating token jti: {e}"))
    })?;
    let jti = hex::encode(jti_bytes);
    let encoded_subject = URL_SAFE_NO_PAD.encode(subject.as_bytes());
    let payload = format!("{purpose}|{encoded_subject}|{exp}|{jti}");
    let encoded_payload = URL_SAFE_NO_PAD.encode(payload.as_bytes());
    let mut mac = HmacSha256::new_from_slice(secret.as_bytes())
        .map_err(|_| SyathirError::Config("Invalid signing secret".into()))?;
    mac.update(encoded_payload.as_bytes());
    let sig = URL_SAFE_NO_PAD.encode(mac.finalize().into_bytes());
    Ok(format!("{encoded_payload}.{sig}"))
}

fn verify_purpose_token_parts(
    purpose: &str,
    token: &str,
    secret: &str,
) -> Result<(String, i64, Option<String>)> {
    if secret.len() < 16 {
        return Err(SyathirError::Config(
            "Signing secret must be at least 16 bytes".into(),
        ));
    }
    let (encoded_payload, encoded_sig) = token.split_once('.').ok_or(SyathirError::Unauthorized)?;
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
    let mut parts = payload.splitn(4, '|');
    let tok_purpose = parts.next().ok_or(SyathirError::Unauthorized)?;
    let encoded_subject = parts.next().ok_or(SyathirError::Unauthorized)?;
    let exp: i64 = parts
        .next()
        .and_then(|s| s.parse().ok())
        .ok_or(SyathirError::Unauthorized)?;
    let jti = parts
        .next()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToString::to_string);

    if tok_purpose != purpose || chrono::Utc::now().timestamp() > exp {
        return Err(SyathirError::Unauthorized);
    }
    let subject_bytes = URL_SAFE_NO_PAD
        .decode(encoded_subject)
        .map_err(|_| SyathirError::Unauthorized)?;
    let subject = String::from_utf8(subject_bytes).map_err(|_| SyathirError::Unauthorized)?;
    Ok((subject, exp, jti))
}

fn verify_purpose_token(purpose: &str, token: &str, secret: &str) -> Result<String> {
    verify_purpose_token_parts(purpose, token, secret).map(|(subj, _, _)| subj)
}

fn verify_and_consume_purpose_token(purpose: &str, token: &str, secret: &str) -> Result<String> {
    let (subject, exp, jti_opt) = verify_purpose_token_parts(purpose, token, secret)?;
    let replay_key = jti_opt.unwrap_or_else(|| {
        let digest = Sha256::digest(token.as_bytes());
        format!("tok:{}", hex::encode(digest))
    });
    let scoped_key = format!("{purpose}:{replay_key}");
    let now = chrono::Utc::now().timestamp();
    let mut guard = consumed_purpose_jtis()
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if guard
        .get(&scoped_key)
        .is_some_and(|&stored_exp| stored_exp >= now)
    {
        return Err(SyathirError::Unauthorized);
    }
    if guard.len() >= MAX_CONSUMED_PURPOSE_JTIS {
        guard.retain(|_, &mut stored_exp| stored_exp >= now);
    }
    if guard.len() >= MAX_CONSUMED_PURPOSE_JTIS {
        // Fail closed rather than evicting unexpired consumed JTIs (which would allow replay).
        return Err(SyathirError::Internal(
            "Purpose token replay cache at capacity; configure DatabasePurposeTokenStore or RedisPurposeTokenStore"
                .into(),
        ));
    }
    guard.insert(scoped_key, exp);
    Ok(subject)
}

pub fn generate_magic_link_token(email: &str, ttl_secs: u64, secret: &str) -> Result<String> {
    sign_purpose_token("magic_link", email, ttl_secs, secret)
}

pub fn verify_magic_link_token(token: &str, secret: &str) -> Result<String> {
    verify_purpose_token("magic_link", token, secret)
}

pub fn verify_and_consume_magic_link_token(token: &str, secret: &str) -> Result<String> {
    verify_and_consume_purpose_token("magic_link", token, secret)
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

pub fn verify_and_consume_email_verification_token(token: &str, secret: &str) -> Result<String> {
    verify_and_consume_purpose_token("email_verify", token, secret)
}

/// Trait defining `PurposeTokenStore` behavior for tokens.
#[async_trait]
pub trait PurposeTokenStore: Send + Sync {
    /// Atomically mark `jti` as consumed until `expires_at_secs` (Unix timestamp).
    /// Returns `Ok(true)` if newly consumed (first use), or `Ok(false)` if already consumed.
    async fn consume_jti(&self, jti: &str, expires_at_secs: i64) -> Result<bool>;
}

/// Storage or driver implementation `MemoryPurposeTokenStore` for tokens.
#[derive(Clone)]
pub struct MemoryPurposeTokenStore {
    consumed: Arc<std::sync::Mutex<HashMap<String, i64>>>,
    max_entries: usize,
}

impl Default for MemoryPurposeTokenStore {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryPurposeTokenStore {
    pub fn new() -> Self {
        Self {
            consumed: Arc::new(std::sync::Mutex::new(HashMap::new())),
            max_entries: MAX_CONSUMED_PURPOSE_JTIS,
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(16);
        self
    }
}

#[async_trait]
impl PurposeTokenStore for MemoryPurposeTokenStore {
    async fn consume_jti(&self, jti: &str, expires_at_secs: i64) -> Result<bool> {
        let now = chrono::Utc::now().timestamp();
        let mut guard = self
            .consumed
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard.get(jti).is_some_and(|&stored_exp| stored_exp >= now) {
            return Ok(false);
        }
        if guard.len() >= self.max_entries {
            guard.retain(|_, &mut stored_exp| stored_exp >= now);
        }
        if guard.len() >= self.max_entries {
            // Fail closed rather than evicting unexpired consumed JTIs (which would allow replay).
            return Err(SyathirError::Internal(
                "MemoryPurposeTokenStore replay cache at capacity".into(),
            ));
        }
        guard.insert(jti.to_string(), expires_at_secs);
        Ok(true)
    }
}

#[cfg(feature = "database")]
pub const DEFAULT_PURPOSE_TOKENS_TABLE: &str = "auth_purpose_tokens";

/// Storage or driver implementation `DatabasePurposeTokenStore` for tokens.
#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabasePurposeTokenStore {
    db: syathir_orm::Db,
    table_name: String,
}

#[cfg(feature = "database")]
impl DatabasePurposeTokenStore {
    pub const DEFAULT_TABLE: &'static str = DEFAULT_PURPOSE_TOKENS_TABLE;

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            table_name: DEFAULT_PURPOSE_TOKENS_TABLE.to_string(),
        }
    }

    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db: syathir_orm::Db { conn: db },
            table_name: DEFAULT_PURPOSE_TOKENS_TABLE.to_string(),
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
                    jti VARCHAR(255) PRIMARY KEY, \
                    expires_at_secs BIGINT NOT NULL, \
                    INDEX idx_{table}_exp (expires_at_secs)\
                )"
            )
        } else {
            format!(
                "CREATE TABLE IF NOT EXISTS {table} (\
                    jti VARCHAR(255) PRIMARY KEY, \
                    expires_at_secs BIGINT NOT NULL\
                )"
            )
        };
        self.db
            .exec(&sql, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table}: {e}")))?;
        if backend != syathir_orm::Backend::MySql {
            let idx_sql =
                format!("CREATE INDEX IF NOT EXISTS idx_{table}_exp ON {table} (expires_at_secs)");
            self.db
                .exec(&idx_sql, syathir_orm::params![])
                .await
                .map_err(|e| {
                    SyathirError::Database(format!("Failed to create index on {table}: {e}"))
                })?;
        }
        Ok(())
    }

    pub async fn prune_expired(&self) -> Result<usize> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let now = chrono::Utc::now().timestamp();
        let sql = format!(
            "DELETE FROM {table} WHERE expires_at_secs < {}",
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let affected = self
            .db
            .exec(&sql, syathir_orm::params![now])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(affected as usize)
    }
}

#[cfg(feature = "database")]
#[async_trait]
impl PurposeTokenStore for DatabasePurposeTokenStore {
    async fn consume_jti(&self, jti: &str, expires_at_secs: i64) -> Result<bool> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.backend();
        let now = chrono::Utc::now().timestamp();
        let del_raw = format!("DELETE FROM {table} WHERE jti = ? AND expires_at_secs < ?");
        let del_sql = syathir_orm::rewrite_placeholders(backend, &del_raw);
        let _ = self
            .db
            .exec(&del_sql, syathir_orm::params![jti.to_string(), now])
            .await;

        let ins_sql = match backend {
            syathir_orm::Backend::Postgres => format!(
                "INSERT INTO {table} (jti, expires_at_secs) VALUES ($1, $2) ON CONFLICT (jti) DO NOTHING"
            ),
            syathir_orm::Backend::Sqlite => format!(
                "INSERT OR IGNORE INTO {table} (jti, expires_at_secs) VALUES (?, ?)"
            ),
            syathir_orm::Backend::MySql => format!(
                "INSERT IGNORE INTO {table} (jti, expires_at_secs) VALUES (?, ?)"
            ),
        };
        let affected = self
            .db
            .exec(
                &ins_sql,
                syathir_orm::params![jti.to_string(), expires_at_secs],
            )
            .await
            .map_err(|e| {
                SyathirError::Database(format!("DatabasePurposeTokenStore consume error: {e}"))
            })?;
        Ok(affected > 0)
    }
}

/// Storage or driver implementation `RedisPurposeTokenStore` for tokens.
#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisPurposeTokenStore {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
}

#[cfg(feature = "redis")]
impl RedisPurposeTokenStore {
    pub fn from_url(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url).map_err(|e| {
            SyathirError::Config(format!("Invalid Redis purpose token store URL: {e}"))
        })?;
        Ok(Self::new(client))
    }

    pub fn new(client: redis::Client) -> Self {
        Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix: "syathir:purpose_jti".to_string(),
        }
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl PurposeTokenStore for RedisPurposeTokenStore {
    async fn consume_jti(&self, jti: &str, expires_at_secs: i64) -> Result<bool> {
        let ttl_secs = expires_at_secs
            .saturating_sub(chrono::Utc::now().timestamp())
            .max(1) as u64;
        let key = format!("{}:{jti}", self.prefix);
        let set: Option<String> = self
            .conn
            .exec_no_retry(|mut conn| {
                let key = key.clone();
                async move {
                    redis::cmd("SET")
                        .arg(&key)
                        .arg("1")
                        .arg("EX")
                        .arg(ttl_secs)
                        .arg("NX")
                        .query_async(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| {
                SyathirError::Database(format!("Redis purpose token SET NX error: {e}"))
            })?;
        Ok(set.is_some())
    }
}

async fn verify_and_consume_purpose_token_with(
    purpose: &str,
    token: &str,
    secret: &str,
    store: &dyn PurposeTokenStore,
) -> Result<String> {
    let (subject, exp, jti_opt) = verify_purpose_token_parts(purpose, token, secret)?;
    let replay_key = jti_opt.unwrap_or_else(|| {
        let digest = Sha256::digest(token.as_bytes());
        format!("tok:{}", hex::encode(digest))
    });
    let scoped_key = format!("{purpose}:{replay_key}");
    let newly_consumed = store.consume_jti(&scoped_key, exp).await?;
    if !newly_consumed {
        return Err(SyathirError::Unauthorized);
    }
    Ok(subject)
}

pub async fn verify_and_consume_magic_link_token_with(
    token: &str,
    secret: &str,
    store: &dyn PurposeTokenStore,
) -> Result<String> {
    verify_and_consume_purpose_token_with("magic_link", token, secret, store).await
}

pub async fn verify_and_consume_email_verification_token_with(
    token: &str,
    secret: &str,
    store: &dyn PurposeTokenStore,
) -> Result<String> {
    verify_and_consume_purpose_token_with("email_verify", token, secret, store).await
}
