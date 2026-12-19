use async_trait::async_trait;
use redis::AsyncCommands;
use std::sync::Arc;
use std::time::Duration;
use syathir_core::{Result, SyathirError};

use crate::cache::driver::CacheDriver;

async fn scan_and_unlink_pattern(
    conn: &mut redis::aio::MultiplexedConnection,
    pattern: &str,
) -> std::result::Result<(), redis::RedisError> {
    // Non-blocking client-side cursor SCAN + batched UNLINK so large keyspaces
    // never stall the single-threaded Redis event loop inside a Lua script.
    let mut cursor: u64 = 0;
    loop {
        let (next_cursor, keys): (u64, Vec<String>) = redis::cmd("SCAN")
            .arg(cursor)
            .arg("MATCH")
            .arg(pattern)
            .arg("COUNT")
            .arg(200)
            .query_async(conn)
            .await?;
        if !keys.is_empty() {
            let mut cmd = redis::cmd("UNLINK");
            for k in &keys {
                cmd.arg(k);
            }
            let _: i64 = cmd.query_async(conn).await?;
        }
        cursor = next_cursor;
        if cursor == 0 {
            break;
        }
    }
    Ok(())
}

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

    async fn exec_with_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = redis::RedisResult<T>>,
    {
        let conn = self.get_conn().await?;
        match op(conn).await {
            Ok(val) => Ok(val),
            Err(e) if e.is_io_error() || e.is_connection_dropped() => {
                self.reset_conn().await;
                let fresh = self.get_conn().await?;
                op(fresh)
                    .await
                    .map_err(|err| SyathirError::Internal(format!("{context}: {err}")))
            }
            Err(e) => Err(SyathirError::Internal(format!("{context}: {e}"))),
        }
    }
}

#[async_trait]
impl CacheDriver for RedisDriver {
    fn name(&self) -> &'static str {
        "redis"
    }

    async fn get(&self, key: &str) -> Result<Option<String>> {
        let full_key = self.scoped_key(key);
        self.exec_with_retry(&format!("Redis GET '{full_key}' failed"), |mut conn| {
            let full_key = full_key.clone();
            async move { conn.get::<_, Option<String>>(&full_key).await }
        })
        .await
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let full_key = self.scoped_key(key);
        let millis = ttl.as_millis().max(1) as u64;
        let value = value.to_string();
        self.exec_with_retry(&format!("Redis PSETEX '{full_key}' failed"), |mut conn| {
            let full_key = full_key.clone();
            let value = value.clone();
            async move { conn.pset_ex::<_, _, ()>(&full_key, value, millis).await }
        })
        .await
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let full_key = self.scoped_key(key);
        let millis = ttl.as_millis().max(1) as u64;
        let value = value.to_string();
        let res: Option<String> = self
            .exec_with_retry(
                &format!("Redis SET NX PX '{full_key}' failed"),
                |mut conn| {
                    let full_key = full_key.clone();
                    let value = value.clone();
                    async move {
                        redis::cmd("SET")
                            .arg(&full_key)
                            .arg(&value)
                            .arg("NX")
                            .arg("PX")
                            .arg(millis)
                            .query_async(&mut conn)
                            .await
                    }
                },
            )
            .await?;
        Ok(res.is_some())
    }

    async fn delete(&self, key: &str) -> Result<bool> {
        let full_key = self.scoped_key(key);
        let deleted: i64 = self
            .exec_with_retry(&format!("Redis DEL '{full_key}' failed"), |mut conn| {
                let full_key = full_key.clone();
                async move { conn.del(&full_key).await }
            })
            .await?;
        Ok(deleted > 0)
    }

    async fn release_lock(&self, key: &str, owner: &str) -> Result<bool> {
        let full_key = self.scoped_key(key);
        let owner = owner.to_string();
        let deleted: i64 = self
            .exec_with_retry(
                &format!("Redis atomic lock release '{full_key}' failed"),
                |mut conn| {
                    let full_key = full_key.clone();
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
                        script.key(&full_key).arg(&owner).invoke_async(&mut conn).await
                    }
                },
            )
            .await?;
        Ok(deleted > 0)
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let full_key = self.scoped_key(key);
        self.exec_with_retry(
            &format!("Redis atomic pull '{full_key}' failed"),
            |mut conn| {
                let full_key = full_key.clone();
                async move {
                    let script = redis::Script::new(
                        r#"
                        local val = redis.call("GET", KEYS[1])
                        if val ~= false then
                            redis.call("DEL", KEYS[1])
                        end
                        return val
                        "#,
                    );
                    script.key(&full_key).invoke_async(&mut conn).await
                }
            },
        )
        .await
    }

    async fn flush(&self) -> Result<()> {
        let p = self.prefix.trim_end_matches(':');
        let match_pattern = if p.is_empty() {
            "*".to_string()
        } else {
            format!("{p}:*")
        };

        self.exec_with_retry("Redis scoped cache flush failed", |mut conn| {
            let match_pattern = match_pattern.clone();
            async move { scan_and_unlink_pattern(&mut conn, &match_pattern).await }
        })
        .await
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let full_prefix = self.scoped_key(prefix);
        let escaped: String = full_prefix
            .chars()
            .flat_map(|c| match c {
                '*' | '?' | '[' | ']' | '\\' => vec!['\\', c],
                other => vec![other],
            })
            .collect();
        let match_pattern = format!("{escaped}*");

        self.exec_with_retry("Redis flush_prefix failed", |mut conn| {
            let match_pattern = match_pattern.clone();
            async move { scan_and_unlink_pattern(&mut conn, &match_pattern).await }
        })
        .await
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let full_key = self.scoped_key(key);
        let millis = ttl.as_millis().max(1) as u64;
        self.exec_with_retry(&format!("Redis INCRBY '{full_key}' failed"), |mut conn| {
            let full_key = full_key.clone();
            async move {
                let script = redis::Script::new(
                    r#"
                    local val = redis.call("INCRBY", KEYS[1], ARGV[1])
                    if redis.call("PTTL", KEYS[1]) < 0 then
                        redis.call("PEXPIRE", KEYS[1], ARGV[2])
                    end
                    return val
                    "#,
                );
                script
                    .key(&full_key)
                    .arg(delta)
                    .arg(millis)
                    .invoke_async(&mut conn)
                    .await
            }
        })
        .await
    }
}
