use super::*;

pub(super) fn validate_target_dimensions(
    width: u32,
    height: u32,
    limits: UploadScanOptions,
) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(SyathirError::Validation(
            "Image width and height must be greater than zero".into(),
        ));
    }
    if width > limits.max_image_width || height > limits.max_image_height {
        return Err(SyathirError::Validation(format!(
            "Image dimensions ({width}x{height}) exceed limit ({}x{})",
            limits.max_image_width, limits.max_image_height
        )));
    }
    let pixels = (width as u64).saturating_mul(height as u64);
    if pixels > MAX_IMAGE_EDITOR_PIXELS {
        return Err(SyathirError::Validation(format!(
            "Image pixel count ({pixels}) exceeds maximum allowed ({MAX_IMAGE_EDITOR_PIXELS})"
        )));
    }
    Ok(())
}

pub(super) fn decode_jpeg_rgba(
    bytes: &[u8],
    limits: UploadScanOptions,
) -> Result<(u32, u32, Vec<u8>)> {
    use zune_jpeg::zune_core::bytestream::ZCursor;
    use zune_jpeg::zune_core::colorspace::ColorSpace;
    use zune_jpeg::zune_core::options::DecoderOptions;
    use zune_jpeg::JpegDecoder;

    let options = DecoderOptions::default()
        .set_max_width(limits.max_image_width as usize)
        .set_max_height(limits.max_image_height as usize)
        .jpeg_set_out_colorspace(ColorSpace::RGBA);

    let mut decoder = JpegDecoder::new_with_options(ZCursor::new(bytes), options);
    decoder
        .decode_headers()
        .map_err(|e| SyathirError::Validation(format!("Invalid JPEG header: {e:?}")))?;
    let info = decoder
        .info()
        .ok_or_else(|| SyathirError::Validation("JPEG header missing image dimensions".into()))?;
    let width = u32::from(info.width);
    let height = u32::from(info.height);
    validate_target_dimensions(width, height, limits)?;

    let pixels = decoder
        .decode()
        .map_err(|e| SyathirError::Validation(format!("Failed to decode JPEG image: {e:?}")))?;
    let expected = (width as usize)
        .checked_mul(height as usize)
        .and_then(|n| n.checked_mul(4))
        .ok_or_else(|| SyathirError::Validation("JPEG pixel buffer overflow".into()))?;
    if pixels.len() != expected {
        return Err(SyathirError::Validation(
            "Decoded JPEG RGBA buffer size does not match header dimensions".into(),
        ));
    }
    if let Some(orientation) = parse_jpeg_exif_orientation(bytes) {
        if orientation != 1 {
            let (out_w, out_h, out_pixels) =
                apply_exif_orientation(width, height, pixels, orientation);
            validate_target_dimensions(out_w, out_h, limits)?;
            return Ok((out_w, out_h, out_pixels));
        }
    }
    Ok((width, height, pixels))
}

fn read_u16_endian(buf: &[u8], off: usize, little: bool) -> Option<u16> {
    let b0 = *buf.get(off)?;
    let b1 = *buf.get(off + 1)?;
    Some(if little {
        u16::from_le_bytes([b0, b1])
    } else {
        u16::from_be_bytes([b0, b1])
    })
}

fn read_u32_endian(buf: &[u8], off: usize, little: bool) -> Option<u32> {
    let b0 = *buf.get(off)?;
    let b1 = *buf.get(off + 1)?;
    let b2 = *buf.get(off + 2)?;
    let b3 = *buf.get(off + 3)?;
    Some(if little {
        u32::from_le_bytes([b0, b1, b2, b3])
    } else {
        u32::from_be_bytes([b0, b1, b2, b3])
    })
}

