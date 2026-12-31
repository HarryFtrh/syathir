use async_trait::async_trait;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

pub const MAX_THROTTLE_CACHE_SIZE: usize = 10_000;

pub const DEFAULT_MAX_ATTEMPTS: u32 = syathir_core::DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS;
pub const DEFAULT_WINDOW_SECS: u64 = syathir_core::DEFAULT_AUTH_THROTTLE_WINDOW_SECS;
pub const DEFAULT_LOCKOUT_SECS: u64 = syathir_core::DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS;

/// Configuration options for `ThrottleConfig` in throttle.
#[derive(Debug, Clone)]
pub struct ThrottleConfig {
    pub max_attempts: u32,

    pub window: Duration,

    pub lockout: Duration,
}

impl Default for ThrottleConfig {
    fn default() -> Self {
        let max_attempts =
            syathir_core::env_parse("AUTH_THROTTLE_MAX_ATTEMPTS", DEFAULT_MAX_ATTEMPTS)
                .unwrap_or(DEFAULT_MAX_ATTEMPTS);
        let window_secs = syathir_core::env_parse("AUTH_THROTTLE_WINDOW_SECS", DEFAULT_WINDOW_SECS)
            .unwrap_or(DEFAULT_WINDOW_SECS);
        let lockout_secs =
            syathir_core::env_parse("AUTH_THROTTLE_LOCKOUT_SECS", DEFAULT_LOCKOUT_SECS)
                .unwrap_or(DEFAULT_LOCKOUT_SECS);
        Self {
            max_attempts,
            window: Duration::from_secs(window_secs),
            lockout: Duration::from_secs(lockout_secs),
        }
    }
}

/// Trait defining `ThrottleStore` behavior for throttle.
#[async_trait]
pub trait ThrottleStore: Send + Sync {
    async fn check(&self, key: &str, config: &ThrottleConfig) -> std::result::Result<(), u64>;
    async fn record_failure(&self, key: &str, config: &ThrottleConfig) -> bool;
    async fn clear(&self, key: &str);
}

#[derive(Debug, Clone)]
struct AttemptRecord {
    attempts: Vec<Instant>,
    locked_until: Option<Instant>,
}

/// Storage or driver implementation `MemoryThrottleStore` for throttle.
#[derive(Debug, Clone, Default)]
pub struct MemoryThrottleStore {
    records: Arc<RwLock<HashMap<String, AttemptRecord>>>,
}

impl MemoryThrottleStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ThrottleStore for MemoryThrottleStore {
    async fn check(&self, key: &str, _config: &ThrottleConfig) -> std::result::Result<(), u64> {
        let now = Instant::now();
        let records = self.records.read().await;
        if let Some(record) = records.get(key) {
            if let Some(locked_until) = record.locked_until {
                if now < locked_until {
                    let remaining = locked_until.duration_since(now).as_secs();
                    return Err(remaining.max(1));
                }
            }
        }
        Ok(())
    }

    async fn record_failure(&self, key: &str, config: &ThrottleConfig) -> bool {
        let now = Instant::now();
        let mut records = self.records.write().await;

        if !records.contains_key(key) && records.len() >= MAX_THROTTLE_CACHE_SIZE {
            let window = config.window;
            records.retain(|_, rec| {
                if let Some(locked) = rec.locked_until {
                    now < locked
                } else {
                    rec.attempts
                        .iter()
                        .any(|&t| now.duration_since(t) <= window)
                }
            });
            if records.len() >= MAX_THROTTLE_CACHE_SIZE {
                let target_remove = (records.len() - MAX_THROTTLE_CACHE_SIZE + 1).max(256);
                let mut unlocked_candidates: Vec<(String, Instant)> = records
                    .iter()
                    .filter(|(_, r)| r.locked_until.is_none_or(|u| now >= u))
                    .map(|(k, r)| {
                        let oldest = r.attempts.first().copied().unwrap_or(now);
                        (k.clone(), oldest)
                    })
                    .collect();
                unlocked_candidates.sort_by_key(|(_, t)| *t);
                let mut removed = 0;
                for (k, _) in unlocked_candidates.into_iter().take(target_remove) {
                    records.remove(&k);
                    removed += 1;
                }
                if removed == 0 && records.len() >= MAX_THROTTLE_CACHE_SIZE {
                    if let Some(oldest_locked_key) = records
                        .iter()
                        .min_by_key(|(_, r)| r.locked_until.unwrap_or(now))
                        .map(|(k, _)| k.clone())
                    {
                        records.remove(&oldest_locked_key);
                    }
                }
            }
        }

        let entry = records
            .entry(key.to_string())
            .or_insert_with(|| AttemptRecord {
                attempts: Vec::new(),
                locked_until: None,
            });

        if let Some(locked) = entry.locked_until {
            if now >= locked {
                entry.locked_until = None;
            }
        }

        entry
            .attempts
            .retain(|&t| now.duration_since(t) <= config.window);
        entry.attempts.push(now);

        if entry.attempts.len() as u32 >= config.max_attempts {
            let locked_until = now
                .checked_add(config.lockout)
                .or_else(|| now.checked_add(Duration::from_secs(86_400 * 365)))
                .unwrap_or(now);
            entry.locked_until = Some(locked_until);
            entry.attempts.clear();
            true
        } else {
            false
        }
    }

