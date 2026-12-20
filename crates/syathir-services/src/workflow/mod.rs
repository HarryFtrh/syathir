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

type CompensationHook = Box<
    dyn FnOnce() -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync,
>;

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
        let mut guard = self.states.write().await;
        let mut merged = state.clone();
        if let Some(existing) = guard.get(&state.id) {
            for (step_k, step_v) in &existing.completed_steps {
                merged
                    .completed_steps
                    .entry(step_k.clone())
                    .or_insert_with(|| step_v.clone());
            }
            for (sig_k, sig_v) in &existing.signals {
                merged.signals.entry(sig_k.clone()).or_insert_with(|| sig_v.clone());
            }
            if existing.status == WorkflowStatus::Completed && merged.status != WorkflowStatus::Completed {
                merged.status = WorkflowStatus::Completed;
                if merged.output.is_none() {
                    merged.output = existing.output.clone();
                }
            }
        }
        if let WorkflowStatus::WaitingSignal(s)
        | WorkflowStatus::WaitingSignalWithDeadline { signal: s, .. } = &merged.status
        {
            if merged.signals.contains_key(s) {
                merged.status = WorkflowStatus::Running;
            }
        }
        guard.insert(merged.id.clone(), merged);
        Ok(())
    }

    async fn deliver_signal(&self, id: &str, signal: &str, payload: Value) -> Result<bool> {
        let mut guard = self.states.write().await;
        let Some(state) = guard.get_mut(id) else {
            return Ok(false);
        };
        state.signals.insert(signal.to_string(), payload);
        if matches!(
            &state.status,
            WorkflowStatus::WaitingSignal(s) | WorkflowStatus::WaitingSignalWithDeadline { signal: s, .. }
                if s == signal
        ) {
            state.status = WorkflowStatus::Running;
        }
        Ok(true)
    }
}

#[cfg(feature = "database-queue")]
pub const DEFAULT_WORKFLOW_TABLE: &str = "syathir_workflows";

#[cfg(feature = "database-queue")]
#[derive(Clone)]
pub struct DatabaseWorkflowStore {
    db: syathir_orm::Db,
    table: String,
}

#[cfg(feature = "database-queue")]
impl DatabaseWorkflowStore {
    pub fn from_db(db: &syathir_orm::Db) -> Self {
        Self {
            db: db.clone(),
            table: DEFAULT_WORKFLOW_TABLE.to_string(),
        }
    }

    pub fn with_table(mut self, table: impl Into<String>) -> Result<Self> {
        let t = table.into();
        syathir_orm::validate_sql_ident(&t)
            .map_err(|e| SyathirError::Validation(format!("Invalid workflow table: {e}")))?;
        self.table = t;
        Ok(self)
    }

    pub async fn ensure_table(&self) -> Result<()> {
        use syathir_orm::SqlExt;
        let sql = format!(
            "CREATE TABLE IF NOT EXISTS {} (\
                id VARCHAR(191) PRIMARY KEY, \
                name VARCHAR(191) NOT NULL, \
                state_json TEXT NOT NULL, \
                updated_at BIGINT NOT NULL\
            )",
            self.table
        );
        self.db
            .exec(&sql, syathir_orm::params![])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }
}

