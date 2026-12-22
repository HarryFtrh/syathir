#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock};

const DEFAULT_CONNECT_TIMEOUT_SECS: u64 = 5;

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
    client: redis::Client,
    conn: Arc<RwLock<Option<(u64, redis::aio::MultiplexedConnection)>>>,
    epoch: Arc<AtomicU64>,
    reconnect_lock: Arc<Mutex<()>>,
}

impl SharedRedisConn {
    pub fn new(client: redis::Client) -> Self {
        Self {
            client,
            conn: Arc::new(RwLock::new(None)),
            epoch: Arc::new(AtomicU64::new(0)),
            reconnect_lock: Arc::new(Mutex::new(())),
        }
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
        let fresh = tokio::time::timeout(timeout, self.client.get_multiplexed_async_connection())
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
    }
}
