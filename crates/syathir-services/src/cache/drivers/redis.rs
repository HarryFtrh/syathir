use async_trait::async_trait;
use redis::AsyncCommands;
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

fn redact_redis_url(url: &str) -> String {
    if let Some(scheme_pos) = url.find("://") {
        let after_scheme = &url[scheme_pos + 3..];
        if let Some(at_pos) = after_scheme.find('@') {
            if !after_scheme[..at_pos].contains('/') && !after_scheme[..at_pos].contains(' ') {
                return format!(
                    "{}://[REDACTED]@{}",
                    &url[..scheme_pos],
                    &after_scheme[at_pos + 1..]
                );
            }
        }
    }
    url.to_string()
}

fn escape_redis_glob(input: &str) -> String {
    input
        .chars()
        .flat_map(|c| match c {
            '*' | '?' | '[' | ']' | '\\' => vec!['\\', c],
            other => vec![other],
        })
        .collect()
}

/// Storage or driver implementation `RedisDriver` for redis.
#[derive(Clone)]
pub struct RedisDriver {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
}

impl RedisDriver {
    pub fn connect(url: &str) -> Result<Self> {
        let client = redis::Client::open(url).map_err(|e| {
            SyathirError::Config(format!(
                "Invalid Redis URL '{}': {e}",
                redact_redis_url(url)
            ))
        })?;
        Ok(Self {
            conn: syathir_redis::SharedRedisConn::new(client),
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

    async fn exec_with_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = redis::RedisResult<T>>,
    {
        self.conn
            .exec_with_retry(op)
            .await
            .map_err(|e| SyathirError::Internal(format!("{context}: {e}")))
    }

    async fn exec_no_retry<T, F, Fut>(&self, context: &str, op: F) -> Result<T>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = redis::RedisResult<T>>,
    {
        self.conn
            .exec_no_retry(op)
            .await
            .map_err(|e| SyathirError::Internal(format!("{context}: {e}")))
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

    async fn get_many(&self, keys: &[String]) -> Result<Vec<Option<String>>> {
        if keys.is_empty() {
            return Ok(Vec::new());
        }
        let full_keys: Vec<String> = keys.iter().map(|k| self.scoped_key(k)).collect();
        self.exec_with_retry("Redis MGET failed", |mut conn| {
            let full_keys = full_keys.clone();
            async move {
                let mut out = Vec::with_capacity(full_keys.len());
                for chunk in full_keys.chunks(500) {
                    let vals: Vec<Option<String>> =
                        redis::cmd("MGET").arg(chunk).query_async(&mut conn).await?;
                    out.extend(vals);
                }
                Ok(out)
            }
        })
        .await
    }

    async fn set(&self, key: &str, value: &str, ttl: Duration) -> Result<()> {
        let full_key = self.scoped_key(key);
        let millis = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);
        let value = value.to_string();
        self.exec_with_retry(&format!("Redis PSETEX '{full_key}' failed"), |mut conn| {
            let full_key = full_key.clone();
            let value = value.clone();
            async move { conn.pset_ex::<_, _, ()>(&full_key, value, millis).await }
        })
        .await
    }

    async fn set_many(&self, entries: &[(String, String)], ttl: Duration) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        let millis = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);
        let scoped: Vec<(String, String)> = entries
            .iter()
            .map(|(k, v)| (self.scoped_key(k), v.clone()))
            .collect();
        self.exec_with_retry("Redis pipeline PSETEX failed", |mut conn| {
            let scoped = scoped.clone();
            async move {
                for chunk in scoped.chunks(500) {
                    let mut pipe = redis::pipe();
                    for (k, v) in chunk {
                        pipe.cmd("PSETEX").arg(k).arg(millis).arg(v).ignore();
                    }
                    let _: () = pipe.query_async(&mut conn).await?;
                }
                Ok(())
            }
        })
        .await
    }

    async fn add(&self, key: &str, value: &str, ttl: Duration) -> Result<bool> {
        let full_key = self.scoped_key(key);
        let millis = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);
        let value = value.to_string();
        let res: Option<String> = self
            .exec_no_retry(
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
                        script
                            .key(&full_key)
                            .arg(&owner)
                            .invoke_async(&mut conn)
                            .await
                    }
                },
            )
            .await?;
        Ok(deleted > 0)
    }

    async fn extend_lock(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let full_key = self.scoped_key(key);
        let owner = owner.to_string();
        let millis = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);
        let updated: i64 = self
            .exec_with_retry(
                &format!("Redis atomic lock extend '{full_key}' failed"),
                |mut conn| {
                    let full_key = full_key.clone();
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
                            .key(&full_key)
                            .arg(&owner)
                            .arg(millis)
                            .invoke_async(&mut conn)
                            .await
                    }
                },
            )
            .await?;
        Ok(updated > 0)
    }

    async fn pull(&self, key: &str) -> Result<Option<String>> {
        let full_key = self.scoped_key(key);
        self.exec_no_retry(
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
        if p.is_empty() {
            return Err(SyathirError::Config(
                "Refusing to flush Redis cache with an empty prefix".into(),
            ));
        }
        let match_pattern = format!("{}:*", escape_redis_glob(p));

        self.exec_with_retry("Redis scoped cache flush failed", |mut conn| {
            let match_pattern = match_pattern.clone();
            async move { scan_and_unlink_pattern(&mut conn, &match_pattern).await }
        })
        .await
    }

    async fn flush_prefix(&self, prefix: &str) -> Result<()> {
        let full_prefix = self.scoped_key(prefix);
        if full_prefix.is_empty() {
            return Err(SyathirError::Config(
                "Refusing to flush_prefix Redis cache with an empty prefix".into(),
            ));
        }
        let match_pattern = format!("{}*", escape_redis_glob(&full_prefix));

        self.exec_with_retry("Redis flush_prefix failed", |mut conn| {
            let match_pattern = match_pattern.clone();
            async move { scan_and_unlink_pattern(&mut conn, &match_pattern).await }
        })
        .await
    }

    async fn increment(&self, key: &str, delta: i64, ttl: Duration) -> Result<i64> {
        let full_key = self.scoped_key(key);
        let millis = u64::try_from(ttl.as_millis().max(1)).unwrap_or(u64::MAX);
        self.exec_no_retry(&format!("Redis INCRBY '{full_key}' failed"), |mut conn| {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn redis_url_redacts_credentials_and_escapes_globs() {
        assert_eq!(
            redact_redis_url("redis://user:s3cr3t@127.0.0.1:6379/0"),
            "redis://[REDACTED]@127.0.0.1:6379/0"
        );
        assert_eq!(
            redact_redis_url("redis://:onlypass@cache.internal:6379/1"),
            "redis://[REDACTED]@cache.internal:6379/1"
        );
        assert_eq!(
            redact_redis_url("redis://127.0.0.1:6379/0"),
            "redis://127.0.0.1:6379/0"
        );
        assert_eq!(escape_redis_glob("app*[a?b]\\c"), "app\\*\\[a\\?b\\]\\\\c");

        let Err(err) = RedisDriver::connect("not-a-valid-url://user:topsecret@host:9999") else {
            panic!("expected invalid Redis URL to fail");
        };
        let msg = err.to_string();
        assert!(
            !msg.contains("topsecret"),
            "error must redact Redis password: {msg}"
        );
    }

    #[tokio::test]
    async fn redis_flush_refuses_empty_prefix() {
        let driver = RedisDriver::connect("redis://127.0.0.1:6379/")
            .unwrap()
            .with_prefix("");
        let err = driver.flush().await.unwrap_err();
        assert!(matches!(err, SyathirError::Config(_)));

        let driver_colons = RedisDriver::connect("redis://127.0.0.1:6379/")
            .unwrap()
            .with_prefix(":::");
        let err2 = driver_colons.flush().await.unwrap_err();
        assert!(matches!(err2, SyathirError::Config(_)));

        let err3 = driver.flush_prefix("").await.unwrap_err();
        assert!(matches!(err3, SyathirError::Config(_)));

        let err4 = driver_colons.flush_prefix("").await.unwrap_err();
        assert!(matches!(err4, SyathirError::Config(_)));
    }
}
