use std::sync::Arc;
use tokio::sync::RwLock;

/// Cached, auto-reconnecting multiplexed Redis connection shared by clones.
#[derive(Clone)]
pub(crate) struct SharedRedisConn {
    client: redis::Client,
    conn: Arc<RwLock<Option<redis::aio::MultiplexedConnection>>>,
}

impl SharedRedisConn {
    pub(crate) fn new(client: redis::Client) -> Self {
        Self {
            client,
            conn: Arc::new(RwLock::new(None)),
        }
    }

    pub(crate) async fn get(&self) -> Result<redis::aio::MultiplexedConnection, redis::RedisError> {
        {
            let guard = self.conn.read().await;
            if let Some(c) = guard.as_ref() {
                return Ok(c.clone());
            }
        }
        let fresh = self.client.get_multiplexed_async_connection().await?;
        let mut guard = self.conn.write().await;
        if let Some(existing) = guard.as_ref() {
            return Ok(existing.clone());
        }
        *guard = Some(fresh.clone());
        Ok(fresh)
    }

    pub(crate) async fn invalidate(&self) {
        *self.conn.write().await = None;
    }
}
