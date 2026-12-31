use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use thiserror::Error;

/// Error variants for inertia error.
#[derive(Debug, Error)]
pub enum InertiaError {
    #[error("Failed to serialize Inertia props: {0}")]
    SerializeProps(#[source] serde_json::Error),

    #[error("Failed to serialize InertiaPage: {0}")]
    SerializePage(#[source] serde_json::Error),
}

impl IntoResponse for InertiaError {
    fn into_response(self) -> Response {
        tracing::error!(error = %self, "Inertia error occurred");
        let msg = if syathir_core::is_production_like() {
            "Internal server error".to_string()
        } else {
            format!("Inertia Error: {self}")
        };
        (StatusCode::INTERNAL_SERVER_ERROR, msg).into_response()
    }
}
