use std::ops::Deref;
use std::sync::Arc;

pub use async_trait::async_trait;
pub use syathir_core::contract::DomainEvent;

/// `Contract` type for contract.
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

impl<T: Send + Sync + 'static> Contract<T> {
    pub fn from_val(val: T) -> Self {
        Self(Arc::new(val))
    }
}

impl<T: Send + Sync + 'static> From<T> for Contract<T> {
    fn from(val: T) -> Self {
        Self::from_val(val)
    }
}

impl<T: ?Sized + Send + Sync + 'static> From<Arc<T>> for Contract<T> {
    fn from(inner: Arc<T>) -> Self {
        Self(inner)
    }
}

impl<T: ?Sized + Send + Sync + 'static> AsRef<T> for Contract<T> {
    fn as_ref(&self) -> &T {
        &self.0
    }
}

impl<T: Default + Send + Sync + 'static> Default for Contract<T> {
    fn default() -> Self {
        Self(Arc::new(T::default()))
    }
}

/// Trait defining `ServiceContract` behavior for contract.
pub trait ServiceContract: Send + Sync + 'static {
    fn contract_name(&self) -> &'static str {
        std::any::type_name::<Self>()
    }
}

/// `ContractRejection` type for contract.
#[derive(Debug, Clone)]
pub struct ContractRejection {
    pub message: String,
}

impl axum::response::IntoResponse for ContractRejection {
    fn into_response(self) -> axum::response::Response {
        tracing::error!(
            "Contract extraction failed: service contract not bound in container: {}",
            self.message
        );
        let client_message = if syathir_core::is_production_like() {
            "Required service contract is not bound".to_string()
        } else {
            self.message
        };
        let body = serde_json::json!({
            "type": syathir_core::problem_type_uri("contract-not-bound"),
            "title": "Internal Server Error",
            "status": 500,
            "detail": client_message,
            "success": false,
            "error": "ContractNotBound",
            "message": client_message,
        });
        let mut res = (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            axum::Json(body),
        )
            .into_response();
        res.headers_mut().insert(
            axum::http::header::CONTENT_TYPE,
            axum::http::HeaderValue::from_static("application/problem+json"),
        );
        res
    }
}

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
        if let Some(contract) = parts.extensions.get::<Arc<T>>() {
            return Ok(Self(contract.clone()));
        }

        if let Some(state) = parts.extensions.get::<Arc<syathir_core::AppState>>() {
            if let Some(contract) = state.services.get::<Arc<T>>() {
                return Ok(Self((*contract).clone()));
            }
            if let Some(raw) = state
                .services
                .get_by_type_id(&std::any::TypeId::of::<Arc<T>>())
            {
                if let Ok(contract) = Arc::downcast::<Arc<T>>(raw) {
                    return Ok(Self((*contract).clone()));
                }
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
