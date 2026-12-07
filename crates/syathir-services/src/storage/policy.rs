//! Secure upload pipeline: magic-bytes validation, mandatory WebP image policy (with EXIF strip),
//! random UUIDv7 filenames, and transparent storage (pairs directly with [`crate::storage::EncryptedDisk`]).

use std::sync::Arc;

use syathir_core::{Result, SyathirError, UuidV7};

use crate::storage::Driver;

/// Policy governing how uploaded image files are handled.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageWebpMode {
    /// Automatically convert JPEG/PNG/GIF/BMP images to WebP (stripping EXIF/GPS metadata) using
    /// `cwebp -q <quality> -metadata none`. Already-WebP files pass through untouched.
    /// Non-image files (PDF, CSV, XLSX, etc.) are untouched if allowed.
    AutoConvert { quality: u8 },
    /// Reject any non-WebP image with `422 Validation` (zero external binary required; ideal when
    /// frontend converts to WebP before upload and backend enforces it strictly).
    StrictWebpOnly,
    /// Keep original validated image format without conversion.
    AllowOriginal,
}

/// Detected safe file kind derived strictly from file magic bytes (never from client filename/MIME).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedKind {
    Webp,
    Jpeg,
    Png,
    Gif,
    Bmp,
    Pdf,
}

impl DetectedKind {
    pub fn is_image(self) -> bool {
        matches!(self, Self::Webp | Self::Jpeg | Self::Png | Self::Gif | Self::Bmp)
    }

    pub fn ext(self) -> &'static str {
        match self {
            Self::Webp => "webp",
            Self::Jpeg => "jpg",
            Self::Png => "png",
            Self::Gif => "gif",
            Self::Bmp => "bmp",
            Self::Pdf => "pdf",
        }
    }

    pub fn mime(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
            Self::Gif => "image/gif",
            Self::Bmp => "image/bmp",
            Self::Pdf => "application/pdf",
        }
    }
}

/// Detect file format strictly from leading magic bytes. Rejects HTML/SVG/JS/executables/unknowns.
pub fn detect_magic_kind(bytes: &[u8]) -> Option<DetectedKind> {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(DetectedKind::Webp);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(DetectedKind::Jpeg);
    }
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(DetectedKind::Png);
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(DetectedKind::Gif);
    }
    if bytes.len() >= 2 && &bytes[0..2] == b"BM" {
        return Some(DetectedKind::Bmp);
    }
    if bytes.len() >= 5 && &bytes[0..5] == b"%PDF-" {
        return Some(DetectedKind::Pdf);
    }
    None
}

/// Metadata returned after a file is validated, optionally converted to WebP, and stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub path: String,
    pub mime: &'static str,
    pub size: usize,
    pub converted_to_webp: bool,
}

/// Framework-native secure upload helper combining size cap, magic-bytes check, WebP enforcement,
/// random UUIDv7 paths, and transparent storage (including [`crate::storage::EncryptedDisk`]).
pub struct SecureUpload {
    disk: Arc<dyn Driver>,
    directory: String,
    max_bytes: usize,
    webp_mode: ImageWebpMode,
    allow_pdf: bool,
}

impl SecureUpload {
    /// Create a secure upload pipeline targeting `directory` on `disk`.
    /// Defaults: `10 MB` max size, `ImageWebpMode::StrictWebpOnly`, `allow_pdf = true`.
    pub fn new(disk: Arc<dyn Driver>, directory: impl Into<String>) -> Self {
        Self {
            disk,
            directory: directory.into().trim_matches('/').to_string(),
            max_bytes: 10 * 1024 * 1024,
            webp_mode: ImageWebpMode::StrictWebpOnly,
            allow_pdf: true,
        }
    }

    /// Configure WebP policy for uploaded images (`AutoConvert { quality }`, `StrictWebpOnly`, `AllowOriginal`).
    pub fn webp_mode(mut self, mode: ImageWebpMode) -> Self {
        self.webp_mode = mode;
        self
    }

    /// Set maximum allowed upload size in bytes.
    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    /// Allow or disallow PDF documents alongside images (default: `true`).
    pub fn allow_pdf(mut self, allow: bool) -> Self {
        self.allow_pdf = allow;
        self
    }

    /// Validate magic bytes, enforce/convert WebP for images, generate a safe UUIDv7 path, and persist.
    pub async fn store(&self, bytes: &[u8]) -> Result<StoredObject> {
        if bytes.is_empty() {
            return Err(SyathirError::Validation("Uploaded file is empty".into()));
        }
        if bytes.len() > self.max_bytes {
            return Err(SyathirError::Validation(format!(
                "Uploaded file exceeds maximum allowed size of {} bytes",
                self.max_bytes
            )));
        }

        let kind = detect_magic_kind(bytes).ok_or_else(|| {
            SyathirError::Validation(
                "Unsupported or unsafe file type (only validated WebP/JPEG/PNG/GIF/BMP images and PDF are permitted)".into(),
            )
        })?;

        if kind == DetectedKind::Pdf && !self.allow_pdf {
            return Err(SyathirError::Validation(
                "PDF uploads are not permitted on this endpoint".into(),
            ));
        }

        let (final_bytes, final_kind, converted) = if kind.is_image() && kind != DetectedKind::Webp {
            match self.webp_mode {
                ImageWebpMode::StrictWebpOnly => {
                    return Err(SyathirError::Validation(
                        "Only WebP images are accepted (convert image to WebP before uploading)".into(),
                    ));
                }
                ImageWebpMode::AutoConvert { quality } => {
                    let webp_bytes = convert_to_webp_via_cwebp(bytes, quality.clamp(1, 100)).await?;
                    (webp_bytes, DetectedKind::Webp, true)
                }
                ImageWebpMode::AllowOriginal => (bytes.to_vec(), kind, false),
            }
        } else {
            (bytes.to_vec(), kind, false)
        };

        let filename = format!("{}.{}", UuidV7::new(), final_kind.ext());
        let path = if self.directory.is_empty() {
            filename
        } else {
            format!("{}/{}", self.directory, filename)
        };

        self.disk.put(&path, &final_bytes).await?;

        Ok(StoredObject {
            path,
            mime: final_kind.mime(),
            size: final_bytes.len(),
            converted_to_webp: converted,
        })
    }
}

