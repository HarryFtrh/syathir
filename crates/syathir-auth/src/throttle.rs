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

        // Bounded memory protection: prune expired entries when map reaches capacity
        if !records.contains_key(key) && records.len() >= MAX_THROTTLE_CACHE_SIZE {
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
            if records.len() >= MAX_THROTTLE_CACHE_SIZE {
                // Prefer evicting unlocked records ordered by oldest window start first,
                // so an attacker cannot evict locked-out victim accounts by flooding random keys.
                let target_remove = (records.len() - MAX_THROTTLE_CACHE_SIZE + 1).max(256);
                let mut unlocked_candidates: Vec<(String, Instant)> = records
                    .iter()
                    .filter(|(_, r)| r.locked_until.is_none_or(|u| now >= u))
                    .map(|(k, r)| {
                        let oldest = r.attempts.first().copied().unwrap_or(now);
                        (k.clone(), oldest)
                    })
                    .collect();
                unlocked_candidates.sort_by_key(|(_, t)| *t);
                let mut removed = 0;
                for (k, _) in unlocked_candidates.into_iter().take(target_remove) {
                    records.remove(&k);
                    removed += 1;
                }
                if removed == 0 && records.len() >= MAX_THROTTLE_CACHE_SIZE {
                    if let Some(oldest_locked_key) = records
                        .iter()
                        .min_by_key(|(_, r)| r.locked_until.unwrap_or(now))
                        .map(|(k, _)| k.clone())
                    {
                        records.remove(&oldest_locked_key);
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

    #[tokio::test]
    async fn throttler_preserves_locked_accounts_under_cache_pressure() {
        let throttler = LoginThrottler::new(ThrottleConfig {
            max_attempts: 2,
            window: Duration::from_secs(60),
            lockout: Duration::from_secs(300),
        });

        // Lock out victim account
        let victim = "victim@example.com";
        assert!(!throttler.record_failure(victim).await);
        assert!(throttler.record_failure(victim).await);
        assert!(throttler.check(victim).await.is_err());

        // Flood with MAX_THROTTLE_CACHE_SIZE + 50 single-attempt unlocked keys
        for i in 0..(MAX_THROTTLE_CACHE_SIZE + 50) {
            let random_key = format!("attacker-flood-{i}");
            throttler.record_failure(&random_key).await;
        }

        // Victim must still be locked out!
        assert!(throttler.check(victim).await.is_err());
    }
}
