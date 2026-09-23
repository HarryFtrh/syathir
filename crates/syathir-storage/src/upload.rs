//! Uploaded file representation and ergonomic validation.

use std::path::Path;
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use crate::Storage;

/// In-memory representation of an uploaded file.
#[derive(Debug, Clone)]
pub struct UploadedFile {
    /// Field name in the HTTP form submission.
    field_name: String,
    /// Client-supplied filename (e.g. "report.pdf").
    original_name: String,
    /// MIME content type (e.g. "image/png").
    content_type: Option<String>,
    /// File bytes.
    bytes: Vec<u8>,
}

impl UploadedFile {
    /// Create a new uploaded file.
    pub fn new(
        field_name: impl Into<String>,
        original_name: impl Into<String>,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        Self {
            field_name: field_name.into(),
            original_name: original_name.into(),
            content_type,
            bytes,
        }
    }

    /// Field name in form submission.
    pub fn field_name(&self) -> &str {
        &self.field_name
    }

    /// Original client-supplied filename.
    pub fn original_name(&self) -> &str {
        &self.original_name
    }

    /// Detected or declared MIME type.
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// File size in bytes.
    pub fn size(&self) -> usize {
        self.bytes.len()
    }

    /// Raw byte contents.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// File extension without leading dot (in lowercase).
    pub fn extension(&self) -> Option<String> {
        Path::new(&self.original_name)
            .extension()
            .and_then(|ext| ext.to_str())
            .map(|s| s.to_lowercase())
    }

    /// Validate that file size does not exceed the allowed threshold.
    pub fn validate_max_size(&self, max_bytes: usize) -> Result<()> {
        if self.bytes.len() > max_bytes {
            return Err(SyathirError::Validation(format!(
                "File '{}' exceeds maximum allowed size of {} bytes (actual: {} bytes)",
                self.original_name,
                max_bytes,
                self.bytes.len()
            )));
        }
        Ok(())
    }

    /// Validate that file extension matches one of the allowed extensions.
    pub fn validate_extensions(&self, allowed: &[&str]) -> Result<()> {
        let ext = self.extension().ok_or_else(|| {
            SyathirError::Validation(format!(
                "File '{}' has no extension, allowed: {:?}",
                self.original_name, allowed
            ))
        })?;

        if !allowed.iter().any(|&a| a.eq_ignore_ascii_case(&ext)) {
            return Err(SyathirError::Validation(format!(
                "File extension '{}' is not allowed. Permitted: {:?}",
                ext, allowed
            )));
        }
        Ok(())
    }

    /// Validate that MIME type matches one of the allowed MIME types.
    pub fn validate_mime_types(&self, allowed: &[&str]) -> Result<()> {
        let mime = self
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        if !allowed.iter().any(|&a| a.eq_ignore_ascii_case(mime)) {
            return Err(SyathirError::Validation(format!(
                "MIME type '{}' is not allowed. Permitted: {:?}",
                mime, allowed
            )));
        }
        Ok(())
    }

    /// Store file with a generated unique UUID filename into target storage disk.
    /// Returns the stored relative path (e.g. "avatars/550e8400-e29b-41d4-a716-446655440000.png").
    pub async fn store(&self, disk_name: &str, folder: &str, storage: &Storage) -> Result<String> {
        let ext_suffix = self
            .extension()
            .map(|ext| format!(".{ext}"))
            .unwrap_or_default();
        let filename = format!("{}{}", Uuid::new_v4(), ext_suffix);
        self.store_as(disk_name, folder, &filename, storage).await
    }

    /// Store file with an explicit filename into target storage disk.
    pub async fn store_as(
        &self,
        disk_name: &str,
        folder: &str,
        filename: &str,
        storage: &Storage,
    ) -> Result<String> {
        let clean_folder = folder.trim_matches(['/', '\\']);
        let clean_filename = filename.trim_matches(['/', '\\']);

        let target_path = if clean_folder.is_empty() {
            clean_filename.to_string()
        } else {
            format!("{clean_folder}/{clean_filename}")
        };

        storage
            .disk(disk_name)?
            .put(&target_path, &self.bytes)
            .await?;

        Ok(target_path)
    }
}
