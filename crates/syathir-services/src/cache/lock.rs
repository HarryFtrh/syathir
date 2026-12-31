use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use syathir_core::{Result, SyathirError};
use tokio::time::sleep;
use uuid::Uuid;

use crate::cache::driver::CacheDriver;

/// Cache-scoped lock helper built directly on a [`CacheDriver`].
///
/// This type is retained as a convenience adapter for [`crate::cache::Cache::lock`].
/// For general application-level distributed locking (with automatic heartbeat lease renewal,
/// RAII [`crate::lock::LockGuard`], and pluggable backends), prefer the canonical
/// [`crate::lock::DistributedLock`] (e.g., [`crate::lock::DistributedLock::from_cache`]).
pub struct Lock {
    driver: Arc<dyn CacheDriver>,
    name: String,
    owner: String,
    active_owner: Arc<std::sync::Mutex<Option<String>>>,
    ttl: Duration,
}

impl Clone for Lock {
    fn clone(&self) -> Self {
        Self {
            driver: self.driver.clone(),
            name: self.name.clone(),
            owner: self.owner.clone(),
            // Each cloned Lock gets its own active_owner slot so concurrent acquisitions never clobber each other.
            active_owner: Arc::new(std::sync::Mutex::new(None)),
            ttl: self.ttl,
        }
    }
}

impl Lock {
    pub fn new(
        driver: Arc<dyn CacheDriver>,
        name: impl Into<String>,
        ttl: Duration,
        owner: Option<String>,
    ) -> Self {
        Self {
            driver,
            name: name.into(),
            owner: owner.unwrap_or_else(|| Uuid::new_v4().to_string()),
            active_owner: Arc::new(std::sync::Mutex::new(None)),
            ttl,
        }
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn owner(&self) -> &str {
        &self.owner
    }

    pub async fn acquire(&self) -> Result<bool> {
        self.driver.add(&self.name, &self.owner, self.ttl).await
    }

    pub async fn release(&self) -> Result<bool> {
        let current = self
            .active_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let tok = current.as_deref().unwrap_or(&self.owner);
        self.driver.release_lock(&self.name, tok).await
    }

    pub async fn extend(&self, ttl: Duration) -> Result<bool> {
        let current = self
            .active_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        let tok = current.as_deref().unwrap_or(&self.owner);
        self.driver.extend_lock(&self.name, tok, ttl).await
    }

    pub async fn force_release(&self) -> Result<bool> {
        self.driver.delete(&self.name).await
    }

    pub async fn get<F, Fut, T>(&self, callback: F) -> Result<Option<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let Some(mut guard) = self.get_once_if_acquired().await? else {
            return Ok(None);
        };
        let res = callback().await;
        if let Err(e) = self.driver.release_lock(&self.name, &guard.owner).await {
            tracing::warn!(lock = %self.name, error = %e, "Failed to release cache lock");
        }
        // Disarm only after release completes (cancel-safe: Drop still cleans up).
        guard.disarm();
        res.map(Some)
    }

    pub async fn block<F, Fut, T>(&self, wait_timeout: Duration, callback: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let start = std::time::Instant::now();
        loop {
            if let Some(mut guard) = self.get_once_if_acquired().await? {
                let out = callback().await;
                if let Err(e) = self.driver.release_lock(&self.name, &guard.owner).await {
                    tracing::warn!(lock = %self.name, error = %e, "Failed to release cache lock");
                }
                guard.disarm();
                return out;
            }
            if start.elapsed() >= wait_timeout {
                return Err(SyathirError::Internal(format!(
                    "Timed out waiting to acquire lock '{}' after {:?}",
                    self.name, wait_timeout
                )));
            }
            sleep(Duration::from_millis(25)).await;
        }
    }

    async fn get_once_if_acquired(&self) -> Result<Option<LockDropGuard>> {
        // Fresh per-acquisition token so a detached Drop from a previously cancelled
        // attempt (or a cloned Lock) can never match and unlock a newly acquired lock.
        let attempt_owner = format!("{}:{}", self.owner, Uuid::new_v4());
        if !self
            .driver
            .add(&self.name, &attempt_owner, self.ttl)
            .await?
        {
            return Ok(None);
        }
        *self
            .active_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(attempt_owner.clone());
        Ok(Some(LockDropGuard {
            driver: self.driver.clone(),
            name: self.name.clone(),
            owner: attempt_owner,
            active_owner: self.active_owner.clone(),
            armed: true,
        }))
    }
}

struct LockDropGuard {
    driver: Arc<dyn CacheDriver>,
    name: String,
    owner: String,
    active_owner: Arc<std::sync::Mutex<Option<String>>>,
    armed: bool,
}

impl LockDropGuard {
    fn clear_active_owner(&self) {
        let mut slot = self
            .active_owner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if slot.as_deref() == Some(self.owner.as_str()) {
            *slot = None;
        }
    }

    fn disarm(&mut self) {
        self.armed = false;
        self.clear_active_owner();
    }
}

impl Drop for LockDropGuard {
    fn drop(&mut self) {
        self.clear_active_owner();
        if self.armed {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let driver = self.driver.clone();
                let name = self.name.clone();
                let owner = self.owner.clone();
                handle.spawn(async move {
                    let _ = driver.release_lock(&name, &owner).await;
                });
            }
        }
    }
}
