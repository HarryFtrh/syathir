use syathir_core::Result;

use super::RedisQueue;

const POP_PAYLOAD_SCRIPT: &str = r#"
            local queue_key = KEYS[1]
            local delayed_key = KEYS[2]
            local inflight_key = KEYS[3]
            local inflight_zset = KEYS[4]
            local failed_key = KEYS[5]
            local unique_map_key = KEYS[6]
            local now_ms = tonumber(ARGV[1])
            local lease_cutoff_ms = tonumber(ARGV[2])

            local function release_unique(job_id)
                local ukey = redis.call('HGET', unique_map_key, job_id)
                if ukey then
                    if redis.call('GET', ukey) == job_id then
                        redis.call('DEL', ukey)
                    end
                    redis.call('HDEL', unique_map_key, job_id)
                end
            end

            local function move_to_dlq(decoded, fallback_id, err_msg)
                local attempts = tonumber(decoded.attempts) or 0
                local max_attempts = tonumber(decoded.max_attempts) or 1
                local jid = decoded.id or fallback_id
                local failed_entry = {
                    job_name = decoded.name or "",
                    attempts = attempts,
                    error = err_msg,
                    payload = decoded.payload,
                    metadata = {
                        job_id = jid,
                        queue = decoded.queue or "default",
                        job_name = decoded.name or "",
                        attempts = attempts,
                        max_attempts = max_attempts,
                        available_at_ms = tonumber(decoded.available_at_ms) or now_ms,
                        failed_at_ms = now_ms,
                        last_error = err_msg,
                        traceparent = decoded.traceparent,
                        baggage = decoded.baggage,
                        retry_policy = decoded.retry_policy
                    }
                }
                local f_ok, f_json = pcall(cjson.encode, failed_entry)
                if f_ok then
                    redis.call('RPUSH', failed_key, f_json)
                    redis.call('LTRIM', failed_key, -10000, -1)
                end
                if jid then
                    release_unique(jid)
                end
            end

            -- 1. O(log N) lease reclamation (bounded batch of 32 per pop)
            local expired_ids = redis.call('ZRANGEBYSCORE', inflight_zset, '-inf', lease_cutoff_ms, 'LIMIT', 0, 32)
            for _, job_id in ipairs(expired_ids) do
                redis.call('ZREM', inflight_zset, job_id)
                local raw_json = redis.call('HGET', inflight_key, job_id)
                if raw_json then
                    redis.call('HDEL', inflight_key, job_id)
                    local ok, decoded = pcall(cjson.decode, raw_json)
                    if ok and type(decoded) == 'table' then
                        local attempts = tonumber(decoded.attempts) or 0
                        local max_attempts = tonumber(decoded.max_attempts) or 1
                        if attempts >= max_attempts then
                            move_to_dlq(decoded, job_id, "Visibility timeout expired after max attempts")
                        else
                            decoded.leased_at_ms = cjson.null
                            local re_ok, re_json = pcall(cjson.encode, decoded)
                            if re_ok then
                                redis.call('LPUSH', queue_key, re_json)
                            else
                                redis.call('LPUSH', queue_key, raw_json)
                            end
                        end
                    end
                end
            end

            -- 2. O(log N) promote due delayed jobs to ready list (bounded batch of 32)
            local due = redis.call('ZRANGEBYSCORE', delayed_key, '-inf', now_ms, 'LIMIT', 0, 32)
            for _, raw_due in ipairs(due) do
                if redis.call('ZREM', delayed_key, raw_due) == 1 then
                    redis.call('RPUSH', queue_key, raw_due)
                end
            end

            -- 3. O(1) pop ready job
            for _ = 1, 32 do
                local raw = redis.call('LPOP', queue_key)
                if not raw then
                    return nil
                end
                local ok, job = pcall(cjson.decode, raw)
                if ok and type(job) == 'table' then
                    local avail = tonumber(job.available_at_ms) or 0
                    local attempts = tonumber(job.attempts) or 0
                    local max_attempts = tonumber(job.max_attempts) or 1
                    if avail > now_ms then
                        redis.call('ZADD', delayed_key, avail, raw)
                    elseif attempts < max_attempts then
                        job.attempts = attempts + 1
                        job.leased_at_ms = now_ms
                        local updated_json = cjson.encode(job)
                        redis.call('HSET', inflight_key, job.id, updated_json)
                        redis.call('ZADD', inflight_zset, now_ms, job.id)
                        return updated_json
                    else
                        move_to_dlq(job, job.id, "Job reached max attempts before execution")
                    end
                end
            end

            return nil
            "#;

