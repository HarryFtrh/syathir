//! Multipart form parsing with streaming disk-spooling for OOM prevention.

use std::collections::HashMap;
use std::path::PathBuf;

use axum::extract::{FromRequest, Multipart, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use syathir_core::{Result, SyathirError};
use tokio::io::AsyncWriteExt;

use super::UploadedFile;

/// Multipart form upload configuration.
#[derive(Debug, Clone)]
pub struct UploadConfig {
    /// Maximum bytes allowed in RAM before spooling to disk. Default: 2MB (2 * 1024 * 1024).
    pub memory_threshold: usize,
    /// Absolute maximum file size allowed. Default: 50MB (50 * 1024 * 1024).
    pub max_file_size: usize,
    /// Directory for spooled files (default: OS temp dir).
    pub spool_dir: Option<PathBuf>,
}

pub const DEFAULT_UPLOAD_MEMORY_THRESHOLD: usize = 2 * 1024 * 1024; // 2MB
pub const DEFAULT_UPLOAD_MAX_FILE_SIZE: usize = 50 * 1024 * 1024;   // 50MB

impl Default for UploadConfig {
    fn default() -> Self {
        let memory_threshold = syathir_core::env_parse(
            "UPLOAD_MEMORY_THRESHOLD",
            DEFAULT_UPLOAD_MEMORY_THRESHOLD,
        )
        .unwrap_or(DEFAULT_UPLOAD_MEMORY_THRESHOLD);

        let max_file_size = syathir_core::env_parse(
            "UPLOAD_MAX_FILE_SIZE",
            DEFAULT_UPLOAD_MAX_FILE_SIZE,
        )
        .unwrap_or(DEFAULT_UPLOAD_MAX_FILE_SIZE);

        let spool_dir = std::env::var("UPLOAD_SPOOL_DIR")
            .ok()
            .filter(|s| !s.trim().is_empty())
            .map(PathBuf::from);

        Self {
            memory_threshold,
            max_file_size,
            spool_dir,
        }
    }
}

/// RAII guard ensuring incomplete or aborted spool files are deleted on drop/error.
struct SpoolCleanupGuard(Option<PathBuf>);

impl Drop for SpoolCleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// Extractor for multipart form requests containing fields and files.
#[derive(Debug, Clone, Default)]
pub struct MultipartForm {
    pub fields: HashMap<String, String>,
    pub files: HashMap<String, Vec<UploadedFile>>,
}

impl MultipartForm {
    /// Retrieve text field value by key.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(|s| s.as_str())
    }

    /// Retrieve required text field value, returning validation error if absent.
    pub fn require(&self, key: &str) -> Result<&str> {
        self.get(key).ok_or_else(|| {
            SyathirError::Validation(format!("Required multipart field '{key}' is missing"))
        })
    }

    /// Retrieve first uploaded file for given field name.
    pub fn file(&self, field_name: &str) -> Option<&UploadedFile> {
        self.files.get(field_name).and_then(|v| v.first())
    }

    /// Retrieve required uploaded file for given field name, returning validation error if absent.
    pub fn require_file(&self, field_name: &str) -> Result<&UploadedFile> {
        self.file(field_name).ok_or_else(|| {
            SyathirError::Validation(format!("Required uploaded file '{field_name}' is missing"))
        })
    }

    /// Retrieve all uploaded files for given field name (e.g. `files[]`).
    pub fn files(&self, field_name: &str) -> &[UploadedFile] {
        self.files
            .get(field_name)
            .map(|v| v.as_slice())
            .unwrap_or(&[])
    }
}

