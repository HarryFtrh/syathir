//! Canonical application-level distributed locking facade for `syathir-services`.
//!
//! [`DistributedLock`] (backed by [`LockBackend`]) is the primary lock API for application
//! business logic and cross-subsystem coordination. It provides:
//! - Per-acquisition owner tokens (and optional strictly monotonic fencing tokens via [`LockLease`]),
//! - RAII [`LockGuard`] cleanup on drop or explicit [`LockGuard::release`],
//! - Automatic background heartbeat lease renewal via [`DistributedLock::with_lease`] and
//!   [`DistributedLock::try_with_lease`], and
//! - Built-in adapters for in-memory ([`MemoryLockBackend`]), cache ([`CacheLockBackend`] via
//!   [`DistributedLock::from_cache`]), and schedule drivers ([`ScheduleLockAdapter`] via
//!   [`DistributedLock::from_schedule_driver`]).
//!
//! Subsystem-specific traits and helpers such as [`crate::cache::Lock`],
//! [`crate::schedule::ScheduleLockDriver`], and [`crate::workflow::WorkflowLockDriver`] exist as
//! driver traits or convenience adapters for their respective subsystems and bridge cleanly to
//! [`DistributedLock`].

use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use tokio::sync::Mutex;

/// Acquired lease metadata returned by [`LockBackend::acquire_lease`].
///
/// - `token`: unique lease-owner token used to guard `extend`/`release` so an expired holder
///   can never extend or release a newer holder's lease.
/// - `fencing_token`: optional strictly monotonic `u64` counter (`1, 2, 3, ...`) issued by
///   backends that support true fencing tokens (e.g., [`MemoryLockBackend`] or a Redis `INCR`
///   / DB sequence backend) so downstream storage can reject stale writes via `WHERE fence < $1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LockLease {
    pub token: String,
    pub fencing_token: Option<u64>,
}

/// Pluggable backend for [`DistributedLock`] with per-acquisition owner tokens (and optional
/// strictly monotonic fencing tokens via [`Self::acquire_lease`]).
#[async_trait]
pub trait LockBackend: Send + Sync {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<String>>;
    async fn acquire_lease(&self, key: &str, ttl: Duration) -> Result<Option<LockLease>> {
        Ok(self.acquire(key, ttl).await?.map(|token| LockLease {
            token,
            fencing_token: None,
        }))
    }
    async fn extend(&self, key: &str, token: &str, ttl: Duration) -> Result<bool>;
    async fn release(&self, key: &str, token: &str) -> Result<()>;
}

struct MemoryLockState {
    locks: HashMap<String, (String, Instant)>,
    next_fence: u64,
    last_prune: Instant,
    last_prune_was_full: bool,
}

/// Process-local fencing-token lock backend for development, testing, and single-node apps.
#[derive(Clone)]
pub struct MemoryLockBackend {
    state: Arc<Mutex<MemoryLockState>>,
    max_entries: usize,
}

impl Default for MemoryLockBackend {
    fn default() -> Self {
        Self::new()
    }
}

