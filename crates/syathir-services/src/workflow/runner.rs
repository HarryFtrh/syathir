use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde::Serialize;
use serde_json::Value;
use syathir_core::{Result, SyathirError};
use tokio::sync::RwLock;

#[cfg(feature = "cache")]
use super::locks::CacheWorkflowLock;
use super::locks::{DistributedWorkflowLock, WorkflowLockDriver};
#[cfg(feature = "database-queue")]
use super::store::DatabaseWorkflowStore;
use super::store::{MemoryWorkflowStore, WorkflowStore};
use super::{SignalWaitResult, WorkflowOutcome, WorkflowState, WorkflowStatus};

type CompensationHook =
    Box<dyn FnOnce() -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

/// `WorkflowContext` type for runner.
#[derive(Clone)]
pub struct WorkflowContext {
    store: Arc<dyn WorkflowStore>,
    state: Arc<RwLock<WorkflowState>>,
    compensations: Arc<tokio::sync::Mutex<Vec<(String, CompensationHook)>>>,
}

impl WorkflowContext {
    pub async fn id(&self) -> String {
        self.state.read().await.id.clone()
    }

    pub async fn name(&self) -> String {
        self.state.read().await.name.clone()
    }

    pub async fn step<T, F, Fut>(&self, step_name: &str, f: F) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
    {
        if let Some(cached) = self
            .state
            .read()
            .await
            .completed_steps
            .get(step_name)
            .cloned()
        {
            return serde_json::from_value(cached).map_err(|e| {
                SyathirError::Internal(format!("Workflow step '{step_name}' decode failed: {e}"))
            });
        }

        let value = f().await?;
        let encoded = serde_json::to_value(&value).map_err(|e| {
            SyathirError::Internal(format!("Workflow step '{step_name}' encode failed: {e}"))
        })?;
        let snapshot = {
            let mut st = self.state.write().await;
            st.completed_steps.insert(step_name.to_string(), encoded);
            st.status = WorkflowStatus::Running;
            st.clone()
        };
        self.store.save(&snapshot).await?;
        Ok(value)
    }

    pub async fn on_compensate<F, Fut>(&self, step_name: impl Into<String>, compensate: F)
    where
        F: FnOnce() -> Fut + Send + Sync + 'static,
        Fut: Future<Output = Result<()>> + Send + 'static,
    {
        let mut guard = self.compensations.lock().await;
        guard.push((step_name.into(), Box::new(move || Box::pin(compensate()))));
    }

    pub async fn step_with_compensation<T, F, Fut, C, CFut>(
        &self,
        step_name: &str,
        f: F,
        compensate: C,
    ) -> Result<T>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce() -> Fut,
        Fut: Future<Output = Result<T>>,
        C: FnOnce() -> CFut + Send + Sync + 'static,
        CFut: Future<Output = Result<()>> + Send + 'static,
    {
        let val = self.step(step_name, f).await?;
        self.on_compensate(step_name, compensate).await;
        Ok(val)
    }

    pub async fn wait_for_signal<T: DeserializeOwned>(&self, signal: &str) -> Result<Option<T>> {
        if let Some(payload) = self.state.read().await.signals.get(signal).cloned() {
            let decoded: T = serde_json::from_value(payload).map_err(|e| {
                SyathirError::Validation(format!(
                    "Workflow signal '{signal}' payload decode failed: {e}"
                ))
            })?;
            return Ok(Some(decoded));
        }

        // Reload from store to catch signals delivered while the previous step was running.
        let id = self.id().await;
        if let Some(fresh) = self.store.load(&id).await? {
            if let Some(payload) = fresh.signals.get(signal).cloned() {
                let mut st = self.state.write().await;
                for (k, v) in fresh.signals {
                    st.signals.entry(k).or_insert(v);
                }
                let decoded: T = serde_json::from_value(payload).map_err(|e| {
                    SyathirError::Validation(format!(
                        "Workflow signal '{signal}' payload decode failed: {e}"
                    ))
                })?;
                return Ok(Some(decoded));
            }
        }

        let snapshot = {
            let mut st = self.state.write().await;
            st.status = WorkflowStatus::WaitingSignal(signal.to_string());
            st.clone()
        };
        self.store.save(&snapshot).await?;
        Ok(None)
    }

