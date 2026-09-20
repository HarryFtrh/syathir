//! Inertia error definitions and response conversion.

use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use thiserror::Error;

/// Errors arising during Inertia rendering or serialization.
#[derive(Debug, Error)]
pub enum InertiaError {
    /// Failed to serialize props passed to `render()`.
    #[error("Failed to serialize Inertia props: {0}")]
    SerializeProps(#[source] serde_json::Error),

    /// Failed to serialize page to JSON or HTML attribute.
    #[error("Failed to serialize InertiaPage: {0}")]
    SerializePage(#[source] serde_json::Error),
}

impl IntoResponse for InertiaError {
    fn into_response(self) -> Response {
        tracing::error!(error = %self, "Inertia error occurred");
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Inertia Error: {self}"),
        )
            .into_response()
    }
}
