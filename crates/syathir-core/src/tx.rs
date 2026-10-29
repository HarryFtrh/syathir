//! Transaction Context and Propagation primitives for Modular Monoliths.
//!
//! Enables transparent, zero-cost transaction propagation across in-process
//! service contracts without polluting domain method signatures.
//! Supports standard enterprise propagation policies: `Required`, `RequiresNew`, `Supports`, `Mandatory`.

use std::any::{Any, TypeId};
use std::collections::HashMap;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::Arc;
use tokio::sync::RwLock;
use uuid::Uuid;

use crate::{Result, SyathirError};

tokio::task_local! {
    static CURRENT_TX_CONTEXT: Arc<TransactionContext>;
}

/// Transaction lifecycle status.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum TransactionStatus {
    Active = 0,
    Committed = 1,
    RolledBack = 2,
}

impl From<u8> for TransactionStatus {
    fn from(val: u8) -> Self {
        match val {
            1 => Self::Committed,
            2 => Self::RolledBack,
            _ => Self::Active,
        }
    }
}

/// Propagation policy governing how transactions boundary across modular contract boundaries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Propagation {
    /// Support a current transaction, create a new one if none exists (default).
    #[default]
    Required,
    /// Create a new transaction, suspending the current transaction if one exists.
    RequiresNew,
    /// Support a current transaction, execute non-transactionally if none exists.
    Supports,
    /// Support a current transaction, throw an exception if none exists.
    Mandatory,
}

/// Context token carrying a distributed in-process transaction across modular boundaries.
#[derive(Clone)]
pub struct TransactionContext {
    id: String,
    status: Arc<AtomicU8>,
    attachments: Arc<RwLock<HashMap<TypeId, Box<dyn Any + Send + Sync>>>>,
}

impl Default for TransactionContext {
    fn default() -> Self {
        Self::new()
    }
}

impl TransactionContext {
    /// Create a new active transaction context with a random UUID.
    pub fn new() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            status: Arc::new(AtomicU8::new(TransactionStatus::Active as u8)),
            attachments: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    /// Unique transaction identifier.
    pub fn id(&self) -> &str {
        &self.id
    }

    /// Current transaction lifecycle status.
    pub fn status(&self) -> TransactionStatus {
        self.status.load(Ordering::SeqCst).into()
    }

    /// Whether the transaction is currently open and active.
    pub fn is_active(&self) -> bool {
        self.status() == TransactionStatus::Active
    }

    /// Mark the transaction as committed.
    pub fn mark_committed(&self) {
        self.status
            .store(TransactionStatus::Committed as u8, Ordering::SeqCst);
    }

    /// Mark the transaction as rolled back.
    pub fn mark_rolled_back(&self) {
        self.status
            .store(TransactionStatus::RolledBack as u8, Ordering::SeqCst);
    }

    /// Attach a driver-specific resource handle (e.g. `DatabaseTransaction`) to this transaction context.
    pub async fn set_attachment<T: Send + Sync + 'static>(&self, val: T) {
        self.attachments
            .write()
            .await
            .insert(TypeId::of::<T>(), Box::new(val));
    }

    /// Retrieve a reference to a driver-specific resource handle attached to this transaction context.
    pub async fn has_attachment<T: 'static>(&self) -> bool {
        self.attachments.read().await.contains_key(&TypeId::of::<T>())
    }

    /// Retrieve the currently active task-local transaction context, if any.
    pub fn current() -> Option<Arc<Self>> {
        CURRENT_TX_CONTEXT.try_with(|ctx| ctx.clone()).ok()
    }

    /// Execute an async closure within this transaction context.
    pub async fn scope<F, R>(self: Arc<Self>, f: F) -> R
    where
        F: std::future::Future<Output = R>,
    {
        CURRENT_TX_CONTEXT.scope(self, f).await
    }

    /// Execute an async closure respecting the specified [`Propagation`] policy.
    pub async fn run_with_propagation<F, Fut, R>(propagation: Propagation, f: F) -> Result<R>
    where
        F: FnOnce(Arc<Self>) -> Fut,
        Fut: std::future::Future<Output = Result<R>>,
    {
        let current = Self::current();

        match propagation {
            Propagation::Required => {
                let ctx = current.unwrap_or_else(|| Arc::new(Self::new()));
                ctx.clone().scope(f(ctx)).await
            }
            Propagation::RequiresNew => {
                let ctx = Arc::new(Self::new());
                ctx.clone().scope(f(ctx)).await
            }
            Propagation::Supports => {
                let ctx = current.unwrap_or_else(|| Arc::new(Self::new()));
                ctx.clone().scope(f(ctx)).await
            }
            Propagation::Mandatory => match current {
                Some(ctx) => ctx.clone().scope(f(ctx)).await,
                None => Err(SyathirError::Internal(
                    "Transaction required: no active transaction found under Propagation::Mandatory".to_string(),
                )),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_transaction_propagation_and_task_local_carrier() {
        assert!(TransactionContext::current().is_none());

        let res = TransactionContext::run_with_propagation(Propagation::Required, |ctx| async move {
            assert!(ctx.is_active());
            assert_eq!(TransactionContext::current().unwrap().id(), ctx.id());
            let parent_id = ctx.id().to_string();

            // Nested call with Propagation::Required reuses same transaction context
            let id_for_nested = parent_id.clone();
            let nested_res = TransactionContext::run_with_propagation(Propagation::Required, move |nested_ctx| async move {
                assert_eq!(nested_ctx.id(), id_for_nested);
                Ok(42)
            }).await?;

            assert_eq!(nested_res, 42);

            // Nested call with Propagation::RequiresNew creates a separate transaction ID
            let id_for_isolated = parent_id.clone();
            let isolated_res = TransactionContext::run_with_propagation(Propagation::RequiresNew, move |isolated_ctx| async move {
                assert_ne!(isolated_ctx.id(), id_for_isolated);
                Ok(100)
            }).await?;

            assert_eq!(isolated_res, 100);

            ctx.mark_committed();
            assert_eq!(ctx.status(), TransactionStatus::Committed);
            Ok(())
        }).await;

        assert!(res.is_ok());
        assert!(TransactionContext::current().is_none());
    }

    #[tokio::test]
    async fn test_propagation_mandatory_fails_when_no_active_transaction() {
        let res = TransactionContext::run_with_propagation(Propagation::Mandatory, |_| async {
            Ok(())
        }).await;

        assert!(res.is_err());
        assert!(res.unwrap_err().to_string().contains("no active transaction"));
    }
}
