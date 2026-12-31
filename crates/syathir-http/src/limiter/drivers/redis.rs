use std::time::Duration;

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};

use crate::limiter::driver::{LimiterDriver, RateLimitStatus};

/// `RedisLimiter` type for redis.
#[derive(Clone)]
pub struct RedisLimiter {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
}

pub const DEFAULT_REDIS_LIMITER_PREFIX: &str = "syathir:ratelimit:";

impl RedisLimiter {
    pub fn connect(redis_url: &str) -> Result<Self> {
        Self::new(redis_url)
    }

    pub fn new(redis_url: &str) -> Result<Self> {
        let client = redis::Client::open(redis_url)
            .map_err(|e| SyathirError::Internal(format!("Redis limiter connection error: {e}")))?;
        let prefix = syathir_core::env_or("RATE_LIMIT_REDIS_PREFIX", DEFAULT_REDIS_LIMITER_PREFIX);
        Ok(Self {
            conn: syathir_redis::SharedRedisConn::new(client),
            prefix,
        })
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }
}

#[async_trait]
impl LimiterDriver for RedisLimiter {
    async fn hit(&self, key: &str, limit: u64, window: Duration) -> Result<RateLimitStatus> {
        let redis_key = format!("{}{}", self.prefix, key);
        let fallback_now = syathir_core::now_ms();
        let window_ms = window.as_millis() as u64;
        let expire_secs = (window.as_secs() + 1).max(2);

        static SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let nonce = uuid::Uuid::new_v4();
        let member = format!("{seq}:{nonce}");

        let lua_script = r"
            local key = KEYS[1]
            local window_ms = tonumber(ARGV[1])
            local limit = tonumber(ARGV[2])
            local expire_secs = tonumber(ARGV[3])
            local member_suffix = ARGV[4]

            local t = redis.call('TIME')
            local now = tonumber(t[1]) * 1000 + math.floor(tonumber(t[2]) / 1000)
            local window_start = now - window_ms

            redis.call('ZREMRANGEBYSCORE', key, '-inf', window_start)
            local current_count = redis.call('ZCARD', key)

            if current_count >= limit then
                local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
                local oldest_score = tonumber(oldest[2]) or now
                return {0, current_count, oldest_score, now}
            else
                redis.call('ZADD', key, now, tostring(now) .. ':' .. member_suffix)
                redis.call('EXPIRE', key, expire_secs)
                local oldest = redis.call('ZRANGE', key, 0, 0, 'WITHSCORES')
                local oldest_score = tonumber(oldest[2]) or now
                return {1, current_count + 1, oldest_score, now}
            end
        ";

        let mut cmd = redis::cmd("EVAL");
        cmd.arg(lua_script)
            .arg(1)
            .arg(&redis_key)
            .arg(window_ms)
            .arg(limit)
            .arg(expire_secs)
            .arg(&member);
        let result: Vec<i64> = self
            .conn
            .exec_with_retry(|mut conn| {
                let cmd = cmd.clone();
                async move { cmd.query_async(&mut conn).await }
            })
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis script failed: {e}")))?;

        if result.len() < 3 {
            tracing::warn!(
                "Malformed Redis rate limiter Lua response for key '{redis_key}': expected 4 elements, received {:?}",
                result
            );
            return Err(SyathirError::Internal(format!(
                "Malformed Redis rate limiter Lua response for key '{redis_key}': expected at least 3 elements, got {result:?}"
            )));
        }

        let allowed = result.first().copied().unwrap_or(0) == 1;
        let count = result.get(1).copied().unwrap_or(0) as u64;
        let server_now = result.get(3).copied().unwrap_or(fallback_now as i64) as u64;
        let oldest_score = result.get(2).copied().unwrap_or(server_now as i64) as u64;
        let time_until_reset = oldest_score
            .saturating_add(window_ms)
            .saturating_sub(server_now);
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
        let redis_key = format!("{}{}", self.prefix, key);
        let () = self
            .conn
            .exec_with_retry(|mut conn| {
                let redis_key = redis_key.clone();
                async move {
                    redis::cmd("DEL")
                        .arg(&redis_key)
                        .query_async(&mut conn)
                        .await
                }
            })
            .await
            .map_err(|e| SyathirError::Internal(format!("Redis reset error: {e}")))?;
        Ok(())
    }
}
