//! Uploaded file representation and ergonomic validation supporting Memory and Spooled Disk storage.

use std::path::{Path, PathBuf};
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use crate::storage::{Disk, Storage};

/// Underlying storage mechanism for an uploaded file.
#[derive(Debug, Clone)]
pub enum FileStorage {
    /// File payload retained entirely in RAM.
    Memory(Vec<u8>),
    /// File payload spooled into a temporary file on disk (to prevent RAM exhaustion / OOM).
    Spooled(PathBuf),
}

#[derive(Debug)]
struct SpooledFileGuard(PathBuf);

impl Drop for SpooledFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// Rich uploaded file abstraction supporting in-memory, disk-spooled storage, validation, and storage persistence.
#[derive(Debug, Clone)]
pub struct UploadedFile {
    /// Field name in the HTTP form submission.
    pub field_name: String,
    /// Client-supplied filename (e.g. "report.pdf").
    pub client_filename: Option<String>,
    /// MIME content type (e.g. "image/png").
    pub content_type: Option<String>,
    /// File size in bytes.
    pub size: usize,
    /// Underlying storage (Memory or Disk Spool).
    pub storage: FileStorage,
    spool_guard: Option<std::sync::Arc<SpooledFileGuard>>,
}

impl UploadedFile {
    /// Creates a new uploaded file stored in memory.
    pub fn memory(
        field_name: String,
        client_filename: Option<String>,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        let size = bytes.len();
        Self {
            field_name,
            client_filename,
            content_type,
            size,
            storage: FileStorage::Memory(bytes),
            spool_guard: None,
        }
    }

    /// Creates a new uploaded file spooled to disk.
    /// Automatically cleans up the temporary file when the last reference to this `UploadedFile` is dropped.
    pub fn spooled(
        field_name: String,
        client_filename: Option<String>,
        content_type: Option<String>,
        size: usize,
        path: PathBuf,
    ) -> Self {
        let actual_size = std::fs::metadata(&path)
            .map(|m| (m.len() as usize).max(size))
            .unwrap_or(size);
        let guard = std::sync::Arc::new(SpooledFileGuard(path.clone()));
        Self {
            field_name,
            client_filename,
            content_type,
            size: actual_size,
            storage: FileStorage::Spooled(path),
            spool_guard: Some(guard),
        }
    }

    /// Construct a new in-memory uploaded file (backward compatibility).
    pub fn new(
        field_name: impl Into<String>,
        original_name: impl Into<String>,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        let orig = original_name.into();
        Self::memory(field_name.into(), Some(orig), content_type, bytes)
    }

    /// Field name in form submission.
    pub fn field_name(&self) -> &str {
        &self.field_name
    }

    /// Original client-supplied filename, if provided.
    pub fn original_name(&self) -> &str {
        self.client_filename.as_deref().unwrap_or("")
    }

    /// Detected or declared MIME type.
    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    /// File size in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Whether the file contains 0 bytes.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Whether this file exceeded the memory threshold and was spooled to disk.
    pub fn is_spooled(&self) -> bool {
        matches!(self.storage, FileStorage::Spooled(_)) || self.spool_guard.is_some()
    }

