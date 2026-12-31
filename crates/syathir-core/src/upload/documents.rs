use super::*;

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
