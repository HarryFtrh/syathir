use async_trait::async_trait;
use redis::AsyncCommands;
use std::sync::Arc;
use std::time::Duration;
use syathir_core::{Result, SyathirError};

use crate::cache::driver::CacheDriver;

const UNLINK_PATTERN_SCRIPT: &str = r#"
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
"#;

#[derive(Clone)]
pub struct RedisDriver {
    client: redis::Client,
    conn: Arc<tokio::sync::Mutex<Option<redis::aio::MultiplexedConnection>>>,
    prefix: String,
}

impl RedisDriver {

    pub fn connect(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis URL '{url}': {e}")))?;
        Ok(Self {
            client,
            conn: Arc::new(tokio::sync::Mutex::new(None)),
            prefix: "syathir:cache".to_string(),
        })
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    fn scoped_key(&self, key: &str) -> String {
        let p = self.prefix.trim_end_matches(':');
        if p.is_empty() {
            key.to_string()
        } else {
            format!("{p}:{key}")
        }
    }

    async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        let mut guard = self.conn.lock().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        let fresh = self
            .client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))?;
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    async fn reset_conn(&self) {
        *self.conn.lock().await = None;
    }
}

#[async_trait]
impl CacheDriver for RedisDriver {
    fn name(&self) -> &'static str {
        "redis"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let full_key = self.scoped_key(key);
        let mut conn = self.get_conn().await?;
        match conn.get::<_, Option<String>>(&full_key).await {
            Ok(res) => Ok(res),
            Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                self.reset_conn().await;
                let mut fresh = self.get_conn().await?;
                fresh
                    .get(&full_key)
                    .await
                    .map_err(|err| SyathirError::Internal(format!("Redis GET '{full_key}' failed: {err}")))
            }
            Err(e) => Err(SyathirError::Internal(format!("Redis GET '{full_key}' failed: {e}"))),
        }
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let full_key = self.scoped_key(key);
        let millis = ttl.as_millis().max(1) as u64;
        let mut conn = self.get_conn().await?;
        match conn.pset_ex::<_, _, ()>(&full_key, value, millis).await {
            Ok(()) => Ok(()),
            Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                self.reset_conn().await;
                let mut fresh = self.get_conn().await?;
                fresh
                    .pset_ex(&full_key, value, millis)
                    .await
                    .map_err(|err| SyathirError::Internal(format!("Redis PSETEX '{full_key}' failed: {err}")))
            }
            Err(e) => Err(SyathirError::Internal(format!("Redis PSETEX '{full_key}' failed: {e}"))),
        }
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let full_key = self.scoped_key(key);
        let millis = ttl.as_millis().max(1) as u64;
        let res: Option<String> = redis::cmd("SET")
            .arg(&full_key)
            .arg(value)
            .arg("NX")
            .arg("PX")
            .arg(millis)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis SET NX PX '{full_key}' failed: {e}")))?;
        Ok(res.is_some())
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let full_key = self.scoped_key(key);
        let deleted: i64 = conn
            .del(&full_key)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis DEL '{full_key}' failed: {e}")))?;
        Ok(deleted > 0)
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let full_key = self.scoped_key(key);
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
            .key(&full_key)
            .arg(owner)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis atomic lock release '{full_key}' failed: {e}")))?;
        Ok(deleted > 0)
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let mut conn = self.get_conn().await?;
        let full_key = self.scoped_key(key);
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
            .key(&full_key)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis atomic pull '{full_key}' failed: {e}")))?;
        Ok(val)
    }

    async fn flush(&self) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let p = self.prefix.trim_end_matches(':');
        let match_pattern = if p.is_empty() {
            "*".to_string()
        } else {
            format!("{p}:*")
        };

        let script = redis::Script::new(UNLINK_PATTERN_SCRIPT);

        script
            .arg(&match_pattern)
            .invoke_async::<()>(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis scoped cache flush failed: {e}")))?;
        Ok(())
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let full_prefix = self.scoped_key(prefix);
        let escaped: String = full_prefix
            .chars()
            .flat_map(|c| match c {
                '*' | '?' | '[' | ']' | '\\' => vec!['\\', c],
                other => vec![other],
            })
            .collect();
        let match_pattern = format!("{escaped}*");

        let script = redis::Script::new(UNLINK_PATTERN_SCRIPT);

        script
            .arg(&match_pattern)
            .invoke_async::<()>(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis flush_prefix failed: {e}")))?;
        Ok(())
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let mut conn = self.get_conn().await?;
        let full_key = self.scoped_key(key);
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
            .key(&full_key)
            .arg(delta)
            .arg(millis)
            .invoke_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis INCRBY '{full_key}' failed: {e}")))?;
        Ok(new_val)
    }
}
