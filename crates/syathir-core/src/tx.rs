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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Propagation {

    #[default]
    Required,

    RequiresNew,

    Supports,

    Mandatory,
}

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

    pub fn new() -> Self {
        Self {
            id: Uuid::new_v4().to_string(),
            status: Arc::new(AtomicU8::new(TransactionStatus::Active as u8)),
            attachments: Arc::new(RwLock::new(HashMap::new())),
        }
    }

    pub fn id(&self) -> &str {
        &self.id
    }

    pub fn status(&self) -> TransactionStatus {
        self.status.load(Ordering::SeqCst).into()
    }

    pub fn is_active(&self) -> bool {
        self.status() == TransactionStatus::Active
    }

    pub fn mark_committed(&self) {
        self.status
            .store(TransactionStatus::Committed as u8, Ordering::SeqCst);
    }

    pub fn mark_rolled_back(&self) {
        self.status
            .store(TransactionStatus::RolledBack as u8, Ordering::SeqCst);
    }

    pub async fn set_attachment<T: Send + Sync + 'static>(&self, val: T) {
        self.attachments
            .write()
            .await
            .insert(TypeId::of::<T>(), Box::new(val));
    }

    pub async fn has_attachment<T: 'static>(&self) -> bool {
        self.attachments.read().await.contains_key(&TypeId::of::<T>())
    }

    pub fn current() -> Option<Arc<Self>> {
        CURRENT_TX_CONTEXT.try_with(|ctx| ctx.clone()).ok()
    }

    pub async fn scope<F, R>(self: Arc<Self>, f: F) -> R
    where
        F: std::future::Future<Output = R>,
    {
        CURRENT_TX_CONTEXT.scope(self, f).await
    }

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

            let id_for_nested = parent_id.clone();
            let nested_res = TransactionContext::run_with_propagation(Propagation::Required, move |nested_ctx| async move {
                assert_eq!(nested_ctx.id(), id_for_nested);
                Ok(42)
            }).await?;

            assert_eq!(nested_res, 42);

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