fn parse_jpeg_exif_orientation(bytes: &[u8]) -> Option<u16> {
    if bytes.len() < 4 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return None;
    }
    let mut pos = 2usize;
    while pos + 1 < bytes.len() {
        while pos < bytes.len() && bytes[pos] != 0xFF {
            pos += 1;
        }
        while pos < bytes.len() && bytes[pos] == 0xFF {
            pos += 1;
        }
        if pos >= bytes.len() {
            break;
        }
        let marker = bytes[pos];
        pos += 1;
        if marker == 0xDA || marker == 0xD9 {
            break;
        }
        if marker == 0x01 || (0xD0..=0xD8).contains(&marker) {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            break;
        }
        let seg = &bytes[pos + 2..pos + seg_len];
        if marker == 0xE1 && seg.len() >= 14 && &seg[..6] == b"Exif\0\0" {
            let tiff = &seg[6..];
            let little = match &tiff[..2] {
                b"II" => true,
                b"MM" => false,
                _ => {
                    pos += seg_len;
                    continue;
                }
            };
            if read_u16_endian(tiff, 2, little) != Some(0x002A) {
                pos += seg_len;
                continue;
            }
            let Some(ifd0) = read_u32_endian(tiff, 4, little).map(|v| v as usize) else {
                pos += seg_len;
                continue;
            };
            let Some(count) = read_u16_endian(tiff, ifd0, little).map(|v| v as usize) else {
                pos += seg_len;
                continue;
            };
            for i in 0..count.min(256) {
                let entry_off = ifd0.saturating_add(2).saturating_add(i * 12);
                if entry_off + 12 > tiff.len() {
                    break;
                }
                if read_u16_endian(tiff, entry_off, little) == Some(0x0112) {
                    let field_type = read_u16_endian(tiff, entry_off + 2, little);
                    let val_count = read_u32_endian(tiff, entry_off + 4, little);
                    if field_type == Some(3) && val_count == Some(1) {
                        if let Some(orient) = read_u16_endian(tiff, entry_off + 8, little) {
                            if (1..=8).contains(&orient) {
                                return Some(orient);
                            }
                        }
                    }
                }
            }
        }
        pos += seg_len;
    }
    None
}

fn apply_exif_orientation(
    width: u32,
    height: u32,
    pixels: Vec<u8>,
    orientation: u16,
) -> (u32, u32, Vec<u8>) {
    let w = width as usize;
    let h = height as usize;
    let (out_w, out_h) = match orientation {
        5..=8 => (h, w),
        _ => (w, h),
    };
    let mut out = vec![0u8; pixels.len()];
    for y in 0..h {
        for x in 0..w {
            let (dx, dy) = match orientation {
                2 => (w - 1 - x, y),
                3 => (w - 1 - x, h - 1 - y),
                4 => (x, h - 1 - y),
                5 => (y, x),
                6 => (h - 1 - y, x),
                7 => (h - 1 - y, w - 1 - x),
                8 => (y, w - 1 - x),
                _ => (x, y),
            };
            let src = (y * w + x) * 4;
            let dst = (dy * out_w + dx) * 4;
            out[dst..dst + 4].copy_from_slice(&pixels[src..src + 4]);
        }
    }
    (out_w as u32, out_h as u32, out)
}

