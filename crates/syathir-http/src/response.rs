//! JSON API envelopes (success / error).

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use axum::Json;
use serde::Serialize;
use syathir_core::SyathirError;

/// Handler result type — prefer this over raw `SyathirError` in HTTP handlers.
pub type HttpResult<T> = std::result::Result<T, ApiError>;

/// Ergonomic shorthand for JSON API handler results (defaults to `serde_json::Value`).
pub type ApiResult<T = serde_json::Value> = HttpResult<ApiResponse<T>>;

/// Ergonomic shorthand for HTTP 201 Created JSON API handler results.
pub type CreatedResult<T = serde_json::Value> = HttpResult<(StatusCode, ApiResponse<T>)>;

/// Return `200 OK` wrapped in [`ApiResponse`].
pub fn ok<T: Serialize>(data: T) -> ApiResult<T> {
    Ok(ApiResponse::ok(data))
}

/// Return `201 Created` wrapped in [`ApiResponse`].
pub fn created<T: Serialize>(data: T) -> CreatedResult<T> {
    Ok(ApiResponse::created(data))
}

/// Return `204 No Content`.
pub fn no_content() -> HttpResult<StatusCode> {
    Ok(StatusCode::NO_CONTENT)
}

/// Return `400 Bad Request` error shorthand for handlers.
pub fn bad_request<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::bad_request(message))
}

/// Return `401 Unauthorized` error shorthand for handlers.
pub fn unauthorized<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::unauthorized_with(message))
}

/// Return `403 Forbidden` error shorthand for handlers.
pub fn forbidden<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::forbidden_with(message))
}

/// Return `404 Not Found` error shorthand for handlers.
pub fn not_found<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::not_found(message))
}

/// Return `409 Conflict` error shorthand for handlers.
pub fn conflict<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::conflict(message))
}

/// Return `422 Unprocessable Entity` error shorthand for handlers.
pub fn unprocessable<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::validation(message))
}

/// Return `500 Internal Server Error` error shorthand for handlers.
pub fn internal_error<T>(message: impl Into<String>) -> HttpResult<T> {
    Err(ApiError::internal(message))
}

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

    /// Return `(StatusCode::CREATED, ApiResponse::ok(data))` for HTTP 201 endpoints.
    pub fn created(data: T) -> (StatusCode, Self) {
        (StatusCode::CREATED, Self::ok(data))
    }

    /// Return a custom HTTP status paired with an `ApiResponse` envelope.
    pub fn status(status: StatusCode, data: T) -> (StatusCode, Self) {
        (status, Self::ok(data))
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
    pub retry_after: Option<u64>,
}

impl ApiError {
    pub fn new(status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            status,
            message: message.into(),
            retry_after: None,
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

    pub fn forbidden_with(message: impl Into<String>) -> Self {
        Self::new(StatusCode::FORBIDDEN, message)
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
            SyathirError::TooManyRequests(secs) => {
                let mut err = Self::new(
                    StatusCode::TOO_MANY_REQUESTS,
                    format!("Too many requests. Retry after {secs} seconds."),
                );
                err.retry_after = Some(secs);
                err
            }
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
        let mut res = problem.into_response();
        if let Some(secs) = self.retry_after {
            if let Ok(hv) = axum::http::HeaderValue::from_str(&secs.to_string()) {
                res.headers_mut().insert(axum::http::header::RETRY_AFTER, hv);
            }
        }
        res
    }
}

impl std::fmt::Display for ApiError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}: {}", self.status, self.message)
    }
}

impl std::error::Error for ApiError {}
