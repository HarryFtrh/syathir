use std::collections::HashMap;

use super::*;

fn next_fencing_token(owner_id: &str) -> String {
    let nonce = uuid::Uuid::new_v4();
    let max_prefix = 255usize.saturating_sub(37); // ':' + 36-char UUIDv4
    let prefix = if owner_id.len() <= max_prefix {
        owner_id
    } else {
        let mut end = max_prefix;
        while !owner_id.is_char_boundary(end) {
            end -= 1;
        }
        &owner_id[..end]
    };
    format!("{prefix}:{nonce}")
}

/// Subsystem driver trait for the task scheduler's overlap-prevention and leader-election locks.
///
/// For general application-level distributed locking, prefer the canonical
/// [`crate::lock::DistributedLock`] facade, which can wrap any `ScheduleLockDriver` via
/// [`crate::lock::DistributedLock::from_schedule_driver`] / [`crate::lock::ScheduleLockAdapter`].
#[async_trait]
pub trait ScheduleLockDriver: Send + Sync {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool>;

    /// Extends an active lock lease owned by the caller, returning `false` if lost/expired.
    async fn extend(&self, _key: &str, _ttl: Duration) -> Result<bool> {
        Ok(true)
    }

    async fn release(&self, key: &str) -> Result<()>;

    /// Acquires a lock using a fresh per-acquisition fencing token.
    ///
    /// Returns `Ok(Some(token))` if acquired, or `Ok(None)` if already held.
    /// Callers must pass the returned token to [`Self::extend_with_token`] and
    /// [`Self::release_with_token`] so an expired holder can never extend or
    /// delete a lock later acquired by another run, even on the same driver instance.
    async fn acquire_with_token(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        if self.acquire(key, ttl).await? {
            Ok(Some(String::new()))
        } else {
            Ok(None)
        }
    }

    /// Extends an active lock lease only if the stored owner token matches `token`.
    async fn extend_with_token(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        let _ = token;
        self.extend(key, ttl).await
    }

    /// Releases an active lock only if the stored owner token matches `token`.
    async fn release_with_token(&self, key: &str, token: &str) -> Result<()> {
        let _ = token;
        self.release(key).await
    }
}

struct InMemoryScheduleLockState {
    locks: HashMap<String, (String, Instant)>,
    last_prune: Instant,
}

/// In-memory [`ScheduleLockDriver`] implementation for development, testing, and single-node apps.
#[derive(Clone)]
pub struct InMemoryScheduleLockDriver {
    owner_id: String,
    state: Arc<Mutex<InMemoryScheduleLockState>>,
}

impl Default for InMemoryScheduleLockDriver {
    fn default() -> Self {
        Self::new()
    }
}

impl InMemoryScheduleLockDriver {
    pub fn new() -> Self {
        Self {
            owner_id: uuid::Uuid::new_v4().to_string(),
            state: Arc::new(Mutex::new(InMemoryScheduleLockState {
                locks: HashMap::new(),
                last_prune: Instant::now(),
            })),
        }
    }

    pub fn with_owner_id(mut self, owner_id: impl Into<String>) -> Self {
        self.owner_id = owner_id.into();
        self
    }

    async fn acquire_with_owner(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        if let Some((_, exp)) = st.locks.get(key) {
            if now < *exp {
                return Ok(false);
            }
            st.locks.remove(key);
        }
        if st.last_prune.elapsed() >= Duration::from_secs(1) {
            st.locks.retain(|_, (_, exp)| *exp > now);
            st.last_prune = now;
        }
        let expires_at = now.checked_add(ttl).unwrap_or_else(|| {
            now.checked_add(Duration::from_secs(315_360_000))
                .unwrap_or(now)
        });
        st.locks
            .insert(key.to_string(), (owner.to_string(), expires_at));
        Ok(true)
    }