const ACK_SCRIPT: &str = "redis.call('HDEL', KEYS[1], ARGV[1]); \
 redis.call('ZREM', KEYS[2], ARGV[1]); \
 local ukey = redis.call('HGET', KEYS[3], ARGV[1]); \
 if ukey then \
   if redis.call('GET', ukey) == ARGV[1] then \
     redis.call('DEL', ukey); \
   end \
   redis.call('HDEL', KEYS[3], ARGV[1]); \
 end \
 return 1;";

const ACK_FENCED_SCRIPT: &str = "local raw = redis.call('HGET', KEYS[1], ARGV[1]); \
 if not raw then return 0; end \
 local exp = tonumber(ARGV[2]); \
 if exp >= 0 then \
   local ok, decoded = pcall(cjson.decode, raw); \
   if not ok or type(decoded) ~= 'table' or tonumber(decoded.attempts) ~= exp then \
     return 0; \
   end \
 end \
 redis.call('HDEL', KEYS[1], ARGV[1]); \
 redis.call('ZREM', KEYS[2], ARGV[1]); \
 local ukey = redis.call('HGET', KEYS[3], ARGV[1]); \
 if ukey then \
   if redis.call('GET', ukey) == ARGV[1] then \
     redis.call('DEL', ukey); \
   end \
   redis.call('HDEL', KEYS[3], ARGV[1]); \
 end \
 return 1;";

const DELAYED_RETRY_SCRIPT: &str = "local raw = redis.call('HGET', KEYS[1], ARGV[1]); \
 if not raw then return 0; end \
 local exp = tonumber(ARGV[4]); \
 if exp >= 0 then \
   local ok, decoded = pcall(cjson.decode, raw); \
   if not ok or type(decoded) ~= 'table' or tonumber(decoded.attempts) ~= exp then \
     return 0; \
   end \
 end \
 redis.call('ZADD', KEYS[3], tonumber(ARGV[3]), ARGV[2]); \
 redis.call('HDEL', KEYS[1], ARGV[1]); \
 redis.call('ZREM', KEYS[2], ARGV[1]); \
 local ukey = redis.call('HGET', KEYS[4], ARGV[1]); \
 if ukey and redis.call('GET', ukey) == ARGV[1] then \
   redis.call('EXPIRE', ukey, tonumber(ARGV[5])); \
 end \
 return 1;";

const IMMEDIATE_RETRY_SCRIPT: &str = "local raw = redis.call('HGET', KEYS[1], ARGV[1]); \
 if not raw then return 0; end \
 local exp = tonumber(ARGV[3]); \
 if exp >= 0 then \
   local ok, decoded = pcall(cjson.decode, raw); \
   if not ok or type(decoded) ~= 'table' or tonumber(decoded.attempts) ~= exp then \
     return 0; \
   end \
 end \
 redis.call('RPUSH', KEYS[3], ARGV[2]); \
 redis.call('HDEL', KEYS[1], ARGV[1]); \
 redis.call('ZREM', KEYS[2], ARGV[1]); \
 return 1;";

const DEAD_LETTER_SCRIPT: &str = "local raw = redis.call('HGET', KEYS[1], ARGV[1]); \
 if not raw then return 0; end \
 local exp = tonumber(ARGV[3]); \
 if exp >= 0 then \
   local ok, decoded = pcall(cjson.decode, raw); \
   if not ok or type(decoded) ~= 'table' or tonumber(decoded.attempts) ~= exp then \
     return 0; \
   end \
 end \
 redis.call('RPUSH', KEYS[3], ARGV[2]); \
 redis.call('LTRIM', KEYS[3], -10000, -1); \
 redis.call('HDEL', KEYS[1], ARGV[1]); \
 redis.call('ZREM', KEYS[2], ARGV[1]); \
 local ukey = redis.call('HGET', KEYS[4], ARGV[1]); \
 if ukey then \
   if redis.call('GET', ukey) == ARGV[1] then \
     redis.call('DEL', ukey); \
   end \
   redis.call('HDEL', KEYS[4], ARGV[1]); \
 end \
 return 1;";