impl<S> FromRequest<S> for MultipartForm
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> std::result::Result<Self, Self::Rejection> {
        let config = req
            .extensions()
            .get::<UploadConfig>()
            .cloned()
            .unwrap_or_default();

        let mut multipart = Multipart::from_request(req, state).await.map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({
                    "success": false,
                    "message": format!("Failed to parse multipart request: {e}")
                })),
            )
                .into_response()
        })?;

        let mut form = MultipartForm::default();
        const MAX_MULTIPART_FIELDS: usize = 200;
        let max_total_bytes = config.max_file_size.saturating_mul(4).max(20 * 1024 * 1024);
        let max_total_memory_bytes = config.memory_threshold.saturating_mul(4).max(10 * 1024 * 1024);
        let mut field_count: usize = 0;
        let mut cumulative_total_bytes: usize = 0;
        let mut cumulative_memory_bytes: usize = 0;

        while let Some(mut field) = multipart.next_field().await.map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({
                    "success": false,
                    "message": format!("Error reading multipart field: {e}")
                })),
            )
                .into_response()
        })? {
            field_count += 1;
            if field_count > MAX_MULTIPART_FIELDS {
                return Err((
                    StatusCode::PAYLOAD_TOO_LARGE,
                    axum::Json(json!({
                        "success": false,
                        "message": format!("Multipart request exceeds maximum field count of {MAX_MULTIPART_FIELDS}")
                    })),
                )
                    .into_response());
            }
            let field_name = field.name().unwrap_or("").to_string();
            let file_name = field.file_name().map(|s| s.to_string());
            let content_type = field.content_type().map(|s| s.to_string());

            if file_name.is_some() {
                let mut buffer = Vec::new();
                let mut spooled_file: Option<(tokio::fs::File, PathBuf)> = None;
                let mut spool_guard = SpoolCleanupGuard(None);
                let mut total_size = 0usize;

                while let Some(chunk) = field.chunk().await.map_err(|e| {
                    (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "success": false,
                            "message": format!("Error streaming chunk: {e}")
                        })),
                    )
                        .into_response()
                })? {
                    total_size = total_size.saturating_add(chunk.len());
                    cumulative_total_bytes = cumulative_total_bytes.saturating_add(chunk.len());

                    if total_size > config.max_file_size || cumulative_total_bytes > max_total_bytes {
                        if let Some((_, ref temp_path)) = spooled_file {
                            let _ = tokio::fs::remove_file(temp_path).await;
                        }
                        return Err((
                            StatusCode::PAYLOAD_TOO_LARGE,
                            axum::Json(json!({
                                "success": false,
                                "message": format!(
                                    "Uploaded payload exceeds maximum allowed size (file max: {} bytes, total max: {} bytes)",
                                    config.max_file_size, max_total_bytes
                                )
                            })),
                        )
                            .into_response());
                    }

                    if let Some((ref mut file, _)) = spooled_file {
                        file.write_all(&chunk).await.map_err(|e| {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                axum::Json(json!({
                                    "success": false,
                                    "message": format!("Error writing to disk spool: {e}")
                                })),
                            )
                                .into_response()
                        })?;
                    } else if buffer.len() + chunk.len() > config.memory_threshold
                        || cumulative_memory_bytes.saturating_add(buffer.len() + chunk.len()) > max_total_memory_bytes
                    {
                        // Exceeded memory threshold -> Spool into temporary disk file
                        let temp_path = if let Some(ref dir) = config.spool_dir {
                            dir.join(format!("syathir_upload_{}.tmp", uuid::Uuid::new_v4()))
                        } else {
                            std::env::temp_dir()
                                .join(format!("syathir_upload_{}.tmp", uuid::Uuid::new_v4()))
                        };

                        let mut file = tokio::fs::File::create(&temp_path).await.map_err(|e| {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                axum::Json(json!({
                                    "success": false,
                                    "message": format!("Error creating spool file: {e}")
                                })),
                            )
                                .into_response()
                        })?;
                        // Arm cleanup guard immediately so any write failure still deletes the temp file.
                        spool_guard.0 = Some(temp_path.clone());

                        // Flush initial buffer
                        file.write_all(&buffer).await.map_err(|e| {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                axum::Json(json!({
                                    "success": false,
                                    "message": format!("Error writing initial buffer to disk spool: {e}")
                                })),
                            )
                                .into_response()
                        })?;

                        // Flush current chunk
                        file.write_all(&chunk).await.map_err(|e| {
                            (
                                StatusCode::INTERNAL_SERVER_ERROR,
                                axum::Json(json!({
                                    "success": false,
                                    "message": format!("Error writing chunk to disk spool: {e}")
                                })),
                            )
                                .into_response()
                        })?;

                        buffer.clear();
                        buffer.shrink_to_fit();
                        spooled_file = Some((file, temp_path));
                    } else {
                        buffer.extend_from_slice(&chunk);
                    }
                }

                let uploaded = if let Some((mut file, path)) = spooled_file {
                    file.flush().await.map_err(|e| {
                        (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            axum::Json(json!({
                                "success": false,
                                "message": format!("Error flushing spooled temporary file: {e}")
                            })),
                        )
                            .into_response()
                    })?;
                    // Disarm guard since file was successfully finalized
                    spool_guard.0 = None;
                    UploadedFile::spooled(
                        field_name.clone(),
                        file_name,
                        content_type,
                        total_size,
                        path,
                    )
                } else {
                    cumulative_memory_bytes = cumulative_memory_bytes.saturating_add(buffer.len());
                    UploadedFile::memory(field_name.clone(), file_name, content_type, buffer)
                };

                form.files.entry(field_name).or_default().push(uploaded);
            } else {
                const MAX_FIELD_BYTES: usize = 1024 * 1024; // 1 MB limit per text field
                let mut field_bytes = Vec::new();
                while let Some(chunk) = field.chunk().await.map_err(|e| {
                    (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "success": false,
                            "message": format!("Error reading field chunk: {e}")
                        })),
                    )
                        .into_response()
                })? {
                    cumulative_total_bytes = cumulative_total_bytes.saturating_add(chunk.len());
                    cumulative_memory_bytes = cumulative_memory_bytes.saturating_add(chunk.len());
                    if field_bytes.len() + chunk.len() > MAX_FIELD_BYTES
                        || cumulative_total_bytes > max_total_bytes
                        || cumulative_memory_bytes > max_total_memory_bytes
                    {
                        return Err((
                            StatusCode::PAYLOAD_TOO_LARGE,
                            axum::Json(json!({
                                "success": false,
                                "message": format!("Form field '{field_name}' exceeds maximum allowed size")
                            })),
                        )
                            .into_response());
                    }
                    field_bytes.extend_from_slice(&chunk);
                }
                let text = String::from_utf8(field_bytes).map_err(|_| {
                    (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "success": false,
                            "message": format!("Form field '{field_name}' contains invalid UTF-8")
                        })),
                    )
                        .into_response()
                })?;
                form.fields.insert(field_name, text);
            }
        }

        Ok(form)
    }
}
