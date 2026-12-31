use axum::body::Bytes;

use super::{IdempotencyBackend, IdempotencyLookup, IdempotencyRecord};

#[derive(serde::Serialize, serde::Deserialize)]
struct RedisIdempotencyPayload {
    state: String,
    request_hash: Option<String>,
    #[serde(default)]
    owner: Option<String>,
    status_code: Option<u16>,
    headers: Option<Vec<(String, String)>>,
    body_b64: Option<String>,
}

/// Distributed Redis-backed [`IdempotencyBackend`] for multi-pod deployments.
#[derive(Clone)]
pub struct RedisIdempotencyBackend {
    conn: syathir_redis::SharedRedisConn,
    prefix: String,
    ttl_ms: u64,
    processing_ttl_ms: u64,
}

impl RedisIdempotencyBackend {
    pub fn new(
        redis_url: impl Into<String>,
        ttl: std::time::Duration,
    ) -> syathir_core::Result<Self> {
        let url = redis_url.into();
        let client = redis::Client::open(url.as_str()).map_err(|e| {
            syathir_core::SyathirError::Config(format!(
                "Invalid Redis URL for idempotency store: {e}"
            ))
        })?;
        let conn = syathir_redis::SharedRedisConn::new(client);
        let prefix = syathir_core::env_or("IDEMPOTENCY_REDIS_PREFIX", "syathir:idem:");
        let ttl_ms = u64::try_from(ttl.as_millis()).unwrap_or(u64::MAX).max(1000);
        let max_processing_secs = (ttl_ms / 1000).max(1);
        let processing_ttl_secs =
            syathir_core::env_parse("IDEMPOTENCY_PROCESSING_TTL_SECS", 120u64)
                .unwrap_or(120)
                .clamp(1, max_processing_secs);
        let processing_ttl_ms = processing_ttl_secs.saturating_mul(1000).min(ttl_ms);
        Ok(Self {
            conn,
            prefix,
            ttl_ms,
            processing_ttl_ms,
        })
    }

    fn key(&self, raw: &str) -> String {
        format!("{}{}", self.prefix, raw)
    }
}

#[async_trait::async_trait]
impl IdempotencyBackend for RedisIdempotencyBackend {
    async fn get(&self, key: &str) -> Option<IdempotencyRecord> {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

        let redis_key = self.key(key);
        let raw: Option<String> = self
            .conn
            .exec_with_retry(|mut conn| {
                let redis_key = redis_key.clone();
                async move {
                    redis::cmd("GET")
                        .arg(&redis_key)
                        .query_async(&mut conn)
                        .await
                }
            })
            .await
            .ok()?;
        let parsed: RedisIdempotencyPayload = serde_json::from_str(&raw?).ok()?;
        if parsed.state == "processing" {
            Some(IdempotencyRecord::Processing)
        } else {
            let body = parsed
                .body_b64
                .as_deref()
                .and_then(|b| BASE64.decode(b).ok())
                .map(Bytes::from)
                .unwrap_or_default();
            Some(IdempotencyRecord::Completed {
                status_code: parsed.status_code.unwrap_or(200),
                headers: parsed.headers.unwrap_or_default(),
                body,
            })
        }
    }

    async fn get_or_acquire_with_hash(
        &self,
        key: &str,
        request_hash: Option<&str>,
    ) -> IdempotencyLookup {
        let owner = uuid::Uuid::new_v4().to_string();
        self.get_or_acquire_with_hash_and_owner(key, request_hash, &owner)
            .await
    }

