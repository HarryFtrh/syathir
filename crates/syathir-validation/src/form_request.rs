//! Form request types: authorize then validate.

use async_trait::async_trait;
use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde_json::json;
use validator::Validate;

use crate::{field_errors, ValidationRejection};

/// `authorize` then field validation.
///
/// ```ignore
/// #[derive(Deserialize, Validate)]
/// struct StoreUser {
///     #[validate(email)]
///     email: String,
/// }
///
/// #[async_trait]
/// impl FormRequest for StoreUser {
///     async fn authorize(&self) -> bool { true }
/// }
///
/// async fn store(FormReq(req): FormReq<StoreUser>) { ... }
/// ```
#[async_trait]
pub trait FormRequest: DeserializeOwned + Validate + Send + Sync {
    /// Return `false` to reject with 403.
    async fn authorize(&self) -> bool {
        true
    }

    /// Authorize with access to request headers and extensions (e.g. `CurrentUser`, `IsolationScopes`).
    /// Defaults to delegating to [`FormRequest::authorize`].
    async fn authorize_with_parts(&self, _parts: &axum::http::request::Parts) -> bool {
        self.authorize().await
    }
}

/// Extractor: JSON → authorize → validate → `FormReq(T)`.
pub struct FormReq<T>(pub T);

impl<T> std::ops::Deref for FormReq<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for FormReq<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Debug)]
pub enum FormRequestRejection {
    Forbidden,
    Validation(ValidationRejection),
    Other(String),
}

impl IntoResponse for FormRequestRejection {
    fn into_response(self) -> Response {
        match self {
            Self::Forbidden => (
                StatusCode::FORBIDDEN,
                Json(json!({
                    "success": false,
                    "message": "This action is unauthorized.",
                })),
            )
                .into_response(),
            Self::Validation(v) => v.into_response(),
            Self::Other(message) => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(json!({
                    "success": false,
                    "message": message,
                    "errors": {},
                })),
            )
                .into_response(),
        }
    }
}

impl<S, T> FromRequest<S> for FormReq<T>
where
    S: Send + Sync,
    T: FormRequest,
{
    type Rejection = FormRequestRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let (parts, body) = req.into_parts();
        let rebuilt_req = Request::from_parts(parts.clone(), body);
        let Json(value) = Json::<T>::from_request(rebuilt_req, state)
            .await
            .map_err(|e| FormRequestRejection::Other(e.to_string()))?;

        if !value.authorize_with_parts(&parts).await {
            return Err(FormRequestRejection::Forbidden);
        }

        value.validate().map_err(|e| {
            FormRequestRejection::Validation(ValidationRejection {
                message: "The given data was invalid.".into(),
                errors: field_errors(e),
            })
        })?;

        Ok(FormReq(value))
    }
}
