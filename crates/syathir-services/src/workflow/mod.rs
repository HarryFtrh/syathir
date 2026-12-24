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

type CompensationHook =
    Box<dyn FnOnce() -> std::pin::Pin<Box<dyn Future<Output = Result<()>> + Send>> + Send + Sync>;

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

    /// Delivers a signal payload to a workflow.
    ///
    /// Returns `Ok(false)` without mutating state when:
    /// - the workflow does not exist,
    /// - the workflow has already finished (`Completed` or `Failed`) or already timed out waiting for `signal`, or
    /// - a payload for `signal` already exists (**first-write-wins**: duplicate deliveries are ignored rather than silently overwriting the persisted signal).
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
                merged
                    .signals
                    .entry(sig_k.clone())
                    .or_insert_with(|| sig_v.clone());
            }
            if existing.status == WorkflowStatus::Completed
                && merged.status != WorkflowStatus::Completed
            {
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
        if matches!(
            state.status,
            WorkflowStatus::Completed | WorkflowStatus::Failed(_)
        ) {
            return Ok(false);
        }
        if matches!(&state.status, WorkflowStatus::TimedOut(s) if s == signal) {
            return Ok(false);
        }
        // First-write-wins: do not silently overwrite an already-recorded signal payload.
        if state.signals.contains_key(signal) {
            return Ok(false);
        }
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
        let txn =
            self.db.conn.begin().await.map_err(|e| {
                SyathirError::Database(format!("Workflow save tx begin failed: {e}"))
            })?;

        let select_sql = match backend {
            DatabaseBackend::Postgres => {
                format!(
                    "SELECT state_json FROM {} WHERE id = $1 FOR UPDATE",
                    self.table
                )
            }
            DatabaseBackend::MySql => {
                format!(
                    "SELECT state_json FROM {} WHERE id = ? FOR UPDATE",
                    self.table
                )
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
            let raw: String = match row.try_get("", "state_json") {
                Ok(v) => v,
                Err(e) => {
                    let _ = txn.rollback().await;
                    return Err(SyathirError::Database(format!(
                        "Workflow state read failed for '{}': {e}",
                        state.id
                    )));
                }
            };
            let existing: WorkflowState = match serde_json::from_str(&raw) {
                Ok(st) => st,
                Err(e) => {
                    let _ = txn.rollback().await;
                    return Err(SyathirError::Internal(format!(
                        "Workflow state decode failed for '{}': {e}",
                        state.id
                    )));
                }
            };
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
        let txn =
            self.db.conn.begin().await.map_err(|e| {
                SyathirError::Database(format!("Workflow signal tx begin failed: {e}"))
            })?;

        let select_sql = match backend {
            DatabaseBackend::Postgres => {
                format!(
                    "SELECT state_json FROM {} WHERE id = $1 FOR UPDATE",
                    self.table
                )
            }
            DatabaseBackend::MySql => {
                format!(
                    "SELECT state_json FROM {} WHERE id = ? FOR UPDATE",
                    self.table
                )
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
        let mut state: WorkflowState = match serde_json::from_str(&raw) {
            Ok(st) => st,
            Err(e) => {
                let _ = txn.rollback().await;
                return Err(SyathirError::Internal(format!(
                    "Workflow state decode failed: {e}"
                )));
            }
        };

        if matches!(
            state.status,
            WorkflowStatus::Completed | WorkflowStatus::Failed(_)
        ) {
            let _ = txn.rollback().await;
            return Ok(false);
        }
        if matches!(&state.status, WorkflowStatus::TimedOut(s) if s == signal) {
            let _ = txn.rollback().await;
            return Ok(false);
        }
        // First-write-wins: do not silently overwrite an already-recorded signal payload.
        if state.signals.contains_key(signal) {
            let _ = txn.rollback().await;
            return Ok(false);
        }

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
        txn.commit().await.map_err(|e| {
            SyathirError::Database(format!("Workflow signal tx commit failed: {e}"))
        })?;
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

/// Pluggable distributed lock for [`WorkflowRunner`] so multi-pod deployments
/// never execute the same `workflow_id` concurrently across nodes.
#[async_trait]
pub trait WorkflowLockDriver: Send + Sync {
    async fn acquire(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool>;

    /// Extends an active lock lease only if the stored owner token matches `owner`.
    ///
    /// Returns `Ok(true)` if extended or `Ok(false)` if the lock expired or was reclaimed.
    async fn extend(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool> {
        let _ = (key, owner, ttl);
        Ok(true)
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()>;
}

#[cfg(feature = "cache")]
pub struct CacheWorkflowLock {
    cache: crate::cache::Cache,
}

#[cfg(feature = "cache")]
impl CacheWorkflowLock {
    pub fn new(cache: crate::cache::Cache) -> Self {
        Self { cache }
    }
}

#[cfg(feature = "cache")]
#[async_trait]
impl WorkflowLockDriver for CacheWorkflowLock {
    async fn acquire(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().add(&full_key, owner, ttl).await
    }

    async fn extend(&self, key: &str, owner: &str, ttl: std::time::Duration) -> Result<bool> {
        let full_key = self.cache.prefixed_key(key);
        self.cache.driver().extend_lock(&full_key, owner, ttl).await
    }

    async fn release(&self, key: &str, owner: &str) -> Result<()> {
        let full_key = self.cache.prefixed_key(key);
        let _ = self.cache.driver().release_lock(&full_key, owner).await?;
        Ok(())
    }
}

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

                        let Some(approval) = ctx.wait_for_signal::<Value>("cfo_approved").await?
                        else {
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
                Ok(WorkflowOutcome::Completed(format!(
                    "{code}:{}",
                    sig["by"].as_str().unwrap_or("")
                )))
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
        assert!(runner2
            .signal("wf-db-1", "approved", json!({ "by": "DIRECTOR" }))
            .await
            .unwrap());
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
                Ok(WorkflowOutcome::Completed(format!(
                    "{code}:{}",
                    sig["by"].as_str().unwrap_or("")
                )))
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
                    SignalWaitResult::Received(_) => {
                        Ok(WorkflowOutcome::Completed("approved".to_string()))
                    }
                    SignalWaitResult::Pending => Ok(ctx.suspended("mgr_ok").await),
                    SignalWaitResult::TimedOut => {
                        Ok(WorkflowOutcome::Completed("auto_expired".to_string()))
                    }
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
                    SignalWaitResult::Received(_) => {
                        Ok(WorkflowOutcome::Completed("approved".to_string()))
                    }
                    SignalWaitResult::Pending => Ok(ctx.suspended("mgr_ok").await),
                    SignalWaitResult::TimedOut => {
                        Ok(WorkflowOutcome::Completed("auto_expired".to_string()))
                    }
                }
            })
            .await
            .unwrap();
        assert_eq!(out2, WorkflowOutcome::Completed("auto_expired".to_string()));
    }

    #[tokio::test]
    async fn workflow_lock_renews_lease_and_awaits_fenced_release() {
        #[derive(Clone, Default)]
        struct TrackingLock {
            holder: Arc<tokio::sync::Mutex<Option<(String, String)>>>,
            extends: Arc<AtomicUsize>,
            releases: Arc<AtomicUsize>,
            rejected_mismatched_release: Arc<AtomicUsize>,
        }
        #[async_trait]
        impl WorkflowLockDriver for TrackingLock {
            async fn acquire(
                &self,
                key: &str,
                owner: &str,
                _ttl: std::time::Duration,
            ) -> Result<bool> {
                let mut h = self.holder.lock().await;
                if h.is_some() {
                    return Ok(false);
                }
                *h = Some((key.to_string(), owner.to_string()));
                Ok(true)
            }
            async fn extend(
                &self,
                key: &str,
                owner: &str,
                _ttl: std::time::Duration,
            ) -> Result<bool> {
                let h = self.holder.lock().await;
                if h.as_ref().is_some_and(|(k, o)| k == key && o == owner) {
                    self.extends.fetch_add(1, Ordering::SeqCst);
                    Ok(true)
                } else {
                    Ok(false)
                }
            }
            async fn release(&self, key: &str, owner: &str) -> Result<()> {
                let mut h = self.holder.lock().await;
                if h.as_ref().is_some_and(|(k, o)| k == key && o == owner) {
                    *h = None;
                    self.releases.fetch_add(1, Ordering::SeqCst);
                } else if h.is_some() {
                    self.rejected_mismatched_release
                        .fetch_add(1, Ordering::SeqCst);
                }
                Ok(())
            }
        }

        let lock = TrackingLock::default();
        let runner = WorkflowRunner::memory()
            .with_lock(Arc::new(lock.clone()))
            .with_lock_ttl(std::time::Duration::from_secs(1));

        let out: WorkflowOutcome<String> = runner
            .run("wf-lock-1", "long_job", |_ctx| async move {
                // Sleep past one heartbeat interval (~333ms) so extend runs at least once.
                tokio::time::sleep(std::time::Duration::from_millis(450)).await;
                Ok(WorkflowOutcome::Completed("ok".to_string()))
            })
            .await
            .unwrap();
        assert_eq!(out, WorkflowOutcome::Completed("ok".to_string()));
        assert!(lock.extends.load(Ordering::SeqCst) >= 1);
        // Explicit release must have completed before `run` returned.
        assert_eq!(lock.releases.load(Ordering::SeqCst), 1);
        assert!(lock.holder.lock().await.is_none());

        // Mismatched token must never release an active holder's lock.
        assert!(lock
            .acquire("k", "tok-a", std::time::Duration::from_secs(10))
            .await
            .unwrap());
        assert!(!lock
            .extend("k", "tok-b", std::time::Duration::from_secs(10))
            .await
            .unwrap());
        lock.release("k", "tok-b").await.unwrap();
        assert_eq!(lock.rejected_mismatched_release.load(Ordering::SeqCst), 1);
        assert!(lock.holder.lock().await.is_some());
    }

    #[tokio::test]
    async fn workflow_rejects_finished_and_duplicate_signals_and_compensates_on_panic() {
        let runner = WorkflowRunner::memory();

        // Duplicate signal is ignored (first-write-wins).
        let _ = runner
            .run("wf-sig-once", "approval", |ctx| async move {
                let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                    return Ok(ctx.suspended("approved").await);
                };
                Ok(WorkflowOutcome::Completed(sig))
            })
            .await
            .unwrap();
        assert!(runner
            .signal("wf-sig-once", "approved", json!({ "by": "first" }))
            .await
            .unwrap());
        assert!(!runner
            .signal("wf-sig-once", "approved", json!({ "by": "second" }))
            .await
            .unwrap());
        let done = runner
            .run("wf-sig-once", "approval", |ctx| async move {
                let Some(sig) = ctx.wait_for_signal::<Value>("approved").await? else {
                    return Ok(ctx.suspended("approved").await);
                };
                Ok(WorkflowOutcome::Completed(sig))
            })
            .await
            .unwrap();
        assert_eq!(done, WorkflowOutcome::Completed(json!({ "by": "first" })));

        // Signal to Completed workflow is rejected.
        assert!(!runner
            .signal("wf-sig-once", "late_signal", json!({ "x": 1 }))
            .await
            .unwrap());

        // Panic in a step still runs previously registered compensations and marks Failed.
        let compensated = Arc::new(tokio::sync::Mutex::new(Vec::<&'static str>::new()));
        let c1 = compensated.clone();
        let c2 = compensated.clone();
        let err: SyathirError = runner
            .run::<(), _, _>("wf-panic-saga", "checkout", |ctx| async move {
                ctx.step_with_compensation(
                    "step_one",
                    || async { Ok(()) },
                    move || async move {
                        c1.lock().await.push("undo_one");
                        Ok(())
                    },
                )
                .await?;
                ctx.step_with_compensation(
                    "step_two",
                    || async { Ok(()) },
                    move || async move {
                        c2.lock().await.push("undo_two");
                        panic!("compensation panic should not skip undo_one");
                    },
                )
                .await?;
                ctx.step::<(), _, _>("step_boom", || async {
                    panic!("step exploded");
                })
                .await?;
                Ok(WorkflowOutcome::Completed(()))
            })
            .await
            .unwrap_err();
        assert!(err.to_string().contains("panicked"));
        assert_eq!(*compensated.lock().await, vec!["undo_two", "undo_one"]);
        assert!(matches!(
            runner.state("wf-panic-saga").await.unwrap().unwrap().status,
            WorkflowStatus::Failed(_)
        ));
        // Signal to Failed workflow is rejected.
        assert!(!runner
            .signal("wf-panic-saga", "retry", json!(true))
            .await
            .unwrap());
    }

    #[cfg(feature = "database-queue")]
    #[tokio::test]
    async fn database_workflow_save_decode_error_preserves_row_and_rejects_signals() {
        use syathir_orm::SqlExt;

        let db = syathir_orm::Db::sqlite("sqlite::memory:").await.unwrap();
        let store = DatabaseWorkflowStore::from_db(&db);
        store.ensure_table().await.unwrap();

        // Corrupt state_json must not be silently overwritten on save.
        db.exec(
            &format!(
                "INSERT INTO {DEFAULT_WORKFLOW_TABLE} (id, name, state_json, updated_at) VALUES (?, ?, ?, ?)"
            ),
            syathir_orm::params!["wf-corrupt", "broken", "{not-valid-json", 1i64],
        )
        .await
        .unwrap();

        let err = store
            .save(&WorkflowState::new("wf-corrupt", "broken"))
            .await
            .unwrap_err();
        assert!(err.to_string().contains("decode failed"));

        let preserved = db
            .query_str(
                &format!("SELECT state_json FROM {DEFAULT_WORKFLOW_TABLE} WHERE id = ?"),
                "state_json",
                syathir_orm::params!["wf-corrupt"],
            )
            .await
            .unwrap();
        assert_eq!(preserved.as_deref(), Some("{not-valid-json"));

        // Duplicate signal and finished-workflow signal are rejected in DB store.
        let mut st = WorkflowState::new("wf-db-sig", "approval");
        st.status = WorkflowStatus::WaitingSignal("approved".into());
        store.save(&st).await.unwrap();
        assert!(store
            .deliver_signal("wf-db-sig", "approved", json!({ "by": "alice" }))
            .await
            .unwrap());
        assert!(!store
            .deliver_signal("wf-db-sig", "approved", json!({ "by": "mallory" }))
            .await
            .unwrap());
        let loaded = store.load("wf-db-sig").await.unwrap().unwrap();
        assert_eq!(
            loaded.signals.get("approved"),
            Some(&json!({ "by": "alice" }))
        );

        st.status = WorkflowStatus::Completed;
        store.save(&st).await.unwrap();
        assert!(!store
            .deliver_signal("wf-db-sig", "after_done", json!(true))
            .await
            .unwrap());
    }
}
