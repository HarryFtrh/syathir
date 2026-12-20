use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};

use syathir_core::{Result, SyathirError};
use tokio::sync::broadcast;

type FlightSender = broadcast::Sender<std::result::Result<String, String>>;
type FlightMap = Arc<Mutex<HashMap<String, FlightSender>>>;

#[derive(Clone, Default)]
pub struct SingleFlight {
    in_flight: FlightMap,
}

impl SingleFlight {

    pub fn new() -> Self {
        Self::default()
    }

    pub async fn execute<F, Fut>(&self, key: &str, fetcher: F) -> Result<String>
    where
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<String>> + Send + 'static,
    {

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

        if let Some(mut rx) = waiter_rx {
            return match rx.recv().await {
                Ok(Ok(val)) => Ok(val),
                Ok(Err(err_msg)) => Err(SyathirError::Internal(err_msg)),
                Err(broadcast::error::RecvError::Lagged(_)) => {

                    fetcher().await
                }
                Err(broadcast::error::RecvError::Closed) => {

                    fetcher().await
                }
            };
        }

        let mut guard = FlightGuard {
            in_flight: &self.in_flight,
            key,
            completed: false,
        };

        let res = fetcher().await;
        guard.completed = true;
        let broadcast_res = res.as_ref().map(|s| s.clone()).map_err(|e| e.to_string());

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::Duration;

    #[tokio::test]
    async fn test_singleflight_deduplication() {
        let sf = Arc::new(SingleFlight::new());
        let counter = Arc::new(AtomicU32::new(0));

        let mut handles = Vec::new();
        for _ in 0..10 {
            let sf_clone = sf.clone();
            let c_clone = counter.clone();
            handles.push(tokio::spawn(async move {
                sf_clone
                    .execute("heavy_key", move || async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        c_clone.fetch_add(1, Ordering::SeqCst);
                        Ok("result_data".to_string())
                    })
                    .await
            }));
        }

        for h in handles {
            let res = h.await.unwrap().unwrap();
            assert_eq!(res, "result_data");
        }

        assert_eq!(counter.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn test_singleflight_leader_cancelled_fallback() {
        let sf = Arc::new(SingleFlight::new());

        let sf_clone = sf.clone();
        let leader_handle = tokio::spawn(async move {
            sf_clone
                .execute("cancel_key", || async {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    Ok("leader_result".to_string())
                })
                .await
        });

        tokio::time::sleep(Duration::from_millis(20)).await;

        leader_handle.abort();

        let res = sf
            .execute("cancel_key", || async {
                Ok("fallback_result".to_string())
            })
            .await
            .unwrap();

        assert_eq!(res, "fallback_result");
    }
}
