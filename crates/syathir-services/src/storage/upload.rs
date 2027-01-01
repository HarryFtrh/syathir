use std::path::{Path, PathBuf};
use syathir_core::{Result, SyathirError};
use uuid::Uuid;

use crate::storage::{Disk, Storage};

/// Enumeration of `FileStorage` variants for upload.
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

/// `UploadedFile` type for upload.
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

    pub fn spooled_with_known_size(
        field_name: String,
        client_filename: Option<String>,
        content_type: Option<String>,
        size: usize,
        path: PathBuf,
    ) -> Self {
        let guard = std::sync::Arc::new(SpooledFileGuard(path.clone()));
        Self {
            field_name,
            client_filename,
            content_type,
            size,
            storage: FileStorage::Spooled(path),
            spool_guard: Some(guard),
        }
    }

    pub fn spooled(
        field_name: String,
        client_filename: Option<String>,
        content_type: Option<String>,
        size: usize,
        path: PathBuf,
    ) -> Self {
        let actual_size = std::fs::metadata(&path).map_or(size, |m| (m.len() as usize).max(size));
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
                .map(str::to_ascii_lowercase)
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
                    | "shtml"
                    | "mhtml"
                    | "mht"
                    | "xhtml"
                    | "svg"
                    | "svgz"
                    | "js"
                    | "mjs"
                    | "cjs"
                    | "php"
                    | "phtml"
                    | "phar"
                    | "pht"
                    | "asp"
                    | "aspx"
                    | "jsp"
                    | "jspx"
                    | "cgi"
                    | "xml"
                    | "xsl"
                    | "xslt"
                    | "swf"
                    | "wasm"
                    | "exe"
                    | "sh"
                    | "bat"
                    | "cmd"
                    | "ps1"
                    | "msi"
                    | "dll"
                    | "com"
                    | "vbs"
                    | "hta"
                    | "jar"
                    | "scr"
                    | "py"
                    | "rb"
                    | "pl"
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

    /// Async variant of [`Self::validate_max_size`] that avoids blocking Tokio workers on spooled uploads.
    pub async fn validate_max_size_async(&self, max_bytes: usize) -> Result<()> {
        let mut effective_size = self.size;
        if let FileStorage::Spooled(ref path) = self.storage {
            if let Ok(meta) = tokio::fs::metadata(path).await {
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
                "File extension '{ext}' is not allowed. Permitted: {allowed:?}"
            )));
        }
        Ok(())
    }

    pub fn validate_mime_types(&self, allowed: &[&str]) -> Result<()> {
        let raw_mime = self
            .content_type
            .as_deref()
            .unwrap_or("application/octet-stream");
        let claimed_mime = normalize_mime(raw_mime);
        let allowed_norm: Vec<String> = allowed.iter().map(|a| normalize_mime(a)).collect();
        if !allowed_norm.iter().any(|a| a == &claimed_mime) {
            return Err(SyathirError::Validation(format!(
                "MIME type '{raw_mime}' is not allowed. Permitted: {allowed:?}"
            )));
        }
        // Inspect leading 4 KiB of magic bytes so >= 512 bytes of leading whitespace cannot evade HTML/SVG sniffing.
        const SNIFF_WINDOW_BYTES: usize = 4096;
        let sample: Vec<u8> = match &self.storage {
            FileStorage::Memory(b) => b.iter().copied().take(SNIFF_WINDOW_BYTES).collect(),
            FileStorage::Spooled(path) => {
                use std::io::Read;
                let mut f = std::fs::File::open(path)?;
                let mut buf = vec![0u8; SNIFF_WINDOW_BYTES];
                let n = f.read(&mut buf)?;
                buf.truncate(n);
                buf
            }
        };
        if let Some(detected) = sniff_magic_mime(&sample) {
            let matches_allowed = allowed_norm.iter().any(|a| a == detected);
            let matches_claimed = detected == claimed_mime
                || (detected == "application/zip" && is_zip_container_mime(&claimed_mime));
            let matches_zip_container =
                detected == "application/zip" && is_zip_container_mime(&claimed_mime);
            if (!matches_allowed && !matches_zip_container) || !matches_claimed {
                return Err(SyathirError::Validation(format!(
                    "Detected file content type '{detected}' does not match claimed MIME type '{claimed_mime}' or allowed MIME types: {allowed:?}"
                )));
            }
        } else if is_magic_verifiable_mime(&claimed_mime) {
            return Err(SyathirError::Validation(format!(
                "File content magic bytes did not match claimed binary MIME type '{claimed_mime}'"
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

    /// Async wrapper around [`Self::write_to_within`] that offloads filesystem confinement,
    /// directory creation, and file copy onto Tokio's blocking thread pool.
    pub async fn write_to_within_async(
        &self,
        base_dir: impl Into<PathBuf>,
        relative_path: impl Into<String>,
    ) -> Result<PathBuf> {
        let this = self.clone();
        let base_dir = base_dir.into();
        let relative_path = relative_path.into();
        tokio::task::spawn_blocking(move || this.write_to_within(&base_dir, &relative_path))
            .await
            .map_err(|e| SyathirError::Internal(format!("Upload write task panicked: {e}")))?
    }

    /// Safely writes the uploaded file to `relative_path` strictly confined within `base_dir`.
    ///
    /// Rejects empty paths, null bytes, absolute paths (leading `/` or `\`), parent-directory
    /// traversal (`..`), Windows drive prefixes, and any symlink along the path. Uses `O_NOFOLLOW`
    /// on Unix when opening the destination file.
    pub fn write_to_within(&self, base_dir: &Path, relative_path: &str) -> Result<PathBuf> {
        if relative_path.is_empty() {
            return Err(SyathirError::Validation(
                "Upload destination relative path cannot be empty".to_string(),
            ));
        }
        if relative_path.contains('\0') {
            return Err(SyathirError::Validation(
                "Null byte detected in upload destination path".to_string(),
            ));
        }
        if relative_path.starts_with('/') || relative_path.starts_with('\\') {
            return Err(SyathirError::Validation(
                "Absolute path is forbidden in upload destination".to_string(),
            ));
        }
        let raw_bytes = relative_path.as_bytes();
        if raw_bytes.len() >= 2 && raw_bytes[0].is_ascii_alphabetic() && raw_bytes[1] == b':' {
            return Err(SyathirError::Validation(
                "Windows drive prefix is forbidden in upload destination".to_string(),
            ));
        }
        for seg in relative_path.split(['/', '\\']) {
            if seg == ".." {
                return Err(SyathirError::Validation(
                    "Path traversal ('..') detected in upload destination path".to_string(),
                ));
            }
        }

        let rel = Path::new(relative_path);
        let mut normal_count = 0usize;
        for component in rel.components() {
            match component {
                std::path::Component::Normal(_) => normal_count += 1,
                std::path::Component::ParentDir => {
                    return Err(SyathirError::Validation(
                        "Path traversal ('..') detected in upload destination path".to_string(),
                    ));
                }
                std::path::Component::RootDir | std::path::Component::Prefix(_) => {
                    return Err(SyathirError::Validation(
                        "Absolute or prefixed path is forbidden in upload destination".to_string(),
                    ));
                }
                std::path::Component::CurDir => {
                    return Err(SyathirError::Validation(
                        "Relative current-dir segment ('.') is forbidden in upload destination"
                            .to_string(),
                    ));
                }
            }
        }
        if normal_count == 0 {
            return Err(SyathirError::Validation(
                "Upload destination path must contain a filename".to_string(),
            ));
        }

        let canon_base = std::fs::canonicalize(base_dir)
            .map_err(|e| SyathirError::Validation(format!("Invalid upload base directory: {e}")))?;
        if !canon_base.is_dir() {
            return Err(SyathirError::Validation(
                "Upload base path must be a directory".to_string(),
            ));
        }

        // Check every path component under base_dir for symlinks before creating directories.
        let mut cur = canon_base.clone();
        for component in rel.components() {
            cur.push(component);
            if let Ok(meta) = std::fs::symlink_metadata(&cur) {
                if meta.file_type().is_symlink() {
                    return Err(SyathirError::Validation(
                        "Symlink detected in upload destination path".to_string(),
                    ));
                }
            }
        }

        let parent = cur.parent().ok_or_else(|| {
            SyathirError::Validation("Invalid upload destination path".to_string())
        })?;
        std::fs::create_dir_all(parent)?;

        // Re-verify no component became a symlink and canonical parent stays within canon_base.
        let mut verify_cur = canon_base.clone();
        for component in rel.components() {
            verify_cur.push(component);
            if let Ok(meta) = std::fs::symlink_metadata(&verify_cur) {
                if meta.file_type().is_symlink() {
                    return Err(SyathirError::Validation(
                        "Symlink detected in upload destination path".to_string(),
                    ));
                }
            }
        }

        let canon_parent = std::fs::canonicalize(parent)?;
        if !canon_parent.starts_with(&canon_base) {
            return Err(SyathirError::Validation(
                "Resolved upload destination escapes base directory".to_string(),
            ));
        }

        let file_name = cur.file_name().ok_or_else(|| {
            SyathirError::Validation("Upload destination must be a file path".to_string())
        })?;
        let final_path = canon_parent.join(file_name);
        if !final_path.starts_with(&canon_base) || final_path == canon_base {
            return Err(SyathirError::Validation(
                "Resolved upload destination escapes base directory".to_string(),
            ));
        }
        if let Ok(meta) = std::fs::symlink_metadata(&final_path) {
            if meta.file_type().is_symlink() {
                return Err(SyathirError::Validation(
                    "Refusing to write upload through a symlink destination".to_string(),
                ));
            }
        }

        let mut std_opts = std::fs::OpenOptions::new();
        std_opts.write(true).create(true).truncate(true);
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std_opts.custom_flags(crate::storage::O_NOFOLLOW);
        }

        let mut out = std_opts.open(&final_path).map_err(|e| {
            #[cfg(target_os = "linux")]
            if e.raw_os_error() == Some(40) {
                return SyathirError::Validation(
                    "Symlink escape detected in upload destination".to_string(),
                );
            }
            #[cfg(any(
                target_os = "macos",
                target_os = "freebsd",
                target_os = "openbsd",
                target_os = "netbsd",
                target_os = "dragonfly"
            ))]
            if e.raw_os_error() == Some(62) {
                return SyathirError::Validation(
                    "Symlink escape detected in upload destination".to_string(),
                );
            }
            SyathirError::Io(e)
        })?;

        use std::io::Write;
        match &self.storage {
            FileStorage::Memory(b) => {
                out.write_all(b)?;
                out.flush()?;
            }
            FileStorage::Spooled(src_path) => {
                let mut src = std::fs::File::open(src_path)?;
                std::io::copy(&mut src, &mut out)?;
                out.flush()?;
            }
        }

        Ok(final_path)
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
            if component == std::path::Component::ParentDir {
                return Err(SyathirError::Validation(
                    "Path traversal ('..') detected in destination path".to_string(),
                ));
            }
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        if let Ok(meta) = tokio::fs::symlink_metadata(dest).await {
            if meta.file_type().is_symlink() {
                return Err(SyathirError::Validation(
                    "Refusing to write upload through a symlink destination".to_string(),
                ));
            }
        }

        let mut std_opts = std::fs::OpenOptions::new();
        std_opts.write(true).create(true).truncate(true);
        #[cfg(any(
            target_os = "linux",
            target_os = "macos",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        {
            use std::os::unix::fs::OpenOptionsExt;
            std_opts.custom_flags(crate::storage::O_NOFOLLOW);
        }
        let mut out = tokio::fs::OpenOptions::from(std_opts).open(dest).await?;
        match &self.storage {
            FileStorage::Memory(b) => {
                use tokio::io::AsyncWriteExt;
                out.write_all(b).await?;
                out.flush().await?;
            }
            FileStorage::Spooled(src_path) => {
                let mut src = tokio::fs::File::open(src_path).await?;
                tokio::io::copy(&mut src, &mut out).await?;
                use tokio::io::AsyncWriteExt;
                out.flush().await?;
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

fn normalize_mime(raw: &str) -> String {
    let base = raw
        .split(';')
        .next()
        .unwrap_or("")
        .trim()
        .to_ascii_lowercase();
    if base == "image/jpg" {
        "image/jpeg".to_string()
    } else {
        base
    }
}

fn is_zip_container_mime(norm_mime: &str) -> bool {
    matches!(
        norm_mime,
        "application/zip" | "application/x-zip-compressed" | "application/epub+zip"
    ) || norm_mime.starts_with("application/vnd.openxmlformats-officedocument.")
        || norm_mime.starts_with("application/vnd.oasis.opendocument.")
}

fn sniff_magic_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        return Some("image/png");
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some("image/jpeg");
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some("image/gif");
    }
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some("image/webp");
    }
    if bytes.starts_with(b"%PDF-") {
        return Some("application/pdf");
    }
    if bytes.starts_with(&[0x50, 0x4B, 0x03, 0x04]) {
        return Some("application/zip");
    }
    // Validate BMP file header + DIB header size (BITMAPCOREHEADER=12, BITMAPINFOHEADER=40,
    // BITMAPV2INFOHEADER=52, BITMAPV3INFOHEADER=56, BITMAPV4HEADER=108, BITMAPV5HEADER=124)
    // so ASCII text/CSV files beginning with "BM" are not misclassified as BMP images.
    if bytes.len() >= 18 && bytes.starts_with(b"BM") {
        let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
        if matches!(dib_size, 12 | 40 | 52 | 56 | 108 | 124) {
            return Some("image/bmp");
        }
    }
    // Strip optional UTF-8 BOM before checking markup signatures.
    let without_bom = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    let trimmed = without_bom
        .iter()
        .copied()
        .skip_while(u8::is_ascii_whitespace)
        .take(512)
        .collect::<Vec<u8>>();
    // Only apply HTML/SVG sniffing to markup-like payloads starting with '<' so valid
    // JSON (`{`/`[`), CSV, or plain text containing literal `<script` text is not rejected.
    if trimmed.first() == Some(&b'<') {
        let lower = String::from_utf8_lossy(&trimmed).to_ascii_lowercase();
        if lower.starts_with("<svg") || (lower.starts_with("<?xml") && lower.contains("<svg")) {
            return Some("image/svg+xml");
        }
        if lower.starts_with("<!doctype html")
            || lower.starts_with("<html")
            || lower.starts_with("<script")
            || lower.starts_with("<iframe")
            || lower.contains("<script")
            || lower.contains("<html")
            || lower.contains("<!doctype html")
            || lower.contains("<iframe")
            || lower.contains("onerror=")
            || lower.contains("onload=")
        {
            return Some("text/html");
        }
    }
    None
}

fn is_magic_verifiable_mime(mime: &str) -> bool {
    let norm = normalize_mime(mime);
    matches!(
        norm.as_str(),
        "image/png"
            | "image/jpeg"
            | "image/gif"
            | "image/webp"
            | "image/bmp"
            | "application/pdf"
            | "application/zip"
    ) || is_zip_container_mime(&norm)
}

#[cfg(test)]
mod mime_regression_tests {
    use super::*;

    fn mem_upload(filename: &str, content_type: &str, data: &[u8]) -> UploadedFile {
        UploadedFile::new(
            "file",
            filename,
            Some(content_type.to_string()),
            data.to_vec(),
        )
    }

    #[test]
    fn accepts_ooxml_docx_with_zip_magic() {
        let docx_bytes = b"PK\x03\x04\x14\x00\x00\x00\x08\x00dummy_docx_payload";
        let file = mem_upload(
            "report.docx",
            "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
            docx_bytes,
        );
        assert!(file
            .validate_mime_types(&[
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
            ])
            .is_ok());
    }

    #[test]
    fn accepts_csv_starting_with_bm_and_charset_param() {
        let csv_bytes = b"BM_CODE,NAME,DESC\nBM01,Widget,\"contains <script> literally\"\n";
        let file = mem_upload("export.csv", "text/csv; charset=utf-8", csv_bytes);
        assert!(file.validate_mime_types(&["text/csv"]).is_ok());
    }

    #[test]
    fn accepts_json_containing_html_like_strings() {
        let json_bytes = br#"{"note":"<script>alert(1)</script>","handler":"onerror=foo"}"#;
        let file = mem_upload("data.json", "application/json; charset=utf-8", json_bytes);
        assert!(file.validate_mime_types(&["application/json"]).is_ok());
    }

    #[test]
    fn accepts_image_jpg_alias_for_jpeg_magic() {
        let jpeg_bytes = [0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, b'J', b'F', b'I', b'F'];
        let file = mem_upload("photo.jpg", "image/jpg", &jpeg_bytes);
        assert!(file.validate_mime_types(&["image/jpg"]).is_ok());
        assert!(file.validate_mime_types(&["image/jpeg"]).is_ok());
    }

    #[test]
    fn still_rejects_html_and_svg_spoofed_as_png() {
        let html = mem_upload(
            "evil.png",
            "image/png",
            b"<html><script>alert(1)</script></html>",
        );
        assert!(html.validate_mime_types(&["image/png"]).is_err());

        let svg = mem_upload("evil.png", "image/png", b"<svg onload=\"alert(1)\"></svg>");
        assert!(svg.validate_mime_types(&["image/png"]).is_err());
    }

    #[test]
    fn write_to_within_enforces_base_dir_confinement() {
        let base = tempfile::tempdir().unwrap();
        let outside = tempfile::tempdir().unwrap();
        let file = mem_upload("doc.txt", "text/plain", b"safe-content");

        // Valid nested relative path succeeds.
        let written = file
            .write_to_within(base.path(), "nested/dir/doc.txt")
            .unwrap();
        assert!(written.starts_with(std::fs::canonicalize(base.path()).unwrap()));
        assert_eq!(std::fs::read(&written).unwrap(), b"safe-content");

        // Rejects empty, null bytes, absolute paths, Windows drive prefixes, and traversal.
        assert!(file.write_to_within(base.path(), "").is_err());
        assert!(file.write_to_within(base.path(), "a\0b.txt").is_err());
        assert!(file.write_to_within(base.path(), "/etc/passwd").is_err());
        assert!(file.write_to_within(base.path(), "\\etc\\passwd").is_err());
        assert!(file
            .write_to_within(base.path(), "C:\\Windows\\win.ini")
            .is_err());
        assert!(file.write_to_within(base.path(), "C:evil.txt").is_err());
        assert!(file.write_to_within(base.path(), "../escape.txt").is_err());
        assert!(file
            .write_to_within(base.path(), "nested/../../escape.txt")
            .is_err());
        assert!(file
            .write_to_within(base.path(), "nested\\..\\escape.txt")
            .is_err());

        // Rejects intermediate and leaf symlinks on Unix.
        #[cfg(unix)]
        {
            let link_dir = base.path().join("escape_link");
            std::os::unix::fs::symlink(outside.path(), &link_dir).unwrap();
            assert!(file
                .write_to_within(base.path(), "escape_link/pwned.txt")
                .is_err());
            assert!(!outside.path().join("pwned.txt").exists());

            let leaf_target = outside.path().join("target.txt");
            std::fs::write(&leaf_target, b"original").unwrap();
            let leaf_link = base.path().join("leaf_link.txt");
            std::os::unix::fs::symlink(&leaf_target, &leaf_link).unwrap();
            assert!(file.write_to_within(base.path(), "leaf_link.txt").is_err());
            assert_eq!(std::fs::read(&leaf_target).unwrap(), b"original");
        }
    }
}
