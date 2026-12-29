#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;
const DEFAULT_RESPONSE_TIMEOUT_SECS: u64 = 5;

fn connect_timeout_from_str(raw: Option<&str>) -> Duration {
    let secs = raw
        .and_then(|s| s.trim().parse::<u64>().ok())
        .filter(|&n| n > 0)
        .unwrap_or(DEFAULT_CONNECT_TIMEOUT_SECS);
    Duration::from_secs(secs)
}

fn connect_timeout() -> Duration {
    connect_timeout_from_str(std::env::var("REDIS_CONNECT_TIMEOUT_SECS").ok().as_deref())
}

fn response_timeout_from_str(raw: Option<&str>) -> Option<Duration> {
    match raw.and_then(|s| s.trim().parse::<u64>().ok()) {
        Some(0) => None,
        Some(n) => Some(Duration::from_secs(n)),
        None => Some(Duration::from_secs(DEFAULT_RESPONSE_TIMEOUT_SECS)),
    }
}

fn response_timeout() -> Option<Duration> {
    response_timeout_from_str(std::env::var("REDIS_RESPONSE_TIMEOUT_SECS").ok().as_deref())
}

fn should_invalidate_epoch(current_epoch: u64, stale_epoch: u64) -> bool {
    current_epoch == stale_epoch
}

/// Cached, auto-reconnecting multiplexed Redis connection shared across clones.
///
/// Uses double-checked locking with a dedicated reconnect mutex to prevent
/// connection stampedes (thundering herd) on cold start or after [`Self::invalidate`].
/// Tracks a monotonically increasing epoch so stale tasks calling
/// [`Self::invalidate_if_epoch`] cannot evict a freshly reconnected handle.
#[derive(Clone)]
pub struct SharedRedisConn {
    client: Arc<redis::Client>,
    conn: Arc<RwLock<Option<(u64, redis::aio::MultiplexedConnection)>>>,
    epoch: Arc<AtomicU64>,
    reconnect_lock: Arc<Mutex<()>>,
    response_timeout_override: Option<Option<Duration>>,
}

impl SharedRedisConn {
    pub fn new(client: redis::Client) -> Self {
        Self {
            client: Arc::new(client),
            conn: Arc::new(RwLock::new(None)),
            epoch: Arc::new(AtomicU64::new(0)),
            reconnect_lock: Arc::new(Mutex::new(())),
            response_timeout_override: None,
        }
    }

    /// Explicitly override the Redis command response timeout for connections opened
    /// by this handle (`None` disables the per-command response timeout).
    pub fn with_response_timeout(mut self, timeout: Option<Duration>) -> Self {
        self.response_timeout_override = Some(timeout);
        self
    }

    pub async fn get(&self) -> Result<redis::aio::MultiplexedConnection, redis::RedisError> {
        self.get_with_epoch().await.map(|(conn, _)| conn)
    }