const EXTEND_LEASE_SCRIPT: &str = "local raw = redis.call('HGET', KEYS[1], ARGV[1]); \
 if not raw then return 0; end \
 local exp = tonumber(ARGV[3]); \
 if exp >= 0 then \
   local ok, decoded = pcall(cjson.decode, raw); \
   if not ok or type(decoded) ~= 'table' or tonumber(decoded.attempts) ~= exp then \
     return 0; \
   end \
 end \
 redis.call('HSET', KEYS[1], ARGV[1], ARGV[2]); \
 redis.call('ZADD', KEYS[2], tonumber(ARGV[4]), ARGV[1]); \
 local ukey = redis.call('HGET', KEYS[3], ARGV[1]); \
 if ukey and redis.call('GET', ukey) == ARGV[1] then \
   redis.call('EXPIRE', ukey, tonumber(ARGV[5])); \
 end \
 return 1;";

const RETRY_FAILED_SCRIPT: &str = "local removed = redis.call('LREM', KEYS[1], 1, ARGV[1]); \
 if removed > 0 then \
   redis.call('RPUSH', KEYS[2], ARGV[2]); \
   return 1; \
 end \
 return 0;";

const CLAIM_UNIQUE_LOCK_SCRIPT: &str = "local cur = redis.call('GET', KEYS[1]); \
 if cur == ARGV[1] then \
   return 1; \
 end \
 if not cur then \
   redis.call('SET', KEYS[1], ARGV[1], 'EX', tonumber(ARGV[2])); \
   redis.call('HSET', KEYS[2], ARGV[1], KEYS[1]); \
   return 1; \
 end \
 return 0;";

#[allow(clippy::too_many_arguments)]
pub(super) async fn pop_payload(
    queue: &RedisQueue,
    queue_key: &str,
    delayed_key: &str,
    inflight_key: &str,
    inflight_zset: &str,
    failed_key: &str,
    unique_map_key: &str,
    now_ms: u64,
    lease_cutoff_ms: u64,
) -> Result<Option<String>> {
    queue
        .exec_no_retry("Redis LPOP/Lua error", |mut conn| async move {
            let script = redis::Script::new(POP_PAYLOAD_SCRIPT);
            script
                .key(queue_key)
                .key(delayed_key)
                .key(inflight_key)
                .key(inflight_zset)
                .key(failed_key)
                .key(unique_map_key)
                .arg(now_ms)
                .arg(lease_cutoff_ms)
                .invoke_async(&mut conn)
                .await
        })
        .await
}

pub(super) async fn ack(
    queue: &RedisQueue,
    inflight_key: &str,
    inflight_zset: &str,
    unique_map_key: &str,
    id: &str,
) -> Result<()> {
    let _: i32 = queue
        .exec_with_retry("Redis ack error", |mut conn| async move {
            let script = redis::Script::new(ACK_SCRIPT);
            script
                .key(inflight_key)
                .key(inflight_zset)
                .key(unique_map_key)
                .arg(id)
                .invoke_async(&mut conn)
                .await
        })
        .await?;
    Ok(())
}

fn expected_attempts_arg(expected_attempts: Option<u32>) -> i64 {
    expected_attempts.map_or(-1, i64::from)
}

