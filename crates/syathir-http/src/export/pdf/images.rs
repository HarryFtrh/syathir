use super::*;

pub(super) fn parse_jpeg_sof(bytes: &[u8]) -> Result<(u32, u32, u8)> {
    if bytes.len() < 16 || bytes[0] != 0xFF || bytes[1] != 0xD8 {
        return Err(SyathirError::Validation("Invalid JPEG header".into()));
    }
    let mut pos = 2usize;
    while pos + 4 <= bytes.len() {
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
        if marker == 0xD9 || marker == 0xDA {
            break;
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            continue;
        }
        if pos + 2 > bytes.len() {
            break;
        }
        let seg_len = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]) as usize;
        if seg_len < 2 || pos + seg_len > bytes.len() {
            return Err(SyathirError::Validation("Truncated JPEG segment".into()));
        }
        // Reject lossless (SOF3/SOF7) and arithmetic-coded (SOF9..=SOF15) JPEGs unsupported by PDF DCTDecode
        if matches!(marker, 0xC3 | 0xC7 | 0xC9..=0xCB | 0xCD..=0xCF) {
            return Err(SyathirError::Validation(format!(
                "Unsupported JPEG encoding (SOF marker 0x{marker:02X}) for PDF embedding"
            )));
        }
        // Baseline (SOF0) / Extended (SOF1) / Progressive (SOF2) / Differential DCT (SOF5..=SOF6)
        if matches!(marker, 0xC0..=0xC2 | 0xC5..=0xC6) {
            if seg_len < 8 {
                return Err(SyathirError::Validation("Invalid JPEG SOF segment".into()));
            }
            let precision = bytes[pos + 2];
            if precision != 8 {
                return Err(SyathirError::Validation(format!(
                    "Unsupported JPEG sample precision ({precision}-bit); PDF embedding requires 8-bit JPEG"
                )));
            }
            let h = u16::from_be_bytes([bytes[pos + 3], bytes[pos + 4]]) as u32;
            let w = u16::from_be_bytes([bytes[pos + 5], bytes[pos + 6]]) as u32;
            let comps = bytes[pos + 7];
            if w == 0 || h == 0 || w > 16_384 || h > 16_384 {
                return Err(SyathirError::Validation(
                    "Invalid JPEG dimensions for PDF embedding".into(),
                ));
            }
            return Ok((w, h, comps));
        }
        pos += seg_len;
    }
    Err(SyathirError::Validation(
        "JPEG missing Start-Of-Frame (SOF) marker".into(),
    ))
}

pub(super) fn decode_png_rgba_for_pdf(bytes: &[u8]) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.len() < 33 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(SyathirError::Validation("Invalid PNG header".into()));
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
    let mut idat = Vec::new();
    while pos + 12 <= bytes.len() {
        let len = u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]])
            as usize;
        let ctype = &bytes[pos + 4..pos + 8];
        let start = pos + 8;
        let end = start
            .checked_add(len)
            .ok_or_else(|| SyathirError::Validation("Corrupted PNG chunk length".into()))?;
        if end.checked_add(4).is_none_or(|e| e > bytes.len()) {
            return Err(SyathirError::Validation("Truncated PNG chunk".into()));
        }
        let data = &bytes[start..end];
        match ctype {
            b"IHDR" if data.len() == 13 => {
                width = u32::from_be_bytes([data[0], data[1], data[2], data[3]]);
                height = u32::from_be_bytes([data[4], data[5], data[6], data[7]]);
                bit_depth = data[8];
                color_type = data[9];
                interlace = data[12];
            }
            b"IDAT" => idat.extend_from_slice(data),
            b"IEND" => break,
            _ => {}
        }
        pos = end + 4;
    }
    if width == 0
        || height == 0
        || width > 4_096
        || height > 4_096
        || (width as u64).saturating_mul(height as u64) > 4_000_000
    {
        return Err(SyathirError::Validation(
            "PNG dimensions exceed PDF embedding bounds".into(),
        ));
    }
    if bit_depth != 8 || interlace != 0 {
        return Err(SyathirError::Validation(
            "PDF PNG embedding supports 8-bit non-interlaced PNGs".into(),
        ));
    }
    let bpp: usize = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        other => {
            return Err(SyathirError::Validation(format!(
                "Unsupported PNG color type ({other}) for PDF embedding"
            )));
        }
    };
    let row_bytes = (width as usize) * bpp;
    let expected = (row_bytes + 1) * (height as usize);
    let mut dec = ZlibDecoder::new(idat.as_slice()).take((expected as u64) + 1);
    let mut raw = Vec::with_capacity(expected);
    dec.read_to_end(&mut raw)
        .map_err(|e| SyathirError::Validation(format!("Corrupted PNG IDAT stream: {e}")))?;
    if raw.len() != expected {
        return Err(SyathirError::Validation(
            "Decompressed PNG scanlines do not match IHDR dimensions".into(),
        ));
    }
    let mut prev = vec![0u8; row_bytes];
    let mut curr = vec![0u8; row_bytes];
    let mut rgba = Vec::with_capacity((width as usize) * (height as usize) * 4);
    for y in 0..height as usize {
        let base = y * (row_bytes + 1);
        let filter = raw[base];
        let src = &raw[base + 1..base + 1 + row_bytes];
        for i in 0..row_bytes {
            let a = if i >= bpp { curr[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            curr[i] = match filter {
                0 => src[i],
                1 => src[i].wrapping_add(a),
                2 => src[i].wrapping_add(b),
                3 => src[i].wrapping_add(((a as u16 + b as u16) / 2) as u8),
                4 => {
                    let (ai, bi, ci) = (a as i32, b as i32, c as i32);
                    let p = ai + bi - ci;
                    let (pa, pb, pc) = ((p - ai).abs(), (p - bi).abs(), (p - ci).abs());
                    let pred = if pa <= pb && pa <= pc {
                        a
                    } else if pb <= pc {
                        b
                    } else {
                        c
                    };
                    src[i].wrapping_add(pred)
                }
                other => {
                    return Err(SyathirError::Validation(format!(
                        "Unsupported PNG filter ({other})"
                    )));
                }
            };
        }
        match color_type {
            0 => {
                for &g in &curr {
                    rgba.extend_from_slice(&[g, g, g, 255]);
                }
            }
            2 => {
                for px in curr.as_chunks::<3>().0 {
                    rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
                }
            }
            4 => {
                for px in curr.as_chunks::<2>().0 {
                    rgba.extend_from_slice(&[px[0], px[0], px[0], px[1]]);
                }
            }
            6 => rgba.extend_from_slice(&curr),
            _ => unreachable!(),
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    Ok((width, height, rgba))
}
