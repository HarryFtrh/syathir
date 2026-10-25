//! Pure domain interfaces and contract primitives for Syathir modular applications.
//!
//! # Philosophy
//!
//! Provides dependency-inverted, decoupled communication between bounded contexts
//! without circular dependencies or concrete struct leakage.
//!
//! A module defines a trait representing its public capability (e.g. `OrderContract`,
//! `InventoryContract`), and dependent modules interact exclusively through that trait
//! via [`Contract<dyn T>`].

#![forbid(unsafe_code)]

use std::ops::Deref;
use std::sync::Arc;

pub use async_trait::async_trait;
pub use syathir_core::{Result, SyathirError};

/// Generic smart pointer wrapping an `Arc<T>` representing a bound interface contract.
///
/// Handlers, services, and background jobs use `Contract<dyn Trait>` to invoke capabilities
/// without coupling to the concrete module implementation:
///
/// ```rust,ignore
/// pub async fn process(
///     inv: Contract<dyn InventoryContract>,
/// ) -> Result<()> {
///     inv.reserve("SKU-1", 10).await?;
///     Ok(())
/// }
/// ```
#[derive(Clone, Debug)]
pub struct Contract<T: ?Sized + Send + Sync + 'static>(pub Arc<T>);

impl<T: ?Sized + Send + Sync + 'static> Deref for Contract<T> {
    type Target = T;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T: ?Sized + Send + Sync + 'static> Contract<T> {
    /// Create a new contract handle from an `Arc<T>`.
    pub fn new(inner: Arc<T>) -> Self {
        Self(inner)
    }

    /// Unwrap into the underlying `Arc<T>`.
    pub fn into_inner(self) -> Arc<T> {
        self.0
    }
}

impl<T: ?Sized + Send + Sync + 'static> From<Arc<T>> for Contract<T> {
    fn from(inner: Arc<T>) -> Self {
        Self(inner)
    }
}

/// Marker trait for cross-module service contracts.
pub trait ServiceContract: Send + Sync + 'static {}

impl<T: Send + Sync + 'static + ?Sized> ServiceContract for T {}

/// Marker trait for domain events passed between modular bounded contexts.
pub trait DomainEvent: Send + Sync + 'static {
    /// Unique event name/topic (e.g. `"order.placed"`, `"payment.captured"`).
    fn event_name() -> &'static str
    where
        Self: Sized;
}

#[cfg(feature = "http")]
#[derive(Debug)]
pub struct ContractRejection {
    pub message: String,
}

#[cfg(feature = "http")]
impl axum::response::IntoResponse for ContractRejection {
    fn into_response(self) -> axum::response::Response {
        let client_message = if syathir_core::is_production() {
            "Required service contract is not bound".to_string()
        } else {
            self.message
        };
        let body = serde_json::json!({
            "success": false,
            "error": "ContractNotBound",
            "message": client_message,
        });
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(body),
        )
            .into_response()
    }
}

#[cfg(feature = "http")]
impl<S, T> axum::extract::FromRequestParts<S> for Contract<T>
where
    S: Send + Sync,
    T: ?Sized + Send + Sync + 'static,
{
    type Rejection = ContractRejection;

    async fn from_request_parts(
        parts: &mut axum::http::request::Parts,
        _state: &S,
    ) -> std::result::Result<Self, Self::Rejection> {
        // 1. Direct extension lookup (fast path)
        if let Some(contract) = parts.extensions.get::<Arc<T>>() {
            return Ok(Contract(contract.clone()));
        }

        // 2. ServiceContainer fallback via AppState extension
        if let Some(state) = parts.extensions.get::<Arc<syathir_core::AppState>>() {
            if let Some(contract) = state.services.get::<Arc<T>>() {
                return Ok(Contract((*contract).clone()));
            }
        }

        let type_name = std::any::type_name::<T>();
        Err(ContractRejection {
            message: format!("Contract '{type_name}' was not bound in application extensions or service container."),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[async_trait]
    trait Greeter: Send + Sync {
        async fn greet(&self, name: &str) -> String;
    }

    struct EnglishGreeter;

    #[async_trait]
    impl Greeter for EnglishGreeter {
        async fn greet(&self, name: &str) -> String {
            format!("Hello, {name}!")
        }
    }

    #[tokio::test]
    async fn test_contract_deref_and_invocation() {
        let contract: Contract<dyn Greeter> = Contract::new(Arc::new(EnglishGreeter));
        let greeting = contract.greet("Syathir").await;
        assert_eq!(greeting, "Hello, Syathir!");
    }
}
