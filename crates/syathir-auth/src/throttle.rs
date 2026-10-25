//! Brute-force login protection — rate-limiting and lockout per key (IP / Email).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::RwLock;

/// Maximum tracked keys before prune of expired login lockout records.
pub const MAX_THROTTLE_CACHE_SIZE: usize = 10_000;

/// Default auth throttle parameters referencing core configuration.
pub const DEFAULT_MAX_ATTEMPTS: u32 = syathir_core::DEFAULT_AUTH_THROTTLE_MAX_ATTEMPTS;
pub const DEFAULT_WINDOW_SECS: u64 = syathir_core::DEFAULT_AUTH_THROTTLE_WINDOW_SECS;
pub const DEFAULT_LOCKOUT_SECS: u64 = syathir_core::DEFAULT_AUTH_THROTTLE_LOCKOUT_SECS;

/// Configuration for login rate-limiting and lockout.
#[derive(Debug, Clone)]
pub struct ThrottleConfig {
    /// Maximum allowed failed attempts within `window` before lockout (default: 5).
    pub max_attempts: u32,
    /// Observation window (default: 60 seconds).
    pub window: Duration,
    /// Lockout duration once max attempts is exceeded (default: 900s / 15 minutes).
    pub lockout: Duration,
}

impl Default for ThrottleConfig {
    fn default() -> Self {
        let max_attempts =
            syathir_core::env_parse("AUTH_THROTTLE_MAX_ATTEMPTS", DEFAULT_MAX_ATTEMPTS)
                .unwrap_or(DEFAULT_MAX_ATTEMPTS);
        let window_secs =
            syathir_core::env_parse("AUTH_THROTTLE_WINDOW_SECS", DEFAULT_WINDOW_SECS)
                .unwrap_or(DEFAULT_WINDOW_SECS);
        let lockout_secs =
            syathir_core::env_parse("AUTH_THROTTLE_LOCKOUT_SECS", DEFAULT_LOCKOUT_SECS)
                .unwrap_or(DEFAULT_LOCKOUT_SECS);
        Self {
            max_attempts,
            window: Duration::from_secs(window_secs),
            lockout: Duration::from_secs(lockout_secs),
        }
    }
}

#[derive(Debug, Clone)]
struct AttemptRecord {
    attempts: Vec<Instant>,
    locked_until: Option<Instant>,
}

/// In-memory sliding window login throttler.
#[derive(Debug, Clone)]
pub struct LoginThrottler {
    config: ThrottleConfig,
    records: Arc<RwLock<HashMap<String, AttemptRecord>>>,
    last_pruned: Arc<RwLock<Instant>>,
}

impl Default for LoginThrottler {
    fn default() -> Self {
        Self::new(ThrottleConfig::default())
    }
}

impl LoginThrottler {
    pub fn new(config: ThrottleConfig) -> Self {
        Self {
            config,
            records: Arc::new(RwLock::new(HashMap::new())),
            last_pruned: Arc::new(RwLock::new(Instant::now())),
        }
    }

    /// Check if a key (e.g. IP or email) is currently locked out.
    ///
    /// Returns `Ok(())` if allowed, or `Err(remaining_seconds)` if locked out.
    pub async fn check(&self, key: &str) -> std::result::Result<(), u64> {
        let now = Instant::now();
        let records = self.records.read().await;
        if let Some(record) = records.get(key) {
            if let Some(locked_until) = record.locked_until {
                if now < locked_until {
                    let remaining = locked_until.duration_since(now).as_secs();
                    return Err(remaining.max(1));
                }
            }
        }
        Ok(())
    }

    /// Record a failed attempt for `key`.
    ///
    /// Returns `true` if this failure triggered a lockout.
    pub async fn record_failure(&self, key: &str) -> bool {
        let now = Instant::now();
        let mut records = self.records.write().await;

        // Bounded memory protection: prune expired entries periodically when map exceeds threshold
        if records.len() > MAX_THROTTLE_CACHE_SIZE {
            let should_prune = {
                let last = *self.last_pruned.read().await;
                now.duration_since(last) >= Duration::from_secs(5)
            };
            if should_prune {
                *self.last_pruned.write().await = now;
                let window = self.config.window;
                records.retain(|_, rec| {
                    if let Some(locked) = rec.locked_until {
                        now < locked
                    } else {
                        rec.attempts
                            .iter()
                            .any(|&t| now.duration_since(t) <= window)
                    }
                });
                if records.len() > MAX_THROTTLE_CACHE_SIZE {
                    records.retain(|_, rec| rec.locked_until.map(|l| now < l).unwrap_or(false));
                    if records.len() > MAX_THROTTLE_CACHE_SIZE {
                        let evict_count = (records.len() - MAX_THROTTLE_CACHE_SIZE)
                            .max(1_000)
                            .min(records.len());
                        let keys_to_remove: Vec<String> =
                            records.keys().take(evict_count).cloned().collect();
                        for k in keys_to_remove {
                            records.remove(&k);
                        }
                    }
                }
            }
        }

        let entry = records
            .entry(key.to_string())
            .or_insert_with(|| AttemptRecord {
                attempts: Vec::new(),
                locked_until: None,
            });

        // Clear expired lockout if past expiry
        if let Some(locked) = entry.locked_until {
            if now >= locked {
                entry.locked_until = None;
            }
        }

        // Clean up attempts outside the sliding window
        entry
            .attempts
            .retain(|&t| now.duration_since(t) <= self.config.window);
        entry.attempts.push(now);

        if entry.attempts.len() as u32 >= self.config.max_attempts {
            entry.locked_until = Some(now + self.config.lockout);
            entry.attempts.clear();
            true
        } else {
            false
        }
    }

    /// Clear failed attempts upon successful login.
    pub async fn clear(&self, key: &str) {
        let mut records = self.records.write().await;
        records.remove(key);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn throttler_locks_out_after_max_attempts() {
        let throttler = LoginThrottler::new(ThrottleConfig {
            max_attempts: 3,
            window: Duration::from_secs(10),
            lockout: Duration::from_secs(60),
        });

        let key = "user@example.com";
        assert!(throttler.check(key).await.is_ok());

        assert!(!throttler.record_failure(key).await);
        assert!(throttler.check(key).await.is_ok());

        assert!(!throttler.record_failure(key).await);
        assert!(throttler.check(key).await.is_ok());

        // 3rd failure triggers lockout
        assert!(throttler.record_failure(key).await);
        let res = throttler.check(key).await;
        assert!(res.is_err());
        assert!(res.unwrap_err() <= 60);

        // Clear resets the lockout
        throttler.clear(key).await;
        assert!(throttler.check(key).await.is_ok());
    }
}