    async fn clear(&self, key: &str) {
        let mut records = self.records.write().await;
        records.remove(key);
    }
}

#[cfg(feature = "database")]
use syathir_orm::SqlExt;

#[cfg(feature = "database")]
pub const DEFAULT_THROTTLE_TABLE: &str = "_syathir_login_throttles";

/// Storage or driver implementation `DatabaseThrottleStore` for throttle.
#[cfg(feature = "database")]
#[derive(Clone)]
pub struct DatabaseThrottleStore {
    db: syathir_orm::Db,
    table_name: String,
    fallback: MemoryThrottleStore,
}

#[cfg(feature = "database")]
impl DatabaseThrottleStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            table_name: DEFAULT_THROTTLE_TABLE.to_string(),
            fallback: MemoryThrottleStore::new(),
        }
    }

    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db: syathir_orm::Db { conn: db },
            table_name: DEFAULT_THROTTLE_TABLE.to_string(),
            fallback: MemoryThrottleStore::new(),
        }
    }

    pub fn with_table(mut self, table_name: impl Into<String>) -> Self {
        self.table_name = table_name.into();
        self
    }

    pub async fn ensure_table(&self) -> syathir_core::Result<()> {
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (\
                throttle_key VARCHAR(255) PRIMARY KEY, \
                attempts INT NOT NULL DEFAULT 0, \
                window_started_at_ms BIGINT NOT NULL, \
                locked_until_ms BIGINT NOT NULL DEFAULT 0\
            )"
        );
        self.db
            .exec(&sql, syathir_orm::params![])
            .await
            .map_err(|e| {
                syathir_core::SyathirError::Database(format!("Failed to create {table}: {e}"))
            })?;
        Ok(())
    }
}

