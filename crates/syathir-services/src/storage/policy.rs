use std::sync::Arc;

use syathir_core::{Result, SyathirError, UuidV7};

use crate::storage::Driver;

/// Variants representing `ImageWebpMode` in policy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ImageWebpMode {
    AutoConvert { quality: u8 },

    StrictWebpOnly,

    AllowOriginal,
}

/// Variants representing `DetectedKind` in policy.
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
        matches!(
            self,
            Self::Webp | Self::Jpeg | Self::Png | Self::Gif | Self::Bmp
        )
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

pub fn detect_magic_kind(bytes: &[u8]) -> Option<DetectedKind> {
    match syathir_core::upload::detect_magic_bytes(bytes)? {
        syathir_core::upload::MagicKind::Webp => Some(DetectedKind::Webp),
        syathir_core::upload::MagicKind::Jpeg => Some(DetectedKind::Jpeg),
        syathir_core::upload::MagicKind::Png => Some(DetectedKind::Png),
        syathir_core::upload::MagicKind::Gif => Some(DetectedKind::Gif),
        syathir_core::upload::MagicKind::Bmp => Some(DetectedKind::Bmp),
        syathir_core::upload::MagicKind::Pdf => Some(DetectedKind::Pdf),
        _ => None,
    }
}

fn core_magic_kind(kind: DetectedKind) -> syathir_core::upload::MagicKind {
    match kind {
        DetectedKind::Webp => syathir_core::upload::MagicKind::Webp,
        DetectedKind::Jpeg => syathir_core::upload::MagicKind::Jpeg,
        DetectedKind::Png => syathir_core::upload::MagicKind::Png,
        DetectedKind::Gif => syathir_core::upload::MagicKind::Gif,
        DetectedKind::Bmp => syathir_core::upload::MagicKind::Bmp,
        DetectedKind::Pdf => syathir_core::upload::MagicKind::Pdf,
    }
}

/// `StoredObject` type for policy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredObject {
    pub path: String,
    pub mime: &'static str,
    pub size: usize,
    pub converted_to_webp: bool,
}

/// `SecureUpload` type for policy.
pub struct SecureUpload {
    disk: Arc<dyn Driver>,
    directory: String,
    max_bytes: usize,
    webp_mode: ImageWebpMode,
    allow_pdf: bool,
}

impl SecureUpload {
    pub fn new(disk: Arc<dyn Driver>, directory: impl Into<String>) -> Self {
        Self {
            disk,
            directory: directory.into().trim_matches('/').to_string(),
            max_bytes: 10 * 1024 * 1024,
            webp_mode: ImageWebpMode::StrictWebpOnly,
            allow_pdf: true,
        }
    }

    pub fn webp_mode(mut self, mode: ImageWebpMode) -> Self {
        self.webp_mode = mode;
        self
    }

    pub fn max_bytes(mut self, max_bytes: usize) -> Self {
        self.max_bytes = max_bytes;
        self
    }

    pub fn allow_pdf(mut self, allow: bool) -> Self {
        self.allow_pdf = allow;
        self
    }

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

        // Enforce structural container/image scanning (blocks polyglots, /JavaScript PDFs, oversized dims).
        syathir_core::upload::validate_magic_structure(
            bytes,
            core_magic_kind(kind),
            None,
            syathir_core::upload::UploadScanOptions::default(),
        )
        .map_err(|msg| SyathirError::Validation(msg.to_string()))?;