    pub async fn wait_for_signal_with_timeout<T: DeserializeOwned>(
        &self,
        signal: &str,
        timeout: std::time::Duration,
    ) -> Result<SignalWaitResult<T>> {
        if let Some(payload) = self.state.read().await.signals.get(signal).cloned() {
            let decoded: T = serde_json::from_value(payload).map_err(|e| {
                SyathirError::Validation(format!(
                    "Workflow signal '{signal}' payload decode failed: {e}"
                ))
            })?;
            return Ok(SignalWaitResult::Received(decoded));
        }

        let id = self.id().await;
        if let Some(fresh) = self.store.load(&id).await? {
            if let Some(payload) = fresh.signals.get(signal).cloned() {
                let mut st = self.state.write().await;
                for (k, v) in fresh.signals {
                    st.signals.entry(k).or_insert(v);
                }
                let decoded: T = serde_json::from_value(payload).map_err(|e| {
                    SyathirError::Validation(format!(
                        "Workflow signal '{signal}' payload decode failed: {e}"
                    ))
                })?;
                return Ok(SignalWaitResult::Received(decoded));
            }
        }

        let now_ms = syathir_core::current_timestamp_ms();
        let existing_deadline = match &self.state.read().await.status {
            WorkflowStatus::WaitingSignalWithDeadline {
                signal: s,
                deadline_ms,
            } if s == signal => Some(*deadline_ms),
            WorkflowStatus::TimedOut(s) if s == signal => return Ok(SignalWaitResult::TimedOut),
            _ => None,
        };

        if let Some(deadline_ms) = existing_deadline {
            if now_ms >= deadline_ms {
                let snapshot = {
                    let mut st = self.state.write().await;
                    st.status = WorkflowStatus::TimedOut(signal.to_string());
                    st.clone()
                };
                self.store.save(&snapshot).await?;
                return Ok(SignalWaitResult::TimedOut);
            }
            return Ok(SignalWaitResult::Pending);
        }

        let timeout_ms = i64::try_from(timeout.as_millis()).unwrap_or(i64::MAX);
        let deadline_ms = now_ms.saturating_add(timeout_ms);
        let snapshot = {
            let mut st = self.state.write().await;
            st.status = WorkflowStatus::WaitingSignalWithDeadline {
                signal: signal.to_string(),
                deadline_ms,
            };
            st.clone()
        };
        self.store.save(&snapshot).await?;
        Ok(SignalWaitResult::Pending)
    }

    pub async fn suspended<T>(&self, signal: impl Into<String>) -> WorkflowOutcome<T> {
        WorkflowOutcome::Suspended {
            workflow_id: self.id().await,
            signal: signal.into(),
        }
    }

    /// Returns the pinned schema version of this workflow execution (for safe in-flight replay branching).
    pub async fn version(&self) -> u32 {
        self.state.read().await.version
    }
}

/// `WorkflowRunner` type for runner.
#[derive(Clone)]
pub struct WorkflowRunner {
    store: Arc<dyn WorkflowStore>,
    active_runs: Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    distributed_lock: Option<Arc<dyn WorkflowLockDriver>>,
    lock_ttl: std::time::Duration,
}

impl WorkflowRunner {
    pub fn new(store: Arc<dyn WorkflowStore>) -> Self {
        Self {
            store,
            active_runs: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
            distributed_lock: None,
            lock_ttl: std::time::Duration::from_secs(300),
        }
    }

    /// Attach a distributed lock driver to serialize workflow execution across pods.
    pub fn with_lock(mut self, lock: Arc<dyn WorkflowLockDriver>) -> Self {
        self.distributed_lock = Some(lock);
        self
    }

    /// Configure the distributed lock lease TTL (default 300s).
    pub fn with_lock_ttl(mut self, ttl: std::time::Duration) -> Self {
        self.lock_ttl = ttl.max(std::time::Duration::from_secs(1));
        self
    }

    /// Attach a [`crate::cache::Cache`] (e.g. Redis/DB cache) as the distributed workflow lock.
    #[cfg(feature = "cache")]
    pub fn with_cache_lock(mut self, cache: crate::cache::Cache) -> Self {
        self.distributed_lock = Some(Arc::new(CacheWorkflowLock::new(cache)));
        self
    }