    async fn extend_with_owner(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        if let Some((current_owner, exp)) = st.locks.get_mut(key) {
            if *exp > now && current_owner == owner {
                *exp = now.checked_add(ttl).unwrap_or_else(|| {
                    now.checked_add(Duration::from_secs(315_360_000))
                        .unwrap_or(now)
                });
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn release_with_owner(&self, key: &str, owner: &str) -> Result<()> {
        let mut st = self.state.lock().await;
        if let Some((current_owner, _)) = st.locks.get(key) {
            if current_owner == owner {
                st.locks.remove(key);
            }
        }
        Ok(())
    }
}

#[async_trait]
impl ScheduleLockDriver for InMemoryScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.acquire_with_owner(key, &self.owner_id, ttl).await
    }

    async fn extend(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.extend_with_owner(key, &self.owner_id, ttl).await
    }

    async fn release(&self, key: &str) -> Result<()> {
        self.release_with_owner(key, &self.owner_id).await
    }

    async fn acquire_with_token(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        let token = next_fencing_token(&self.owner_id);
        if self.acquire_with_owner(key, &token, ttl).await? {
            Ok(Some(token))
        } else {
            Ok(None)
        }
    }

    async fn extend_with_token(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        self.extend_with_owner(key, token, ttl).await
    }

    async fn release_with_token(&self, key: &str, token: &str) -> Result<()> {
        self.release_with_owner(key, token).await
    }
}

/// Storage or driver implementation `RedisScheduleLockDriver` for locks.
#[cfg(feature = "redis-schedule")]
#[derive(Clone)]
pub struct RedisScheduleLockDriver {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
    owner_id: String,
}

#[cfg(feature = "redis-schedule")]
impl RedisScheduleLockDriver {
    pub fn new(client: redis::Client) -> Self {
        Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix: "syathir:schedule:lock:".to_string(),
            owner_id: uuid::Uuid::new_v4().to_string(),
        }
    }