impl MemoryLockBackend {
    pub fn new() -> Self {
        Self {
            state: Arc::new(Mutex::new(MemoryLockState {
                locks: HashMap::new(),
                next_fence: 0,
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
}

const MAX_MEMORY_LOCK_TTL: Duration = Duration::from_secs(365 * 86_400);

fn checked_expiry(now: Instant, ttl: Duration) -> Result<Instant> {
    let clamped = ttl.min(MAX_MEMORY_LOCK_TTL);
    now.checked_add(clamped)
        .ok_or_else(|| SyathirError::Validation("Lock TTL overflow".into()))
}

#[async_trait]
impl LockBackend for MemoryLockBackend {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        Ok(self.acquire_lease(key, ttl).await?.map(|l| l.token))
    }

    async fn acquire_lease(&self, key: &str, ttl: Duration) -> Result<Option<LockLease>> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        let expiry = checked_expiry(now, ttl)?;
        if let Some((_, exp)) = st.locks.get(key) {
            if *exp > now {
                return Ok(None);
            }
            st.locks.remove(key);
        }
        let should_prune = st.last_prune.elapsed() >= Duration::from_secs(1)
            || (st.locks.len() >= self.max_entries && !st.last_prune_was_full);
        if should_prune {
            st.locks.retain(|_, (_, exp)| *exp > now);
            st.last_prune = now;
            st.last_prune_was_full = st.locks.len() >= self.max_entries;
        }
        if st.locks.len() >= self.max_entries {
            return Err(SyathirError::Internal(
                "MemoryLockBackend capacity limit reached".into(),
            ));
        }
        st.next_fence = st.next_fence.checked_add(1).ok_or_else(|| {
            SyathirError::Internal("MemoryLockBackend fencing token overflow".into())
        })?;
        let fencing_token = st.next_fence;
        let token = format!("{fencing_token}:{}", uuid::Uuid::new_v4());
        st.locks.insert(key.to_string(), (token.clone(), expiry));
        Ok(Some(LockLease {
            token,
            fencing_token: Some(fencing_token),
        }))
    }

    async fn extend(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        let expiry = checked_expiry(now, ttl)?;
        if let Some((owner, exp)) = st.locks.get_mut(key) {
            if *exp > now && owner == token {
                *exp = expiry;
                return Ok(true);
            }
        }
        Ok(false)
    }

    async fn release(&self, key: &str, token: &str) -> Result<()> {
        let mut st = self.state.lock().await;
        if st.locks.get(key).is_some_and(|(owner, _)| owner == token) {
            st.locks.remove(key);
        }
        Ok(())
    }
}

/// Adapter exposing any [`crate::cache::Cache`] (Memory, Redis, or Database cache driver)
/// as a [`LockBackend`] for [`DistributedLock`].
#[cfg(feature = "cache")]
#[derive(Clone)]
pub struct CacheLockBackend {
    cache: crate::cache::Cache,
}

#[cfg(feature = "cache")]
impl CacheLockBackend {
    pub fn new(cache: crate::cache::Cache) -> Self {
        Self { cache }
    }
}

#[cfg(feature = "cache")]
#[async_trait]
impl LockBackend for CacheLockBackend {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        let token = uuid::Uuid::new_v4().to_string();
        let full_key = self.cache.prefixed_key(key);
        if self.cache.driver().add(&full_key, &token, ttl).await? {
            Ok(Some(token))
        } else {
            Ok(None)
        }
    }

    async fn extend(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().extend_lock(&full_key, token, ttl).await
    }

    async fn release(&self, key: &str, token: &str) -> Result<()> {
        let full_key = self.cache.prefixed_key(key);
        let _ = self.cache.driver().release_lock(&full_key, token).await?;
        Ok(())
    }
}

/// Adapter exposing any [`crate::schedule::ScheduleLockDriver`] (including Postgres/MySQL/SQLite
/// and Redis drivers) as a generic [`LockBackend`].
#[cfg(feature = "schedule")]
#[derive(Clone)]
pub struct ScheduleLockAdapter {
    driver: Arc<dyn crate::schedule::ScheduleLockDriver>,
}

#[cfg(feature = "schedule")]
impl ScheduleLockAdapter {
    pub fn new(driver: Arc<dyn crate::schedule::ScheduleLockDriver>) -> Self {
        Self { driver }
    }
}

#[cfg(feature = "schedule")]
#[async_trait]
impl LockBackend for ScheduleLockAdapter {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        self.driver.acquire_with_token(key, ttl).await
    }

    async fn extend(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        self.driver.extend_with_token(key, token, ttl).await
    }

    async fn release(&self, key: &str, token: &str) -> Result<()> {
        self.driver.release_with_token(key, token).await
    }
}

/// RAII guard for an acquired [`DistributedLock`]. Automatically releases the lock on drop
/// (or cleanly via [`Self::release`]) using the lease owner token.
pub struct LockGuard {
    backend: Arc<dyn LockBackend>,
    key: String,
    token: String,
    fencing_token: Option<u64>,
    heartbeat: Option<tokio::task::JoinHandle<()>>,
    released: bool,
}

impl LockGuard {
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Unique lease-owner token used to guard `extend`/`release`.
    pub fn token(&self) -> &str {
        &self.token
    }

    /// Strictly monotonic fencing token (`1, 2, 3, ...`) when issued by the backend.
    ///
    /// Pass this to downstream storage (`WHERE last_fence < $fence`) to reject writes
    /// from expired lease holders. Returns `None` for backends that only issue opaque owner tokens.
    pub fn fencing_token(&self) -> Option<u64> {
        self.fencing_token
    }

    pub async fn extend(&self, ttl: Duration) -> Result<bool> {
        self.backend.extend(&self.key, &self.token, ttl).await
    }

