use std::collections::HashMap;
use std::future::Future;
use std::pin::Pin;
use std::sync::atomic::AtomicU64;
use std::sync::{Arc, RwLock};
use std::time::{SystemTime, UNIX_EPOCH};

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use syathir_core::{Result, SyathirError};

use crate::queue::traits::{Job, Queue};
use crate::retry::RetryPolicy;

pub(crate) static JOB_COUNTER: AtomicU64 = AtomicU64::new(1);

pub(crate) fn current_timestamp_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

/// `JobMetadata` type for job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobMetadata {
    pub job_id: String,
    pub queue: String,
    pub job_name: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub available_at_ms: u64,
    pub failed_at_ms: Option<u64>,
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baggage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_policy: Option<RetryPolicy>,
}

pub fn calculate_backoff_ms(attempt: u32, base_ms: u64) -> u64 {
    if base_ms == 0 {
        return 0;
    }
    let factor = 2u64.saturating_pow(attempt.saturating_sub(1));
    let base = base_ms.saturating_mul(factor);

    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .subsec_nanos();
    let jitter = (nanos % 50) as u64;
    base.saturating_add(jitter)
}

/// `Dispatcher` type for job.
pub struct Dispatcher;

impl Dispatcher {
    pub async fn dispatch_to<Q, J>(queue: &Q, job: J) -> Result<()>
    where
        Q: Queue + ?Sized,
        J: Job + 'static,
    {
        queue.push(Box::new(job)).await
    }
}

pub fn default_base_backoff_ms() -> u64 {
    100
}

pub const DEFAULT_QUEUE_VISIBILITY_TIMEOUT_SECS: u64 = 60;

/// Request or input payload `JobPayload` for job.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JobPayload {
    pub id: String,
    pub name: String,
    pub queue: String,
    pub payload: String,
    pub attempts: u32,
    pub max_attempts: u32,
    pub available_at_ms: u64,
    #[serde(default = "default_base_backoff_ms")]
    pub base_backoff_ms: u64,
    #[serde(default)]
    pub leased_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub traceparent: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub baggage: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub retry_policy: Option<RetryPolicy>,
}

/// Resolves W3C `(traceparent, baggage)` for an enqueued job, falling back to active task-local trace.
pub fn resolve_push_trace(job: &dyn Job) -> (Option<String>, Option<String>) {
    if job.traceparent().is_some() || job.baggage().is_some() {
        (
            job.traceparent().map(str::to_string),
            job.baggage().map(str::to_string),
        )
    } else {
        syathir_core::current_trace_headers()
    }
}

impl JobPayload {
    pub fn with_w3c_trace(mut self, traceparent: Option<String>, baggage: Option<String>) -> Self {
        self.traceparent = traceparent;
        self.baggage = baggage;
        self
    }

    pub fn encrypt(&mut self) -> Result<()> {
        if !crate::queue::crypto::is_encrypted_payload(&self.payload) {
            self.payload = crate::queue::crypto::encrypt_payload(&self.payload)?;
        }
        Ok(())
    }

    pub fn decrypt(&mut self) -> Result<()> {
        self.payload = crate::queue::crypto::decrypt_payload_or_plain(&self.payload)?;
        Ok(())
    }

    pub fn is_encrypted(&self) -> bool {
        crate::queue::crypto::is_encrypted_payload(&self.payload)
    }
}

struct DelayedJob<J> {
    inner: J,
    delay_ms: u64,
}

#[async_trait]
impl<J: Job> Job for DelayedJob<J> {
    async fn handle(&self) -> Result<()> {
        self.inner.handle().await
    }

    fn job_name(&self) -> &str {
        self.inner.job_name()
    }

    fn queue_name(&self) -> &str {
        self.inner.queue_name()
    }

    fn max_retries(&self) -> u32 {
        self.inner.max_retries()
    }

    fn retry_policy(&self) -> Option<RetryPolicy> {
        self.inner.retry_policy()
    }

    fn traceparent(&self) -> Option<&str> {
        self.inner.traceparent()
    }

    fn baggage(&self) -> Option<&str> {
        self.inner.baggage()
    }

    fn base_backoff_ms(&self) -> u64 {
        self.inner.base_backoff_ms()
    }

    fn serialize_payload(&self) -> Result<String> {
        self.inner.serialize_payload()
    }

    fn job_id(&self) -> Option<&str> {
        self.inner.job_id()
    }

    fn attempts(&self) -> u32 {
        self.inner.attempts()
    }

    fn timeout_secs(&self) -> Option<u64> {
        self.inner.timeout_secs()
    }

    fn unique_id(&self) -> Option<String> {
        self.inner.unique_id()
    }

    fn unique_for_secs(&self) -> u64 {
        self.inner.unique_for_secs()
    }

