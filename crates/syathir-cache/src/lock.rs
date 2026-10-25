//! Distributed atomic lock abstraction with TTL expiration and owner tracking.

use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use syathir_core::{Result, SyathirError};
use tokio::time::sleep;
use uuid::Uuid;

use crate::driver::CacheDriver;

/// Distributed atomic lock handle with TTL expiration and owner tracking.
#[derive(Clone)]
pub struct Lock {
    driver: Arc<dyn CacheDriver>,
    name: String,
    owner: String,
    ttl: Duration,
}

impl Lock {
    /// Create a new lock instance. If owner is `None`, a random UUID is generated.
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
            ttl,
        }
    }

    /// The unique name of the lock.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The owner identifier of this lock instance.
    pub fn owner(&self) -> &str {
        &self.owner
    }

    /// Attempt to acquire the lock immediately.
    /// Returns `true` if acquired, or `false` if the lock is held by another process.
    pub async fn acquire(&self) -> Result<bool> {
        self.driver.add(&self.name, &self.owner, self.ttl).await
    }

    /// Release the lock if and only if the current holder matches this lock's owner.
    pub async fn release(&self) -> Result<bool> {
        if let Some(current_owner) = self.driver.get(&self.name).await? {
            if current_owner == self.owner {
                return self.driver.delete(&self.name).await;
            }
        }
        Ok(false)
    }

    /// Forcefully release the lock regardless of owner.
    pub async fn force_release(&self) -> Result<bool> {
        self.driver.delete(&self.name).await
    }

    /// Execute the closure if the lock can be acquired immediately, releasing the lock afterwards.
    pub async fn get<F, Fut, T>(&self, callback: F) -> Result<Option<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if !self.acquire().await? {
            return Ok(None);
        }
        let res = callback().await;
        let _ = self.release().await;
        res.map(Some)
    }

    /// Attempt to acquire the lock within `wait_timeout`. If acquired, runs the callback and releases the lock.
    pub async fn block<F, Fut, T>(&self, wait_timeout: Duration, callback: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let start = std::time::Instant::now();
        loop {
            if self.acquire().await? {
                let res = callback().await;
                let _ = self.release().await;
                return res;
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
}
