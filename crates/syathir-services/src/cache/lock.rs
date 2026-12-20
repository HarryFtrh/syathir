use std::future::Future;
use std::sync::Arc;
use std::time::Duration;
use syathir_core::{Result, SyathirError};
use tokio::time::sleep;
use uuid::Uuid;

use crate::cache::driver::CacheDriver;

#[derive(Clone)]
pub struct Lock {
    driver: Arc<dyn CacheDriver>,
    name: String,
    owner: String,
    ttl: Duration,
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
        self.driver.release_lock(&self.name, &self.owner).await
    }

    pub async fn force_release(&self) -> Result<bool> {
        self.driver.delete(&self.name).await
    }

    pub async fn get<F, Fut, T>(&self, callback: F) -> Result<Option<T>>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if !self.acquire().await? {
            return Ok(None);
        }
        let res = callback().await;
        if let Err(e) = self.release().await {
            tracing::warn!(lock = %self.name, error = %e, "Failed to release cache lock");
        }
        res.map(Some)
    }

    pub async fn block<F, Fut, T>(&self, wait_timeout: Duration, callback: F) -> Result<T>
    where
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        let start = std::time::Instant::now();
        loop {
            if self.acquire().await? {
                let res = callback().await;
                if let Err(e) = self.release().await {
                    tracing::warn!(lock = %self.name, error = %e, "Failed to release cache lock");
                }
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
