use std::path::{Path, PathBuf};
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use crate::storage::{Disk, Storage};

#[derive(Debug, Clone)]
pub enum FileStorage {
    Memory(Vec<u8>),

    Spooled(PathBuf),
}

#[derive(Debug)]
struct SpooledFileGuard(PathBuf);

impl Drop for SpooledFileGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

#[derive(Debug, Clone)]
pub struct UploadedFile {
    pub field_name: String,

    pub client_filename: Option<String>,

    pub content_type: Option<String>,

    pub size: usize,

    pub storage: FileStorage,
    spool_guard: Option<std::sync::Arc<SpooledFileGuard>>,
}

impl UploadedFile {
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

    pub fn new(
        field_name: impl Into<String>,
        original_name: impl Into<String>,
        content_type: Option<String>,
        bytes: Vec<u8>,
    ) -> Self {
        let orig = original_name.into();
        Self::memory(field_name.into(), Some(orig), content_type, bytes)
    }

    pub fn field_name(&self) -> &str {
        &self.field_name
    }

    pub fn original_name(&self) -> &str {
        self.client_filename.as_deref().unwrap_or("")
    }

    pub fn content_type(&self) -> Option<&str> {
        self.content_type.as_deref()
    }

    pub fn size(&self) -> usize {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    pub fn is_spooled(&self) -> bool {
        matches!(self.storage, FileStorage::Spooled(_)) || self.spool_guard.is_some()
    }

    pub fn spooled_path(&self) -> Option<&Path> {
        match &self.storage {
            FileStorage::Spooled(path) => Some(path.as_path()),
            FileStorage::Memory(_) => None,
        }
    }

    pub fn extension(&self) -> Option<String> {
        self.client_filename.as_deref().and_then(|fname| {
            Path::new(fname)
                .extension()
                .and_then(|ext| ext.to_str())
                .map(|ext| ext.to_ascii_lowercase())
        })
    }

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

    pub fn hash_filename(&self) -> String {
        let id = Uuid::new_v4();
        if let Some(ext) = self.extension() {
            let safe_chars = !ext.is_empty()
                && ext.len() <= 16
                && ext.chars().all(|c| c.is_ascii_alphanumeric());
            let active_web_ext = matches!(
                ext.as_str(),
                "html"
                    | "htm"
                    | "xhtml"
                    | "svg"
                    | "svgz"
                    | "js"
                    | "mjs"
                    | "cjs"
                    | "php"
                    | "phtml"
                    | "asp"
                    | "aspx"
                    | "jsp"
                    | "xml"
                    | "xsl"
                    | "swf"
            );
            if safe_chars && !active_web_ext {
                return format!("{id}.{ext}");
            }
        }
        id.to_string()
    }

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

    pub async fn bytes(&self) -> Result<Vec<u8>> {
        match &self.storage {
            FileStorage::Memory(b) => Ok(b.clone()),
            FileStorage::Spooled(path) => {
                let metadata = tokio::fs::metadata(path).await?;
                let max_in_memory_read_limit: u64 =
                    syathir_core::env_parse("UPLOAD_MAX_IN_MEMORY_BYTES", 50 * 1024 * 1024)
                        .unwrap_or(50 * 1024 * 1024);
                if metadata.len() > max_in_memory_read_limit {
                    return Err(SyathirError::Validation(format!(
                        "File size ({} bytes) exceeds in-memory bytes() safety ceiling of {} bytes; stream file or use write_to() instead",
                        metadata.len(),
                        max_in_memory_read_limit
                    )));
                }
                let data = tokio::fs::read(path).await?;
                Ok(data)
            }
        }
    }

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

    pub async fn store(&self, disk_name: &str, folder: &str, storage: &Storage) -> Result<String> {
        let filename = self.hash_filename();
        self.store_as(disk_name, folder, &filename, storage).await
    }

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

    pub async fn store_to_disk(&self, disk: &Disk, folder: &str) -> Result<String> {
        let filename = self.hash_filename();
        self.store_as_on_disk(disk, folder, &filename).await
    }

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
        let target_path =
            crate::storage::LocalDisk::validate_relative_path(&target_path)?.to_string();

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
