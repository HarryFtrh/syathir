use std::collections::HashMap;
use std::future::Future;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use syathir_core::{Result, SyathirError};

const MAX_MIDDLEWARE_ENTRIES: usize = 10_000;
const MAX_DEADLINE_SECS: u64 = 10 * 365 * 24 * 60 * 60;

fn checked_deadline(now: Instant, dur: Duration) -> Instant {
    now.checked_add(dur)
        .or_else(|| now.checked_add(Duration::from_secs(MAX_DEADLINE_SECS)))
        .unwrap_or(now)
}

/// `WithoutOverlapping` type for middleware.
#[derive(Clone, Default)]
pub struct WithoutOverlapping {
    locks: Arc<Mutex<HashMap<String, (u64, Instant)>>>,
    next_token: Arc<AtomicU64>,
}

struct OverlapGuard<'a> {
    middleware: &'a WithoutOverlapping,
    key: String,
    token: u64,
}

impl Drop for OverlapGuard<'_> {
    fn drop(&mut self) {
        self.middleware.release_token(&self.key, self.token);
    }
}

impl WithoutOverlapping {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn try_acquire_token(&self, key: &str, ttl: Duration) -> Option<u64> {
        let now = Instant::now();
        let mut map = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&(_, expires_at)) = map.get(key) {
            if expires_at > now {
                return None;
            }
        }
        if map.len() >= MAX_MIDDLEWARE_ENTRIES {
            map.retain(|_, &mut (_, exp)| exp > now);
            if map.len() >= MAX_MIDDLEWARE_ENTRIES && !map.contains_key(key) {
                return None;
            }
        }
        let token = self
            .next_token
            .fetch_add(1, Ordering::Relaxed)
            .wrapping_add(1);
        map.insert(key.to_string(), (token, checked_deadline(now, ttl)));
        Some(token)
    }

    pub fn try_acquire(&self, key: &str, ttl: Duration) -> bool {
        self.try_acquire_token(key, ttl).is_some()
    }

    pub fn release_token(&self, key: &str, token: u64) -> bool {
        let mut map = self
            .locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(&(owner, _)) = map.get(key) {
            if owner == token {
                map.remove(key);
                return true;
            }
        }
        false
    }

    pub fn release(&self, key: &str) {
        self.locks
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .remove(key);
    }

    pub async fn run<T, F>(&self, key: &str, ttl: Duration, fut: F) -> Result<Option<T>>
    where
        F: Future<Output = Result<T>>,
    {
        let Some(token) = self.try_acquire_token(key, ttl) else {
            return Ok(None);
        };
        let _guard = OverlapGuard {
            middleware: self,
            key: key.to_string(),
            token,
        };
        let res = fut.await;
        res.map(Some)
    }
}

#[derive(Debug, Clone)]
struct ThrottleEntry {
    failures: usize,
    blocked_until: Option<Instant>,
    last_updated: Instant,
}

