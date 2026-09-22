//! File representation for multipart uploads supporting in-memory and disk-spooled storage.

use std::path::{Path, PathBuf};
use syathir_core::Result;
use uuid::Uuid;

/// Underlying storage mechanism for an uploaded file.
#[derive(Debug, Clone)]
pub enum FileStorage {
    /// File payload retained entirely in RAM.
    Memory(Vec<u8>),
    /// File payload spooled into a temporary file on disk (to prevent RAM exhaustion / OOM).
    Spooled(PathBuf),
}

/// Represents an uploaded file from a multipart form request.
#[derive(Debug, Clone)]
pub struct UploadedFile {
    /// Form field name
    pub field_name: String,
    /// Client-supplied filename, if provided
    pub client_filename: Option<String>,
    /// Content-Type header of the part
    pub content_type: Option<String>,
    /// Total size in bytes
    pub size: usize,
    /// Storage location (RAM or Spooled on Disk)
    pub storage: FileStorage,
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
        }
    }

    /// Creates a new uploaded file spooled to disk.
    pub fn spooled(
        field_name: String,
        client_filename: Option<String>,
        content_type: Option<String>,
        size: usize,
        path: PathBuf,
    ) -> Self {
        Self {
            field_name,
            client_filename,
            content_type,
            size,
            storage: FileStorage::Spooled(path),
        }
    }

    /// Total file size in bytes.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Whether the file contains 0 bytes.
    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Whether this file exceeded the memory threshold and was spooled to disk.
    pub fn is_spooled(&self) -> bool {
        matches!(self.storage, FileStorage::Spooled(_))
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

    /// Retrieve full file bytes into memory.
    pub async fn bytes(&self) -> Result<Vec<u8>> {
        match &self.storage {
            FileStorage::Memory(b) => Ok(b.clone()),
            FileStorage::Spooled(path) => {
                let data = tokio::fs::read(path).await?;
                Ok(data)
            }
        }
    }

    /// Write uploaded file directly to local filesystem.
    /// If spooled to disk, performs an optimized filesystem copy.
    pub async fn write_to(&self, destination_path: impl AsRef<Path>) -> Result<()> {
        let dest = destination_path.as_ref();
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
        let bytes = self.bytes().await?;
        disk.put(&full_path, &bytes).await?;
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
        let bytes = self.bytes().await?;
        disk.put(&full_path, &bytes).await?;
        Ok(full_path)
    }
}