    async fn get_or_acquire_with_hash_and_owner(
        &self,
        key: &str,
        request_hash: Option<&str>,
        owner: &str,
    ) -> IdempotencyLookup {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

        const ACQUIRE_LUA: &str = "\
if redis.call('SET', KEYS[1], ARGV[1], 'NX', 'PX', tonumber(ARGV[2])) then \
  return nil; \
end \
local existing = redis.call('GET', KEYS[1]); \
if not existing then \
  if redis.call('SET', KEYS[1], ARGV[1], 'NX', 'PX', tonumber(ARGV[2])) then \
    return nil; \
  end \
  existing = redis.call('GET', KEYS[1]); \
end \
if existing then \
  local ok, parsed = pcall(cjson.decode, existing); \
  if ok and type(parsed) == 'table' and parsed.state == 'processing' and parsed.owner == ARGV[3] then \
    redis.call('PEXPIRE', KEYS[1], tonumber(ARGV[2])); \
    return nil; \
  end \
end \
return existing;";

        let payload = RedisIdempotencyPayload {
            state: "processing".to_string(),
            request_hash: request_hash.map(ToString::to_string),
            owner: Some(owner.to_string()),
            status_code: None,
            headers: None,
            body_b64: None,
        };
        let Ok(encoded) = serde_json::to_string(&payload) else {
            tracing::error!("RedisIdempotencyBackend failed to serialize processing payload");
            return IdempotencyLookup::Unavailable;
        };
        let redis_key = self.key(key);
        let processing_ttl_ms = self.processing_ttl_ms;
        let owner_owned = owner.to_string();
        // Atomic SET NX PX or return existing JSON (treating matching processing owner as Acquired
        // so exec_with_retry after a mid-flight disconnect is idempotent).
        let existing: std::result::Result<Option<String>, _> = self
            .conn
            .exec_with_retry(|mut conn| {
                let redis_key = redis_key.clone();
                let encoded = encoded.clone();
                let owner_owned = owner_owned.clone();
                async move {
                    redis::Script::new(ACQUIRE_LUA)
                        .key(redis_key)
                        .arg(encoded)
                        .arg(processing_ttl_ms)
                        .arg(owner_owned)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await;
        match existing {
            Ok(None) => IdempotencyLookup::Acquired,
            Ok(Some(raw)) => {
                let Ok(parsed) = serde_json::from_str::<RedisIdempotencyPayload>(&raw) else {
                    return IdempotencyLookup::Processing;
                };
                if let (Some(req_h), Some(ref stored_h)) = (request_hash, &parsed.request_hash) {
                    if req_h != stored_h {
                        return IdempotencyLookup::PayloadMismatch;
                    }
                }
                if parsed.state == "processing" {
                    IdempotencyLookup::Processing
                } else {
                    let body = parsed
                        .body_b64
                        .as_deref()
                        .and_then(|b| BASE64.decode(b).ok())
                        .map(Bytes::from)
                        .unwrap_or_default();
                    IdempotencyLookup::Completed(IdempotencyRecord::Completed {
                        status_code: parsed.status_code.unwrap_or(200),
                        headers: parsed.headers.unwrap_or_default(),
                        body,
                    })
                }
            }
            Err(err) => {
                tracing::error!(error = %err, "RedisIdempotencyBackend acquire Lua error");
                IdempotencyLookup::Unavailable
            }
        }
    }

    async fn complete_with_hash(
        &self,
        key: &str,
        request_hash: Option<String>,
        status_code: u16,
        headers: Vec<(String, String)>,
        body: Bytes,
    ) {
        use base64::{engine::general_purpose::STANDARD as BASE64, Engine};

        let payload = RedisIdempotencyPayload {
            state: "completed".to_string(),
            request_hash,
            owner: None,
            status_code: Some(status_code),
            headers: Some(headers),
            body_b64: Some(BASE64.encode(&body)),
        };
        let encoded = match serde_json::to_string(&payload) {
            Ok(s) => s,
            Err(err) => {
                tracing::warn!(
                    error = %err,
                    key = %key,
                    "RedisIdempotencyBackend failed to serialize completed payload; retaining processing lock until processing_ttl_ms expires"
                );
                return;
            }
        };
        let redis_key = self.key(key);
        let ttl_ms = self.ttl_ms;
        let res: std::result::Result<(), _> = self
            .conn
            .exec_with_retry(|mut conn| {
                let redis_key = redis_key.clone();
                let encoded = encoded.clone();
                async move {
                    redis::cmd("SET")
                        .arg(&redis_key)
                        .arg(&encoded)
                        .arg("PX")
                        .arg(ttl_ms)
                        .query_async(&mut conn)
                        .await
                }
            })
            .await;
        if let Err(err) = res {
            tracing::warn!(
                error = %err,
                key = %key,
                "RedisIdempotencyBackend failed to persist completed record; retaining processing lock until processing_ttl_ms expires to prevent duplicate execution"
            );
        }
    }

    async fn clear(&self, key: &str) {
        let redis_key = self.key(key);
        let _: std::result::Result<i32, _> = self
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
            .await;
    }

    async fn clear_if_owner(&self, key: &str, owner: &str) {
        const CLEAR_IF_OWNER_LUA: &str = "\
local raw = redis.call('GET', KEYS[1]); \
if not raw then return 0; end \
local ok, parsed = pcall(cjson.decode, raw); \
if ok and type(parsed) == 'table' and parsed.state == 'processing' and parsed.owner == ARGV[1] then \
  return redis.call('DEL', KEYS[1]); \
end \
return 0;";
        let redis_key = self.key(key);
        let owner_owned = owner.to_string();
        let _: std::result::Result<i32, _> = self
            .conn
            .exec_with_retry(|mut conn| {
                let redis_key = redis_key.clone();
                let owner_owned = owner_owned.clone();
                async move {
                    redis::Script::new(CLEAR_IF_OWNER_LUA)
                        .key(redis_key)
                        .arg(owner_owned)
                        .invoke_async(&mut conn)
                        .await
                }
            })
            .await;
    }
}