    pub fn from_url(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis schedule lock URL: {e}")))?;
        Ok(Self::new(client))
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    pub fn with_owner_id(mut self, owner_id: impl Into<String>) -> Self {
        self.owner_id = owner_id.into();
        self
    }

    async fn acquire_with_owner(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let redis_key = format!("{}{key}", self.prefix);
        let owner = owner.to_string();
        let ttl_ms = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);

        let res: Option<String> = self
            .conn
            .exec_no_retry(|mut conn| {
                let redis_key = redis_key.clone();
                let owner = owner.clone();
                async move {
                    redis::cmd("SET")
                        .arg(&redis_key)
                        .arg(&owner)
                        .arg("NX")
                        .arg("PX")
                        .arg(ttl_ms)
                        .query_async(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Redis schedule lock acquire error: {e}"))
            })?;

        Ok(res.as_deref() == Some("OK"))
    }

    async fn extend_with_owner(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let redis_key = format!("{}{key}", self.prefix);
        let owner = owner.to_string();
        let ttl_ms = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);
        let updated: i64 = self
            .conn
            .exec_no_retry(|mut conn| {
                let redis_key = redis_key.clone();
                let owner = owner.clone();
                async move {
                    let script = redis::Script::new(
                        r#"
                        if redis.call("GET", KEYS[1]) == ARGV[1] then
                            return redis.call("PEXPIRE", KEYS[1], ARGV[2])
                        else
                            return 0
                        end
                        "#,
                    );
                    script
                        .key(&redis_key)
                        .arg(&owner)
                        .arg(ttl_ms)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Redis schedule lock extend error: {e}"))
            })?;

        Ok(updated > 0)
    }

    async fn release_with_owner(&self, key: &str, owner: &str) -> Result<()> {
        let redis_key = format!("{}{key}", self.prefix);
        let owner = owner.to_string();
        self.conn
            .exec_no_retry(|mut conn| {
                let redis_key = redis_key.clone();
                let owner = owner.clone();
                async move {
                    let script = redis::Script::new(
                        r#"
                        if redis.call("GET", KEYS[1]) == ARGV[1] then
                            return redis.call("DEL", KEYS[1])
                        else
                            return 0
                        end
                        "#,
                    );
                    script
                        .key(&redis_key)
                        .arg(&owner)
                        .invoke_async::<i64>(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| {
                SyathirError::Internal(format!("Redis schedule lock release error: {e}"))
            })?;

        Ok(())
    }
}

#[cfg(feature = "redis-schedule")]
#[async_trait]
impl ScheduleLockDriver for RedisScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.acquire_with_owner(key, &self.owner_id, ttl).await
    }

    async fn extend(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.extend_with_owner(key, &self.owner_id, ttl).await
    }

    async fn release(&self, key: &str) -> Result<()> {
        self.release_with_owner(key, &self.owner_id).await
    }

    async fn acquire_with_token(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        let token = next_fencing_token(&self.owner_id);
        if self.acquire_with_owner(key, &token, ttl).await? {
            Ok(Some(token))
        } else {
            Ok(None)
        }
    }

    async fn extend_with_token(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        self.extend_with_owner(key, token, ttl).await
    }

    async fn release_with_token(&self, key: &str, token: &str) -> Result<()> {
        self.release_with_owner(key, token).await
    }
}

#[cfg(feature = "database-schedule")]
pub const DEFAULT_SCHEDULE_LOCKS_TABLE: &str = "schedule_locks";

/// Storage or driver implementation `DatabaseScheduleLockDriver` for locks.
#[cfg(feature = "database-schedule")]
#[derive(Clone)]
pub struct DatabaseScheduleLockDriver {
    db: syathir_orm::DatabaseConnection,
    table_name: String,
    owner_id: String,
}

#[cfg(feature = "database-schedule")]
impl DatabaseScheduleLockDriver {
    pub fn new(db: syathir_orm::DatabaseConnection) -> Self {
        Self {
            db,
            table_name: DEFAULT_SCHEDULE_LOCKS_TABLE.to_string(),
            owner_id: syathir_core::UuidV7::new().to_string(),
        }
    }

    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self::new(db.conn.clone())
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Self {
        self.table_name = table.into();
        self
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {table} (
                lock_key VARCHAR(255) PRIMARY KEY,
                owner VARCHAR(255) NOT NULL,
                expires_at_ms BIGINT NOT NULL
            )"
        );
        self.db
            .execute(Statement::from_string(backend, sql))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to create {table} table: {e}")))?;
        Ok(())
    }
    async fn acquire_with_owner(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let now_ms = syathir_core::current_timestamp_ms();
        let ttl_ms = i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX).max(1);
        let expires_at_ms = now_ms.saturating_add(ttl_ms);

        let res = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                // Single-statement atomic acquire-or-reclaim using authoritative PostgreSQL server clock.
                let sql = format!(
                    "INSERT INTO {table} (lock_key, owner, expires_at_ms) \
                     VALUES ($1, $2, (FLOOR(EXTRACT(EPOCH FROM NOW()) * 1000))::BIGINT + $3) \
                     ON CONFLICT (lock_key) DO UPDATE SET owner = EXCLUDED.owner, expires_at_ms = EXCLUDED.expires_at_ms \
                     WHERE {table}.expires_at_ms <= (FLOOR(EXTRACT(EPOCH FROM NOW()) * 1000))::BIGINT"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &sql,
                        [
                            key.to_string().into(),
                            owner.to_string().into(),
                            ttl_ms.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            lock_key = %key,
                            error = %e,
                            "Failed to cleanup or acquire postgres schedule lock"
                        );
                        SyathirError::Database(format!(
                            "Failed to cleanup expired schedule lock: {e}"
                        ))
                    })?
            }
            syathir_orm::DatabaseBackend::Sqlite => {
                let sql = format!(
                    "INSERT INTO {table} (lock_key, owner, expires_at_ms) VALUES (?, ?, ?) \
                     ON CONFLICT (lock_key) DO UPDATE SET owner = excluded.owner, expires_at_ms = excluded.expires_at_ms \
                     WHERE {table}.expires_at_ms <= ?"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &sql,
                        [
                            key.to_string().into(),
                            owner.to_string().into(),
                            expires_at_ms.into(),
                            now_ms.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            lock_key = %key,
                            error = %e,
                            "Failed to cleanup or acquire sqlite schedule lock"
                        );
                        SyathirError::Database(format!(
                            "Failed to cleanup expired schedule lock: {e}"
                        ))
                    })?
            }
            syathir_orm::DatabaseBackend::MySql => {
                let del_sql = format!(
                    "DELETE FROM {table} WHERE lock_key = ? AND expires_at_ms <= FLOOR(UNIX_TIMESTAMP(NOW(3)) * 1000)"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &del_sql,
                        [key.to_string().into()],
                    ))
                    .await
                    .map_err(|e| {
                        tracing::error!(
                            lock_key = %key,
                            error = %e,
                            "Failed to delete expired schedule lock prior to acquire"
                        );
                        SyathirError::Database(format!(
                            "Failed to cleanup expired schedule lock: {e}"
                        ))
                    })?;

                let ins_sql = format!(
                    "INSERT IGNORE INTO {table} (lock_key, owner, expires_at_ms) \
                     VALUES (?, ?, FLOOR(UNIX_TIMESTAMP(NOW(3)) * 1000) + ?)"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &ins_sql,
                        [
                            key.to_string().into(),
                            owner.to_string().into(),
                            ttl_ms.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Failed to acquire schedule lock: {e}"))
                    })?
            }
        };

        Ok(res.rows_affected() > 0)
    }

    async fn extend_with_owner(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let ttl_ms = i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX).max(1);

        let res = match backend {
            syathir_orm::DatabaseBackend::Postgres => {
                let upd_sql = format!(
                    "UPDATE {table} SET expires_at_ms = (FLOOR(EXTRACT(EPOCH FROM NOW()) * 1000))::BIGINT + $1 \
                     WHERE lock_key = $2 AND owner = $3 \
                     AND expires_at_ms > (FLOOR(EXTRACT(EPOCH FROM NOW()) * 1000))::BIGINT"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &upd_sql,
                        [
                            ttl_ms.into(),
                            key.to_string().into(),
                            owner.to_string().into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Failed to extend schedule lock: {e}"))
                    })?
            }
            syathir_orm::DatabaseBackend::MySql => {
                let upd_sql = format!(
                    "UPDATE {table} SET expires_at_ms = FLOOR(UNIX_TIMESTAMP(NOW(3)) * 1000) + ? \
                     WHERE lock_key = ? AND owner = ? \
                     AND expires_at_ms > FLOOR(UNIX_TIMESTAMP(NOW(3)) * 1000)"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &upd_sql,
                        [
                            ttl_ms.into(),
                            key.to_string().into(),
                            owner.to_string().into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Failed to extend schedule lock: {e}"))
                    })?
            }
            syathir_orm::DatabaseBackend::Sqlite => {
                let now_ms = syathir_core::current_timestamp_ms();
                let new_expires_ms = now_ms.saturating_add(ttl_ms);
                let upd_sql = format!(
                    "UPDATE {table} SET expires_at_ms = ? WHERE lock_key = ? AND owner = ? AND expires_at_ms > ?"
                );
                self.db
                    .execute(Statement::from_sql_and_values(
                        backend,
                        &upd_sql,
                        [
                            new_expires_ms.into(),
                            key.to_string().into(),
                            owner.to_string().into(),
                            now_ms.into(),
                        ],
                    ))
                    .await
                    .map_err(|e| {
                        SyathirError::Database(format!("Failed to extend schedule lock: {e}"))
                    })?
            }
        };

        Ok(res.rows_affected() > 0)
    }

    async fn release_with_owner(&self, key: &str, owner: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();

        let raw_sql = format!("DELETE FROM {table} WHERE lock_key = ? AND owner = ?");
        let del_sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                del_sql.as_ref(),
                [key.to_string().into(), owner.to_string().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to release schedule lock: {e}")))?;

        Ok(())
    }
}