    /// Attach the canonical [`crate::lock::DistributedLock`] as the distributed workflow lock.
    pub fn with_distributed_lock(mut self, lock: crate::lock::DistributedLock) -> Self {
        self.distributed_lock = Some(Arc::new(DistributedWorkflowLock::new(lock)));
        self
    }

    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryWorkflowStore::new()))
    }

    #[cfg(feature = "database-queue")]
    pub fn database(db: &syathir_orm::Db) -> Self {
        Self::new(Arc::new(DatabaseWorkflowStore::from_db(db)))
    }

    pub async fn state(&self, id: &str) -> Result<Option<WorkflowState>> {
        self.store.load(id).await
    }

    /// Delivers a signal payload to a workflow.
    ///
    /// Returns `Ok(false)` without mutating state if the workflow does not exist,
    /// has already finished (`Completed` or `Failed`), already timed out waiting
    /// for `signal`, or already recorded a payload for `signal` (first-write-wins).
    pub async fn signal(&self, id: &str, signal: &str, payload: Value) -> Result<bool> {
        self.store.deliver_signal(id, signal, payload).await
    }

    pub async fn run<T, F, Fut>(
        &self,
        workflow_id: &str,
        workflow_name: &str,
        f: F,
    ) -> Result<WorkflowOutcome<T>>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(WorkflowContext) -> Fut,
        Fut: Future<Output = Result<WorkflowOutcome<T>>>,
    {
        self.run_versioned(workflow_id, workflow_name, 1, f).await
    }

    /// Run or resume a workflow pinned to `version`.
    /// New executions record `version`; resumed executions retain their original persisted version
    /// so in-flight workflows can branch safely via `ctx.version().await`.
    pub async fn run_versioned<T, F, Fut>(
        &self,
        workflow_id: &str,
        workflow_name: &str,
        version: u32,
        f: F,
    ) -> Result<WorkflowOutcome<T>>
    where
        T: Serialize + DeserializeOwned,
        F: FnOnce(WorkflowContext) -> Fut,
        Fut: Future<Output = Result<WorkflowOutcome<T>>>,
    {
        // Serialize concurrent runs/resumes of the same workflow_id so completed steps
        // and external side effects are never duplicated or overwritten.
        let run_lock = {
            let mut map = self.active_runs.lock().await;
            map.entry(workflow_id.to_string())
                .or_insert_with(|| Arc::new(tokio::sync::Mutex::new(())))
                .clone()
        };
        let _cleaner = RunLockCleaner {
            map: self.active_runs.clone(),
            id: workflow_id.to_string(),
        };
        let _run_guard = run_lock.lock_owned().await;

        let (dist_guard, mut lock_lost_rx) = if let Some(ref driver) = self.distributed_lock {
            let lock_key = format!("syathir:workflow:lock:{workflow_id}");
            // Fresh per-acquisition fencing token so stale holders can never extend or release a newer lease.
            let owner = uuid::Uuid::new_v4().to_string();
            let acquired = driver.acquire(&lock_key, &owner, self.lock_ttl).await?;
            if !acquired {
                return Err(SyathirError::Conflict(format!(
                    "Workflow '{workflow_id}' is currently locked by another worker"
                )));
            }
            let (lock_lost_tx, lock_lost_rx) = tokio::sync::watch::channel(false);
            let hb_driver = driver.clone();
            let hb_key = lock_key.clone();
            let hb_owner = owner.clone();
            let hb_ttl = self.lock_ttl;
            let hb_interval = (self.lock_ttl / 3).max(std::time::Duration::from_millis(20));
            let hb_wf_id = workflow_id.to_string();
            let renewal = tokio::spawn(async move {
                loop {
                    tokio::time::sleep(hb_interval).await;
                    match hb_driver.extend(&hb_key, &hb_owner, hb_ttl).await {
                        Ok(true) => {}
                        Ok(false) => {
                            tracing::error!(
                                workflow_id = %hb_wf_id,
                                "Workflow distributed lock lost or expired during execution"
                            );
                            let _ = lock_lost_tx.send(true);
                            break;
                        }
                        Err(err) => {
                            tracing::error!(
                                workflow_id = %hb_wf_id,
                                error = %err,
                                "Failed to renew workflow distributed lock"
                            );
                            let _ = lock_lost_tx.send(true);
                            break;
                        }
                    }
                }
            });
            (
                Some(DistributedLockGuard {
                    driver: driver.clone(),
                    key: lock_key,
                    owner,
                    renewal: Some(renewal),
                    released: false,
                }),
                Some(lock_lost_rx),
            )
        } else {
            (None, None)
        };

        let result = async {
            let existing = self.store.load(workflow_id).await?;
            if let Some(ref st) = existing {
                if st.status == WorkflowStatus::Completed {
                    if let Some(ref out) = st.output {
                        let decoded: T = serde_json::from_value(out.clone()).map_err(|e| {
                            SyathirError::Internal(format!("Workflow output decode failed: {e}"))
                        })?;
                        return Ok(WorkflowOutcome::Completed(decoded));
                    }
                }
                if let WorkflowStatus::Failed(ref reason) = st.status {
                    return Err(SyathirError::Internal(reason.clone()));
                }
            }

            let initial = existing
                .unwrap_or_else(|| WorkflowState::with_version(workflow_id, workflow_name, version));
            self.store.save(&initial).await?;
            let ctx = WorkflowContext {
                store: self.store.clone(),
                state: Arc::new(RwLock::new(initial)),
                compensations: Arc::new(tokio::sync::Mutex::new(Vec::new())),
            };

            enum RunOutcome<T> {
                Finished(Result<WorkflowOutcome<T>>),
                LockLost,
            }

            let run_fut = async { f(ctx.clone()).await };
            let run_outcome = tokio::select! {
                res = crate::retry::CatchUnwindFuture(std::pin::pin!(run_fut)) => match res {
                    Ok(inner) => RunOutcome::Finished(inner),
                    Err(panic_payload) => {
                        let msg = crate::retry::format_panic_payload(
                            &*panic_payload,
                            &format!("Workflow '{workflow_id}'"),
                        );
                        RunOutcome::Finished(Err(SyathirError::Internal(msg)))
                    }
                },
                _ = async {
                    match lock_lost_rx.as_mut() {
                        Some(rx) => {
                            let lost_signaled = rx.wait_for(|&lost| lost).await.is_ok();
                            if !lost_signaled && !*rx.borrow() {
                                std::future::pending::<()>().await;
                            }
                        }
                        None => std::future::pending::<()>().await,
                    }
                } => RunOutcome::LockLost,
            };

            match run_outcome {
                RunOutcome::LockLost => Err(SyathirError::Conflict(format!(
                    "Workflow '{workflow_id}' lost distributed lock during execution"
                ))),
                RunOutcome::Finished(Ok(WorkflowOutcome::Completed(out))) => {
                    let encoded = serde_json::to_value(&out).map_err(|e| {
                        SyathirError::Internal(format!("Workflow output encode failed: {e}"))
                    })?;
                    let snapshot = {
                        let mut st = ctx.state.write().await;
                        st.status = WorkflowStatus::Completed;
                        st.output = Some(encoded);
                        st.clone()
                    };
                    self.store.save(&snapshot).await?;
                    Ok(WorkflowOutcome::Completed(out))
                }
                RunOutcome::Finished(Ok(WorkflowOutcome::Suspended {
                    workflow_id,
                    signal,
                })) => {
                    let snapshot = {
                        let mut st = ctx.state.write().await;
                        if !matches!(
                            &st.status,
                            WorkflowStatus::WaitingSignalWithDeadline { signal: s, .. } if s == &signal
                        ) {
                            st.status = WorkflowStatus::WaitingSignal(signal.clone());
                        }
                        st.clone()
                    };
                    self.store.save(&snapshot).await?;
                    Ok(WorkflowOutcome::Suspended {
                        workflow_id,
                        signal,
                    })
                }
                RunOutcome::Finished(Err(err)) => {
                    let mut hooks = {
                        let mut guard = ctx.compensations.lock().await;
                        std::mem::take(&mut *guard)
                    };
                    hooks.reverse();
                    for (step_name, comp) in hooks {
                        match crate::retry::CatchUnwindFuture(std::pin::pin!(async { comp().await })).await {
                            Ok(Ok(())) => {}
                            Ok(Err(ce)) => {
                                tracing::error!(step = %step_name, error = %ce, "Workflow saga compensation failed");
                            }
                            Err(panic_payload) => {
                                let msg = crate::retry::format_panic_payload(
                                    &*panic_payload,
                                    &format!("Workflow saga compensation '{step_name}'"),
                                );
                                tracing::error!(step = %step_name, error = %msg, "Workflow saga compensation panicked");
                            }
                        }
                    }
                    let snapshot = {
                        let mut st = ctx.state.write().await;
                        st.status = WorkflowStatus::Failed(err.to_string());
                        st.clone()
                    };
                    if let Err(save_err) = self.store.save(&snapshot).await {
                        tracing::error!(
                            workflow_id = %snapshot.id,
                            error = %save_err,
                            "Failed to persist failed workflow snapshot"
                        );
                    }
                    Err(err)
                }
            }
        }
        .await;

        if let Some(guard) = dist_guard {
            guard.release().await;
        }
        result
    }
}