/// `ThrottlesExceptions` type for middleware.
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

    pub fn is_throttled(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut map = self
            .entries
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(entry) = map.get(key) {
            if let Some(until) = entry.blocked_until {
                if until > now {
                    return true;
                }
                map.remove(key);
            }
        }
        false
    }

    pub async fn run<T, F>(&self, key: &str, fut: F) -> Result<T>
    where
        F: Future<Output = Result<T>>,
    {
        if self.is_throttled(key) {
            return Err(SyathirError::TooManyRequests(self.cooldown.as_secs()));
        }

        match fut.await {
            Ok(val) => {
                let now = Instant::now();
                let mut map = self
                    .entries
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                // Do not clear an active cooldown block triggered by concurrent failures.
                if map
                    .get(key)
                    .is_some_and(|e| e.blocked_until.is_none_or(|until| until <= now))
                {
                    map.remove(key);
                }
                Ok(val)
            }
            Err(err) => {
                let now = Instant::now();
                let mut map = self
                    .entries
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if map.len() >= MAX_MIDDLEWARE_ENTRIES && !map.contains_key(key) {
                    map.retain(|_, e| match e.blocked_until {
                        Some(until) => until > now,
                        None => now.saturating_duration_since(e.last_updated) <= self.cooldown,
                    });
                    if map.len() >= MAX_MIDDLEWARE_ENTRIES {
                        if let Some(oldest_key) = map
                            .iter()
                            .min_by_key(|(_, e)| e.last_updated)
                            .map(|(k, _)| k.clone())
                        {
                            map.remove(&oldest_key);
                        }
                    }
                }
                let entry = map.entry(key.to_string()).or_insert(ThrottleEntry {
                    failures: 0,
                    blocked_until: None,
                    last_updated: now,
                });
                entry.failures += 1;
                entry.last_updated = now;
                if entry.failures >= self.max_exceptions {
                    entry.blocked_until = Some(checked_deadline(now, self.cooldown));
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
            .run("invoice:42", Duration::from_secs(30), async {
                Ok::<_, SyathirError>(1)
            })
            .await
            .unwrap();
        assert_eq!(skipped, None);

        guard.release("invoice:42");
        let executed = guard
            .run("invoice:42", Duration::from_secs(30), async {
                Ok::<_, SyathirError>(99)
            })
            .await
            .unwrap();
        assert_eq!(executed, Some(99));
    }

    #[tokio::test]
    async fn throttles_exceptions_blocks_after_threshold() {
        let throttle = ThrottlesExceptions::new(2, Duration::from_secs(30));

        assert!(throttle
            .run("sync:mp", async {
                Err::<(), _>(SyathirError::Internal("boom 1".into()))
            })
            .await
            .is_err());
        assert!(!throttle.is_throttled("sync:mp"));

        assert!(throttle
            .run("sync:mp", async {
                Err::<(), _>(SyathirError::Internal("boom 2".into()))
            })
            .await
            .is_err());
        assert!(throttle.is_throttled("sync:mp"));

        let err = throttle
            .run("sync:mp", async { Ok::<_, SyathirError>(()) })
            .await
            .unwrap_err();
        assert!(matches!(err, SyathirError::TooManyRequests(30)));
    }

    #[tokio::test]
    async fn without_overlapping_token_prevents_aba_release() {
        let guard = WithoutOverlapping::new();
        let token_a = guard
            .try_acquire_token("order:1", Duration::from_millis(20))
            .expect("job A acquires lock");

        tokio::time::sleep(Duration::from_millis(35)).await;

        let token_b = guard
            .try_acquire_token("order:1", Duration::from_secs(30))
            .expect("job B acquires lock after A expired");
        assert_ne!(token_a, token_b);

        assert!(!guard.release_token("order:1", token_a));
        assert!(!guard.try_acquire("order:1", Duration::from_secs(30)));

        assert!(guard.release_token("order:1", token_b));
        assert!(guard.try_acquire("order:1", Duration::from_secs(30)));
    }

    #[tokio::test]
    async fn without_overlapping_releases_lock_on_cancel_and_panic() {
        let guard = WithoutOverlapping::new();

        {
            let fut = guard.run("cancel:key", Duration::from_secs(30), async {
                tokio::time::sleep(Duration::from_secs(10)).await;
                Ok::<_, SyathirError>(())
            });
            let _ = tokio::time::timeout(Duration::from_millis(15), fut).await;
        }
        assert!(guard.try_acquire("cancel:key", Duration::from_secs(30)));
        guard.release("cancel:key");

        let guard_clone = guard.clone();
        let join_res = tokio::spawn(async move {
            let _ = guard_clone
                .run("panic:key", Duration::from_secs(30), async {
                    panic!("simulated panic inside guarded job");
                    #[allow(unreachable_code)]
                    Ok::<_, SyathirError>(())
                })
                .await;
        })
        .await;
        assert!(join_res.is_err());
        assert!(guard.try_acquire("panic:key", Duration::from_secs(30)));
    }
}
