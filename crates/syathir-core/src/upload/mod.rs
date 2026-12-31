/// Detected binary file signature kinds for safe upload & storage validation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MagicKind {
    Webp,
    Jpeg,
    Png,
    Gif,
    Bmp,
    Pdf,
    Zip,
}

impl MagicKind {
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
            Self::Zip => "zip",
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
            Self::Zip => "application/zip",
        }
    }
}

pub const DEFAULT_UPLOAD_MAX_IMAGE_WIDTH: u32 = 16_384;
pub const DEFAULT_UPLOAD_MAX_IMAGE_HEIGHT: u32 = 16_384;
pub const DEFAULT_UPLOAD_MAX_IMAGE_PIXELS: u64 = 50_000_000;
pub const DEFAULT_UPLOAD_MAX_ZIP_ENTRIES: usize = 2_048;
pub const DEFAULT_UPLOAD_MAX_ZIP_UNCOMPRESSED_BYTES: u64 = 128 * 1024 * 1024;
pub const DEFAULT_UPLOAD_MAX_ZIP_COMPRESSION_RATIO: u64 = 100;
pub const DEFAULT_UPLOAD_PDF_EOF_TAIL_BYTES: usize = 1024;
pub const DEFAULT_UPLOAD_MAX_JPEG_TRAILING_BYTES: usize = 64;

/// Configurable bounds and security policy for structural container/image scanning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UploadScanOptions {
    pub allow_pdf_active_content: bool,
    pub allow_office_macros: bool,
    pub max_image_width: u32,
    pub max_image_height: u32,
    pub max_image_pixels: u64,
    pub max_zip_entries: usize,
    pub max_zip_uncompressed_bytes: u64,
    pub max_zip_compression_ratio: u64,
    pub pdf_eof_tail_bytes: usize,
    pub max_jpeg_trailing_bytes: usize,
}

impl Default for UploadScanOptions {
    fn default() -> Self {
        Self {
            allow_pdf_active_content: false,
            allow_office_macros: false,
            max_image_width: DEFAULT_UPLOAD_MAX_IMAGE_WIDTH,
            max_image_height: DEFAULT_UPLOAD_MAX_IMAGE_HEIGHT,
            max_image_pixels: DEFAULT_UPLOAD_MAX_IMAGE_PIXELS,
            max_zip_entries: DEFAULT_UPLOAD_MAX_ZIP_ENTRIES,
            max_zip_uncompressed_bytes: DEFAULT_UPLOAD_MAX_ZIP_UNCOMPRESSED_BYTES,
            max_zip_compression_ratio: DEFAULT_UPLOAD_MAX_ZIP_COMPRESSION_RATIO,
            pdf_eof_tail_bytes: DEFAULT_UPLOAD_PDF_EOF_TAIL_BYTES,
            max_jpeg_trailing_bytes: DEFAULT_UPLOAD_MAX_JPEG_TRAILING_BYTES,
        }
    }
}

impl UploadScanOptions {
    pub fn from_env() -> Self {
        let def = Self::default();
        Self {
            allow_pdf_active_content: crate::env_bool(
                "UPLOAD_ALLOW_PDF_ACTIVE_CONTENT",
                def.allow_pdf_active_content,
            ),
            allow_office_macros: crate::env_bool(
                "UPLOAD_ALLOW_OFFICE_MACROS",
                def.allow_office_macros,
            ),
            max_image_width: crate::env_parse("UPLOAD_MAX_IMAGE_WIDTH", def.max_image_width)
                .unwrap_or(def.max_image_width),
            max_image_height: crate::env_parse("UPLOAD_MAX_IMAGE_HEIGHT", def.max_image_height)
                .unwrap_or(def.max_image_height),
            max_image_pixels: crate::env_parse("UPLOAD_MAX_IMAGE_PIXELS", def.max_image_pixels)
                .unwrap_or(def.max_image_pixels),
            max_zip_entries: crate::env_parse("UPLOAD_MAX_ZIP_ENTRIES", def.max_zip_entries)
                .unwrap_or(def.max_zip_entries),
            max_zip_uncompressed_bytes: crate::env_parse(
                "UPLOAD_MAX_ZIP_UNCOMPRESSED_BYTES",
                def.max_zip_uncompressed_bytes,
            )
            .unwrap_or(def.max_zip_uncompressed_bytes),
            max_zip_compression_ratio: crate::env_parse(
                "UPLOAD_MAX_ZIP_COMPRESSION_RATIO",
                def.max_zip_compression_ratio,
            )
            .unwrap_or(def.max_zip_compression_ratio),
            pdf_eof_tail_bytes: crate::env_parse(
                "UPLOAD_PDF_EOF_TAIL_BYTES",
                def.pdf_eof_tail_bytes,
            )
            .unwrap_or(def.pdf_eof_tail_bytes)
            .max(5),
            max_jpeg_trailing_bytes: crate::env_parse(
                "UPLOAD_MAX_JPEG_TRAILING_BYTES",
                def.max_jpeg_trailing_bytes,
            )
            .unwrap_or(def.max_jpeg_trailing_bytes),
        }
    }
}

/// Detect known binary file signatures from leading magic bytes.
pub fn detect_magic_bytes(bytes: &[u8]) -> Option<MagicKind> {
    if bytes.len() >= 12 && &bytes[0..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(MagicKind::Webp);
    }
    if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
        return Some(MagicKind::Jpeg);
    }
    if bytes.len() >= 8 && &bytes[0..8] == b"\x89PNG\r\n\x1a\n" {
        return Some(MagicKind::Png);
    }
    if bytes.len() >= 6 && (&bytes[0..6] == b"GIF87a" || &bytes[0..6] == b"GIF89a") {
        return Some(MagicKind::Gif);
    }
    if bytes.len() >= 2 && &bytes[0..2] == b"BM" {
        return Some(MagicKind::Bmp);
    }
    if bytes.len() >= 5 && &bytes[0..5] == b"%PDF-" {
        return Some(MagicKind::Pdf);
    }
    if bytes.len() >= 4 && &bytes[0..4] == b"PK\x03\x04" {
        return Some(MagicKind::Zip);
    }
    None
}

/// Perform fail-closed structural validation beyond leading magic-byte prefixes.
pub fn validate_magic_structure(
    bytes: &[u8],
    kind: MagicKind,
    expected_ext: Option<&str>,
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    match kind {
        MagicKind::Pdf => validate_pdf_structure(bytes, opts),
        MagicKind::Zip => validate_zip_ooxml_structure(bytes, expected_ext, opts),
        MagicKind::Png => validate_png_structure(bytes, opts),
        MagicKind::Jpeg => validate_jpeg_structure(bytes, opts),
        MagicKind::Webp => validate_webp_structure(bytes, opts),
        MagicKind::Gif => validate_gif_structure(bytes, opts),
        MagicKind::Bmp => validate_bmp_structure(bytes, opts),
    }
}

mod documents;
mod images;
#[cfg(test)]
mod tests;

pub use documents::{validate_pdf_structure, validate_zip_ooxml_structure};
pub use images::{
    validate_bmp_structure, validate_gif_structure, validate_jpeg_structure,
    validate_png_structure, validate_webp_structure,
};
