//! Distributed Redis sliding window rate limiter.

#[cfg(feature = "redis-limiter")]
use std::time::{Duration, SystemTime, UNIX_EPOCH};

#[cfg(feature = "redis-limiter")]
use async_trait::async_trait;
#[cfg(feature = "redis-limiter")]
use redis::aio::MultiplexedConnection;
#[cfg(feature = "redis-limiter")]
use syathir_core::{Result, SyathirError};

#[cfg(feature = "redis-limiter")]
use crate::limiter::driver::{LimiterDriver, RateLimitStatus};

#[cfg(feature = "redis-limiter")]
fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// Redis-backed distributed rate limiter using atomic Lua script.
#[cfg(feature = "redis-limiter")]
#[derive(Clone)]
pub struct RedisLimiter {
    client: redis::Client,
    conn: std::sync::Arc<tokio::sync::OnceCell<MultiplexedConnection>>,
    prefix: String,
}

/// Default prefix for Redis rate limiter keys.
pub const DEFAULT_REDIS_LIMITER_PREFIX: &str = "syathir:ratelimit:";

#[cfg(feature = "redis-limiter")]
impl RedisLimiter {
    /// Connect to Redis instance.
    pub fn new(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| SyathirError::Internal(format!("Redis limiter connection error: {e}")))?;
        let prefix = syathir_core::env_or("RATE_LIMIT_REDIS_PREFIX", DEFAULT_REDIS_LIMITER_PREFIX);
        Ok(Self {
            client,
            conn: std::sync::Arc::new(tokio::sync::OnceCell::new()),
            prefix,
        })
    }

    /// Set custom prefix for Redis keys.
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    async fn get_conn(&self) -> Result<MultiplexedConnection> {
        let c = self
            .conn
            .get_or_try_init(|| async {
                self.client
                    .get_multiplexed_async_connection()
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Redis connection failed: {e}")))
            })
            .await?;
        Ok(c.clone())
    }
}

#[cfg(feature = "redis-limiter")]
#[async_trait]
impl LimiterDriver for RedisLimiter {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus> {
        let mut conn = self.get_conn().await?;
        let redis_key = format!("{}{}", self.prefix, key);
        let now = now_millis();
        let window_ms = window.as_millis() as u64;
        let window_start = now.saturating_sub(window_ms);
        let expire_secs = (window.as_secs() + 1).max(2);

        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let member = format!("{now}:{seq}");

        // Atomic Lua script for sliding window in Redis ZSET
        let lua_script = r#"
            local key = KEYS[1]
            local now = tonumber(ARGV[1])
            local window_start = tonumber(ARGV[2])
            local limit = tonumber(ARGV[3])
            local expire_secs = tonumber(ARGV[4])
            local member = ARGV[5]

            redis.call('ZREMRANGEBYSCORE', key, '-inf', window_start)
            local current_count = redis.call('ZCARD', key)

            if current_count >= limit then
                local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
                local oldest_score = tonumber(oldest[2]) or now
                return {0, current_count, oldest_score}
            else
                redis.call('ZADD', key, now, member)
                redis.call('EXPIRE', key, expire_secs)
                local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
                local oldest_score = tonumber(oldest[2]) or now
                return {1, current_count + 1, oldest_score}
            end
        "#;

        let result: Vec<i64> = redis::cmd("EVAL")
            .arg(lua_script)
            .arg(1)
            .arg(&redis_key)
            .arg(now)
            .arg(window_start)
            .arg(limit)
            .arg(expire_secs)
            .arg(member)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis script failed: {e}")))?;

        if result.len() < 3 {
            tracing::warn!(
                "Malformed Redis rate limiter Lua response for key '{redis_key}': expected 3 elements, received {:?}",
                result
            );
            return Err(SyathirError::Internal(format!(
                "Malformed Redis rate limiter Lua response for key '{redis_key}': expected at least 3 elements, got {:?}",
                result
            )));
        }

        let allowed = result.first().copied().unwrap_or(0) == 1;
        let count = result.get(1).copied().unwrap_or(0) as u64;
        let oldest_score = result.get(2).copied().unwrap_or(now as i64) as u64;
        let time_until_reset = oldest_score.saturating_add(window_ms).saturating_sub(now);
        let reset_after_secs = time_until_reset.div_ceil(1000).max(1);

        if allowed {
            let remaining = limit.saturating_sub(count);
            Ok(RateLimitStatus {
                allowed: true,
                limit,
                remaining,
                reset_after_secs,
            })
        } else {
            Ok(RateLimitStatus {
                allowed: false,
                limit,
                remaining: 0,
                reset_after_secs,
            })
        }
    }

    async fn reset(&self, key: &str) -> Result<()> {
        let mut conn = self.get_conn().await?;
        let redis_key = format!("{}{}", self.prefix, key);
        let () = redis::cmd("DEL")
            .arg(redis_key)
            .query_async(&mut conn)
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis reset error: {e}")))?;
        Ok(())
    }
}