    fn delay_ms(&self) -> u64 {
        self.delay_ms
    }
}

/// Trait defining `JobDispatchExt` behavior for job.
#[async_trait]
pub trait JobDispatchExt: Job + Sized + 'static {
    async fn dispatch_to<Q: Queue + ?Sized>(self, queue: &Q) -> Result<()> {
        queue.push(Box::new(self)).await
    }

    async fn dispatch_after<Q: Queue + ?Sized>(
        self,
        queue: &Q,
        delay: std::time::Duration,
    ) -> Result<()> {
        let wrapped = DelayedJob {
            inner: self,
            delay_ms: delay.as_millis() as u64,
        };
        queue.push(Box::new(wrapped)).await
    }
}

impl<J: Job + Sized + 'static> JobDispatchExt for J {}

pub type BoxFutureResult = Pin<Box<dyn Future<Output = Result<()>> + Send>>;
pub type AsyncJobHandler = Arc<dyn Fn(&str) -> BoxFutureResult + Send + Sync>;

/// `JobRegistry` type for job.
#[derive(Default, Clone)]
pub struct JobRegistry {
    handlers: Arc<RwLock<HashMap<String, AsyncJobHandler>>>,
}

impl JobRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn register<F, Fut>(&self, job_name: impl Into<String>, handler: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let h = Arc::new(move |payload: &str| {
            let fut = handler(payload.to_string());
            Box::pin(fut) as BoxFutureResult
        });
        self.handlers
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(job_name.into(), h);
    }

    pub fn register_encrypted<F, Fut>(&self, job_name: impl Into<String>, handler: F)
    where
        F: Fn(String) -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let handler = Arc::new(handler);
        let h = Arc::new(move |payload: &str| {
            let decrypted = crate::queue::crypto::decrypt_payload_strict(payload);
            let handler = handler.clone();
            Box::pin(async move {
                let plain = decrypted?;
                handler(plain).await
            }) as BoxFutureResult
        });
        self.handlers
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(job_name.into(), h);
    }

    pub async fn execute(&self, name: &str, payload: &str) -> Result<()> {
        let handler = self
            .handlers
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .get(name)
            .cloned()
            .ok_or_else(|| {
                SyathirError::NotFound(format!("No queue job handler registered for '{name}'"))
            })?;
        handler(payload).await
    }
}

impl std::fmt::Debug for JobRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let count = self.handlers.read().map_or(0, |h| h.len());
        f.debug_struct("JobRegistry")
            .field("registered_handlers_count", &count)
            .finish()
    }
}

/// `DistributedJob` type for job.
#[derive(Clone, Debug)]
pub struct DistributedJob {
    pub metadata: JobMetadata,
    pub name: String,
    pub payload: String,
    pub base_backoff_ms: u64,
    pub leased_at_ms: Option<u64>,
    pub registry: Arc<JobRegistry>,
}

impl DistributedJob {
    pub fn from_payload(payload: JobPayload, registry: Arc<JobRegistry>) -> Self {
        Self {
            metadata: JobMetadata {
                job_id: payload.id,
                queue: payload.queue,
                job_name: payload.name.clone(),
                attempts: payload.attempts,
                max_attempts: payload.max_attempts,
                available_at_ms: payload.available_at_ms,
                failed_at_ms: None,
                last_error: None,
                traceparent: payload.traceparent,
                baggage: payload.baggage,
                retry_policy: payload.retry_policy,
            },
            name: payload.name,
            payload: payload.payload,
            base_backoff_ms: payload.base_backoff_ms,
            leased_at_ms: payload.leased_at_ms,
            registry,
        }
    }
}

#[async_trait]
impl Job for DistributedJob {
    async fn handle(&self) -> Result<()> {
        self.registry.execute(&self.name, &self.payload).await
    }

    fn max_retries(&self) -> u32 {
        self.metadata.max_attempts
    }

    fn retry_policy(&self) -> Option<RetryPolicy> {
        self.metadata.retry_policy.clone()
    }

    fn traceparent(&self) -> Option<&str> {
        self.metadata.traceparent.as_deref()
    }

    fn baggage(&self) -> Option<&str> {
        self.metadata.baggage.as_deref()
    }

    fn job_name(&self) -> &str {
        &self.name
    }

    fn queue_name(&self) -> &str {
        &self.metadata.queue
    }

    fn base_backoff_ms(&self) -> u64 {
        self.base_backoff_ms
    }

    fn serialize_payload(&self) -> Result<String> {
        Ok(self.payload.clone())
    }

    fn job_id(&self) -> Option<&str> {
        Some(&self.metadata.job_id)
    }

    fn attempts(&self) -> u32 {
        self.metadata.attempts
    }

    fn timeout_secs(&self) -> Option<u64> {
        None
    }
}