#[cfg(feature = "database-queue")]
#[async_trait]
impl WorkflowStore for DatabaseWorkflowStore {
    async fn load(&self, id: &str) -> Result<Option<WorkflowState>> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, SqlExt};
        let p1 = if self.db.conn.get_database_backend() == DatabaseBackend::Postgres {
            "$1"
        } else {
            "?"
        };
        let sql = format!("SELECT state_json FROM {} WHERE id = {p1}", self.table);
        let raw = self
            .db
            .query_str(&sql, "state_json", syathir_orm::params![id.to_string()])
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        match raw {
            Some(json_str) => {
                let st: WorkflowState = serde_json::from_str(&json_str).map_err(|e| {
                    SyathirError::Internal(format!("Workflow state decode failed: {e}"))
                })?;
                Ok(Some(st))
            }
            None => Ok(None),
        }
    }

    async fn save(&self, state: &WorkflowState) -> Result<()> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
        let now_ms = syathir_core::current_timestamp_ms();
        let backend = self.db.conn.get_database_backend();
        let txn = self
            .db
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(format!("Workflow save tx begin failed: {e}")))?;

        let select_sql = match backend {
            DatabaseBackend::Postgres => {
                format!("SELECT state_json FROM {} WHERE id = $1 FOR UPDATE", self.table)
            }
            DatabaseBackend::MySql => {
                format!("SELECT state_json FROM {} WHERE id = ? FOR UPDATE", self.table)
            }
            DatabaseBackend::Sqlite => {
                format!("SELECT state_json FROM {} WHERE id = ?", self.table)
            }
        };
        let mut merged = state.clone();
        if let Some(row) = txn
            .query_one(Statement::from_sql_and_values(
                backend,
                &select_sql,
                [state.id.clone().into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?
        {
            if let Ok(raw) = row.try_get::<String>("", "state_json") {
                if let Ok(existing) = serde_json::from_str::<WorkflowState>(&raw) {
                    for (step_k, step_v) in existing.completed_steps {
                        merged.completed_steps.entry(step_k).or_insert(step_v);
                    }
                    for (sig_k, sig_v) in existing.signals {
                        merged.signals.entry(sig_k).or_insert(sig_v);
                    }
                    if existing.status == WorkflowStatus::Completed
                        && merged.status != WorkflowStatus::Completed
                    {
                        merged.status = WorkflowStatus::Completed;
                        if merged.output.is_none() {
                            merged.output = existing.output;
                        }
                    }
                }
            }
        }
        if let WorkflowStatus::WaitingSignal(s)
        | WorkflowStatus::WaitingSignalWithDeadline { signal: s, .. } = &merged.status
        {
            if merged.signals.contains_key(s) {
                merged.status = WorkflowStatus::Running;
            }
        }

        let encoded = serde_json::to_string(&merged)
            .map_err(|e| SyathirError::Internal(format!("Workflow state encode failed: {e}")))?;
        let sql = match backend {
            DatabaseBackend::Postgres => format!(
                "INSERT INTO {} (id, name, state_json, updated_at) VALUES ($1, $2, $3, $4) \
                 ON CONFLICT (id) DO UPDATE SET name = EXCLUDED.name, state_json = EXCLUDED.state_json, updated_at = EXCLUDED.updated_at",
                self.table
            ),
            DatabaseBackend::MySql => format!(
                "INSERT INTO {} (id, name, state_json, updated_at) VALUES (?, ?, ?, ?) \
                 ON DUPLICATE KEY UPDATE name = VALUES(name), state_json = VALUES(state_json), updated_at = VALUES(updated_at)",
                self.table
            ),
            DatabaseBackend::Sqlite => format!(
                "INSERT INTO {} (id, name, state_json, updated_at) VALUES (?, ?, ?, ?) \
                 ON CONFLICT (id) DO UPDATE SET name = excluded.name, state_json = excluded.state_json, updated_at = excluded.updated_at",
                self.table
            ),
        };
        txn.execute(Statement::from_sql_and_values(
            backend,
            &sql,
            [
                merged.id.clone().into(),
                merged.name.clone().into(),
                encoded.into(),
                now_ms.into(),
            ],
        ))
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        txn.commit()
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        Ok(())
    }

    async fn deliver_signal(&self, id: &str, signal: &str, payload: Value) -> Result<bool> {
        use syathir_orm::{ConnectionTrait, DatabaseBackend, Statement, TransactionTrait};
        let backend = self.db.conn.get_database_backend();
        let txn = self
            .db
            .conn
            .begin()
            .await
            .map_err(|e| SyathirError::Database(format!("Workflow signal tx begin failed: {e}")))?;

        let select_sql = match backend {
            DatabaseBackend::Postgres => {
                format!("SELECT state_json FROM {} WHERE id = $1 FOR UPDATE", self.table)
            }
            DatabaseBackend::MySql => {
                format!("SELECT state_json FROM {} WHERE id = ? FOR UPDATE", self.table)
            }
            DatabaseBackend::Sqlite => {
                format!("SELECT state_json FROM {} WHERE id = ?", self.table)
            }
        };
        let row = txn
            .query_one(Statement::from_sql_and_values(
                backend,
                &select_sql,
                [id.into()],
            ))
            .await
            .map_err(|e| SyathirError::Database(e.to_string()))?;

        let Some(row) = row else {
            let _ = txn.rollback().await;
            return Ok(false);
        };
        let raw: String = row
            .try_get("", "state_json")
            .map_err(|e| SyathirError::Database(e.to_string()))?;
        let mut state: WorkflowState = serde_json::from_str(&raw)
            .map_err(|e| SyathirError::Internal(format!("Workflow state decode failed: {e}")))?;

        state.signals.insert(signal.to_string(), payload);
        if matches!(
            &state.status,
            WorkflowStatus::WaitingSignal(s) | WorkflowStatus::WaitingSignalWithDeadline { signal: s, .. }
                if s == signal
        ) {
            state.status = WorkflowStatus::Running;
        }

        let encoded = serde_json::to_string(&state)
            .map_err(|e| SyathirError::Internal(format!("Workflow state encode failed: {e}")))?;
        let now_ms = syathir_core::current_timestamp_ms();
        let update_sql = match backend {
            DatabaseBackend::Postgres => format!(
                "UPDATE {} SET state_json = $1, updated_at = $2 WHERE id = $3",
                self.table
            ),
            _ => format!(
                "UPDATE {} SET state_json = ?, updated_at = ? WHERE id = ?",
                self.table
            ),
        };
        txn.execute(Statement::from_sql_and_values(
            backend,
            &update_sql,
            [encoded.into(), now_ms.into(), id.into()],
        ))
        .await
        .map_err(|e| SyathirError::Database(e.to_string()))?;
        txn.commit()
            .await
            .map_err(|e| SyathirError::Database(format!("Workflow signal tx commit failed: {e}")))?;
        Ok(true)
    }
}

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
            WorkflowStatus::WaitingSignalWithDeadline { signal: s, deadline_ms } if s == signal => {
                Some(*deadline_ms)
            }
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

#[derive(Clone)]
pub struct WorkflowRunner {
    store: Arc<dyn WorkflowStore>,
    active_runs: Arc<tokio::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>>,
}

impl WorkflowRunner {
    pub fn new(store: Arc<dyn WorkflowStore>) -> Self {
        Self {
            store,
            active_runs: Arc::new(tokio::sync::Mutex::new(HashMap::new())),
        }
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
        let _cleaner = RunLockCleaner {
            map: self.active_runs.clone(),
            id: workflow_id.to_string(),
        };
        let _run_guard = run_lock.lock_owned().await;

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
            Err(err) => {
                let mut hooks = {
                    let mut guard = ctx.compensations.lock().await;
                    std::mem::take(&mut *guard)
                };
                hooks.reverse();
                for (step_name, comp) in hooks {
                    if let Err(ce) = comp().await {
                        tracing::error!(step = %step_name, error = %ce, "Workflow saga compensation failed");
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

    #[cfg(feature = "database-queue")]
    #[tokio::test]
    async fn database_workflow_store_persists_across_runner_restarts() {
        let db = syathir_orm::Db::sqlite("sqlite::memory:").await.unwrap();
        let store = DatabaseWorkflowStore::from_db(&db);
        store.ensure_table().await.unwrap();

        let runner1 = WorkflowRunner::database(&db);
        let s1 = Arc::new(AtomicUsize::new(0));
        let s1_a = s1.clone();
        let first: WorkflowOutcome<String> = runner1
            .run("wf-db-1", "invoice_approval", |ctx| async move {
                let code: String = ctx
                    .step("prepare", || async move {
                        s1_a.fetch_add(1, Ordering::SeqCst);
                        Ok("INV-99".to_string())
                    })
                    .await?;
                let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                    return Ok(ctx.suspended("approved").await);
                };
                Ok(WorkflowOutcome::Completed(format!("{code}:{}", sig["by"].as_str().unwrap_or(""))))
            })
            .await
            .unwrap();
        assert_eq!(
            first,
            WorkflowOutcome::Suspended {
                workflow_id: "wf-db-1".into(),
                signal: "approved".into(),
            }
        );

        let runner2 = WorkflowRunner::database(&db);
        assert!(runner2.signal("wf-db-1", "approved", json!({ "by": "DIRECTOR" })).await.unwrap());
        let s1_b = s1.clone();
        let second: WorkflowOutcome<String> = runner2
            .run("wf-db-1", "invoice_approval", |ctx| async move {
                let code: String = ctx
                    .step("prepare", || async move {
                        s1_b.fetch_add(1, Ordering::SeqCst);
                        Ok("INV-99".to_string())
                    })
                    .await?;
                let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                    return Ok(ctx.suspended("approved").await);
                };
                Ok(WorkflowOutcome::Completed(format!("{code}:{}", sig["by"].as_str().unwrap_or(""))))
            })
            .await
            .unwrap();
        assert_eq!(second, WorkflowOutcome::Completed("INV-99:DIRECTOR".into()));
        assert_eq!(s1.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn saga_compensation_runs_in_reverse_order_and_signal_timeout_expires() {
        let runner = WorkflowRunner::memory();
        let order = Arc::new(tokio::sync::Mutex::new(Vec::<&'static str>::new()));

        let res: Result<WorkflowOutcome<()>> = runner
            .run("saga-1", "order_checkout", |ctx| {
                let order = order.clone();
                async move {
                    let o1 = order.clone();
                    ctx.step_with_compensation(
                        "reserve_stock",
                        || async move { Ok(()) },
                        move || async move {
                            o1.lock().await.push("release_stock");
                            Ok(())
                        },
                    )
                    .await?;

                    let o2 = order.clone();
                    ctx.step_with_compensation(
                        "hold_credit",
                        || async move { Ok(()) },
                        move || async move {
                            o2.lock().await.push("refund_credit");
                            Ok(())
                        },
                    )
                    .await?;

                    Err(SyathirError::Internal("shipping gateway down".into()))
                }
            })
            .await;

        assert!(res.is_err());
        assert_eq!(*order.lock().await, vec!["refund_credit", "release_stock"]);

        let out1: WorkflowOutcome<String> = runner
            .run("wf-timeout-1", "approval_timeout", |ctx| async move {
                match ctx
                    .wait_for_signal_with_timeout::<Value>(
                        "mgr_ok",
                        std::time::Duration::from_millis(10),
                    )
                    .await?
                {
                    SignalWaitResult::Received(_) => Ok(WorkflowOutcome::Completed("approved".to_string())),
                    SignalWaitResult::Pending => Ok(ctx.suspended("mgr_ok").await),
                    SignalWaitResult::TimedOut => Ok(WorkflowOutcome::Completed("auto_expired".to_string())),
                }
            })
            .await
            .unwrap();
        assert!(matches!(out1, WorkflowOutcome::Suspended { .. }));

        tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        let out2: WorkflowOutcome<String> = runner
            .run("wf-timeout-1", "approval_timeout", |ctx| async move {
                match ctx
                    .wait_for_signal_with_timeout::<Value>(
                        "mgr_ok",
                        std::time::Duration::from_millis(10),
                    )
                    .await?
                {
                    SignalWaitResult::Received(_) => Ok(WorkflowOutcome::Completed("approved".to_string())),
                    SignalWaitResult::Pending => Ok(ctx.suspended("mgr_ok").await),
                    SignalWaitResult::TimedOut => Ok(WorkflowOutcome::Completed("auto_expired".to_string())),
                }
            })
            .await
            .unwrap();
        assert_eq!(out2, WorkflowOutcome::Completed("auto_expired".to_string()));
    }
}
