use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::Result;
use tokio::sync::Mutex;

use crate::lock::DistributedLock;

const MAX_LEASE_TRACKING_TTL: Duration = Duration::from_secs(365 * 86_400);

fn checked_expiry(now: Instant, ttl: Duration) -> Instant {
    let clamped = ttl.min(MAX_LEASE_TRACKING_TTL);
    now.checked_add(clamped).unwrap_or(now)
}

/// Subsystem driver trait for [`super::WorkflowRunner`] so multi-pod deployments
/// never execute the same `workflow_id` concurrently across nodes.
///
/// For general application-level distributed locking, prefer the canonical
/// [`crate::lock::DistributedLock`] facade. To run durable workflows directly on
/// [`crate::lock::DistributedLock`], wrap it in [`DistributedWorkflowLock`] or call
/// [`super::WorkflowRunner::with_distributed_lock`].
#[async_trait]
pub trait WorkflowLockDriver: Send + Sync {
    async fn acquire(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool>;

    /// Extends an active lock lease only if the stored owner token matches `owner`.
    ///
    /// Returns `Ok(true)` if extended or `Ok(false)` if the lock expired or was reclaimed.
    async fn extend(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let _ = (key, owner, ttl);
        Ok(true)
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()>;
}

struct LeaseMapState {
    /// Maps `(key, caller_owner) -> (backend_token, expires_at)`.
    entries: HashMap<(String, String), (String, Instant)>,
    last_prune: Instant,
    last_prune_was_full: bool,
}

/// [`WorkflowLockDriver`] adapter backed by the canonical [`DistributedLock`].
///
/// Bridges [`WorkflowLockDriver`]'s caller-supplied `owner` tokens onto [`DistributedLock`]'s
/// backend-issued owner/fencing tokens so durable workflows reuse the same lock backend
/// (in-memory, cache, Redis, or database schedule driver) as the rest of the application.
#[derive(Clone)]
pub struct DistributedWorkflowLock {
    lock: DistributedLock,
    state: Arc<Mutex<LeaseMapState>>,
    max_entries: usize,
}

impl DistributedWorkflowLock {
    pub fn new(lock: DistributedLock) -> Self {
        Self {
            lock,
            state: Arc::new(Mutex::new(LeaseMapState {
                entries: HashMap::new(),
                last_prune: Instant::now(),
                last_prune_was_full: false,
            })),
            max_entries: 65_536,
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }

    pub fn inner(&self) -> &DistributedLock {
        &self.lock
    }
}

impl From<DistributedLock> for DistributedWorkflowLock {
    fn from(lock: DistributedLock) -> Self {
        Self::new(lock)
    }
}

#[async_trait]
impl WorkflowLockDriver for DistributedWorkflowLock {
    async fn acquire(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let Some(lease) = self.lock.acquire_lease_raw(key, ttl).await? else {
            return Ok(false);
        };
        let now = Instant::now();
        let expires_at = checked_expiry(now, ttl);
        let at_capacity = {
            let mut st = self.state.lock().await;
            let should_prune = st.last_prune.elapsed() >= Duration::from_secs(1)
                || (st.entries.len() >= self.max_entries && !st.last_prune_was_full);
            if should_prune {
                st.entries.retain(|_, (_, exp)| *exp > now);
                st.last_prune = now;
                st.last_prune_was_full = st.entries.len() >= self.max_entries;
            }
            if st.entries.len() >= self.max_entries {
                true
            } else {
                st.entries.insert(
                    (key.to_string(), owner.to_string()),
                    (lease.token.clone(), expires_at),
                );
                false
            }
        };
        if at_capacity {
            let _ = self.lock.release_raw(key, &lease.token).await;
            return Err(syathir_core::SyathirError::Internal(
                "DistributedWorkflowLock capacity limit reached".into(),
            ));
        }
        Ok(true)
    }

    async fn extend(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let token = {
            let st = self.state.lock().await;
            st.entries
                .get(&(key.to_string(), owner.to_string()))
                .map(|(tok, _)| tok.clone())
        };
        let Some(token) = token else {
            return Ok(false);
        };
        let extended = self.lock.extend_raw(key, &token, ttl).await?;
        let now = Instant::now();
        let mut st = self.state.lock().await;
        let lookup = (key.to_string(), owner.to_string());
        if extended {
            if let Some((stored_tok, exp)) = st.entries.get_mut(&lookup) {
                if *stored_tok == token {
                    *exp = checked_expiry(now, ttl);
                }
            }
        } else if st
            .entries
            .get(&lookup)
            .is_some_and(|(stored_tok, _)| *stored_tok == token)
        {
            st.entries.remove(&lookup);
        }
        Ok(extended)
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()> {
        let token = {
            let mut st = self.state.lock().await;
            st.entries
                .remove(&(key.to_string(), owner.to_string()))
                .map(|(tok, _)| tok)
        };
        if let Some(token) = token {
            self.lock.release_raw(key, &token).await?;
        }
        Ok(())
    }
}

/// Direct [`crate::cache::Cache`] adapter implementing [`WorkflowLockDriver`].
///
/// Retained for backward compatibility; prefer [`DistributedWorkflowLock`] with
/// [`DistributedLock::from_cache`] to share a single canonical lock facade.
#[cfg(feature = "cache")]
pub struct CacheWorkflowLock {
    cache: crate::cache::Cache,
}

#[cfg(feature = "cache")]
impl CacheWorkflowLock {
    pub fn new(cache: crate::cache::Cache) -> Self {
        Self { cache }
    }
}

#[cfg(feature = "cache")]
#[async_trait]
impl WorkflowLockDriver for CacheWorkflowLock {
    async fn acquire(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().add(&full_key, owner, ttl).await
    }

    async fn extend(&self, key: &str, owner: &str, ttl: Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().extend_lock(&full_key, owner, ttl).await
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()> {
        let full_key = self.cache.prefixed_key(key);
        let _ = self.cache.driver().release_lock(&full_key, owner).await?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn distributed_workflow_lock_enforces_owner_fencing_and_expiry() {
        let dist = DistributedLock::memory();
        let driver = DistributedWorkflowLock::new(dist);

        // First acquire succeeds.
        assert!(driver
            .acquire("wf:order-1", "owner-a", Duration::from_millis(70))
            .await
            .unwrap());

        // Concurrent acquire by another owner is rejected.
        assert!(!driver
            .acquire("wf:order-1", "owner-b", Duration::from_secs(5))
            .await
            .unwrap());

        // Wrong owner cannot extend or release.
        assert!(!driver
            .extend("wf:order-1", "owner-b", Duration::from_secs(5))
            .await
            .unwrap());
        driver.release("wf:order-1", "owner-b").await.unwrap();
        assert!(!driver
            .acquire("wf:order-1", "owner-b", Duration::from_secs(5))
            .await
            .unwrap());

        // Active owner can extend.
        assert!(driver
            .extend("wf:order-1", "owner-a", Duration::from_millis(70))
            .await
            .unwrap());

        // Wait for expiry, then owner-b acquires.
        tokio::time::sleep(Duration::from_millis(90)).await;
        assert!(driver
            .acquire("wf:order-1", "owner-b", Duration::from_secs(5))
            .await
            .unwrap());

        // Stale owner-a cannot extend or release owner-b's lease.
        assert!(!driver
            .extend("wf:order-1", "owner-a", Duration::from_secs(5))
            .await
            .unwrap());
        driver.release("wf:order-1", "owner-a").await.unwrap();
        assert!(!driver
            .acquire("wf:order-1", "owner-c", Duration::from_secs(5))
            .await
            .unwrap());

        // Valid owner-b releases cleanly.
        driver.release("wf:order-1", "owner-b").await.unwrap();
        assert!(driver
            .acquire("wf:order-1", "owner-c", Duration::MAX)
            .await
            .unwrap());
        assert!(driver
            .extend("wf:order-1", "owner-c", Duration::MAX)
            .await
            .unwrap());
        driver.release("wf:order-1", "owner-c").await.unwrap();
    }

    #[cfg(feature = "cache")]
    #[tokio::test]
    async fn distributed_workflow_lock_works_with_cache_backed_distributed_lock() {
        let cache = crate::cache::Cache::memory();
        let dist = DistributedLock::from_cache(cache);
        let runner = crate::workflow::WorkflowRunner::memory().with_distributed_lock(dist);

        let out: crate::workflow::WorkflowOutcome<u32> = runner
            .run("wf-cache-dist-1", "billing", |ctx| async move {
                let v = ctx
                    .step("charge", || async {
                        Ok::<_, syathir_core::SyathirError>(42u32)
                    })
                    .await?;
                Ok(crate::workflow::WorkflowOutcome::Completed(v))
            })
            .await
            .unwrap();
        assert_eq!(out, crate::workflow::WorkflowOutcome::Completed(42));
    }
}
