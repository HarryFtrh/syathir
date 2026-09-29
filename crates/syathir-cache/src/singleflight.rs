//! SingleFlight anti-stampede concurrency deduplication.
//!
//! Guarantees that only one asynchronous fetcher executes per key at any given time,
//! even if hundreds of concurrent requests request the same key simultaneously.

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use syathir_core::{Result, SyathirError};
use tokio::sync::broadcast;

type FlightSender = broadcast::Sender<std::result::Result<String, String>>;
type FlightMap = Arc<Mutex<HashMap<String, FlightSender>>>;

/// Concurrency deduplicator preventing Cache Stampede / Thundering Herd.
#[derive(Clone, Default)]
pub struct SingleFlight {
    in_flight: FlightMap,
}

impl SingleFlight {
    /// Create a new `SingleFlight` manager.
    pub fn new() -> Self {
        Self::default()
    }

    /// Execute the async `fetcher` closure, or wait for an in-progress execution of the same key.
    pub async fn execute<F, Fut>(&self, key: &str, fetcher: F) -> Result<String>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<String>> + Send + 'static,
    {
        // 1. Check if another task is already executing for this key (holding lock briefly)
        let waiter_rx = {
            let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(sender) = map.get(key) {
                Some(sender.subscribe())
            } else {
                let (tx, _rx) = broadcast::channel(32);
                map.insert(key.to_string(), tx);
                None
            }
        };

        // 2. If we are a waiter, await the leader's broadcast
        if let Some(mut rx) = waiter_rx {
            return match rx.recv().await {
                Ok(Ok(val)) => Ok(val),
                Ok(Err(err_msg)) => Err(SyathirError::Internal(err_msg)),
                Err(broadcast::error::RecvError::Lagged(_)) => {
                    // Receiver lagged behind buffer; fallback to executing directly
                    fetcher().await
                }
                Err(broadcast::error::RecvError::Closed) => Err(SyathirError::Internal(
                    "SingleFlight leader dropped without returning result".to_string(),
                )),
            };
        }

        // 3. We are the leader — execute fetcher with RAII drop guard against panic/cancellation
        let mut guard = FlightGuard {
            in_flight: &self.in_flight,
            key,
            completed: false,
        };

        let res = fetcher().await;
        guard.completed = true;
        let broadcast_res = res.as_ref().map(|s| s.clone()).map_err(|e| e.to_string());

        // Broadcast result to all concurrent waiters and cleanup
        {
            let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            if let Some(tx) = map.remove(key) {
                let _ = tx.send(broadcast_res);
            }
        }

        res
    }
}

struct FlightGuard<'a> {
    in_flight: &'a FlightMap,
    key: &'a str,
    completed: bool,
}

impl<'a> Drop for FlightGuard<'a> {
    fn drop(&mut self) {
        if !self.completed {
            let mut map = self.in_flight.lock().unwrap_or_else(|e| e.into_inner());
            map.remove(self.key);
        }
    }
}