pub(super) fn decode_png_rgba(
    bytes: &[u8],
    limits: UploadScanOptions,
) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.len() < 33 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(SyathirError::Validation("Invalid PNG header".into()));
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut palette: Option<Vec<[u8; 3]>> = None;
    let mut trns: Option<Vec<u8>> = None;
    let mut idat_data = Vec::new();

    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        let data_start = pos + 8;
        let data_end = data_start
            .checked_add(len)
            .ok_or_else(|| SyathirError::Validation("Corrupted PNG chunk length".into()))?;
        if data_end + 4 > bytes.len() {
            return Err(SyathirError::Validation("Truncated PNG chunk".into()));
        }
        let chunk_data = &bytes[data_start..data_end];
        match ctype {
            b"IHDR" => {
                if chunk_data.len() != 13 {
                    return Err(SyathirError::Validation("Invalid PNG IHDR chunk".into()));
                }
                width = u32::from_be_bytes([
                    chunk_data[0],
                    chunk_data[1],
                    chunk_data[2],
                    chunk_data[3],
                ]);
                height = u32::from_be_bytes([
                    chunk_data[4],
                    chunk_data[5],
                    chunk_data[6],
                    chunk_data[7],
                ]);
                bit_depth = chunk_data[8];
                color_type = chunk_data[9];
                interlace = chunk_data[12];
            }
            b"PLTE" => {
                if chunk_data.is_empty()
                    || !chunk_data.len().is_multiple_of(3)
                    || chunk_data.len() > 768
                {
                    return Err(SyathirError::Validation("Invalid PNG PLTE chunk".into()));
                }
                palette = Some(chunk_data.as_chunks::<3>().0.to_vec());
            }
            b"tRNS" => {
                trns = Some(chunk_data.to_vec());
            }
            b"IDAT" => idat_data.extend_from_slice(chunk_data),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }

    validate_target_dimensions(width, height, limits)?;
    if interlace != 0 {
        return Err(SyathirError::Validation(
            "Native PNG decoder supports non-interlaced PNGs only".into(),
        ));
    }
    let (bpp, row_bytes): (usize, usize) = match color_type {
        0 | 2 | 4 | 6 => {
            if bit_depth != 8 {
                return Err(SyathirError::Validation(
                    "Native PNG decoder supports 8-bit non-interlaced PNGs (Grayscale, RGB, Indexed, Grayscale+Alpha, RGBA)".into(),
                ));
            }
            let bpp = match color_type {
                0 => 1,
                2 => 3,
                4 => 2,
                6 => 4,
                _ => unreachable!(),
            };
            (bpp, (width as usize) * bpp)
        }
        3 => {
            if !matches!(bit_depth, 1 | 2 | 4 | 8) {
                return Err(SyathirError::Validation(format!(
                    "Unsupported indexed PNG bit depth ({bit_depth})"
                )));
            }
            if palette.is_none() {
                return Err(SyathirError::Validation(
                    "Indexed PNG is missing required PLTE chunk".into(),
                ));
            }
            let bits = (width as usize)
                .checked_mul(bit_depth as usize)
                .ok_or_else(|| SyathirError::Validation("PNG scanline width overflow".into()))?;
            (1, bits.div_ceil(8))
        }
        _ => {
            return Err(SyathirError::Validation(format!(
                "Unsupported PNG color type ({color_type})"
            )));
        }
    };

    let expected_raw = (row_bytes + 1)
        .checked_mul(height as usize)
        .ok_or_else(|| SyathirError::Validation("PNG scanline buffer overflow".into()))?;
    let mut decoder = ZlibDecoder::new(idat_data.as_slice());
    let mut raw = Vec::with_capacity(expected_raw.min(64 * 1024));
    let mut scratch = [0u8; 16 * 1024];
    loop {
        let n = decoder
            .read(&mut scratch)
            .map_err(|e| SyathirError::Validation(format!("Corrupted PNG IDAT stream: {e}")))?;
        if n == 0 {
            break;
        }
        if raw.len().saturating_add(n) > expected_raw {
            return Err(SyathirError::Validation(
                "Decompressed PNG scanline length exceeds IHDR dimensions".into(),
            ));
        }
        raw.extend_from_slice(&scratch[..n]);
    }
    if raw.len() != expected_raw {
        return Err(SyathirError::Validation(
            "Decompressed PNG scanline length does not match IHDR dimensions".into(),
        ));
    }

    // Reconstruct PNG scanlines (filters 0..=4).
    let mut prev_row = vec![0u8; row_bytes];
    let mut curr_row = vec![0u8; row_bytes];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);

    for y in 0..height as usize {
        let base = y * (row_bytes + 1);
        let filter = raw[base];
        let src = &raw[base + 1..base + 1 + row_bytes];
        for i in 0..row_bytes {
            let a = if i >= bpp { curr_row[i - bpp] } else { 0 };
            let b = prev_row[i];
            let c = if i >= bpp { prev_row[i - bpp] } else { 0 };
            curr_row[i] = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => src[i].wrapping_add(paeth_predictor(a, b, c)),
                other => {
                    return Err(SyathirError::Validation(format!(
                        "Unsupported PNG scanline filter ({other})"
                    )));
                }
            };
        }
        match color_type {
            0 => {
                for &g in &curr_row {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            2 => {
                for px in curr_row.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            3 => {
                let pal = palette.as_deref().unwrap_or(&[]);
                let trns_slice = trns.as_deref().unwrap_or(&[]);
                let pixels_per_byte = 8usize / (bit_depth as usize);
                let mask = ((1u16 << bit_depth) - 1) as u8;
                let mut px_written = 0usize;
                for &byte in &curr_row {
                    for slot in 0..pixels_per_byte {
                        if px_written >= width as usize {
                            break;
                        }
                        let shift = 8 - (slot + 1) * (bit_depth as usize);
                        let idx = ((byte >> shift) & mask) as usize;
                        let rgb = pal.get(idx).ok_or_else(|| {
                            SyathirError::Validation("PNG palette index out of bounds".into())
                        })?;
                        let alpha = trns_slice.get(idx).copied().unwrap_or(255);
                        rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
                        px_written += 1;
                    }
                }
            }
            4 => {
                for px in curr_row.as_chunks::<2>().0 {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            6 => rgba.extend_from_slice(&curr_row),
            _ => unreachable!(),
        }
        std::mem::swap(&mut prev_row, &mut curr_row);
    }

    Ok((width, height, rgba))
}

pub(super) fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
    let a = a as i32;
    let b = b as i32;
    let c = c as i32;
    let p = a + b - c;
    let pa = (p - a).abs();
    let pb = (p - b).abs();
    let pc = (p - c).abs();
    if pa <= pb && pa <= pc {
        a as u8
    } else if pb <= pc {
        b as u8
    } else {
        c as u8
    }
}

pub(super) fn decode_bmp_rgba(
    bytes: &[u8],
    limits: UploadScanOptions,
) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.len() < 54 || &bytes[..2] != b"BM" {
        return Err(SyathirError::Validation("Invalid BMP header".into()));
    }
    let data_offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    let raw_w = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let raw_h = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
    let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);

    if raw_w <= 0 || raw_h == 0 || compression != 0 || !matches!(bpp, 24 | 32) {
        return Err(SyathirError::Validation(
            "Native BMP decoder supports uncompressed 24-bit or 32-bit BI_RGB BMPs".into(),
        ));
    }
    let width = raw_w as u32;
    let top_down = raw_h < 0;
    let height = raw_h.unsigned_abs();
    validate_target_dimensions(width, height, limits)?;

    let bytes_per_px = (bpp / 8) as usize;
    let row_stride = ((width as usize) * bytes_per_px).div_ceil(4) * 4;
    let needed = data_offset
        .checked_add(row_stride.saturating_mul(height as usize))
        .ok_or_else(|| SyathirError::Validation("BMP pixel buffer overflow".into()))?;
    if needed > bytes.len() {
        return Err(SyathirError::Validation("Truncated BMP pixel data".into()));
    }

    let mut rgba = vec![0u8; (width as usize) * (height as usize) * 4];
    for row in 0..height as usize {
        let src_row = if top_down {
            row
        } else {
            (height as usize) - 1 - row
        };
        let src_base = data_offset + src_row * row_stride;
        for x in 0..width as usize {
            let p = src_base + x * bytes_per_px;
            let dst = (row * (width as usize) + x) * 4;
            rgba[dst] = bytes[p + 2];
            rgba[dst + 1] = bytes[p + 1];
            rgba[dst + 2] = bytes[p];
            rgba[dst + 3] = if bytes_per_px == 4 { bytes[p + 3] } else { 255 };
        }
    }
    Ok((width, height, rgba))
}

pub(super) fn write_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = syathir_core::crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}
