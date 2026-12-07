//! Domain event listener contracts and type erasure.

use crate::event::Event;
use async_trait::async_trait;
use std::any::Any;
use std::sync::Arc;
use syathir_core::Result;

/// Asynchronous domain event listener.
#[async_trait]
pub trait Listener<E: Event>: Send + Sync + 'static {
    /// Handle the incoming event.
    async fn handle(&self, event: &E) -> Result<()>;
}

/// Internal type-erased listener handler.
#[async_trait]
pub(crate) trait AnyListener: Send + Sync + 'static {
    async fn handle_any(&self, event: Arc<dyn Any + Send + Sync>) -> Result<()>;
}

pub(crate) struct TypedListenerWrapper<E: Event, L: Listener<E>> {
    listener: L,
    _marker: std::marker::PhantomData<E>,
}

impl<E: Event, L: Listener<E>> TypedListenerWrapper<E, L> {
    pub(crate) fn new(listener: L) -> Self {
        Self {
            listener,
            _marker: std::marker::PhantomData,
        }
    }
}

#[async_trait]
impl<E: Event, L: Listener<E>> AnyListener for TypedListenerWrapper<E, L> {
    async fn handle_any(&self, event: Arc<dyn Any + Send + Sync>) -> Result<()> {
        if let Some(concrete_event) = event.downcast_ref::<E>() {
            self.listener.handle(concrete_event).await
        } else {
            Err(syathir_core::SyathirError::Internal(
                "Event type mismatch during listener dispatch".to_string(),
            ))
        }
    }
}
