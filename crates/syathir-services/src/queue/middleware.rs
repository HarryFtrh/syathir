//! Queue job guardrails: [`WithoutOverlapping`] and [`ThrottlesExceptions`].

use std::collections::HashMap;
use std::future::Future;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syathir_core::{Result, SyathirError};

/// Prevents two jobs sharing the same logical `key` from executing concurrently.
///
/// Ideal for idempotent ERP/SaaS operations (e.g. syncing a specific order, sending an invoice,
/// or reconciling inventory for a warehouse).
#[derive(Clone, Default)]
pub struct WithoutOverlapping {
    locks: Arc<Mutex<HashMap<String, Instant>>>,
}

impl WithoutOverlapping {
    pub fn new() -> Self {
        Self::default()
    }

    /// Try to acquire an exclusive lock for `key` with an expiry `ttl`.
    /// Returns `true` if acquired, or `false` if another execution currently holds it.
    pub fn try_acquire(&self, key: &str, ttl: Duration) -> bool {
        let now = Instant::now();
        let mut map = self.locks.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(&expires_at) = map.get(key) {
            if expires_at > now {
                return false;
            }
        }
        map.insert(key.to_string(), now + ttl);
        true
    }

    /// Release the lock for `key`.
    pub fn release(&self, key: &str) {
        self.locks
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(key);
    }

    /// Execute `fut` only if `key` is not currently locked.
    /// Returns `Ok(None)` when skipped due to an active overlapping execution, or `Ok(Some(val))`.
    pub async fn run<T, F>(&self, key: &str, ttl: Duration, fut: F) -> Result<Option<T>>
    where
        F: Future<Output = Result<T>>,
    {
        if !self.try_acquire(key, ttl) {
            return Ok(None);
        }
        let res = fut.await;
        self.release(key);
        res.map(Some)
    }
}

#[derive(Debug, Clone)]
struct ThrottleEntry {
    failures: usize,
    blocked_until: Option<Instant>,
}

/// Throttles jobs after `max_exceptions` consecutive failures by pausing execution for `cooldown`.
#[derive(Clone)]
pub struct ThrottlesExceptions {
    max_exceptions: usize,
    cooldown: Duration,
    entries: Arc<Mutex<HashMap<String, ThrottleEntry>>>,
}

impl ThrottlesExceptions {
    pub fn new(max_exceptions: usize, cooldown: Duration) -> Self {
        Self {
            max_exceptions: max_exceptions.max(1),
            cooldown,
            entries: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    /// Returns `true` if `key` is currently in cooldown.
    pub fn is_throttled(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(entry) = map.get_mut(key) {
            if let Some(until) = entry.blocked_until {
                if until > now {
                    return true;
                }
                entry.blocked_until = None;
                entry.failures = 0;
            }
        }
        false
    }

    /// Execute `fut`, returning `SyathirError::RateLimited` when `key` is in cooldown.
    pub async fn run<T, F>(&self, key: &str, fut: F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        if self.is_throttled(key) {
            return Err(SyathirError::TooManyRequests(self.cooldown.as_secs()));
        }

        match fut.await {
            Ok(val) => {
                self.entries
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .remove(key);
                Ok(val)
            }
            Err(err) => {
                let now = Instant::now();
                let mut map = self.entries.lock().unwrap_or_else(|e| e.into_inner());
                let entry = map.entry(key.to_string()).or_insert(ThrottleEntry {
                    failures: 0,
                    blocked_until: None,
                });
                entry.failures += 1;
                if entry.failures >= self.max_exceptions {
                    entry.blocked_until = Some(now + self.cooldown);
                }
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn without_overlapping_skips_duplicate_concurrent_key() {
        let guard = WithoutOverlapping::new();
        assert!(guard.try_acquire("invoice:42", Duration::from_secs(30)));
        let skipped = guard
            .run("invoice:42", Duration::from_secs(30), async { Ok::<_, SyathirError>(1) })
            .await
            .unwrap();
        assert_eq!(skipped, None);

        guard.release("invoice:42");
        let executed = guard
            .run("invoice:42", Duration::from_secs(30), async { Ok::<_, SyathirError>(99) })
            .await
            .unwrap();
        assert_eq!(executed, Some(99));
    }

    #[tokio::test]
    async fn throttles_exceptions_blocks_after_threshold() {
        let throttle = ThrottlesExceptions::new(2, Duration::from_secs(30));

        assert!(throttle
            .run("sync:mp", async { Err::<(), _>(SyathirError::Internal("boom 1".into())) })
            .await
            .is_err());
        assert!(!throttle.is_throttled("sync:mp"));

        assert!(throttle
            .run("sync:mp", async { Err::<(), _>(SyathirError::Internal("boom 2".into())) })
            .await
            .is_err());
        assert!(throttle.is_throttled("sync:mp"));

        let err = throttle
            .run("sync:mp", async { Ok::<_, SyathirError>(()) })
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::TooManyRequests(30)));
    }
}
