//! First-class cross-module contract binding and extraction.
//!
//! Provides dependency-inverted, decoupled communication between bounded contexts
//! without circular dependencies or duplicate DTOs.

use std::ops::Deref;
use std::sync::Arc;

use axum::extract::FromRequestParts;
use axum::http::request::Parts;
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Extension;
use serde_json::json;
use syathir_core::{Result, SyathirError};
use syathir_http::App;

/// Type-safe Axum extractor for cross-module contracts.
///
/// Handlers can inject any bound trait contract directly without coupling to
/// the concrete module implementation:
///
/// ```ignore
/// async fn checkout(
///     Contract(inventory): Contract<dyn InventoryContract>,
///     Json(body): Json<CheckoutRequest>,
/// ) -> Result<Json<ApiResponse>> {
///     inventory.reserve(&body.sku, body.qty).await?;
///     Ok(Json(ApiResponse::success()))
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
    pub fn new(inner: Arc<T>) -> Self {
        Self(inner)
    }

    pub fn into_inner(self) -> Arc<T> {
        self.0
    }
}

impl<S, T> FromRequestParts<S> for Contract<T>
where
    S: Send + Sync,
    T: ?Sized + Send + Sync + 'static,
{
    type Rejection = ContractRejection;

    async fn from_request_parts(parts: &mut Parts, _state: &S) -> std::result::Result<Self, Self::Rejection> {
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

/// Rejection response when a required contract is not bound.
#[derive(Debug)]
pub struct ContractRejection {
    pub message: String,
}

impl IntoResponse for ContractRejection {
    fn into_response(self) -> Response {
        let body = json!({
            "error": "ContractNotBound",
            "message": self.message,
        });
        (StatusCode::INTERNAL_SERVER_ERROR, axum::Json(body)).into_response()
    }
}

/// Contract binding and resolution extensions on [`App`].
pub trait AppContracts {
    /// Bind a contract implementation by trait object or concrete type into both
    /// the service container and HTTP router extensions.
    fn bind_contract<T: ?Sized + Send + Sync + 'static>(self, contract: Arc<T>) -> Self;

    /// Bind a contract from a mutable App reference (ideal for `Module::register`).
    fn provide_contract<T: ?Sized + Send + Sync + 'static>(&mut self, contract: Arc<T>) -> &mut Self;

    /// Retrieve a bound contract from the application's service container.
    fn get_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Option<Arc<T>>;

    /// Require a bound contract, returning a [`SyathirError`] if not registered.
    fn require_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>>;
}

impl AppContracts for App {
    fn bind_contract<T: ?Sized + Send + Sync + 'static>(self, contract: Arc<T>) -> Self {
        self.set_service(contract.clone())
            .map_router(|r| r.layer(Extension(contract)))
    }

    fn provide_contract<T: ?Sized + Send + Sync + 'static>(&mut self, contract: Arc<T>) -> &mut Self {
        self.provide(contract)
    }

    fn get_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Option<Arc<T>> {
        self.services().get::<Arc<T>>().map(|a| (*a).clone())
    }

    fn require_contract<T: ?Sized + Send + Sync + 'static>(&self) -> Result<Arc<T>> {
        self.get_contract::<T>().ok_or_else(|| {
            SyathirError::NotFound(format!(
                "Contract '{}' not registered in service container",
                std::any::type_name::<T>()
            ))
        })
    }
}
