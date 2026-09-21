//! Form request — authorize then validate.

#![forbid(unsafe_code)]

mod form_request;

pub use form_request::{FormReq, FormRequest, FormRequestRejection};
pub use validator;
pub use validator::{Validate, ValidationError, ValidationErrors};

use axum::extract::{FromRequest, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::de::DeserializeOwned;
use serde_json::{json, Map, Value};

/// Extractor that deserializes JSON and runs `Validate` (no authorize step).
pub struct Validated<T>(pub T);

impl<T> std::ops::Deref for Validated<T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<T> std::ops::DerefMut for Validated<T> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

#[derive(Debug)]
pub struct ValidationRejection {
    pub message: String,
    pub errors: Map<String, Value>,
}

impl ValidationRejection {
    pub fn from_errors(errs: ValidationErrors) -> Self {
        Self {
            message: "The given data was invalid.".into(),
            errors: field_errors(errs),
        }
    }

    pub fn message_only(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            errors: Map::new(),
        }
    }
}

impl IntoResponse for ValidationRejection {
    fn into_response(self) -> Response {
        (
            StatusCode::UNPROCESSABLE_ENTITY,
            Json(json!({
                "success": false,
                "message": self.message,
                "errors": self.errors,
            })),
        )
            .into_response()
    }
}

impl<S, T> FromRequest<S> for Validated<T>
where
    S: Send + Sync,
    T: DeserializeOwned + Validate,
{
    type Rejection = ValidationRejection;

    async fn from_request(req: Request, state: &S) -> Result<Self, Self::Rejection> {
        let Json(value) = Json::<T>::from_request(req, state)
            .await
            .map_err(|e| ValidationRejection::message_only(e.to_string()))?;
        value
            .validate()
            .map_err(ValidationRejection::from_errors)?;
        Ok(Validated(value))
    }
}

/// Field-keyed `{ "field": ["message", ...] }` map from `validator` errors.
pub fn field_errors(errs: ValidationErrors) -> Map<String, Value> {
    let mut out = Map::new();
    for (field, field_errs) in errs.field_errors() {
        let messages: Vec<Value> = field_errs
            .iter()
            .map(|e| {
                Value::String(
                    e.message
                        .as_ref()
                        .map(|m| m.to_string())
                        .unwrap_or_else(|| e.code.to_string()),
                )
            })
            .collect();
        out.insert(field.to_string(), Value::Array(messages));
    }
    out
}
