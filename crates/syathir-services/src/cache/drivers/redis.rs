//! Redis distributed cache driver.

use async_trait::async_trait;
use redis::AsyncCommands;
use std::sync::Arc;
use std::time::Duration;
use syathir_core::{Result, SyathirError};
use tokio::sync::OnceCell;

use crate::cache::driver::CacheDriver;

/// Distributed Redis cache driver backed by a cached multiplexed async connection.
#[derive(Clone)]
pub struct RedisDriver {
    client: redis::Client,
    conn: Arc<OnceCell<redis::aio::MultiplexedConnection>>,
    prefix: String,
}

impl RedisDriver {
    /// Create a new Redis driver connected to the specified Redis URL (e.g. `"redis://127.0.0.1:6379"`).
    pub fn connect(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis URL '{url}': {e}")))?;
        Ok(Self {
            client,
            conn: Arc::new(OnceCell::new()),
            prefix: "syathir:cache".to_string(),
        })
    }

    /// Set an explicit key namespace prefix for this Redis driver.
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        let c = self
            .conn
            .get_or_try_init(|| async {
                self.client
                    .get_multiplexed_async_connection()
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))
            })
            .await?;
        Ok(c.clone())
    }
}

#[async_trait]
impl CacheDriver for RedisDriver {
    fn name(&self) -> &'static str {
        "redis"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let mut conn = self.get_conn().await?;
        let res: Option<String> = conn
            .get(key)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis GET '{key}' failed: {e}")))?;
        Ok(res)
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let millis = ttl.as_millis().max(1) as u64;
        let () = conn
            .pset_ex(key, value, millis)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis PSETEX '{key}' failed: {e}")))?;
        Ok(())
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let millis = ttl.as_millis().max(1) as u64;
        let res: Option<String> = redis::cmd("SET")
            .arg(key)
            .arg(value)
            .arg("NX")
            .arg("PX")
            .arg(millis)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis SET NX PX '{key}' failed: {e}")))?;
        Ok(res.is_some())
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let deleted: i64 = conn
            .del(key)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis DEL '{key}' failed: {e}")))?;
        Ok(deleted > 0)
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let script = redis::Script::new(
            r#"
            if redis.call("GET", KEYS[1]) == ARGV[1] then
                return redis.call("DEL", KEYS[1])
            else
                return 0
            end
            "#,
        );
        let deleted: i64 = script
            .key(key)
            .arg(owner)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis atomic lock release '{key}' failed: {e}")))?;
        Ok(deleted > 0)
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let mut conn = self.get_conn().await?;
        let script = redis::Script::new(
            r#"
            local val = redis.call("GET", KEYS[1])
            if val ~= false then
                redis.call("DEL", KEYS[1])
            end
            return val
            "#,
        );
        let val: Option<String> = script
            .key(key)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis atomic pull '{key}' failed: {e}")))?;
        Ok(val)
    }

    async fn flush(&self) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let match_pattern = if self.prefix.is_empty() {
            "syathir:cache:*".to_string()
        } else {
            format!("{}:*", self.prefix.trim_end_matches(':'))
        };

        let script = redis::Script::new(r#"
            local cursor = "0"
            repeat
                local res = redis.call("SCAN", cursor, "MATCH", ARGV[1], "COUNT", 100)
                cursor = res[1]
                local keys = res[2]
                if #keys > 0 then
                    redis.call("UNLINK", unpack(keys))
                end
            until cursor == "0"
            return true
        "#);

        script
            .arg(&match_pattern)
            .invoke_async::<()>(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis scoped cache flush failed: {e}")))?;
        Ok(())
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let escaped: String = prefix
            .chars()
            .flat_map(|c| match c {
                '*' | '?' | '[' | ']' | '\\' => vec!['\\', c],
                other => vec![other],
            })
            .collect();
        let match_pattern = format!("{escaped}*");

        let script = redis::Script::new(r#"
            local cursor = "0"
            repeat
                local res = redis.call("SCAN", cursor, "MATCH", ARGV[1], "COUNT", 100)
                cursor = res[1]
                local keys = res[2]
                if #keys > 0 then
                    redis.call("UNLINK", unpack(keys))
                end
            until cursor == "0"
            return true
        "#);

        script
            .arg(&match_pattern)
            .invoke_async::<()>(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis flush_prefix failed: {e}")))?;
        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let mut conn = self.get_conn().await?;
        let millis = ttl.as_millis().max(1) as u64;
        let script = redis::Script::new(
            r#"
            local val = redis.call("INCRBY", KEYS[1], ARGV[1])
            if redis.call("PTTL", KEYS[1]) < 0 then
                redis.call("PEXPIRE", KEYS[1], ARGV[2])
            end
            return val
            "#,
        );
        let new_val: i64 = script
            .key(key)
            .arg(delta)
            .arg(millis)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis INCRBY '{key}' failed: {e}")))?;
        Ok(new_val)
    }
}
