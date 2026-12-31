use std::collections::HashMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod locks;
mod runner;
mod store;

#[cfg(test)]
mod tests;

#[cfg(feature = "cache")]
pub use locks::CacheWorkflowLock;
pub use locks::{DistributedWorkflowLock, WorkflowLockDriver};
pub use runner::{WorkflowContext, WorkflowRunner};
#[cfg(feature = "database-queue")]
pub use store::{DatabaseWorkflowStore, DEFAULT_WORKFLOW_TABLE};
pub use store::{MemoryWorkflowStore, WorkflowStore};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum WorkflowStatus {
    Running,
    WaitingSignal(String),
    WaitingSignalWithDeadline { signal: String, deadline_ms: i64 },
    TimedOut(String),
    Completed,
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SignalWaitResult<T> {
    Received(T),
    Pending,
    TimedOut,
}

fn default_workflow_version() -> u32 {
    1
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct WorkflowState {
    pub id: String,
    pub name: String,
    #[serde(default = "default_workflow_version")]
    pub version: u32,
    pub status: WorkflowStatus,
    pub completed_steps: HashMap<String, Value>,
    pub signals: HashMap<String, Value>,
    pub output: Option<Value>,
}

impl WorkflowState {
    pub fn new(id: impl Into<String>, name: impl Into<String>) -> Self {
        Self::with_version(id, name, 1)
    }

    pub fn with_version(id: impl Into<String>, name: impl Into<String>, version: u32) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            version: version.max(1),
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
