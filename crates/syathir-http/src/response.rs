//! JSON API envelopes (success / error).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use syathir_core::SyathirError;

/// Handler result type — prefer this over raw `SyathirError` in HTTP handlers.
pub type HttpResult<T> = std::result::Result<T, ApiError>;

#[derive(Serialize)]
pub struct ApiResponse<T: Serialize> {
    pub success: bool,
    pub data: T,
}

impl<T: Serialize> ApiResponse<T> {
    pub fn ok(data: T) -> Self {
        Self {
            success: true,
            data,
        }
    }
}

impl<T: Serialize> IntoResponse for ApiResponse<T> {
    fn into_response(self) -> Response {
        Json(self).into_response()
    }
}

#[derive(Serialize)]
pub struct ApiErrorBody {
    pub success: bool,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct ApiError {
    pub status: StatusCode,
    pub message: String,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
        }
    }

    /// Build an `ApiError` with a custom HTTP status code and message.
    pub fn status(status: StatusCode, message: impl Into<String>) -> Self {
        Self::new(status, message)
    }

    pub fn status_code(&self) -> StatusCode {
        self.status
    }

    pub fn code(&self) -> StatusCode {
        self.status
    }

    pub fn message(&self) -> &str {
        &self.message
    }

    pub fn not_found(message: impl Into<String>) -> Self {
        Self::new(StatusCode::NOT_FOUND, message)
    }

    pub fn validation(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNPROCESSABLE_ENTITY, message)
    }

    pub fn unauthorized() -> Self {
        Self::new(StatusCode::UNAUTHORIZED, "unauthorized")
    }

    pub fn unauthorized_with(message: impl Into<String>) -> Self {
        Self::new(StatusCode::UNAUTHORIZED, message)
    }

    pub fn forbidden() -> Self {
        Self::new(StatusCode::FORBIDDEN, "forbidden")
    }

    pub fn conflict(message: impl Into<String>) -> Self {
        Self::new(StatusCode::CONFLICT, message)
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(StatusCode::BAD_REQUEST, message)
    }

    pub fn internal(message: impl Into<String>) -> Self {
        Self::new(StatusCode::INTERNAL_SERVER_ERROR, message)
    }
}

impl From<SyathirError> for ApiError {
    fn from(err: SyathirError) -> Self {
        match err {
            SyathirError::NotFound(m) => Self::not_found(m),
            SyathirError::Validation(m) => Self::validation(m),
            SyathirError::Conflict(m) => Self::conflict(m),
            SyathirError::Unauthorized => Self::unauthorized(),
            SyathirError::Forbidden => Self::forbidden(),
            SyathirError::Timeout(m) => Self::new(StatusCode::GATEWAY_TIMEOUT, m),
            SyathirError::TooManyRequests(secs) => Self::new(
                StatusCode::TOO_MANY_REQUESTS,
                format!("Too many requests. Retry after {secs} seconds."),
            ),
            SyathirError::Config(m) | SyathirError::Database(m) => {
                tracing::error!(error = %m, "Internal server error");
                let msg = if syathir_core::is_production() {
                    "Internal server error".to_string()
                } else {
                    m
                };
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
            other => {
                let err_str = other.to_string();
                tracing::error!(error = %err_str, "Internal server error");
                let msg = if syathir_core::is_production() {
                    "Internal server error".to_string()
                } else {
                    err_str
                };
                Self::new(StatusCode::INTERNAL_SERVER_ERROR, msg)
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let title = self.status.canonical_reason().unwrap_or("Error");
        let problem = crate::problem::ProblemDetails::new(self.status, title)
            .detail(self.message.clone())
            .extension("success", false)
            .extension("message", self.message);
        problem.into_response()
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.message)
    }
}

impl std::error::Error for ApiError {}