#[cfg(feature = "database")]
#[async_trait]
impl ThrottleStore for DatabaseThrottleStore {
    async fn check(&self, key: &str, config: &ThrottleConfig) -> std::result::Result<(), u64> {
        use syathir_orm::RowExt;
        let table = match syathir_orm::validate_sql_ident(&self.table_name) {
            Ok(t) => t,
            Err(err) => {
                tracing::error!(error = %err, table = %self.table_name, "Invalid throttle table identifier; falling back to local memory throttler");
                return self.fallback.check(key, config).await;
            }
        };
        self.fallback.check(key, config).await?;
        let sql = format!(
            "SELECT locked_until_ms FROM {table} WHERE throttle_key = {}",
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        let row_opt = match self
            .db
            .query_one(&sql, syathir_orm::params![key.to_string()])
            .await
        {
            Ok(opt) => opt,
            Err(err) => {
                tracing::error!(error = %err, "DatabaseThrottleStore::check failed; falling back to local memory throttler");
                return self.fallback.check(key, config).await;
            }
        };
        let Some(row) = row_opt else {
            return Ok(());
        };
        let locked_until_ms = row.i64_or("locked_until_ms", 0);
        let now_ms = syathir_core::current_timestamp_ms();
        if locked_until_ms > now_ms {
            let rem_secs = ((locked_until_ms - now_ms) as u64).div_ceil(1000);
            return Err(rem_secs.max(1));
        }
        Ok(())
    }

    async fn record_failure(&self, key: &str, config: &ThrottleConfig) -> bool {
        use syathir_orm::RowExt;
        let table_ref = match syathir_orm::validate_sql_ident(&self.table_name) {
            Ok(t) => t,
            Err(err) => {
                tracing::error!(error = %err, table = %self.table_name, "Invalid throttle table identifier; falling back to local memory throttler");
                return self.fallback.record_failure(key, config).await;
            }
        };
        let table = table_ref.to_string();
        let now_ms = syathir_core::current_timestamp_ms();
        let window_ms = i64::try_from(config.window.as_millis()).unwrap_or(i64::MAX);
        let lockout_ms = i64::try_from(config.lockout.as_millis()).unwrap_or(i64::MAX);

        let backend = self.db.backend();
        let key_owned = key.to_string();
        let max_attempts = config.max_attempts;
        let res = self
            .db
            .transaction_with_options(
                syathir_orm::TxOptions::default().lock_timeout(std::time::Duration::from_secs(2)),
                move |tx| {
                Box::pin(async move {
                    let lock_suffix = match backend {
                        syathir_orm::Backend::Postgres | syathir_orm::Backend::MySql => " FOR UPDATE",
                        syathir_orm::Backend::Sqlite => "",
                    };
                    let sel = format!(
                        "SELECT attempts, window_started_at_ms, locked_until_ms FROM {table} WHERE throttle_key = {}{lock_suffix}",
                        syathir_orm::sql_placeholder(backend, 1)
                    );
                    let existing = tx.query_one(&sel, syathir_orm::params![key_owned.clone()]).await?;
                    let (new_attempts, new_window_start, new_locked_until, locked_now) =
                        match existing {
                            Some(row) => {
                                let prev_attempts = row.i64_or("attempts", 0).max(0) as u32;
                                let win_start = row.i64_or("window_started_at_ms", now_ms);
                                let prev_locked = row.i64_or("locked_until_ms", 0);
                                if prev_locked > now_ms {
                                    (0u32, win_start, prev_locked, true)
                                } else {
                                    let within = now_ms.saturating_sub(win_start) <= window_ms;
                                    let count = if within {
                                        prev_attempts.saturating_add(1)
                                    } else {
                                        1
                                    };
                                    let ws = if within { win_start } else { now_ms };
                                    if count >= max_attempts {
                                        (0, now_ms, now_ms.saturating_add(lockout_ms), true)
                                    } else {
                                        (count, ws, 0, false)
                                    }
                                }
                            }
                            None => {
                                if max_attempts <= 1 {
                                    (0, now_ms, now_ms.saturating_add(lockout_ms), true)
                                } else {
                                    (1, now_ms, 0, false)
                                }
                            }
                        };

                    let raw_upsert = match backend {
                        syathir_orm::Backend::MySql => format!(
                            "INSERT INTO {table} (throttle_key, attempts, window_started_at_ms, locked_until_ms) \
                             VALUES (?, ?, ?, ?) \
                             ON DUPLICATE KEY UPDATE attempts = VALUES(attempts), window_started_at_ms = VALUES(window_started_at_ms), locked_until_ms = VALUES(locked_until_ms)"
                        ),
                        _ => format!(
                            "INSERT INTO {table} (throttle_key, attempts, window_started_at_ms, locked_until_ms) \
                             VALUES (?, ?, ?, ?) \
                             ON CONFLICT (throttle_key) DO UPDATE SET attempts = EXCLUDED.attempts, window_started_at_ms = EXCLUDED.window_started_at_ms, locked_until_ms = EXCLUDED.locked_until_ms"
                        ),
                    };
                    let upsert = syathir_orm::rewrite_placeholders(backend, &raw_upsert);
                    tx.exec(
                        &upsert,
                        syathir_orm::params![
                            key_owned,
                            new_attempts as i64,
                            new_window_start,
                            new_locked_until
                        ],
                    )
                    .await?;
                    Ok(locked_now)
                })
            })
            .await;

        match res {
            Ok(locked) => locked,
            Err(err) => {
                tracing::error!(error = %err, "Failed to persist login throttle failure; falling back to local memory throttler");
                self.fallback.record_failure(key, config).await
            }
        }
    }

    async fn clear(&self, key: &str) {
        self.fallback.clear(key).await;
        let Ok(table) = syathir_orm::validate_sql_ident(&self.table_name) else {
            return;
        };
        let sql = format!(
            "DELETE FROM {table} WHERE throttle_key = {}",
            syathir_orm::sql_placeholder(self.db.backend(), 1)
        );
        if let Err(err) = self
            .db
            .exec(&sql, syathir_orm::params![key.to_string()])
            .await
        {
            tracing::error!(error = %err, "Failed to clear login throttle entry");
        }
    }
}

/// Storage or driver implementation `RedisThrottleStore` for throttle.
#[cfg(feature = "redis")]
#[derive(Clone)]
pub struct RedisThrottleStore {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
    fallback: MemoryThrottleStore,
}

#[cfg(feature = "redis")]
impl RedisThrottleStore {
    pub fn from_url(redis_url: &str) -> syathir_core::Result<Self> {
        let client = redis::Client::open(redis_url).map_err(|e| {
            syathir_core::SyathirError::Config(format!("Invalid Redis throttle URL: {e}"))
        })?;
        Ok(Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix: "syathir:login_throttle".to_string(),
            fallback: MemoryThrottleStore::new(),
        })
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    fn hash_tag(key: &str) -> String {
        let tag: String = key.chars().filter(|&c| c != '{' && c != '}').collect();
        if tag.is_empty() {
            "_".to_string()
        } else {
            tag
        }
    }