pub(super) async fn ack_fenced(
    queue: &RedisQueue,
    inflight_key: &str,
    inflight_zset: &str,
    unique_map_key: &str,
    id: &str,
    expected_attempts: Option<u32>,
) -> Result<()> {
    let exp_arg = expected_attempts_arg(expected_attempts);
    let _: i32 = queue
        .exec_with_retry("Redis atomic fenced ack error", |mut conn| async move {
            let script = redis::Script::new(ACK_FENCED_SCRIPT);
            script
                .key(inflight_key)
                .key(inflight_zset)
                .key(unique_map_key)
                .arg(id)
                .arg(exp_arg)
                .invoke_async(&mut conn)
                .await
        })
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn delayed_retry(
    queue: &RedisQueue,
    inflight_key: &str,
    inflight_zset: &str,
    delayed_key: &str,
    unique_map_key: &str,
    id: &str,
    retry_json: &str,
    avail_ms: u64,
    expected_attempts: Option<u32>,
    unique_ttl_secs: u64,
) -> Result<()> {
    let exp_arg = expected_attempts_arg(expected_attempts);
    let _: i32 = queue
        .exec_with_retry(
            "Redis atomic delayed retry move error",
            |mut conn| async move {
                let script = redis::Script::new(DELAYED_RETRY_SCRIPT);
                script
                    .key(inflight_key)
                    .key(inflight_zset)
                    .key(delayed_key)
                    .key(unique_map_key)
                    .arg(id)
                    .arg(retry_json)
                    .arg(avail_ms)
                    .arg(exp_arg)
                    .arg(unique_ttl_secs)
                    .invoke_async(&mut conn)
                    .await
            },
        )
        .await?;
    Ok(())
}

pub(super) async fn immediate_retry(
    queue: &RedisQueue,
    inflight_key: &str,
    inflight_zset: &str,
    queue_key: &str,
    id: &str,
    retry_json: &str,
    expected_attempts: Option<u32>,
) -> Result<()> {
    let exp_arg = expected_attempts_arg(expected_attempts);
    let _: i32 = queue
        .exec_with_retry("Redis atomic retry move error", |mut conn| async move {
            let script = redis::Script::new(IMMEDIATE_RETRY_SCRIPT);
            script
                .key(inflight_key)
                .key(inflight_zset)
                .key(queue_key)
                .arg(id)
                .arg(retry_json)
                .arg(exp_arg)
                .invoke_async(&mut conn)
                .await
        })
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn move_to_dlq(
    queue: &RedisQueue,
    inflight_key: &str,
    inflight_zset: &str,
    failed_key: &str,
    unique_map_key: &str,
    id: &str,
    failed_json: &str,
    expected_attempts: Option<u32>,
) -> Result<()> {
    let exp_arg = expected_attempts_arg(expected_attempts);
    let _: i32 = queue
        .exec_with_retry("Redis atomic DLQ move error", |mut conn| async move {
            let script = redis::Script::new(DEAD_LETTER_SCRIPT);
            script
                .key(inflight_key)
                .key(inflight_zset)
                .key(failed_key)
                .key(unique_map_key)
                .arg(id)
                .arg(failed_json)
                .arg(exp_arg)
                .invoke_async(&mut conn)
                .await
        })
        .await?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) async fn extend_lease(
    queue: &RedisQueue,
    inflight_key: &str,
    inflight_zset: &str,
    unique_map_key: &str,
    id: &str,
    updated_json: &str,
    expected_attempts: Option<u32>,
    now_ms: u64,
    unique_ttl_secs: u64,
) -> Result<()> {
    let exp_arg = expected_attempts_arg(expected_attempts);
    let _: i32 = queue
        .exec_with_retry("Redis atomic extend_lease error", |mut conn| async move {
            let script = redis::Script::new(EXTEND_LEASE_SCRIPT);
            script
                .key(inflight_key)
                .key(inflight_zset)
                .key(unique_map_key)
                .arg(id)
                .arg(updated_json)
                .arg(exp_arg)
                .arg(now_ms)
                .arg(unique_ttl_secs)
                .invoke_async(&mut conn)
                .await
        })
        .await?;
    Ok(())
}

pub(super) async fn retry_failed(
    queue: &RedisQueue,
    failed_key: &str,
    queue_key: &str,
    raw: &str,
    json: &str,
) -> Result<i32> {
    queue
        .exec_with_retry("Redis atomic retry_failed error", |mut conn| async move {
            let script = redis::Script::new(RETRY_FAILED_SCRIPT);
            script
                .key(failed_key)
                .key(queue_key)
                .arg(raw)
                .arg(json)
                .invoke_async(&mut conn)
                .await
        })
        .await
}

pub(super) async fn claim_unique_lock(
    queue: &RedisQueue,
    unique_key: &str,
    unique_map_key: &str,
    job_id: &str,
    ttl_secs: u64,
) -> Result<i32> {
    queue
        .exec_with_retry("Redis unique job lock error", |mut conn| async move {
            let script = redis::Script::new(CLAIM_UNIQUE_LOCK_SCRIPT);
            script
                .key(unique_key)
                .key(unique_map_key)
                .arg(job_id)
                .arg(ttl_secs)
                .invoke_async(&mut conn)
                .await
        })
        .await
}
