use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use syathir_core::{Result, SyathirError};
use tokio::sync::Mutex;

/// Pluggable backend for [`DistributedLock`] with mandatory fencing tokens so a stale
/// holder whose lease expired can never extend or release a newer holder's lock.
#[async_trait]
pub trait LockBackend: Send + Sync {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<String>>;
    async fn extend(&self, key: &str, token: &str, ttl: Duration) -> Result<bool>;
    async fn release(&self, key: &str, token: &str) -> Result<()>;
}

struct MemoryLockState {
    locks: HashMap<String, (String, Instant)>,
    last_prune: Instant,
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
                last_prune: Instant::now(),
            })),
            max_entries: 65_536,
        }
    }

    pub fn with_max_entries(mut self, max_entries: usize) -> Self {
        self.max_entries = max_entries.max(1);
        self
    }
}

#[async_trait]
impl LockBackend for MemoryLockBackend {
    async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<String>> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        if let Some((_, exp)) = st.locks.get(key) {
            if *exp > now {
                return Ok(None);
            }
            st.locks.remove(key);
        }
        if st.locks.len() >= self.max_entries || st.last_prune.elapsed() >= Duration::from_secs(1) {
            st.locks.retain(|_, (_, exp)| *exp > now);
            st.last_prune = now;
        }
        if st.locks.len() >= self.max_entries {
            return Err(SyathirError::Internal(
                "MemoryLockBackend capacity limit reached".into(),
            ));
        }
        let token = uuid::Uuid::new_v4().to_string();
        st.locks.insert(key.to_string(), (token.clone(), now + ttl));
        Ok(Some(token))
    }

    async fn extend(&self, key: &str, token: &str, ttl: Duration) -> Result<bool> {
        let mut st = self.state.lock().await;
        let now = Instant::now();
        if let Some((owner, exp)) = st.locks.get_mut(key) {
            if *exp > now && owner == token {
                *exp = now + ttl;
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
/// (or cleanly via [`Self::release`]) using the fencing token.
pub struct LockGuard {
    backend: Arc<dyn LockBackend>,
    key: String,
    token: String,
    heartbeat: Option<tokio::task::JoinHandle<()>>,
    released: bool,
}

impl LockGuard {
    pub fn key(&self) -> &str {
        &self.key
    }

    pub fn token(&self) -> &str {
        &self.token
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

/// High-level distributed lock primitive for application business logic
/// (e.g., preventing inventory oversell, wallet double-spend, or duplicate invoice generation).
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

    /// Attempts to acquire a fenced lock once without waiting.
    pub async fn acquire(&self, key: &str, ttl: Duration) -> Result<Option<LockGuard>> {
        let ttl = ttl.max(Duration::from_millis(50));
        let full_key = self.full_key(key);
        let Some(token) = self.backend.acquire(&full_key, ttl).await? else {
            return Ok(None);
        };
        Ok(Some(LockGuard {
            backend: self.backend.clone(),
            key: full_key,
            token,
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
}