    fn count_key(&self, key: &str) -> String {
        let tag = Self::hash_tag(key);
        format!("{}:{{{tag}}}:cnt:{key}", self.prefix)
    }

    fn lock_key(&self, key: &str) -> String {
        let tag = Self::hash_tag(key);
        format!("{}:{{{tag}}}:lock:{key}", self.prefix)
    }
}

#[cfg(feature = "redis")]
#[async_trait]
impl ThrottleStore for RedisThrottleStore {
    async fn check(&self, key: &str, config: &ThrottleConfig) -> std::result::Result<(), u64> {
        self.fallback.check(key, config).await?;
        let lk = self.lock_key(key);
        let pttl: i64 = match self
            .conn
            .exec_with_retry(|mut conn| {
                let lk = lk.clone();
                async move { redis::cmd("PTTL").arg(&lk).query_async(&mut conn).await }
            })
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::error!(error = %e, "RedisThrottleStore::check error; falling back to local memory throttler");
                return self.fallback.check(key, config).await;
            }
        };
        if pttl > 0 {
            return Err(((pttl as u64).div_ceil(1000)).max(1));
        }
        Ok(())
    }

    async fn record_failure(&self, key: &str, config: &ThrottleConfig) -> bool {
        const THROTTLE_LUA: &str = r#"
            if redis.call("EXISTS", KEYS[2]) == 1 then
                return 1
            end
            local cur = redis.call("INCR", KEYS[1])
            if cur == 1 then
                redis.call("PEXPIRE", KEYS[1], ARGV[2])
            end
            if cur >= tonumber(ARGV[1]) then
                redis.call("DEL", KEYS[1])
                redis.call("SET", KEYS[2], "1", "PX", ARGV[3])
                return 1
            end
            return 0
            "#;
        let ck = self.count_key(key);
        let lk = self.lock_key(key);
        let win_ms = config.window.as_millis().max(1) as i64;
        let lock_ms = config.lockout.as_millis().max(1) as i64;
        let max_attempts = config.max_attempts as i64;
        let res: i64 = match self
            .conn
            .exec_no_retry(|mut conn| {
                let ck = ck.clone();
                let lk = lk.clone();
                async move {
                    redis::Script::new(THROTTLE_LUA)
                        .key(&ck)
                        .key(&lk)
                        .arg(max_attempts)
                        .arg(win_ms)
                        .arg(lock_ms)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await
        {
            Ok(v) => v,
            Err(e) => {
                tracing::error!(error = %e, "RedisThrottleStore::record_failure error; falling back to local memory throttler");
                return self.fallback.record_failure(key, config).await;
            }
        };
        res == 1
    }

    async fn clear(&self, key: &str) {
        self.fallback.clear(key).await;
        let ck = self.count_key(key);
        let lk = self.lock_key(key);
        if let Err(e) = self
            .conn
            .exec_with_retry(|mut conn| {
                let ck = ck.clone();
                let lk = lk.clone();
                async move {
                    redis::cmd("DEL")
                        .arg(&ck)
                        .arg(&lk)
                        .query_async::<()>(&mut conn)
                        .await
                }
            })
            .await
        {
            tracing::error!(error = %e, "RedisThrottleStore::clear error");
        }
    }
}

/// `LoginThrottler` type for throttle.
#[derive(Clone)]
pub struct LoginThrottler {
    config: ThrottleConfig,
    store: Arc<dyn ThrottleStore>,
}

impl std::fmt::Debug for LoginThrottler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginThrottler")
            .field("config", &self.config)
            .finish()
    }
}

impl Default for LoginThrottler {
    fn default() -> Self {
        Self::new(ThrottleConfig::default())
    }
}

impl LoginThrottler {
    pub fn new(config: ThrottleConfig) -> Self {
        Self::with_store(config, Arc::new(MemoryThrottleStore::new()))
    }

    pub fn with_store(config: ThrottleConfig, store: Arc<dyn ThrottleStore>) -> Self {
        Self { config, store }
    }

