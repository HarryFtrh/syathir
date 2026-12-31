use std::collections::HashMap;
use std::sync::Arc;

use async_trait::async_trait;
use serde_json::Value;
use syathir_core::Result;
#[cfg(feature = "database-queue")]
use syathir_core::SyathirError;
use tokio::sync::RwLock;

use super::{WorkflowState, WorkflowStatus};

/// Trait defining `WorkflowStore` behavior for store.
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

/// Storage or driver implementation `MemoryWorkflowStore` for store.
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
        const MAX_MEMORY_WORKFLOW_STATES: usize = 50_000;
        let mut guard = self.states.write().await;
        if !guard.contains_key(&state.id) && guard.len() >= MAX_MEMORY_WORKFLOW_STATES {
            let evict_id = guard
                .iter()
                .find(|(_, s)| {
                    matches!(
                        s.status,
                        WorkflowStatus::Completed | WorkflowStatus::Failed(_)
                    )
                })
                .map(|(k, _)| k.clone())
                .or_else(|| guard.keys().next().cloned());
            if let Some(k) = evict_id {
                guard.remove(&k);
            }
        }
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
                    merged.output.clone_from(&existing.output);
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

/// Storage or driver implementation `DatabaseWorkflowStore` for store.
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
        use syathir_orm::{ConnectionTrait, SqlExt};
        let backend = self.db.conn.get_database_backend();
        let raw_sql = format!("SELECT state_json FROM {} WHERE id = ?", self.table);
        let sql = syathir_orm::rewrite_placeholders(backend, &raw_sql);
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

        let lock_clause = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => " FOR UPDATE",
            DatabaseBackend::Sqlite => "",
        };
        let raw_select = format!(
            "SELECT state_json FROM {} WHERE id = ?{lock_clause}",
            self.table
        );
        let select_sql = syathir_orm::rewrite_placeholders(backend, &raw_select);
        let mut merged = state.clone();
        if let Some(row) = txn
            .query_one(Statement::from_sql_and_values(
                backend,
                select_sql.as_ref(),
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

        let lock_clause = match backend {
            DatabaseBackend::Postgres | DatabaseBackend::MySql => " FOR UPDATE",
            DatabaseBackend::Sqlite => "",
        };
        let raw_select = format!(
            "SELECT state_json FROM {} WHERE id = ?{lock_clause}",
            self.table
        );
        let select_sql = syathir_orm::rewrite_placeholders(backend, &raw_select);
        let row = txn
            .query_one(Statement::from_sql_and_values(
                backend,
                select_sql.as_ref(),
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
        let raw_update = format!(
            "UPDATE {} SET state_json = ?, updated_at = ? WHERE id = ?",
            self.table
        );
        let update_sql = syathir_orm::rewrite_placeholders(backend, &raw_update);
        txn.execute(Statement::from_sql_and_values(
            backend,
            update_sql.as_ref(),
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
