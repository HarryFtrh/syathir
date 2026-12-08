use std::collections::HashMap;

use super::*;

#[async_trait]
pub trait ScheduleLockDriver: Send + Sync {

    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool>;

    async fn release(&self, key: &str) -> Result<()>;
}

#[derive(Default, Clone)]
pub struct InMemoryScheduleLockDriver {
    locks: Arc<Mutex<HashMap<String, Instant>>>,
}

impl InMemoryScheduleLockDriver {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl ScheduleLockDriver for InMemoryScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        let mut map = self.locks.lock().await;
        let now = Instant::now();
        map.retain(|_, exp| *exp > now);
        if let Some(exp) = map.get(key) {
            if now < *exp {
                return Ok(false);
            }
        }
        map.insert(key.to_string(), now + ttl);
        Ok(true)
    }

    async fn release(&self, key: &str) -> Result<()> {
        let mut map = self.locks.lock().await;
        map.remove(key);
        Ok(())
    }
}

#[cfg(feature = "redis-schedule")]
#[derive(Clone)]
pub struct RedisScheduleLockDriver {
    client: redis::Client,
    prefix: String,
    owner_id: String,
}

#[cfg(feature = "redis-schedule")]
impl RedisScheduleLockDriver {
    pub fn new(client: redis::Client) -> Self {
        Self {
            client,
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
}

#[cfg(feature = "redis-schedule")]
#[async_trait]
impl ScheduleLockDriver for RedisScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock connection error: {e}")))?;

        let redis_key = format!("{}{key}", self.prefix);
        let ttl_ms = ttl.as_millis().max(1) as u64;

        let res: Option<String> = redis::cmd("SET")
            .arg(&redis_key)
            .arg(&self.owner_id)
            .arg("NX")
            .arg("PX")
            .arg(ttl_ms)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock acquire error: {e}")))?;

        Ok(res.as_deref() == Some("OK"))
    }

    async fn release(&self, key: &str) -> Result<()> {
        let mut conn = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock connection error: {e}")))?;

        let redis_key = format!("{}{key}", self.prefix);

        let script = redis::Script::new(
            r#"
            if redis.call("GET", KEYS[1]) == ARGV[1] then
                return redis.call("DEL", KEYS[1])
            else
                return 0
            end
            "#,
        );
        let _: i64 = script
            .key(&redis_key)
            .arg(&self.owner_id)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis schedule lock release error: {e}")))?;

        Ok(())
    }
}

#[cfg(feature = "database-schedule")]
pub const DEFAULT_SCHEDULE_LOCKS_TABLE: &str = "schedule_locks";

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
}

#[cfg(feature = "database-schedule")]
#[async_trait]
impl ScheduleLockDriver for DatabaseScheduleLockDriver {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;
        let now_ms = syathir_core::current_timestamp_ms();
        let expires_at_ms = now_ms + ttl.as_millis() as i64;

        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE lock_key = $1 AND expires_at_ms <= $2")
        } else {
            format!("DELETE FROM {table} WHERE lock_key = ? AND expires_at_ms <= ?")
        };
        let _ = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), now_ms.into()],
            ))
            .await;

        let ins_sql = match backend {
            syathir_orm::DatabaseBackend::Postgres => format!(
                "INSERT INTO {table} (lock_key, owner, expires_at_ms) VALUES ($1, $2, $3) ON CONFLICT (lock_key) DO NOTHING"
            ),
            syathir_orm::DatabaseBackend::Sqlite => format!(
                "INSERT INTO {table} (lock_key, owner, expires_at_ms) VALUES (?, ?, ?) ON CONFLICT (lock_key) DO NOTHING"
            ),
            syathir_orm::DatabaseBackend::MySql => format!(
                "INSERT IGNORE INTO {table} (lock_key, owner, expires_at_ms) VALUES (?, ?, ?)"
            ),
        };

        let res = self
            .db
            .execute(Statement::from_sql_and_values(
                backend,
                &ins_sql,
                [
                    key.to_string().into(),
                    self.owner_id.clone().into(),
                    expires_at_ms.into(),
                ],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to acquire schedule lock: {e}")))?;

        Ok(res.rows_affected() > 0)
    }

    async fn release(&self, key: &str) -> Result<()> {
        use syathir_orm::{ConnectionTrait, Statement};
        let table = syathir_orm::validate_sql_ident(&self.table_name)?;
        let backend = self.db.get_database_backend();
        let pg = backend == syathir_orm::DatabaseBackend::Postgres;

        let del_sql = if pg {
            format!("DELETE FROM {table} WHERE lock_key = $1 AND owner = $2")
        } else {
            format!("DELETE FROM {table} WHERE lock_key = ? AND owner = ?")
        };

        self.db
            .execute(Statement::from_sql_and_values(
                backend,
                &del_sql,
                [key.to_string().into(), self.owner_id.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(format!("Failed to release schedule lock: {e}")))?;

        Ok(())
    }
}