struct RunLockCleaner {
    map: Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
    id: String,
}

impl Drop for RunLockCleaner {
    fn drop(&mut self) {
        if let Ok(mut map) = self.map.try_lock() {
            if map
                .get(&self.id)
                .is_some_and(|entry| Arc::strong_count(entry) <= 1)
            {
                map.remove(&self.id);
            }
        } else if let Ok(handle) = tokio::runtime::Handle::try_current() {
            let map = self.map.clone();
            let id = self.id.clone();
            handle.spawn(async move {
                let mut guard = map.lock().await;
                if guard
                    .get(&id)
                    .is_some_and(|entry| Arc::strong_count(entry) <= 1)
                {
                    guard.remove(&id);
                }
            });
        }
    }
}

struct DistributedLockGuard {
    driver: Arc<dyn WorkflowLockDriver>,
    key: String,
    owner: String,
    renewal: Option<tokio::task::JoinHandle<()>>,
    released: bool,
}

impl DistributedLockGuard {
    async fn release(mut self) {
        if let Some(handle) = self.renewal.take() {
            handle.abort();
            let _ = handle.await;
        }
        // Only mark released after the driver call completes so that a
        // cancellation mid-release still lets `Drop` schedule cleanup.
        if let Err(err) = self.driver.release(&self.key, &self.owner).await {
            tracing::warn!(
                lock_key = %self.key,
                error = %err,
                "Failed to release distributed workflow lock"
            );
        }
        self.released = true;
    }
}