    pub async fn release(mut self) -> Result<()> {
        if let Some(hb) = self.heartbeat.take() {
            hb.abort();
            let _ = hb.await;
        }
        let res = self.backend.release(&self.key, &self.token).await;
        self.released = true;
        res
    }
}

impl Drop for LockGuard {
    fn drop(&mut self) {
        if let Some(hb) = self.heartbeat.take() {
            hb.abort();
        }
        if !self.released {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let backend = self.backend.clone();
                let key = self.key.clone();
                let token = self.token.clone();
                handle.spawn(async move {
                    let _ = backend.release(&key, &token).await;
                });
            }
        }
    }
}

/// Canonical high-level distributed lock primitive for application business logic
/// (e.g., preventing inventory oversell, wallet double-spend, or duplicate invoice generation).
///
/// Prefer [`DistributedLock`] over subsystem-specific lock helpers (`cache::Lock`,
/// `schedule::ScheduleLockDriver`, `workflow::WorkflowLockDriver`) in application code.
/// Existing cache and schedule backends plug directly into [`DistributedLock`] via
/// [`Self::from_cache`] and [`Self::from_schedule_driver`].
#[derive(Clone)]
pub struct DistributedLock {
    backend: Arc<dyn LockBackend>,
    prefix: String,
}

impl DistributedLock {
    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryLockBackend::new()))
    }

    pub fn new(backend: Arc<dyn LockBackend>) -> Self {
        Self {
            backend,
            prefix: "syathir:lock:".to_string(),
        }
    }

    /// Construct a [`DistributedLock`] backed by a [`crate::cache::Cache`]
    /// (Memory, Redis, or Database cache driver).
    #[cfg(feature = "cache")]
    pub fn from_cache(cache: crate::cache::Cache) -> Self {
        Self::new(Arc::new(CacheLockBackend::new(cache)))
    }

    #[cfg(feature = "schedule")]
    pub fn from_schedule_driver(driver: Arc<dyn crate::schedule::ScheduleLockDriver>) -> Self {
        Self::new(Arc::new(ScheduleLockAdapter::new(driver)))
    }

    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    fn full_key(&self, key: &str) -> String {
        format!("{}{key}", self.prefix)
    }

    #[cfg(feature = "queue")]
    pub(crate) async fn acquire_lease_raw(
        &self,
        key: &str,
        ttl: Duration,
    ) -> Result<Option<LockLease>> {
        let ttl = ttl.max(Duration::from_millis(50));
        let full_key = self.full_key(key);
        self.backend.acquire_lease(&full_key, ttl).await
    }

    #[cfg(feature = "queue")]
    pub(crate) async fn extend_raw(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        let ttl = ttl.max(Duration::from_millis(50));
        let full_key = self.full_key(key);
        self.backend.extend(&full_key, token, ttl).await
    }

    #[cfg(feature = "queue")]
    pub(crate) async fn release_raw(&self, key: &str, token: &str) -> Result<()> {
        let full_key = self.full_key(key);
        self.backend.release(&full_key, token).await
    }

    /// Attempts to acquire a lock once without waiting.
    pub async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<LockGuard>> {
        let ttl = ttl.max(Duration::from_millis(50));
        let full_key = self.full_key(key);
        let Some(lease) = self.backend.acquire_lease(&full_key, ttl).await? else {
            return Ok(None);
        };
        Ok(Some(LockGuard {
            backend: self.backend.clone(),
            key: full_key,
            token: lease.token,
            fencing_token: lease.fencing_token,
            heartbeat: None,
            released: false,
        }))
    }

    /// Acquires a lock with automatic background lease renewal (`ttl / 3` heartbeat),
    /// executes `f`, and releases the lock cleanly when `f` finishes.
    ///
    /// Returns `Ok(None)` if the lock is currently held by another caller.
    pub async fn try_with_lease<T, F, Fut>(
        &self,
        key: &str,
        ttl: Duration,
        f: F,
    ) -> Result<Option<T>>
    where
        F: FnOnce(&str) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let ttl = ttl.max(Duration::from_millis(60));
        let Some(mut guard) = self.acquire(key, ttl).await? else {
            return Ok(None);
        };

        let renew_every = (ttl / 3).max(Duration::from_millis(20));
        let hb_backend = self.backend.clone();
        let hb_key = guard.key.clone();
        let hb_token = guard.token.clone();
        let (lost_tx, lost_rx) = tokio::sync::oneshot::channel::<()>();
        guard.heartbeat = Some(tokio::spawn(async move {
            loop {
                tokio::time::sleep(renew_every).await;
                match hb_backend.extend(&hb_key, &hb_token, ttl).await {
                    Ok(true) => {}
                    _ => {
                        let _ = lost_tx.send(());
                        break;
                    }
                }
            }
        }));

        let work_fut = f(guard.token());
        tokio::pin!(work_fut);
        let res = tokio::select! {
            out = &mut work_fut => out,
            _ = lost_rx => Err(SyathirError::Conflict(format!(
                "Distributed lock lease lost for '{key}' during execution"
            ))),
        };
        let _ = guard.release().await;
        res.map(Some)
    }

    /// Like [`Self::try_with_lease`], but returns [`SyathirError::Conflict`] when already locked.
    pub async fn with_lease<T, F, Fut>(&self, key: &str, ttl: Duration, f: F) -> Result<T>
    where
        F: FnOnce(&str) -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        self.try_with_lease(key, ttl, f)
            .await?
            .ok_or_else(|| SyathirError::Conflict(format!("Resource '{key}' is currently locked")))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn distributed_lock_prevents_overlap_and_auto_renews_lease() {
        let lock = DistributedLock::memory();

        let guard = lock
            .acquire("stock:sku-42", Duration::from_secs(5))
            .await
            .unwrap()
            .expect("first acquire succeeds");

        // Second acquire while held must fail to acquire.
        assert!(lock
            .acquire("stock:sku-42", Duration::from_secs(5))
            .await
            .unwrap()
            .is_none());

        guard.release().await.unwrap();

        // with_lease auto-renews a short 90ms TTL across a 160ms critical section.
        let lock_clone = lock.clone();
        let result = lock
            .with_lease("stock:sku-42", Duration::from_millis(90), |_tok| async {
                tokio::time::sleep(Duration::from_millis(160)).await;
                // Must still be locked during the critical section thanks to heartbeat renewal.
                assert!(lock_clone
                    .acquire("stock:sku-42", Duration::from_secs(1))
                    .await
                    .unwrap()
                    .is_none());
                Ok::<_, SyathirError>(42)
            })
            .await
            .unwrap();
        assert_eq!(result, 42);

        // Released cleanly after with_lease returns.
        assert!(lock
            .acquire("stock:sku-42", Duration::from_secs(1))
            .await
            .unwrap()
            .is_some());
    }

    #[tokio::test]
    async fn memory_lock_backend_issues_strictly_monotonic_fencing_tokens() {
        let lock = DistributedLock::memory();
        let g1 = lock
            .acquire("ledger:acct-1", Duration::from_secs(5))
            .await
            .unwrap()
            .unwrap();
        let f1 = g1.fencing_token().expect("monotonic fencing token");
        g1.release().await.unwrap();

        let g2 = lock
            .acquire("ledger:acct-1", Duration::from_secs(5))
            .await
            .unwrap()
            .unwrap();
        let f2 = g2.fencing_token().expect("monotonic fencing token");
        g2.release().await.unwrap();

        assert!(
            f2 > f1,
            "expected strictly increasing fencing token: {f1} -> {f2}"
        );

        // Huge TTL must be safely clamped instead of panicking on Instant::add overflow.
        let g_max = lock
            .acquire("ledger:max-ttl", Duration::MAX)
            .await
            .unwrap()
            .unwrap();
        assert!(g_max.extend(Duration::MAX).await.unwrap());
        g_max.release().await.unwrap();
    }

    #[cfg(feature = "cache")]
    #[tokio::test]
    async fn distributed_lock_from_cache_enforces_exclusivity_extend_and_release() {
        let cache = crate::cache::Cache::memory().with_prefix("tenant-a");
        let lock = DistributedLock::from_cache(cache);

        let guard = lock
            .acquire("invoice:1001", Duration::from_secs(5))
            .await
            .unwrap()
            .expect("first cache-backed acquire must succeed");

        // Second concurrent acquire must return None.
        assert!(lock
            .acquire("invoice:1001", Duration::from_secs(5))
            .await
            .unwrap()
            .is_none());

        // Extending with the active guard's owner token succeeds.
        assert!(guard.extend(Duration::from_secs(10)).await.unwrap());

        // Releasing frees the lock for subsequent callers.
        guard.release().await.unwrap();

        let result = lock
            .with_lease("invoice:1001", Duration::from_millis(90), |_tok| async {
                tokio::time::sleep(Duration::from_millis(140)).await;
                Ok::<_, SyathirError>("paid")
            })
            .await
            .unwrap();
        assert_eq!(result, "paid");

        // Lock is released after with_lease completes.
        assert!(lock
            .acquire("invoice:1001", Duration::from_secs(1))
            .await
            .unwrap()
            .is_some());
    }
}