        let (final_bytes, final_kind, converted) = if kind.is_image() && kind != DetectedKind::Webp
        {
            match self.webp_mode {
                ImageWebpMode::StrictWebpOnly => {
                    return Err(SyathirError::Validation(
                        "Only WebP images are accepted (convert image to WebP before uploading)"
                            .into(),
                    ));
                }
                ImageWebpMode::AutoConvert { quality } => {
                    let webp_bytes =
                        convert_to_webp_via_cwebp(bytes, quality.clamp(1, 100)).await?;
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

pub(crate) async fn convert_to_webp_via_cwebp(input: &[u8], quality: u8) -> Result<Vec<u8>> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::process::Command;

    let cwebp_bin = syathir_core::env_or("CWEBP_BIN", "cwebp");
    let cwebp_trimmed = cwebp_bin.trim();
    let cwebp_path = std::path::Path::new(cwebp_trimmed);
    let cwebp_basename = cwebp_path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("");
    if cwebp_trimmed.is_empty()
        || cwebp_trimmed.bytes().any(|b| b < 0x20 || b == 0x7F)
        || cwebp_path
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || !matches!(cwebp_basename, "cwebp" | "cwebp.exe")
    {
        return Err(SyathirError::Config(
            "Invalid CWEBP_BIN path (must point to a `cwebp` binary without `..` or control chars)"
                .into(),
        ));
    }
    let cwebp_timeout_secs = syathir_core::env_parse("CWEBP_TIMEOUT_SECS", 15u64)
        .unwrap_or(15)
        .max(1);
    let max_webp_out = syathir_core::env_parse("CWEBP_MAX_OUTPUT_BYTES", 25u64 * 1024 * 1024)
        .unwrap_or(25 * 1024 * 1024)
        .max(1024);

    // Bound concurrent cwebp OS subprocesses to prevent CPU/memory exhaustion on upload bursts.
    static CWEBP_SEMAPHORE: std::sync::OnceLock<tokio::sync::Semaphore> =
        std::sync::OnceLock::new();
    let sem = CWEBP_SEMAPHORE.get_or_init(|| {
        let permits = syathir_core::env_parse("CWEBP_MAX_CONCURRENCY", 4usize)
            .unwrap_or(4)
            .max(1);
        tokio::sync::Semaphore::new(permits)
    });
    let _cwebp_permit = sem
        .acquire()
        .await
        .map_err(|_| SyathirError::Internal("cwebp concurrency limiter closed".into()))?;

    let mut child = Command::new(cwebp_trimmed)
        .args(["-q", &quality.to_string(), "-metadata", "none", "-quiet", "-o", "-", "--", "-"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            SyathirError::Config(format!(
                "AutoConvert WebP requires `{cwebp_bin}` installed on PATH (e.g. `apt install webp`), or use `ImageWebpMode::StrictWebpOnly`: {e}"
            ))
        })?;

    let mut stdin = child.stdin.take();
    let mut stdout = child.stdout.take();
    let mut stderr = child.stderr.take();

    let run = async {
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
            let mut buf = Vec::new();
            if let Some(out) = stdout.take() {
                out.take(max_webp_out + 1)
                    .read_to_end(&mut buf)
                    .await
                    .map_err(|e| {
                        SyathirError::Internal(format!("Failed reading cwebp stdout: {e}"))
                    })?;
            }
            if buf.len() > max_webp_out as usize {
                return Err(SyathirError::Validation(
                    "Converted WebP image exceeds maximum WebP output size".into(),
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
                    .map_err(|e| {
                        SyathirError::Internal(format!("Failed reading cwebp stderr: {e}"))
                    })?;
            }
            Ok::<Vec<u8>, SyathirError>(buf)
        };

        let (_, out_bytes, err_bytes) = tokio::try_join!(write_fut, stdout_fut, stderr_fut)?;
        let status = child
            .wait()
            .await
            .map_err(|e| SyathirError::Internal(format!("cwebp execution failed: {e}")))?;
        Ok::<(std::process::ExitStatus, Vec<u8>, Vec<u8>), SyathirError>((
            status, out_bytes, err_bytes,
        ))
    };

    let (status, out_bytes, err_bytes) =
        tokio::time::timeout(std::time::Duration::from_secs(cwebp_timeout_secs), run)
            .await
            .map_err(|_| {
                SyathirError::Internal(format!(
                    "cwebp conversion timed out after {cwebp_timeout_secs}s"
                ))
            })??;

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
        let enc = Arc::new(
            EncryptedDisk::from_secret(MemoryDisk::default(), "test-key-32-bytes-long-for-aes!!")
                .unwrap(),
        );
        let uploader = SecureUpload::new(enc.clone(), "avatars")
            .webp_mode(ImageWebpMode::StrictWebpOnly)
            .allow_pdf(true);

        assert!(uploader.store(b"<script>alert(1)</script>").await.is_err());

        let fake_png = b"\x89PNG\r\n\x1a\nrest-of-png";
        assert!(uploader.store(fake_png).await.is_err());

        let fake_webp = b"RIFF\x18\x00\x00\x00WEBPVP8 \x0c\x00\x00\x00\x00\x00\x00\x9d\x01\x2a\x01\x00\x01\x00\x00\x00";
        let stored = uploader.store(fake_webp).await.unwrap();
        assert!(stored.path.starts_with("avatars/"));
        assert!(stored.path.ends_with(".webp"));
        assert_eq!(stored.mime, "image/webp");

        let raw_bytes = enc.inner().get(&stored.path).await.unwrap();
        assert_ne!(raw_bytes, fake_webp);
        assert_eq!(enc.get(&stored.path).await.unwrap(), fake_webp);

        let evil_pdf = b"%PDF-1.7\n1 0 obj<< /OpenAction << /JS (app.alert(1)) >> >>endobj\n%%EOF";
        assert!(uploader.store(evil_pdf).await.is_err());

        let valid_pdf = b"%PDF-1.7\n1 0 obj<<>>endobj\n%%EOF";
        let stored_pdf = uploader.store(valid_pdf).await.unwrap();
        assert!(stored_pdf.path.ends_with(".pdf"));
        assert_eq!(enc.get(&stored_pdf.path).await.unwrap(), valid_pdf);
    }

    const VALID_1X1_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x01, 0x00,
        0x48, 0x00, 0x48, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02,
        0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04,
        0x05, 0x0A, 0x07, 0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D,
        0x0E, 0x12, 0x10, 0x0D, 0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14,
        0x15, 0x15, 0x15, 0x0C, 0x0F, 0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF,
        0xDB, 0x00, 0x43, 0x01, 0x03, 0x04, 0x04, 0x05, 0x04, 0x05, 0x09, 0x05, 0x05, 0x09, 0x14,
        0x0D, 0x0B, 0x0D, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x01,
        0x00, 0x01, 0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xFF, 0xC4, 0x00,
        0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xC4, 0x00, 0x14,
        0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0xFF, 0xC4, 0x00, 0x14, 0x11, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00, 0x0C, 0x03,
        0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00, 0xBF, 0x00, 0xFF, 0xD9,
    ];

    fn valid_2x2_png() -> Vec<u8> {
        crate::storage::ImageEditor::from_rgba(2, 2, vec![200u8; 16])
            .unwrap()
            .encode_png()
            .unwrap()
    }

    #[tokio::test]
    async fn strict_webp_only_rejects_valid_png_and_jpeg() {
        let disk = Arc::new(MemoryDisk::default());
        let uploader = SecureUpload::new(disk, "images").webp_mode(ImageWebpMode::StrictWebpOnly);

        let png = valid_2x2_png();
        assert!(uploader.store(&png).await.is_err());
        assert!(uploader.store(VALID_1X1_JPEG).await.is_err());
    }

    #[tokio::test]
    async fn allow_original_stores_valid_png_and_jpeg_with_uuidv7_ext_and_mime() {
        let disk = Arc::new(MemoryDisk::default());
        let uploader =
            SecureUpload::new(disk.clone(), "uploads").webp_mode(ImageWebpMode::AllowOriginal);

        let png = valid_2x2_png();
        let stored_png = uploader.store(&png).await.unwrap();
        assert_eq!(stored_png.mime, "image/png");
        assert_eq!(stored_png.size, png.len());
        assert!(!stored_png.converted_to_webp);
        let png_stem = stored_png
            .path
            .strip_prefix("uploads/")
            .and_then(|s| s.strip_suffix(".png"))
            .expect("PNG path must be uploads/<uuidv7>.png");
        let png_uuid = uuid::Uuid::parse_str(png_stem).expect("filename must be valid UUID");
        assert_eq!(png_uuid.get_version_num(), 7);
        assert_eq!(disk.get(&stored_png.path).await.unwrap(), png);

        let stored_jpg = uploader.store(VALID_1X1_JPEG).await.unwrap();
        assert_eq!(stored_jpg.mime, "image/jpeg");
        assert_eq!(stored_jpg.size, VALID_1X1_JPEG.len());
        assert!(!stored_jpg.converted_to_webp);
        let jpg_stem = stored_jpg
            .path
            .strip_prefix("uploads/")
            .and_then(|s| s.strip_suffix(".jpg"))
            .expect("JPEG path must be uploads/<uuidv7>.jpg");
        let jpg_uuid = uuid::Uuid::parse_str(jpg_stem).expect("filename must be valid UUID");
        assert_eq!(jpg_uuid.get_version_num(), 7);
        assert_eq!(disk.get(&stored_jpg.path).await.unwrap(), VALID_1X1_JPEG);
    }

    #[tokio::test]
    async fn allow_pdf_false_rejects_valid_pdf() {
        let disk = Arc::new(MemoryDisk::default());
        let uploader = SecureUpload::new(disk, "docs").allow_pdf(false);

        let valid_pdf = b"%PDF-1.7\n1 0 obj<<>>endobj\n%%EOF";
        let err = uploader.store(valid_pdf).await.unwrap_err();
        assert!(err.to_string().contains("PDF"));
    }

    #[tokio::test]
    async fn rejects_empty_file_and_max_bytes_overflow() {
        let disk = Arc::new(MemoryDisk::default());
        let uploader = SecureUpload::new(disk, "uploads")
            .webp_mode(ImageWebpMode::AllowOriginal)
            .max_bytes(64);

        let empty_err = uploader.store(b"").await.unwrap_err();
        assert!(empty_err.to_string().contains("empty"));

        // VALID_1X1_JPEG is > 64 bytes and must be rejected by max_bytes.
        assert!(VALID_1X1_JPEG.len() > 64);
        let size_err = uploader.store(VALID_1X1_JPEG).await.unwrap_err();
        assert!(size_err.to_string().contains("maximum allowed size"));
    }

    #[tokio::test]
    async fn rejects_pdf_with_javascript_active_content() {
        let disk = Arc::new(MemoryDisk::default());
        let uploader = SecureUpload::new(disk, "docs").allow_pdf(true);

        let js_pdf =
            b"%PDF-1.7\n1 0 obj<< /Type /Action /S /JavaScript /JS (app.alert(1)) >>endobj\n%%EOF";
        assert!(uploader.store(js_pdf).await.is_err());
    }
}