impl Drop for DistributedLockGuard {
    fn drop(&mut self) {
        if let Some(handle) = self.renewal.take() {
            handle.abort();
        }
        if !self.released {
            if let Ok(handle) = tokio::runtime::Handle::try_current() {
                let driver = self.driver.clone();
                let key = self.key.clone();
                let owner = self.owner.clone();
                handle.spawn(async move {
                    let _ = driver.release(&key, &owner).await;
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn workflow_runner_memoizes_completed_steps_and_compensates_in_reverse() {
        let store = Arc::new(MemoryWorkflowStore::new());
        let runner = WorkflowRunner::new(store.clone());

        let step1_runs = Arc::new(AtomicUsize::new(0));
        let comp_log = Arc::new(tokio::sync::Mutex::new(Vec::<String>::new()));

        let s1 = step1_runs.clone();
        let c1 = comp_log.clone();
        let c2 = comp_log.clone();

        let outcome = runner
            .run("wf-saga-1", "checkout", move |ctx| {
                let s1 = s1.clone();
                let c1 = c1.clone();
                let c2 = c2.clone();
                async move {
                    let reserved: String = ctx
                        .step_with_compensation(
                            "reserve_stock",
                            || {
                                let s1 = s1.clone();
                                async move {
                                    s1.fetch_add(1, Ordering::SeqCst);
                                    Ok("res-1".to_string())
                                }
                            },
                            move || {
                                let c1 = c1.clone();
                                async move {
                                    c1.lock().await.push("undo_stock".into());
                                    Ok(())
                                }
                            },
                        )
                        .await?;
                    assert_eq!(reserved, "res-1");

                    ctx.step_with_compensation(
                        "charge_card",
                        || async { Ok("chg-1".to_string()) },
                        move || {
                            let c2 = c2.clone();
                            async move {
                                c2.lock().await.push("undo_card".into());
                                Ok(())
                            }
                        },
                    )
                    .await?;

                    Err::<WorkflowOutcome<()>, _>(SyathirError::Internal("shipping failed".into()))
                }
            })
            .await;

        assert!(outcome.is_err());
        assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
        assert_eq!(
            *comp_log.lock().await,
            vec!["undo_card".to_string(), "undo_stock".to_string()]
        );
    }
}