    #[cfg(feature = "database")]
    pub fn database(db: &syathir_orm::Db, config: ThrottleConfig) -> Self {
        Self::with_store(config, Arc::new(DatabaseThrottleStore::from_db(db)))
    }

    #[cfg(feature = "database")]
    pub async fn database_ready(
        db: &syathir_orm::Db,
        config: ThrottleConfig,
    ) -> syathir_core::Result<Self> {
        let store = DatabaseThrottleStore::from_db(db);
        store.ensure_table().await?;
        Ok(Self::with_store(config, Arc::new(store)))
    }

    #[cfg(feature = "redis")]
    pub fn redis(redis_url: &str, config: ThrottleConfig) -> syathir_core::Result<Self> {
        let store = RedisThrottleStore::from_url(redis_url)?;
        Ok(Self::with_store(config, Arc::new(store)))
    }

    pub async fn check(&self, key: &str) -> std::result::Result<(), u64> {
        self.store.check(key, &self.config).await
    }

    pub async fn record_failure(&self, key: &str) -> bool {
        self.store.record_failure(key, &self.config).await
    }

    pub async fn clear(&self, key: &str) {
        self.store.clear(key).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn throttler_locks_out_after_max_attempts() {
        let throttler = LoginThrottler::new(ThrottleConfig {
            max_attempts: 3,
            window: Duration::from_secs(10),
            lockout: Duration::from_secs(60),
        });

        let key = "user@example.com";
        assert!(throttler.check(key).await.is_ok());

        assert!(!throttler.record_failure(key).await);
        assert!(throttler.check(key).await.is_ok());

        assert!(!throttler.record_failure(key).await);
        assert!(throttler.check(key).await.is_ok());

        assert!(throttler.record_failure(key).await);
        let res = throttler.check(key).await;
        assert!(res.is_err());
        assert!(res.unwrap_err() <= 60);

        throttler.clear(key).await;
        assert!(throttler.check(key).await.is_ok());
    }

    #[tokio::test]
    async fn throttler_preserves_locked_accounts_under_cache_pressure() {
        let throttler = LoginThrottler::new(ThrottleConfig {
            max_attempts: 2,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(300),
        });

        let victim = "victim@example.com";
        assert!(!throttler.record_failure(victim).await);
        assert!(throttler.record_failure(victim).await);
        assert!(throttler.check(victim).await.is_err());

        for i in 0..(MAX_THROTTLE_CACHE_SIZE + 50) {
            let random_key = format!("attacker-flood-{i}");
            throttler.record_failure(&random_key).await;
        }

        assert!(throttler.check(victim).await.is_err());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_throttler_persists_across_instances() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let cfg = ThrottleConfig {
            max_attempts: 2,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(120),
        };
        let t1 = LoginThrottler::database_ready(&db, cfg.clone())
            .await
            .unwrap();
        assert!(!t1.record_failure("bob@example.com").await);
        assert!(t1.record_failure("bob@example.com").await);

        let t2 = LoginThrottler::database(&db, cfg);
        assert!(t2.check("bob@example.com").await.is_err());
        t2.clear("bob@example.com").await;
        assert!(t2.check("bob@example.com").await.is_ok());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_throttle_store_supports_custom_table() {
        let db = syathir_orm::Db::memory().await.unwrap();
        let store = DatabaseThrottleStore::from_db(&db).with_table("custom_auth_throttles");
        store.ensure_table().await.unwrap();
        let cfg = ThrottleConfig {
            max_attempts: 1,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(60),
        };
        assert!(store.record_failure("alice@example.com", &cfg).await);
        assert!(store.check("alice@example.com", &cfg).await.is_err());
        store.clear("alice@example.com").await;
        assert!(store.check("alice@example.com", &cfg).await.is_ok());
    }

    #[cfg(feature = "database")]
    #[tokio::test]
    async fn database_throttle_store_fails_safe_on_backend_error() {
        let db = syathir_orm::Db::memory().await.unwrap();
        // Deliberately do NOT create the table so every SQL query fails.
        let store = DatabaseThrottleStore::from_db(&db).with_table("missing_throttle_table");
        let cfg = ThrottleConfig {
            max_attempts: 2,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(120),
        };
        assert!(store.check("eve@example.com", &cfg).await.is_ok());
        assert!(!store.record_failure("eve@example.com", &cfg).await);
        assert!(store.check("eve@example.com", &cfg).await.is_ok());
        assert!(store.record_failure("eve@example.com", &cfg).await);
        assert!(store.check("eve@example.com", &cfg).await.is_err());
        store.clear("eve@example.com").await;
        assert!(store.check("eve@example.com", &cfg).await.is_ok());
    }
}
