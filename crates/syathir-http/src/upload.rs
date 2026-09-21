//! High-level multipart file upload handling and storage integration.

use std::collections::HashMap;
use std::path::Path;

use axum::extract::{FromRequest, Multipart, Request};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde_json::json;
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

/// Represents an uploaded file from a multipart form request.
#[derive(Debug, Clone)]
pub struct UploadedFile {
    /// Form field name
    pub field_name: String,
    /// Client-supplied filename, if provided
    pub client_filename: Option<String>,
    /// Content-Type header of the part
    pub content_type: Option<String>,
    /// Raw file bytes
    pub bytes: Vec<u8>,
}

impl UploadedFile {
    /// Total file size in bytes.
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// Whether the file contains 0 bytes.
    pub fn is_empty(&self) -> bool {
        self.bytes.is_empty()
    }

    /// Original file extension without leading dot (lowercase).
    pub fn extension(&self) -> Option<String> {
        self.client_filename.as_deref().and_then(|fname| {
            Path::new(fname)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
        })
    }

    /// Clean sanitized filename, preventing directory traversal attacks.
    pub fn sanitized_filename(&self) -> String {
        let base = self
            .client_filename
            .as_deref()
            .unwrap_or("file")
            .trim();

        let clean = Path::new(base)
            .file_name()
            .and_then(|f| f.to_str())
            .unwrap_or("file");

        clean.replace(['/', '\\', '\0'], "_")
    }

    /// Generate a collision-resistant unique filename preserving original extension.
    ///
    /// Example: `550e8400-e29b-41d4-a716-446655440000.png`
    pub fn hash_filename(&self) -> String {
        let id = Uuid::new_v4();
        if let Some(ext) = self.extension() {
            format!("{id}.{ext}")
        } else {
            id.to_string()
        }
    }

    /// Write uploaded file directly to local filesystem.
    pub async fn write_to(&self, destination_path: impl AsRef<Path>) -> Result<()> {
        let dest = destination_path.as_ref();
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        tokio::fs::write(dest, &self.bytes).await?;
        Ok(())
    }

    #[cfg(feature = "storage")]
    /// Store file onto a [`syathir_storage::Disk`] using auto-generated unique filename.
    ///
    /// Returns stored path, e.g. `"avatars/550e8400-e29b-41d4-a716-446655440000.png"`.
    pub async fn store_to(&self, disk: &syathir_storage::Disk, directory: &str) -> Result<String> {
        let filename = self.hash_filename();
        let clean_dir = directory.trim_matches(['/', '\\']);
        let full_path = if clean_dir.is_empty() {
            filename
        } else {
            format!("{clean_dir}/{filename}")
        };
        disk.put(&full_path, &self.bytes).await?;
        Ok(full_path)
    }

    #[cfg(feature = "storage")]
    /// Store file onto a [`syathir_storage::Disk`] with an explicit filename.
    pub async fn store_as(
        &self,
        disk: &syathir_storage::Disk,
        directory: &str,
        filename: &str,
    ) -> Result<String> {
        let clean_dir = directory.trim_matches(['/', '\\']);
        let clean_fname = filename.trim_matches(['/', '\\']);
        let full_path = if clean_dir.is_empty() {
            clean_fname.to_string()
        } else {
            format!("{clean_dir}/{clean_fname}")
        };
        disk.put(&full_path, &self.bytes).await?;
        Ok(full_path)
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

    /// Retrieve all uploaded files for given field name (e.g. `files[]`).
    pub fn files(&self, field_name: &str) -> &[UploadedFile] {
        self.files.get(field_name).map(|v| v.as_slice()).unwrap_or(&[])
    }
}

impl<S> FromRequest<S> for MultipartForm
where
    S: Send + Sync,
{
    type Rejection = Response;

    async fn from_request(req: Request, state: &S) -> std::result::Result<Self, Self::Rejection> {
        let mut multipart = Multipart::from_request(req, state)
            .await
            .map_err(|e| {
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

        while let Some(field) = multipart.next_field().await.map_err(|e| {
            (
                StatusCode::BAD_REQUEST,
                axum::Json(json!({
                    "success": false,
                    "message": format!("Error reading multipart field: {e}")
                })),
            )
                .into_response()
        })? {
            let field_name = field.name().unwrap_or("").to_string();
            let file_name = field.file_name().map(|s| s.to_string());
            let content_type = field.content_type().map(|s| s.to_string());

            if file_name.is_some() {
                let bytes = field.bytes().await.map_err(|e| {
                    (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "success": false,
                            "message": format!("Error reading file bytes: {e}")
                        })),
                    )
                        .into_response()
                })?;

                let uploaded = UploadedFile {
                    field_name: field_name.clone(),
                    client_filename: file_name,
                    content_type,
                    bytes: bytes.to_vec(),
                };

                form.files.entry(field_name).or_default().push(uploaded);
            } else {
                let text = field.text().await.map_err(|e| {
                    (
                        StatusCode::BAD_REQUEST,
                        axum::Json(json!({
                            "success": false,
                            "message": format!("Error reading field text: {e}")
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn test_uploaded_file_properties() {
        let file = UploadedFile {
            field_name: "avatar".into(),
            client_filename: Some("photo.PNG".into()),
            content_type: Some("image/png".into()),
            bytes: b"fake-png-bytes".to_vec(),
        };

        assert_eq!(file.size(), 14);
        assert!(!file.is_empty());
        assert_eq!(file.extension().as_deref(), Some("png"));
        assert_eq!(file.sanitized_filename(), "photo.PNG");
        let hashed = file.hash_filename();
        assert!(hashed.ends_with(".png"));

        let temp_dir = tempfile::tempdir().unwrap();
        let target = temp_dir.path().join("sub/test.png");
        file.write_to(&target).await.unwrap();
        assert!(tokio::fs::try_exists(&target).await.unwrap());
    }
}