async fn convert_to_webp_via_cwebp(input: &[u8], quality: u8) -> Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::Command;

    let mut child = Command::new("cwebp")
        .args(["-q", &quality.to_string(), "-metadata", "none", "-quiet", "-o", "-", "--", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            SyathirError::Config(format!(
                "AutoConvert WebP requires `cwebp` installed on PATH (e.g. `apt install webp`), or use `ImageWebpMode::StrictWebpOnly`: {e}"
            ))
        })?;

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let run = async {
        // Drive stdin write and stdout/stderr reads concurrently to prevent OS pipe deadlocks.
        // Ignore BrokenPipe on stdin (cwebp exits early on malformed images) so stderr is still read.
        let write_fut = async {
            if let Some(ref mut s) = stdin {
                if let Err(e) = s.write_all(input).await {
                    if e.kind() != std::io::ErrorKind::BrokenPipe {
                        return Err(SyathirError::Internal(format!(
                            "Failed writing image to cwebp: {e}"
                        )));
                    }
                }
                let _ = s.shutdown().await;
            }
            drop(stdin.take());
            Ok::<(), SyathirError>(())
        };
        let stdout_fut = async {
            const MAX_WEBP_OUT: u64 = 25 * 1024 * 1024;
            let mut buf = Vec::new();
            if let Some(out) = stdout.take() {
                out.take(MAX_WEBP_OUT + 1)
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Failed reading cwebp stdout: {e}")))?;
            }
            if buf.len() > MAX_WEBP_OUT as usize {
                return Err(SyathirError::Validation(
                    "Converted WebP image exceeds maximum 25 MiB output size".into(),
                ));
            }
            Ok::<Vec<u8>, SyathirError>(buf)
        };
        let stderr_fut = async {
            const MAX_STDERR_OUT: u64 = 64 * 1024;
            let mut buf = Vec::new();
            if let Some(err) = stderr.take() {
                err.take(MAX_STDERR_OUT)
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|e| SyathirError::Internal(format!("Failed reading cwebp stderr: {e}")))?;
            }
            Ok::<Vec<u8>, SyathirError>(buf)
        };

        let (_, out_bytes, err_bytes) = tokio::try_join!(write_fut, stdout_fut, stderr_fut)?;
        let status = child
            .wait()
            .await
            .map_err(|e| SyathirError::Internal(format!("cwebp execution failed: {e}")))?;
        Ok::<(std::process::ExitStatus, Vec<u8>, Vec<u8>), SyathirError>((status, out_bytes, err_bytes))
    };

    let (status, out_bytes, err_bytes) =
        tokio::time::timeout(std::time::Duration::from_secs(15), run)
            .await
            .map_err(|_| SyathirError::Internal("cwebp conversion timed out after 15s".into()))??;

    if !status.success() || detect_magic_kind(&out_bytes) != Some(DetectedKind::Webp) {
        let stderr = String::from_utf8_lossy(&err_bytes);
        return Err(SyathirError::Validation(format!(
            "Failed to convert image to WebP: {}",
            stderr.trim()
        )));
    }

    Ok(out_bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::{EncryptedDisk, MemoryDisk};

    #[tokio::test]
    async fn secure_upload_enforces_webp_magic_bytes_and_encrypts_at_rest() {
        let enc = Arc::new(EncryptedDisk::from_secret(MemoryDisk::default(), "test-key").unwrap());
        let uploader = SecureUpload::new(enc.clone(), "avatars")
            .webp_mode(ImageWebpMode::StrictWebpOnly)
            .allow_pdf(true);

        // 1. Spoofed HTML/XSS payload is rejected immediately
        assert!(uploader.store(b"<script>alert(1)</script>").await.is_err());

        // 2. PNG rejected in StrictWebpOnly mode
        let fake_png = b"\x89PNG\r\n\x1a\nrest-of-png";
        assert!(uploader.store(fake_png).await.is_err());

        // 3. Valid WebP header accepted, stored encrypted with UUIDv7 .webp name
        let fake_webp = b"RIFF\x24\x00\x00\x00WEBPVP8 payload-bytes";
        let stored = uploader.store(fake_webp).await.unwrap();
        assert!(stored.path.starts_with("avatars/"));
        assert!(stored.path.ends_with(".webp"));
        assert_eq!(stored.mime, "image/webp");

        // Backing store holds ciphertext, EncryptedDisk returns plaintext
        let raw_bytes = enc.inner().get(&stored.path).await.unwrap();
        assert_ne!(raw_bytes, fake_webp);
        assert_eq!(enc.get(&stored.path).await.unwrap(), fake_webp);

        // 4. PDF still allowed & encrypted
        let fake_pdf = b"%PDF-1.7\nbody";
        let stored_pdf = uploader.store(fake_pdf).await.unwrap();
        assert!(stored_pdf.path.ends_with(".pdf"));
        assert_eq!(enc.get(&stored_pdf.path).await.unwrap(), fake_pdf);
    }
}
