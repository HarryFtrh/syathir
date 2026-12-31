use std::collections::HashMap;
use std::path::PathBuf;

use axum::extract::{FromRequest, Multipart, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use syathir_core::{Result, SyathirError};
use tokio::io::AsyncWriteExt;

use super::UploadedFile;

/// Configuration options for `UploadConfig` in multipart.
#[derive(Debug, Clone)]
pub struct UploadConfig {
    pub memory_threshold: usize,

    pub max_file_size: usize,

    pub spool_dir: Option<PathBuf>,
}

pub const DEFAULT_UPLOAD_MEMORY_THRESHOLD: usize = 2 * 1024 * 1024;
pub const DEFAULT_UPLOAD_MAX_FILE_SIZE: usize = 50 * 1024 * 1024;

impl Default for UploadConfig {
    fn default() -> Self {
        let memory_threshold =
            syathir_core::env_parse("UPLOAD_MEMORY_THRESHOLD", DEFAULT_UPLOAD_MEMORY_THRESHOLD)
                .unwrap_or(DEFAULT_UPLOAD_MEMORY_THRESHOLD);

        let max_file_size =
            syathir_core::env_parse("UPLOAD_MAX_FILE_SIZE", DEFAULT_UPLOAD_MAX_FILE_SIZE)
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

struct SpoolCleanupGuard(Option<PathBuf>);

impl Drop for SpoolCleanupGuard {
    fn drop(&mut self) {
        if let Some(path) = self.0.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// `MultipartForm` type for multipart.
#[derive(Debug, Clone, Default)]
pub struct MultipartForm {
    pub fields: HashMap<String, String>,
    pub files: HashMap<String, Vec<UploadedFile>>,
}

impl MultipartForm {
    pub fn get(&self, key: &str) -> Option<&str> {
        self.fields.get(key).map(std::string::String::as_str)
    }

    pub fn require(&self, key: &str) -> Result<&str> {
        self.get(key).ok_or_else(|| {
            SyathirError::Validation(format!("Required multipart field '{key}' is missing"))
        })
    }

    pub fn file(&self, field_name: &str) -> Option<&UploadedFile> {
        self.files.get(field_name).and_then(|v| v.first())
    }

    pub fn require_file(&self, field_name: &str) -> Result<&UploadedFile> {
        self.file(field_name).ok_or_else(|| {
            SyathirError::Validation(format!("Required uploaded file '{field_name}' is missing"))
        })
    }

    pub fn files(&self, field_name: &str) -> &[UploadedFile] {
        self.files.get(field_name).map_or(&[], Vec::as_slice)
    }
}

fn multipart_err(status: StatusCode, message: impl Into<String>) -> Response {
    (
        status,
        axum::Json(json!({
            "success": false,
            "message": message.into()
        })),
    )
        .into_response()
}

struct MultipartLimits {
    max_file_size: usize,
    memory_threshold: usize,
    max_total_bytes: usize,
    max_total_memory_bytes: usize,
}

async fn open_spool_file(
    spool_dir: Option<&PathBuf>,
) -> std::result::Result<(tokio::fs::File, PathBuf), Response> {
    let temp_path = if let Some(dir) = spool_dir {
        tokio::fs::create_dir_all(dir).await.map_err(|e| {
            multipart_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Error creating spool directory: {e}"),
            )
        })?;
        dir.join(format!("syathir_upload_{}.tmp", uuid::Uuid::new_v4()))
    } else {
        std::env::temp_dir().join(format!("syathir_upload_{}.tmp", uuid::Uuid::new_v4()))
    };

    let mut open_opts = tokio::fs::OpenOptions::new();
    open_opts.create_new(true).write(true);
    #[cfg(unix)]
    open_opts.mode(0o600);
    let file = open_opts.open(&temp_path).await.map_err(|e| {
        multipart_err(
            StatusCode::INTERNAL_SERVER_ERROR,
            format!("Error creating spool file: {e}"),
        )
    })?;
    Ok((file, temp_path))
}

struct MultipartCounters {
    total_bytes: usize,
    memory_bytes: usize,
}

async fn read_uploaded_file_field(
    field: &mut axum::extract::multipart::Field<'_>,
    field_name: String,
    file_name: Option<String>,
    content_type: Option<String>,
    config: &UploadConfig,
    limits: &MultipartLimits,
    counters: &mut MultipartCounters,
) -> std::result::Result<UploadedFile, Response> {
    let mut buffer = Vec::new();
    let mut spooled_file: Option<(tokio::fs::File, PathBuf)> = None;
    let mut spool_guard = SpoolCleanupGuard(None);
    let mut total_size = 0usize;

    while let Some(chunk) = field.chunk().await.map_err(|e| {
        multipart_err(
            StatusCode::BAD_REQUEST,
            format!("Error streaming chunk: {e}"),
        )
    })? {
        total_size = total_size.saturating_add(chunk.len());
        counters.total_bytes = counters.total_bytes.saturating_add(chunk.len());

        if total_size > limits.max_file_size || counters.total_bytes > limits.max_total_bytes {
            if let Some((_, ref temp_path)) = spooled_file {
                let _ = tokio::fs::remove_file(temp_path).await;
            }
            return Err(multipart_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!(
                    "Uploaded payload exceeds maximum allowed size (file max: {} bytes, total max: {} bytes)",
                    limits.max_file_size, limits.max_total_bytes
                ),
            ));
        }

        if let Some((ref mut file, _)) = spooled_file {
            file.write_all(&chunk).await.map_err(|e| {
                multipart_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Error writing to disk spool: {e}"),
                )
            })?;
        } else if buffer.len() + chunk.len() > limits.memory_threshold
            || counters
                .memory_bytes
                .saturating_add(buffer.len() + chunk.len())
                > limits.max_total_memory_bytes
        {
            let (mut file, temp_path) = open_spool_file(config.spool_dir.as_ref()).await?;
            spool_guard.0 = Some(temp_path.clone());
            file.write_all(&buffer).await.map_err(|e| {
                multipart_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Error writing initial buffer to disk spool: {e}"),
                )
            })?;
            file.write_all(&chunk).await.map_err(|e| {
                multipart_err(
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("Error writing chunk to disk spool: {e}"),
                )
            })?;
            buffer.clear();
            buffer.shrink_to_fit();
            spooled_file = Some((file, temp_path));
        } else {
            buffer.extend_from_slice(&chunk);
        }
    }

    if let Some((mut file, path)) = spooled_file {
        file.flush().await.map_err(|e| {
            multipart_err(
                StatusCode::INTERNAL_SERVER_ERROR,
                format!("Error flushing spooled temporary file: {e}"),
            )
        })?;
        spool_guard.0 = None;
        Ok(UploadedFile::spooled(
            field_name,
            file_name,
            content_type,
            total_size,
            path,
        ))
    } else {
        counters.memory_bytes = counters.memory_bytes.saturating_add(buffer.len());
        Ok(UploadedFile::memory(
            field_name,
            file_name,
            content_type,
            buffer,
        ))
    }
}

async fn read_text_form_field(
    field: &mut axum::extract::multipart::Field<'_>,
    field_name: &str,
    limits: &MultipartLimits,
    counters: &mut MultipartCounters,
) -> std::result::Result<String, Response> {
    const MAX_FIELD_BYTES: usize = 1024 * 1024;
    let mut field_bytes = Vec::new();
    while let Some(chunk) = field.chunk().await.map_err(|e| {
        multipart_err(
            StatusCode::BAD_REQUEST,
            format!("Error reading field chunk: {e}"),
        )
    })? {
        counters.total_bytes = counters.total_bytes.saturating_add(chunk.len());
        counters.memory_bytes = counters.memory_bytes.saturating_add(chunk.len());
        if field_bytes.len() + chunk.len() > MAX_FIELD_BYTES
            || counters.total_bytes > limits.max_total_bytes
            || counters.memory_bytes > limits.max_total_memory_bytes
        {
            return Err(multipart_err(
                StatusCode::PAYLOAD_TOO_LARGE,
                format!("Form field '{field_name}' exceeds maximum allowed size"),
            ));
        }
        field_bytes.extend_from_slice(&chunk);
    }
    String::from_utf8(field_bytes).map_err(|_| {
        multipart_err(
            StatusCode::BAD_REQUEST,
            format!("Form field '{field_name}' contains invalid UTF-8"),
        )
    })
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
            multipart_err(
                StatusCode::BAD_REQUEST,
                format!("Failed to parse multipart request: {e}"),
            )
        })?;

        let mut form = Self::default();
        const MAX_MULTIPART_FIELDS: usize = 200;
        let limits = MultipartLimits {
            max_file_size: config.max_file_size,
            memory_threshold: config.memory_threshold,
            max_total_bytes: config.max_file_size.saturating_mul(4).max(20 * 1024 * 1024),
            max_total_memory_bytes: config
                .memory_threshold
                .saturating_mul(4)
                .max(10 * 1024 * 1024),
        };
        let mut field_count: usize = 0;
        let mut counters = MultipartCounters {
            total_bytes: 0,
            memory_bytes: 0,
        };

        while let Some(mut field) = multipart.next_field().await.map_err(|e| {
            multipart_err(
                StatusCode::BAD_REQUEST,
                format!("Error reading multipart field: {e}"),
            )
        })? {
            field_count += 1;
            if field_count > MAX_MULTIPART_FIELDS {
                return Err(multipart_err(
                    StatusCode::PAYLOAD_TOO_LARGE,
                    format!(
                        "Multipart request exceeds maximum field count of {MAX_MULTIPART_FIELDS}"
                    ),
                ));
            }
            let field_name = field.name().unwrap_or("").to_string();
            let file_name = field.file_name().map(std::string::ToString::to_string);
            let content_type = field.content_type().map(std::string::ToString::to_string);

            if file_name.is_some() {
                let uploaded = read_uploaded_file_field(
                    &mut field,
                    field_name.clone(),
                    file_name,
                    content_type,
                    &config,
                    &limits,
                    &mut counters,
                )
                .await?;
                form.files.entry(field_name).or_default().push(uploaded);
            } else {
                let text =
                    read_text_form_field(&mut field, &field_name, &limits, &mut counters).await?;
                form.fields.insert(field_name, text);
            }
        }

        Ok(form)
    }
}
