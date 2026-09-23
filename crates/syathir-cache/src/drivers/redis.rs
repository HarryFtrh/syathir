//! Redis distributed cache driver.

#[cfg(feature = "redis-driver")]
use std::time::Duration;
#[cfg(feature = "redis-driver")]
use async_trait::async_trait;
#[cfg(feature = "redis-driver")]
use redis::AsyncCommands;
#[cfg(feature = "redis-driver")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "redis-driver")]
use crate::driver::CacheDriver;

/// Distributed Redis cache driver backed by a multiplexed async connection.
#[cfg(feature = "redis-driver")]
#[derive(Clone)]
pub struct RedisDriver {
    client: redis::Client,
}

#[cfg(feature = "redis-driver")]
impl RedisDriver {
    /// Create a new Redis driver connected to the specified Redis URL (e.g. `"redis://127.0.0.1:6379"`).
    pub fn connect(url: &str) -> Result<Self> {
        let client = redis::Client::open(url)
            .map_err(|e| SyathirError::Config(format!("Invalid Redis URL '{url}': {e}")))?;
        Ok(Self { client })
    }

    async fn get_conn(&self) -> Result<redis::aio::MultiplexedConnection> {
        self.client
            .get_multiplexed_async_connection()
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis connection error: {e}")))
    }
}

#[cfg(feature = "redis-driver")]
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
        let seconds = ttl.as_secs().max(1);
        let () = conn
            .set_ex(key, value, seconds)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis SETEX '{key}' failed: {e}")))?;
        Ok(())
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let mut conn = self.get_conn().await?;
        let deleted: i64 = conn
            .del(key)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis DEL '{key}' failed: {e}")))?;
        Ok(deleted > 0)
    }

    async fn flush(&self) -> Result<()> {
        let mut conn = self.get_conn().await?;
        redis::cmd("FLUSHDB")
            .query_async::<()>(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis FLUSHDB failed: {e}")))?;
        Ok(())
    }
}
