use super::*;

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
            if w == 0
                || h == 0
                || w > opts.max_image_width
                || h > opts.max_image_height
                || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
            {
                return Err("PNG dimensions are zero or exceed safety limit");
            }
            seen_ihdr = true;
        } else if chunk_type == b"IHDR" {
            return Err("PNG contains duplicate IHDR chunk");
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
            if w == 0
                || h == 0
                || w > opts.max_image_width
                || h > opts.max_image_height
                || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
            {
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
            if w > opts.max_image_width
                || h > opts.max_image_height
                || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
            {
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
            if w == 0
                || h == 0
                || w > opts.max_image_width
                || h > opts.max_image_height
                || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
            {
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
            if w > opts.max_image_width
                || h > opts.max_image_height
                || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
            {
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
    if w == 0
        || h == 0
        || w > opts.max_image_width
        || h > opts.max_image_height
        || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
    {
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
        if w == 0
            || h == 0
            || w > opts.max_image_width
            || h > opts.max_image_height
            || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
        {
            return Err("BMP dimensions exceed safety limit");
        }
    } else if dib_size == 12 {
        let w = u16::from_le_bytes([bytes[18], bytes[19]]) as u32;
        let h = u16::from_le_bytes([bytes[20], bytes[21]]) as u32;
        if w == 0
            || h == 0
            || w > opts.max_image_width
            || h > opts.max_image_height
            || u64::from(w).saturating_mul(u64::from(h)) > opts.max_image_pixels
        {
            return Err("BMP OS/2 dimensions exceed safety limit");
        }
    } else {
        return Err("Unsupported BMP DIB header size");
    }
    Ok(())
}