    /// Spooled disk path if stored on disk.
    pub fn spooled_path(&self) -> Option<&Path> {
        match &self.storage {
            FileStorage::Spooled(path) => Some(path.as_path()),
            FileStorage::Memory(_) => None,
        }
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

    /// Clean sanitized filename, preventing directory traversal attacks across Unix and Windows paths.
    pub fn sanitized_filename(&self) -> String {
        let base = self.client_filename.as_deref().unwrap_or("file").trim();
        let leaf = base.rsplit(['/', '\\']).next().unwrap_or("file").trim();
        let clean = Path::new(leaf)
            .file_name()
            .and_then(|f| f.to_str())
            .filter(|s| !s.is_empty() && *s != "." && *s != "..")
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

    /// Validate that file size does not exceed the allowed threshold.
    pub fn validate_max_size(&self, max_bytes: usize) -> Result<()> {
        let mut effective_size = self.size;
        if let FileStorage::Spooled(ref path) = self.storage {
            if let Ok(meta) = std::fs::metadata(path) {
                effective_size = effective_size.max(meta.len() as usize);
            }
        }
        if effective_size > max_bytes {
            return Err(SyathirError::Validation(format!(
                "File '{}' exceeds maximum allowed size of {} bytes (actual: {} bytes)",
                self.original_name(),
                max_bytes,
                effective_size
            )));
        }
        Ok(())
    }

    /// Validate that file extension matches one of the allowed extensions.
    pub fn validate_extensions(&self, allowed: &[&str]) -> Result<()> {
        let ext = self.extension().ok_or_else(|| {
            SyathirError::Validation(format!(
                "File '{}' has no extension, allowed: {:?}",
                self.original_name(),
                allowed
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

    /// Alias for `validate_extensions`.
    pub fn validate_extension(&self, allowed: &[&str]) -> Result<()> {
        self.validate_extensions(allowed)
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

    /// Alias for `validate_mime_types`.
    pub fn validate_mime(&self, allowed: &[&str]) -> Result<()> {
        self.validate_mime_types(allowed)
    }

    /// Retrieve full file bytes into memory.
    ///
    /// Guarded by a 50MB safety ceiling for spooled files to prevent accidental
    /// OOM exhaustion. Larger files should be streamed or written using [`write_to`].
    pub async fn bytes(&self) -> Result<Vec<u8>> {
        match &self.storage {
            FileStorage::Memory(b) => Ok(b.clone()),
            FileStorage::Spooled(path) => {
                let metadata = tokio::fs::metadata(path).await?;
                const MAX_IN_MEMORY_READ_LIMIT: u64 = 50 * 1024 * 1024; // 50 MB
                if metadata.len() > MAX_IN_MEMORY_READ_LIMIT {
                    return Err(SyathirError::Validation(format!(
                        "File size ({} bytes) exceeds in-memory bytes() safety ceiling of 50MB; stream file or use write_to() instead",
                        metadata.len()
                    )));
                }
                let data = tokio::fs::read(path).await?;
                Ok(data)
            }
        }
    }

    /// Write uploaded file directly to local filesystem.
    /// If spooled to disk, performs an optimized filesystem copy.
    pub async fn write_to(&self, destination_path: impl AsRef<Path>) -> Result<()> {
        let dest = destination_path.as_ref();
        let path_str = dest.to_string_lossy();
        if path_str.contains('\0') {
            return Err(SyathirError::Validation(
                "Null byte detected in destination path".to_string(),
            ));
        }
        for component in dest.components() {
            if let std::path::Component::ParentDir = component {
                return Err(SyathirError::Validation(
                    "Path traversal ('..') detected in destination path".to_string(),
                ));
            }
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }

        match &self.storage {
            FileStorage::Memory(b) => {
                tokio::fs::write(dest, b).await?;
            }
            FileStorage::Spooled(src_path) => {
                tokio::fs::copy(src_path, dest).await?;
            }
        }
        Ok(())
    }

    /// Store file with a generated unique UUID filename into target storage disk.
    /// Returns the stored relative path (e.g. "avatars/550e8400-e29b-41d4-a716-446655440000.png").
    pub async fn store(&self, disk_name: &str, folder: &str, storage: &Storage) -> Result<String> {
        let filename = self.hash_filename();
        self.store_as(disk_name, folder, &filename, storage).await
    }

    /// Open an async reader for streaming file content without full memory buffering.
    pub async fn open_reader(&self) -> Result<Box<dyn tokio::io::AsyncRead + Unpin + Send>> {
        match &self.storage {
            FileStorage::Memory(b) => {
                let cursor = std::io::Cursor::new(b.clone());
                Ok(Box::new(cursor))
            }
            FileStorage::Spooled(path) => {
                let file = tokio::fs::File::open(path).await?;
                Ok(Box::new(file))
            }
        }
    }

    /// Store file with an explicit filename into target storage disk.
    pub async fn store_as(
        &self,
        disk_name: &str,
        folder: &str,
        filename: &str,
        storage: &Storage,
    ) -> Result<String> {
        let disk = storage.disk(disk_name)?;
        self.store_as_on_disk(disk, folder, filename).await
    }

    /// Store file onto a [`Disk`] using an auto-generated unique filename.
    pub async fn store_to_disk(&self, disk: &Disk, folder: &str) -> Result<String> {
        let filename = self.hash_filename();
        self.store_as_on_disk(disk, folder, &filename).await
    }

    /// Store file onto a [`Disk`] with an explicit filename.
    /// Streams directly from disk if file was spooled, completely preventing RAM exhaustion.
    pub async fn store_as_on_disk(
        &self,
        disk: &Disk,
        folder: &str,
        filename: &str,
    ) -> Result<String> {
        let clean_folder = folder.trim_matches(['/', '\\']);
        let clean_filename = filename.trim_matches(['/', '\\']);
        if clean_filename.is_empty()
            || clean_filename == "."
            || clean_filename == ".."
            || clean_filename.contains("..")
            || clean_filename.contains(['/', '\\', '\0'])
        {
            return Err(SyathirError::Validation(format!(
                "Invalid upload target filename '{filename}'"
            )));
        }

        let target_path = if clean_folder.is_empty() {
            clean_filename.to_string()
        } else {
            format!("{clean_folder}/{clean_filename}")
        };
        let target_path = crate::storage::LocalDisk::validate_relative_path(&target_path)?.to_string();

        match &self.storage {
            FileStorage::Memory(bytes) => {
                disk.put(&target_path, bytes).await?;
            }
            FileStorage::Spooled(path) => {
                let file = tokio::fs::File::open(path).await?;
                disk.put_stream(&target_path, Box::new(file)).await?;
            }
        }

        Ok(target_path)
    }
}
