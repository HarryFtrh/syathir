//! First-class cross-module contract binding and extraction.
//!
//! Provides dependency-inverted, decoupled communication between bounded contexts
//! without circular dependencies or duplicate DTOs.

use std::sync::Arc;

use axum::Extension;
pub use syathir_contracts::{Contract, ContractRejection, DomainEvent, ServiceContract};
use syathir_core::{Result, SyathirError};
use syathir_http::App;

/// Contract binding and resolution extensions on [`App`].
pub trait AppContracts {
    /// Bind a contract implementation by trait object or concrete type into both
    /// the service container and HTTP router extensions.
    fn bind_contract<T: ?Sized + Send + Sync + 'static>(self, contract: Arc<T>) -> Self;

    /// Bind a contract from a mutable App reference (ideal for `Module::register`).
    fn provide_contract<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        contract: Arc<T>,
    ) -> &mut Self;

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

    fn provide_contract<T: ?Sized + Send + Sync + 'static>(
        &mut self,
        contract: Arc<T>,
    ) -> &mut Self {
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
