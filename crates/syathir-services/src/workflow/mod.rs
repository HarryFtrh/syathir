use std::collections::HashMap;
use std::future::Future;
use std::sync::Arc;

use async_trait::async_trait;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use syathir_core::{Result, SyathirError};
use tokio::sync::RwLock;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkflowStatus {
    Running,
    WaitingSignal(String),
    Completed,
    Failed(String),
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowState {
    pub id: String,
    pub name: String,
    pub status: WorkflowStatus,
    pub completed_steps: HashMap<String, Value>,
    pub signals: HashMap<String, Value>,
    pub output: Option<Value>,
}

impl WorkflowState {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            status: WorkflowStatus::Running,
            completed_steps: HashMap::new(),
            signals: HashMap::new(),
            output: None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorkflowOutcome<T> {
    Completed(T),
    Suspended { workflow_id: String, signal: String },
}

#[async_trait]
pub trait WorkflowStore: Send + Sync {
    async fn load(&self, id: &str) -> Result<Option<WorkflowState>>;
    async fn save(&self, state: &WorkflowState) -> Result<()>;
    async fn deliver_signal(&self, id: &str, signal: &str, payload: Value) -> Result<bool>;
}

#[derive(Clone, Default)]
pub struct MemoryWorkflowStore {
    states: Arc<RwLock<HashMap<String, WorkflowState>>>,
}

impl MemoryWorkflowStore {
    pub fn new() -> Self {
        Self::default()
    }
}

#[async_trait]
impl WorkflowStore for MemoryWorkflowStore {
    async fn load(&self, id: &str) -> Result<Option<WorkflowState>> {
        Ok(self.states.read().await.get(id).cloned())
    }

    async fn save(&self, state: &WorkflowState) -> Result<()> {
        self.states
            .write()
            .await
            .insert(state.id.clone(), state.clone());
        Ok(())
    }

    async fn deliver_signal(&self, id: &str, signal: &str, payload: Value) -> Result<bool> {
        let mut guard = self.states.write().await;
        let Some(state) = guard.get_mut(id) else {
            return Ok(false);
        };
        state.signals.insert(signal.to_string(), payload);
        if matches!(&state.status, WorkflowStatus::WaitingSignal(s) if s == signal) {
            state.status = WorkflowStatus::Running;
        }
        Ok(true)
    }
}

#[derive(Clone)]
pub struct WorkflowContext {
    store: Arc<dyn WorkflowStore>,
    state: Arc<RwLock<WorkflowState>>,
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
        if let Some(cached) = self.state.read().await.completed_steps.get(step_name).cloned() {
            return serde_json::from_value(cached).map_err(|e| {
                SyathirError::Internal(format!(
                    "Workflow step '{step_name}' decode failed: {e}"
                ))
            });
        }

        let value = f().await?;
        let encoded = serde_json::to_value(&value).map_err(|e| {
            SyathirError::Internal(format!(
                "Workflow step '{step_name}' encode failed: {e}"
            ))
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

    pub async fn wait_for_signal<T: DeserializeOwned>(&self, signal: &str) -> Result<Option<T>> {
        if let Some(payload) = self.state.read().await.signals.get(signal).cloned() {
            let decoded: T = serde_json::from_value(payload).map_err(|e| {
                SyathirError::Validation(format!(
                    "Workflow signal '{signal}' payload decode failed: {e}"
                ))
            })?;
            return Ok(Some(decoded));
        }

        let snapshot = {
            let mut st = self.state.write().await;
            st.status = WorkflowStatus::WaitingSignal(signal.to_string());
            st.clone()
        };
        self.store.save(&snapshot).await?;
        Ok(None)
    }

    pub async fn suspended<T>(&self, signal: impl Into<String>) -> WorkflowOutcome<T> {
        WorkflowOutcome::Suspended {
            workflow_id: self.id().await,
            signal: signal.into(),
        }
    }
}

#[derive(Clone)]
pub struct WorkflowRunner {
    store: Arc<dyn WorkflowStore>,
}

impl WorkflowRunner {
    pub fn new(store: Arc<dyn WorkflowStore>) -> Self {
        Self { store }
    }

    pub fn memory() -> Self {
        Self::new(Arc::new(MemoryWorkflowStore::new()))
    }

    pub async fn state(&self, id: &str) -> Result<Option<WorkflowState>> {
        self.store.load(id).await
    }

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
        }

        let initial = existing.unwrap_or_else(|| WorkflowState::new(workflow_id, workflow_name));
        self.store.save(&initial).await?;
        let ctx = WorkflowContext {
            store: self.store.clone(),
            state: Arc::new(RwLock::new(initial)),
        };

        match f(ctx.clone()).await {
            Ok(WorkflowOutcome::Completed(out)) => {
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
            Ok(WorkflowOutcome::Suspended {
                workflow_id,
                signal,
            }) => {
                let snapshot = {
                    let mut st = ctx.state.write().await;
                    st.status = WorkflowStatus::WaitingSignal(signal.clone());
                    st.clone()
                };
                self.store.save(&snapshot).await?;
                Ok(WorkflowOutcome::Suspended {
                    workflow_id,
                    signal,
                })
            }
            Err(err) => {
                let snapshot = {
                    let mut st = ctx.state.write().await;
                    st.status = WorkflowStatus::Failed(err.to_string());
                    st.clone()
                };
                let _ = self.store.save(&snapshot).await;
                Err(err)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[tokio::test]
    async fn durable_workflow_suspends_and_resumes_without_rerunning_completed_steps() {
        let runner = WorkflowRunner::memory();
        let step1_runs = Arc::new(AtomicUsize::new(0));
        let step2_runs = Arc::new(AtomicUsize::new(0));

        let run_po = |s1: Arc<AtomicUsize>, s2: Arc<AtomicUsize>, runner: WorkflowRunner| async move {
            runner
                .run("po-101", "purchase_approval", |ctx| {
                    let s1 = s1.clone();
                    let s2 = s2.clone();
                    async move {
                        let draft_id: String = ctx
                            .step("create_draft", || async move {
                                s1.fetch_add(1, Ordering::SeqCst);
                                Ok("DRAFT-101".to_string())
                            })
                            .await?;

                        let Some(approval) = ctx.wait_for_signal::<Value>("cfo_approved").await? else {
                            return Ok(ctx.suspended("cfo_approved").await);
                        };

                        let approver = approval["by"].as_str().unwrap_or("unknown").to_string();
                        let final_code: String = ctx
                            .step("issue_po", || async move {
                                s2.fetch_add(1, Ordering::SeqCst);
                                Ok(format!("{draft_id}:APPROVED_BY:{approver}"))
                            })
                            .await?;

                        Ok(WorkflowOutcome::Completed(final_code))
                    }
                })
                .await
        };

        let first = run_po(step1_runs.clone(), step2_runs.clone(), runner.clone())
            .await
            .unwrap();
        assert_eq!(
            first,
            WorkflowOutcome::Suspended {
                workflow_id: "po-101".to_string(),
                signal: "cfo_approved".to_string(),
            }
        );
        assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
        assert_eq!(step2_runs.load(Ordering::SeqCst), 0);

        assert!(runner
            .signal("po-101", "cfo_approved", json!({ "by": "CFO" }))
            .await
            .unwrap());

        let second = run_po(step1_runs.clone(), step2_runs.clone(), runner.clone())
            .await
            .unwrap();
        assert_eq!(
            second,
            WorkflowOutcome::Completed("DRAFT-101:APPROVED_BY:CFO".to_string())
        );
        assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
        assert_eq!(step2_runs.load(Ordering::SeqCst), 1);

        let third = run_po(step1_runs.clone(), step2_runs.clone(), runner.clone())
            .await
            .unwrap();
        assert_eq!(
            third,
            WorkflowOutcome::Completed("DRAFT-101:APPROVED_BY:CFO".to_string())
        );
        assert_eq!(step1_runs.load(Ordering::SeqCst), 1);
        assert_eq!(step2_runs.load(Ordering::SeqCst), 1);
    }
}