#[cfg(feature = "database-schedule")]
#[async_trait]
impl ScheduleLockDriver for DatabaseScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.acquire_with_owner(key, &self.owner_id, ttl).await
    }

    async fn extend(&self, key: &str, ttl: Duration) -> Result<bool> {
        self.extend_with_owner(key, &self.owner_id, ttl).await
    }

    async fn release(&self, key: &str) -> Result<()> {
        self.release_with_owner(key, &self.owner_id).await
    }

    async fn acquire_with_token(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        let token = next_fencing_token(&self.owner_id);
        if self.acquire_with_owner(key, &token, ttl).await? {
            Ok(Some(token))
        } else {
            Ok(None)
        }
    }

    async fn extend_with_token(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        self.extend_with_owner(key, token, ttl).await
    }

    async fn release_with_token(&self, key: &str, token: &str) -> Result<()> {
        self.release_with_owner(key, token).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn in_memory_schedule_lock_enforces_fencing_tokens_and_expiry() {
        let drv = InMemoryScheduleLockDriver::new();
        let tok1 = drv
            .acquire_with_token("job:daily", Duration::from_millis(60))
            .await
            .unwrap()
            .expect("first acquire must succeed");

        assert!(drv
            .acquire_with_token("job:daily", Duration::from_secs(5))
            .await
            .unwrap()
            .is_none());

        // Wrong token cannot extend or release.
        assert!(!drv
            .extend_with_token("job:daily", "wrong-token", Duration::from_secs(5))
            .await
            .unwrap());
        drv.release_with_token("job:daily", "wrong-token")
            .await
            .unwrap();
        assert!(drv
            .acquire_with_token("job:daily", Duration::from_secs(5))
            .await
            .unwrap()
            .is_none());

        // Wait for expiry, then second holder acquires with a new fencing token.
        tokio::time::sleep(Duration::from_millis(80)).await;
        let tok2 = drv
            .acquire_with_token("job:daily", Duration::from_secs(5))
            .await
            .unwrap()
            .expect("acquire after expiry must succeed");
        assert_ne!(tok1, tok2);

        // Stale tok1 cannot release tok2's lock.
        drv.release_with_token("job:daily", &tok1).await.unwrap();
        assert!(drv
            .acquire_with_token("job:daily", Duration::from_secs(5))
            .await
            .unwrap()
            .is_none());

        // Valid tok2 releases cleanly.
        drv.release_with_token("job:daily", &tok2).await.unwrap();
        assert!(drv
            .acquire_with_token("job:daily", Duration::from_secs(5))
            .await
            .unwrap()
            .is_some());
    }

    #[cfg(feature = "database-schedule")]
    #[tokio::test]
    async fn database_schedule_lock_enforces_fencing_tokens() {
        let db = syathir_orm::Db::connect("sqlite::memory:").await.unwrap();
        let drv = DatabaseScheduleLockDriver::new(db.conn.clone());
        drv.ensure_table().await.unwrap();

        let tok = drv
            .acquire_with_token("task:billing", Duration::from_secs(30))
            .await
            .unwrap()
            .expect("initial DB lock acquire must succeed");
        assert!(drv
            .acquire_with_token("task:billing", Duration::from_secs(30))
            .await
            .unwrap()
            .is_none());
        assert!(!drv
            .extend_with_token("task:billing", "stale-owner", Duration::from_secs(30))
            .await
            .unwrap());
        assert!(drv
            .extend_with_token("task:billing", &tok, Duration::from_secs(60))
            .await
            .unwrap());

        drv.release_with_token("task:billing", "stale-owner")
            .await
            .unwrap();
        assert!(drv
            .acquire_with_token("task:billing", Duration::from_secs(30))
            .await
            .unwrap()
            .is_none());

        drv.release_with_token("task:billing", &tok).await.unwrap();
        assert!(drv
            .acquire_with_token("task:billing", Duration::from_secs(30))
            .await
            .unwrap()
            .is_some());
    }
}
