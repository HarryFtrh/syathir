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

fn contains_pdf_name_token(haystack: &[u8], token: &[u8]) -> bool {
    if haystack.len() < token.len() {
        return false;
    }
    for (idx, window) in haystack.windows(token.len()).enumerate() {
        if window.eq_ignore_ascii_case(token) {
            let next_ok = match haystack.get(idx + token.len()) {
                None => true,
                Some(&b) => !b.is_ascii_alphanumeric() && b != b'_' && b != b'-',
            };
            if next_ok {
                return true;
            }
        }
    }
    false
}

fn decode_pdf_hex_escapes(bytes: &[u8]) -> Vec<u8> {
    if !bytes.contains(&b'#') {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'#' && i + 2 < bytes.len() {
            let h1 = (bytes[i + 1] as char).to_digit(16);
            let h2 = (bytes[i + 2] as char).to_digit(16);
            if let (Some(a), Some(b)) = (h1, h2) {
                out.push(((a << 4) | b) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

pub fn validate_pdf_structure(
    bytes: &[u8],
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 12 || !(bytes.starts_with(b"%PDF-1.") || bytes.starts_with(b"%PDF-2.")) {
        return Err("Invalid PDF header structure");
    }
    let tail_start = bytes.len().saturating_sub(opts.pdf_eof_tail_bytes.max(5));
    let has_eof = bytes[tail_start..].windows(5).any(|w| w == b"%%EOF");
    if !has_eof {
        return Err("Corrupt PDF structure: missing %%EOF trailer");
    }
    if !opts.allow_pdf_active_content {
        const DANGEROUS_PDF_NAMES: &[&[u8]] = &[
            b"/JavaScript",
            b"/JS",
            b"/OpenAction",
            b"/AA",
            b"/Launch",
            b"/RichMedia",
            b"/EmbeddedFile",
            b"/SubmitForm",
            b"/GoToR",
            b"/GoToE",
            b"/ImportData",
            b"/Rendition",
            b"/XFA",
            b"/ObjStm",
        ];
        let decoded = decode_pdf_hex_escapes(bytes);
        let scan_buf: &[u8] = if decoded.is_empty() { bytes } else { &decoded };
        for token in DANGEROUS_PDF_NAMES {
            if contains_pdf_name_token(scan_buf, token) {
                return Err("PDF contains disallowed active actions, scripts, or embedded files");
            }
        }
    }
    Ok(())
}

pub fn validate_zip_ooxml_structure(
    bytes: &[u8],
    expected_ext: Option<&str>,
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 22 || &bytes[0..4] != b"PK\x03\x04" {
        return Err("Invalid ZIP local file header");
    }

    // Locate End of Central Directory (PK\x05\x06) searching backwards up to 64 KiB + 22.
    let min_eocd_pos = bytes.len().saturating_sub(65_535 + 22);
    let mut eocd_pos = None;
    let mut i = bytes.len() - 22;
    loop {
        if &bytes[i..i + 4] == b"PK\x05\x06" {
            let comment_len = u16::from_le_bytes([bytes[i + 20], bytes[i + 21]]) as usize;
            if i + 22 + comment_len == bytes.len() {
                eocd_pos = Some(i);
                break;
            }
        }
        if i <= min_eocd_pos {
            break;
        }
        i -= 1;
    }

    let eocd = eocd_pos.ok_or("Invalid or truncated ZIP archive (missing EOCD)")?;
    let disk_no = u16::from_le_bytes([bytes[eocd + 4], bytes[eocd + 5]]);
    let cd_disk = u16::from_le_bytes([bytes[eocd + 6], bytes[eocd + 7]]);
    if disk_no != 0 || cd_disk != 0 {
        return Err("Multi-disk ZIP archives are rejected");
    }
    let total_entries = u16::from_le_bytes([bytes[eocd + 10], bytes[eocd + 11]]) as usize;
    let cd_size = u32::from_le_bytes([
        bytes[eocd + 12],
        bytes[eocd + 13],
        bytes[eocd + 14],
        bytes[eocd + 15],
    ]) as usize;
    let cd_offset = u32::from_le_bytes([
        bytes[eocd + 16],
        bytes[eocd + 17],
        bytes[eocd + 18],
        bytes[eocd + 19],
    ]) as usize;

    if total_entries == 0 || total_entries > opts.max_zip_entries {
        return Err("ZIP entry count is zero or exceeds safety limit");
    }
    if cd_offset.saturating_add(cd_size) > eocd {
        return Err("ZIP central directory bounds are corrupted");
    }

    let mut pos = cd_offset;
    let cd_end = cd_offset + cd_size;
    let mut parsed_entries = 0usize;
    let mut total_uncompressed: u64 = 0;
    let mut has_content_types = false;
    let mut has_xlsx_root = false;
    let mut has_docx_root = false;
    let mut has_pptx_root = false;
    let mut entry_ranges: Vec<(u64, u64)> = Vec::new();

    while pos < cd_end {
        if pos + 46 > cd_end || &bytes[pos..pos + 4] != b"PK\x01\x02" {
            return Err("Corrupted ZIP central directory entry header");
        }
        let flags = u16::from_le_bytes([bytes[pos + 8], bytes[pos + 9]]);
        if flags & 0x0001 != 0 {
            return Err("Encrypted ZIP/Office containers are not allowed");
        }
        let method = u16::from_le_bytes([bytes[pos + 10], bytes[pos + 11]]);
        let comp_size = u32::from_le_bytes([
            bytes[pos + 20],
            bytes[pos + 21],
            bytes[pos + 22],
            bytes[pos + 23],
        ]) as u64;
        let uncomp_size = u32::from_le_bytes([
            bytes[pos + 24],
            bytes[pos + 25],
            bytes[pos + 26],
            bytes[pos + 27],
        ]) as u64;
        let name_len = u16::from_le_bytes([bytes[pos + 28], bytes[pos + 29]]) as usize;
        let extra_len = u16::from_le_bytes([bytes[pos + 30], bytes[pos + 31]]) as usize;
        let comment_len = u16::from_le_bytes([bytes[pos + 32], bytes[pos + 33]]) as usize;
        let local_off = u32::from_le_bytes([
            bytes[pos + 42],
            bytes[pos + 43],
            bytes[pos + 44],
            bytes[pos + 45],
        ]) as usize;

        let name_start = pos + 46;
        let next_pos = name_start
            .saturating_add(name_len)
            .saturating_add(extra_len)
            .saturating_add(comment_len);
        if next_pos > cd_end
            || local_off.saturating_add(30) > cd_offset
            || &bytes[local_off..local_off + 4] != b"PK\x03\x04"
        {
            return Err("Corrupted ZIP entry metadata or local header offset");
        }

        let cd_name_bytes = &bytes[name_start..name_start + name_len];
        let lfh_flags = u16::from_le_bytes([bytes[local_off + 6], bytes[local_off + 7]]);
        if lfh_flags & 0x0001 != 0 {
            return Err("Encrypted ZIP local file header is not allowed");
        }
        let lfh_method = u16::from_le_bytes([bytes[local_off + 8], bytes[local_off + 9]]);
        let lfh_comp_size = u32::from_le_bytes([
            bytes[local_off + 18],
            bytes[local_off + 19],
            bytes[local_off + 20],
            bytes[local_off + 21],
        ]) as u64;
        let lfh_uncomp_size = u32::from_le_bytes([
            bytes[local_off + 22],
            bytes[local_off + 23],
            bytes[local_off + 24],
            bytes[local_off + 25],
        ]) as u64;
        let lfh_name_len =
            u16::from_le_bytes([bytes[local_off + 26], bytes[local_off + 27]]) as usize;
        let lfh_extra_len =
            u16::from_le_bytes([bytes[local_off + 28], bytes[local_off + 29]]) as usize;
        let lfh_name_start = local_off + 30;
        let lfh_data_start = lfh_name_start
            .saturating_add(lfh_name_len)
            .saturating_add(lfh_extra_len);
        let lfh_data_end = (lfh_data_start as u64)
            .checked_add(comp_size)
            .ok_or("ZIP local file entry size overflow")?;
        if lfh_data_start > cd_offset || lfh_data_end > cd_offset as u64 {
            return Err("Corrupted ZIP local file header bounds");
        }
        entry_ranges.push((local_off as u64, lfh_data_end));
        if lfh_method != method
            || lfh_name_len != name_len
            || &bytes[lfh_name_start..lfh_name_start + lfh_name_len] != cd_name_bytes
        {
            return Err("ZIP local file header does not match central directory entry");
        }
        if (lfh_flags & 0x0008) == 0
            && (lfh_comp_size != comp_size || lfh_uncomp_size != uncomp_size)
        {
            return Err("ZIP local file header size mismatch with central directory");
        }

        let name =
            std::str::from_utf8(cd_name_bytes).map_err(|_| "Invalid UTF-8 path in ZIP archive")?;
        let has_drive_prefix = name.len() >= 2
            && name.as_bytes()[0].is_ascii_alphabetic()
            && name.as_bytes()[1] == b':';
        if name.starts_with('/')
            || has_drive_prefix
            || name.contains('\\')
            || name.contains('\0')
            || name.split('/').any(|seg| seg == "..")
        {
            return Err("Unsafe path traversal entry inside ZIP container");
        }
        let lower = name.to_ascii_lowercase();
        if !opts.allow_office_macros
            && (lower.contains("vbaproject.bin") || lower.ends_with(".bin"))
        {
            return Err("Office macros / binary blobs (vbaProject.bin) are not allowed");
        }
        if name == "[Content_Types].xml" {
            has_content_types = true;
        } else if lower.starts_with("xl/") {
            has_xlsx_root = true;
        } else if lower.starts_with("word/") {
            has_docx_root = true;
        } else if lower.starts_with("ppt/") {
            has_pptx_root = true;
        }

        if comp_size == 0xFFFF_FFFF || uncomp_size == 0xFFFF_FFFF {
            return Err("ZIP64 sentinel entries are not permitted in upload archive");
        }
        if comp_size == 0 && uncomp_size > 0 {
            return Err("Suspicious zero-compressed-size ZIP entry rejected");
        }
        if comp_size > 0 && uncomp_size / comp_size > opts.max_zip_compression_ratio {
            return Err("ZIP decompression ratio exceeds anti-zip-bomb limit");
        }
        total_uncompressed = total_uncompressed.saturating_add(uncomp_size);
        if total_uncompressed > opts.max_zip_uncompressed_bytes {
            return Err("ZIP total uncompressed payload exceeds safety limit");
        }

        parsed_entries += 1;
        if parsed_entries > opts.max_zip_entries {
            return Err("ZIP entry count exceeds safety limit");
        }
        pos = next_pos;
    }

    if parsed_entries != total_entries {
        return Err("ZIP entry count does not match central directory header");
    }
    entry_ranges.sort_unstable_by_key(|&(start, _)| start);
    for pair in entry_ranges.windows(2) {
        if pair[0].1 > pair[1].0 {
            return Err("Overlapping ZIP local file entries rejected (anti-zip-bomb)");
        }
    }

    if let Some(ext) = expected_ext {
        match ext.to_ascii_lowercase().as_str() {
            "xlsx" if !has_content_types || !has_xlsx_root => {
                return Err("Invalid OOXML XLSX structure (missing [Content_Types].xml or xl/)");
            }
            "docx" if !has_content_types || !has_docx_root => {
                return Err("Invalid OOXML DOCX structure (missing [Content_Types].xml or word/)");
            }
            "pptx" if !has_content_types || !has_pptx_root => {
                return Err("Invalid OOXML PPTX structure (missing [Content_Types].xml or ppt/)");
            }
            _ => {}
        }
    }

    Ok(())
}

pub fn validate_png_structure(
    bytes: &[u8],
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 8 + 25 + 12 || &bytes[0..8] != b"\x89PNG\r\n\x1a\n" {
        return Err("Invalid or truncated PNG structure");
    }
    let mut pos = 8usize;
    let mut seen_ihdr = false;
    let mut seen_idat = false;
    let mut seen_iend = false;

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let chunk_type = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or("Invalid PNG chunk length")?;
        let crc_end = data_end.checked_add(4).ok_or("Invalid PNG chunk bounds")?;
        if crc_end > bytes.len() {
            return Err("Truncated PNG chunk payload");
        }
        let expected_crc = u32::from_be_bytes([
            bytes[data_end],
            bytes[data_end + 1],
            bytes[data_end + 2],
            bytes[data_end + 3],
        ]);
        let computed_crc = crate::crc32_ieee(&bytes[pos + 4..data_end]);
        if expected_crc != computed_crc {
            return Err("PNG chunk CRC verification failed");
        }

        if !seen_ihdr {
            if chunk_type != b"IHDR" || len != 13 {
                return Err("PNG must start with valid 13-byte IHDR chunk");
            }
            let w = u32::from_be_bytes([
                bytes[data_start],
                bytes[data_start + 1],
                bytes[data_start + 2],
                bytes[data_start + 3],
            ]);
            let h = u32::from_be_bytes([
                bytes[data_start + 4],
                bytes[data_start + 5],
                bytes[data_start + 6],
                bytes[data_start + 7],
            ]);
            if w == 0 || h == 0 || w > opts.max_image_width || h > opts.max_image_height {
                return Err("PNG dimensions are zero or exceed safety limit");
            }
            seen_ihdr = true;
        } else if chunk_type == b"IDAT" {
            seen_idat = true;
        } else if chunk_type == b"IEND" {
            if len != 0 || crc_end != bytes.len() {
                return Err("PNG IEND chunk must be empty and at end of file");
            }
            seen_iend = true;
            break;
        }
        pos = crc_end;
    }

    if !seen_ihdr || !seen_idat || !seen_iend {
        return Err("Incomplete PNG stream (missing IHDR/IDAT/IEND)");
    }
    Ok(())
}

pub fn validate_jpeg_structure(
    bytes: &[u8],
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 || bytes[2] != 0xFF {
        return Err("Invalid JPEG header structure");
    }
    let mut pos = 2usize;
    let mut seen_sof = false;
    let mut seen_eoi = false;

    while pos + 1 < bytes.len() {
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0x00 || (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if marker == 0xD9 {
            seen_eoi = true;
            if bytes.len() - pos > opts.max_jpeg_trailing_bytes {
                return Err("JPEG contains unexpected trailing payload after EOI");
            }
            break;
        }
        if marker == 0xDA {
            // Scan entropy-coded data for EOI (FF D9).
            let mut scan = pos;
            while scan + 1 < bytes.len() {
                if bytes[scan] == 0xFF && bytes[scan + 1] == 0xD9 {
                    seen_eoi = true;
                    if bytes.len() - (scan + 2) > opts.max_jpeg_trailing_bytes {
                        return Err("JPEG contains unexpected trailing payload after EOI");
                    }
                    break;
                }
                scan += 1;
            }
            break;
        }
        if pos + 2 > bytes.len() {
            return Err("Truncated JPEG marker length");
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err("Invalid JPEG segment length");
        }
        let is_sof = matches!(
            marker,
            0xC0..=0xC3 | 0xC5..=0xC7 | 0xC9..=0xCB | 0xCD..=0xCF
        );
        if is_sof {
            if seg_len < 7 {
                return Err("Truncated JPEG SOF frame header");
            }
            let h = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            if w == 0 || h == 0 || w > opts.max_image_width || h > opts.max_image_height {
                return Err("JPEG dimensions are zero or exceed safety limit");
            }
            seen_sof = true;
        }
        pos += seg_len;
    }

    if !seen_sof || !seen_eoi {
        return Err("Incomplete JPEG frame (missing SOF or EOI marker)");
    }
    Ok(())
}

pub fn validate_webp_structure(
    bytes: &[u8],
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 20 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
        return Err("Invalid WebP RIFF header");
    }
    let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
    let expected_end = riff_size.saturating_add(8);
    if expected_end > bytes.len() || bytes.len().saturating_sub(expected_end) > 1 {
        return Err("WebP RIFF chunk size mismatches payload length");
    }
    let fourcc = &bytes[12..16];
    let chunk_size = u32::from_le_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]) as usize;
    if 20usize.saturating_add(chunk_size) > bytes.len() {
        return Err("WebP bitstream chunk extends past EOF");
    }
    let payload = &bytes[20..20 + chunk_size];
    match fourcc {
        b"VP8X" => {
            if payload.len() < 10 {
                return Err("Truncated WebP VP8X header");
            }
            let w =
                1 + (payload[4] as u32 | ((payload[5] as u32) << 8) | ((payload[6] as u32) << 16));
            let h =
                1 + (payload[7] as u32 | ((payload[8] as u32) << 8) | ((payload[9] as u32) << 16));
            if w > opts.max_image_width || h > opts.max_image_height {
                return Err("WebP VP8X dimensions exceed safety limit");
            }
        }
        b"VP8 " => {
            if payload.len() < 10 || payload[3] != 0x9D || payload[4] != 0x01 || payload[5] != 0x2A
            {
                return Err("Invalid WebP VP8 bitstream header");
            }
            let w = u16::from_le_bytes([payload[6], payload[7]]) as u32 & 0x3FFF;
            let h = u16::from_le_bytes([payload[8], payload[9]]) as u32 & 0x3FFF;
            if w == 0 || h == 0 || w > opts.max_image_width || h > opts.max_image_height {
                return Err("WebP VP8 dimensions exceed safety limit");
            }
        }
        b"VP8L" => {
            if payload.len() < 5 || payload[0] != 0x2F {
                return Err("Invalid WebP VP8L header");
            }
            let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
            let w = (bits & 0x3FFF) + 1;
            let h = ((bits >> 14) & 0x3FFF) + 1;
            if w > opts.max_image_width || h > opts.max_image_height {
                return Err("WebP VP8L dimensions exceed safety limit");
            }
        }
        _ => return Err("Unsupported WebP chunk layout"),
    }
    Ok(())
}

pub fn validate_gif_structure(
    bytes: &[u8],
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 14 || (&bytes[0..6] != b"GIF87a" && &bytes[0..6] != b"GIF89a") {
        return Err("Invalid GIF header");
    }
    let w = u16::from_le_bytes([bytes[6], bytes[7]]) as u32;
    let h = u16::from_le_bytes([bytes[8], bytes[9]]) as u32;
    if w == 0 || h == 0 || w > opts.max_image_width || h > opts.max_image_height {
        return Err("GIF dimensions exceed safety limit");
    }
    if bytes.last() != Some(&0x3B) {
        return Err("Incomplete GIF stream (missing 0x3B trailer)");
    }
    Ok(())
}

pub fn validate_bmp_structure(
    bytes: &[u8],
    opts: UploadScanOptions,
) -> std::result::Result<(), &'static str> {
    if bytes.len() < 26 || &bytes[0..2] != b"BM" {
        return Err("Invalid BMP header");
    }
    let file_size = u32::from_le_bytes([bytes[2], bytes[3], bytes[4], bytes[5]]) as usize;
    if file_size > bytes.len() || file_size < 26 {
        return Err("Invalid BMP declared file size");
    }
    let dib_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    if dib_size >= 40 {
        let w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]).unsigned_abs();
        let h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]).unsigned_abs();
        if w == 0 || h == 0 || w > opts.max_image_width || h > opts.max_image_height {
            return Err("BMP dimensions exceed safety limit");
        }
    } else if dib_size == 12 {
        let w = u16::from_le_bytes([bytes[18], bytes[19]]) as u32;
        let h = u16::from_le_bytes([bytes[20], bytes[21]]) as u32;
        if w == 0 || h == 0 || w > opts.max_image_width || h > opts.max_image_height {
            return Err("BMP OS/2 dimensions exceed safety limit");
        }
    } else {
        return Err("Unsupported BMP DIB header size");
    }
    Ok(())
}