    pub async fn get_with_epoch(
        &self,
    ) -> Result<(redis::aio::MultiplexedConnection, u64), redis::RedisError> {
        if let Some((ep, c)) = self.conn.read().await.as_ref() {
            return Ok((c.clone(), *ep));
        }
        let _connecting = self.reconnect_lock.lock().await;
        if let Some((ep, c)) = self.conn.read().await.as_ref() {
            return Ok((c.clone(), *ep));
        }
        let timeout = connect_timeout();
        let resp_timeout = self
            .response_timeout_override
            .unwrap_or_else(response_timeout);
        let conn_config = redis::AsyncConnectionConfig::new()
            .set_connection_timeout(Some(timeout))
            .set_response_timeout(resp_timeout);
        let fresh = tokio::time::timeout(
            timeout,
            self.client
                .get_multiplexed_async_connection_with_config(&conn_config),
        )
        .await
        .map_err(|_| {
            redis::RedisError::from(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("Redis connect timed out after {}s", timeout.as_secs()),
            ))
        })??;
        let ep = self.epoch.fetch_add(1, Ordering::AcqRel) + 1;
        *self.conn.write().await = Some((ep, fresh.clone()));
        Ok((fresh, ep))
    }

    pub async fn invalidate(&self) {
        *self.conn.write().await = None;
    }

    /// Invalidates the cached connection only if its epoch still matches `epoch`,
    /// preventing a stale failed request from evicting a newer connection.
    pub async fn invalidate_if_epoch(&self, epoch: u64) {
        let mut guard = self.conn.write().await;
        if let Some((current, _)) = guard.as_ref() {
            if should_invalidate_epoch(*current, epoch) {
                *guard = None;
            }
        }
    }

    /// Execute a Redis operation with epoch-guarded invalidation on error and
    /// a single automatic reconnect + retry on I/O or connection-dropped errors.
    pub async fn exec_with_retry<T, F, Fut>(&self, op: F) -> Result<T, redis::RedisError>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = Result<T, redis::RedisError>>,
    {
        self.exec_inner(true, op).await
    }

    /// Execute a non-idempotent Redis operation with epoch-guarded invalidation on
    /// error (without retrying automatically).
    pub async fn exec_no_retry<T, F, Fut>(&self, op: F) -> Result<T, redis::RedisError>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = Result<T, redis::RedisError>>,
    {
        self.exec_inner(false, op).await
    }

    fn should_invalidate_error(err: &redis::RedisError) -> bool {
        err.is_io_error()
            || err.is_connection_dropped()
            || err.is_timeout()
            || err.is_unrecoverable_error()
    }

    async fn exec_inner<T, F, Fut>(&self, retry_on_io: bool, op: F) -> Result<T, redis::RedisError>
    where
        F: Fn(redis::aio::MultiplexedConnection) -> Fut,
        Fut: std::future::Future<Output = Result<T, redis::RedisError>>,
    {
        let (conn, epoch) = self.get_with_epoch().await?;
        match op(conn).await {
            Ok(v) => Ok(v),
            Err(e) => {
                if Self::should_invalidate_error(&e) {
                    self.invalidate_if_epoch(epoch).await;
                }
                if retry_on_io && (e.is_io_error() || e.is_connection_dropped()) {
                    let (fresh, fresh_epoch) = self.get_with_epoch().await?;
                    match op(fresh).await {
                        Ok(v) => Ok(v),
                        Err(err) => {
                            if Self::should_invalidate_error(&err) {
                                self.invalidate_if_epoch(fresh_epoch).await;
                            }
                            Err(err)
                        }
                    }
                } else {
                    Err(e)
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn shared_redis_conn_invalidate_clears_slot() {
        let client = redis::Client::open("redis://127.0.0.1:6379/").expect("valid redis url");
        let shared = SharedRedisConn::new(client);
        shared.invalidate().await;
        shared.invalidate_if_epoch(0).await;
        assert!(shared.conn.read().await.is_none());
        assert_eq!(shared.epoch.load(Ordering::Acquire), 0);
    }

    #[test]
    fn shared_redis_conn_epoch_and_timeout_helpers() {
        assert!(should_invalidate_epoch(3, 3));
        assert!(!should_invalidate_epoch(4, 3));
        assert_eq!(connect_timeout_from_str(None), Duration::from_secs(5));
        assert_eq!(connect_timeout_from_str(Some("0")), Duration::from_secs(5));
        assert_eq!(
            connect_timeout_from_str(Some("invalid")),
            Duration::from_secs(5)
        );
        assert_eq!(
            connect_timeout_from_str(Some(" 12 ")),
            Duration::from_secs(12)
        );
        assert_eq!(
            response_timeout_from_str(None),
            Some(Duration::from_secs(5))
        );
        assert_eq!(response_timeout_from_str(Some("0")), None);
        assert_eq!(
            response_timeout_from_str(Some("invalid")),
            Some(Duration::from_secs(5))
        );
        assert_eq!(
            response_timeout_from_str(Some(" 15 ")),
            Some(Duration::from_secs(15))
        );

        let client = redis::Client::open("redis://127.0.0.1:6379/").expect("valid redis url");
        let disabled = SharedRedisConn::new(client).with_response_timeout(None);
        assert_eq!(disabled.response_timeout_override, Some(None));
    }

    #[test]
    fn shared_redis_conn_accepts_tls_url() {
        let client =
            redis::Client::open("rediss://127.0.0.1:6379/").expect("rediss:// TLS URL supported");
        let _shared = SharedRedisConn::new(client);
    }

    #[test]
    fn shared_redis_conn_invalidates_only_transport_or_unrecoverable_errors() {
        let io_err = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::ConnectionReset,
            "connection reset",
        ));
        let timeout_err = redis::RedisError::from(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            "timed out",
        ));
        let wrongtype_err = redis::RedisError::from((
            redis::ErrorKind::Server(redis::ServerErrorKind::ResponseError),
            "WRONGTYPE operation",
        ));
        let client_err =
            redis::RedisError::from((redis::ErrorKind::InvalidClientConfig, "bad argument"));

        assert!(SharedRedisConn::should_invalidate_error(&io_err));
        assert!(SharedRedisConn::should_invalidate_error(&timeout_err));
        assert!(!SharedRedisConn::should_invalidate_error(&wrongtype_err));
        assert!(!SharedRedisConn::should_invalidate_error(&client_err));
    }
}
