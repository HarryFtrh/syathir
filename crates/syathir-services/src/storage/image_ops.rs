use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use syathir_core::upload::{detect_magic_bytes, validate_magic_structure, MagicKind, UploadScanOptions};
use syathir_core::{Result, SyathirError};

/// Placement anchor for [`ImageEditor::watermark`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatermarkPosition {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
    Center,
}

/// Pure-Rust general-purpose image editor (`resize`, `resize_fit`, `thumbnail`, `crop`,
/// `grayscale`, `flip_*`, `rotate_90`, `watermark`) with built-in decompression-bomb limits.
///
/// Supports native zero-dependency PNG and BMP decode/encode, plus hardened `cwebp` WebP encoding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageEditor {
    width: u32,
    height: u32,
    /// Packed RGBA8888 pixel buffer (`width * height * 4` bytes).
    pixels: Vec<u8>,
    limits: UploadScanOptions,
}

impl ImageEditor {
    /// Construct an editor directly from raw RGBA8888 pixels.
    pub fn from_rgba(width: u32, height: u32, pixels: Vec<u8>) -> Result<Self> {
        let limits = UploadScanOptions::default();
        validate_target_dimensions(width, height, limits)?;
        let expected = (width as usize)
            .checked_mul(height as usize)
            .and_then(|p| p.checked_mul(4))
            .ok_or_else(|| SyathirError::Validation("Image dimensions overflow buffer size".into()))?;
        if pixels.len() != expected {
            return Err(SyathirError::Validation(format!(
                "RGBA pixel buffer length ({}) does not match {}x{}x4 ({expected})",
                pixels.len(),
                width,
                height
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
            limits,
        })
    }

    /// Decode PNG or BMP image bytes using default [`UploadScanOptions`] anti-decompression-bomb limits.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_with_options(bytes, UploadScanOptions::default())
    }

    /// Decode PNG or BMP image bytes with custom [`UploadScanOptions`] bounds.
    pub fn from_bytes_with_options(bytes: &[u8], limits: UploadScanOptions) -> Result<Self> {
        let kind = detect_magic_bytes(bytes).ok_or_else(|| {
            SyathirError::Validation("Unsupported or unrecognized image format".into())
        })?;
        validate_magic_structure(bytes, kind, None, limits)
            .map_err(|msg| SyathirError::Validation(msg.to_string()))?;

        let (width, height, pixels) = match kind {
            MagicKind::Png => decode_png_rgba(bytes, limits)?,
            MagicKind::Bmp => decode_bmp_rgba(bytes, limits)?,
            other => {
                return Err(SyathirError::Validation(format!(
                    "Native ImageEditor decode supports PNG and BMP directly (got {:?}); convert to PNG first",
                    other
                )));
            }
        };

        Ok(Self {
            width,
            height,
            pixels,
            limits,
        })
    }

    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }

    pub fn rgba_pixels(&self) -> &[u8] {
        &self.pixels
    }

    /// Resize to exact `(new_width, new_height)` using bilinear interpolation.
    pub fn resize(self, new_width: u32, new_height: u32) -> Result<Self> {
        validate_target_dimensions(new_width, new_height, self.limits)?;
        if new_width == self.width && new_height == self.height {
            return Ok(self);
        }

        let mut out = vec![0u8; (new_width as usize) * (new_height as usize) * 4];
        let scale_x = (self.width as f64) / (new_width as f64);
        let scale_y = (self.height as f64) / (new_height as f64);

        for dy in 0..new_height {
            let sy = ((dy as f64 + 0.5) * scale_y - 0.5).clamp(0.0, (self.height - 1) as f64);
            let y0 = sy.floor() as u32;
            let y1 = (y0 + 1).min(self.height - 1);
            let fy = sy - (y0 as f64);

            for dx in 0..new_width {
                let sx = ((dx as f64 + 0.5) * scale_x - 0.5).clamp(0.0, (self.width - 1) as f64);
                let x0 = sx.floor() as u32;
                let x1 = (x0 + 1).min(self.width - 1);
                let fx = sx - (x0 as f64);

                let p00 = self.pixel_at(x0, y0);
                let p10 = self.pixel_at(x1, y0);
                let p01 = self.pixel_at(x0, y1);
                let p11 = self.pixel_at(x1, y1);

                let dst_idx = ((dy as usize) * (new_width as usize) + (dx as usize)) * 4;
                for c in 0..4 {
                    let top = (p00[c] as f64) * (1.0 - fx) + (p10[c] as f64) * fx;
                    let bot = (p01[c] as f64) * (1.0 - fx) + (p11[c] as f64) * fx;
                    let val = top * (1.0 - fy) + bot * fy;
                    out[dst_idx + c] = val.round().clamp(0.0, 255.0) as u8;
                }
            }
        }

        Ok(Self {
            width: new_width,
            height: new_height,
            pixels: out,
            limits: self.limits,
        })
    }

    /// Resize proportionally so the image fits inside `(max_width, max_height)` without distortion.
    pub fn resize_fit(self, max_width: u32, max_height: u32) -> Result<Self> {
        validate_target_dimensions(max_width, max_height, self.limits)?;
        if self.width <= max_width && self.height <= max_height {
            return Ok(self);
        }
        let ratio_w = (max_width as f64) / (self.width as f64);
        let ratio_h = (max_height as f64) / (self.height as f64);
        let ratio = ratio_w.min(ratio_h);
        let target_w = ((self.width as f64) * ratio).round().max(1.0) as u32;
        let target_h = ((self.height as f64) * ratio).round().max(1.0) as u32;
        self.resize(target_w.min(max_width), target_h.min(max_height))
    }

    /// Create an exact-dimension thumbnail by center-cropping to the target aspect ratio and resizing.
    pub fn thumbnail(self, target_width: u32, target_height: u32) -> Result<Self> {
        validate_target_dimensions(target_width, target_height, self.limits)?;
        let src_ratio = (self.width as f64) / (self.height as f64);
        let dst_ratio = (target_width as f64) / (target_height as f64);

        let (crop_x, crop_y, crop_w, crop_h) = if (src_ratio - dst_ratio).abs() < 1e-6 {
            (0, 0, self.width, self.height)
        } else if src_ratio > dst_ratio {
            let new_w = ((self.height as f64) * dst_ratio).round().max(1.0) as u32;
            let new_w = new_w.min(self.width);
            ((self.width - new_w) / 2, 0, new_w, self.height)
        } else {
            let new_h = ((self.width as f64) / dst_ratio).round().max(1.0) as u32;
            let new_h = new_h.min(self.height);
            (0, (self.height - new_h) / 2, self.width, new_h)
        };

        self.crop(crop_x, crop_y, crop_w, crop_h)?
            .resize(target_width, target_height)
    }

    /// Crop a rectangular region `(x, y, width, height)` with strict bounds validation.
    pub fn crop(self, x: u32, y: u32, width: u32, height: u32) -> Result<Self> {
        if width == 0 || height == 0 {
            return Err(SyathirError::Validation(
                "Crop width and height must be greater than zero".into(),
            ));
        }
        let end_x = x
            .checked_add(width)
            .ok_or_else(|| SyathirError::Validation("Crop X bounds overflow".into()))?;
        let end_y = y
            .checked_add(height)
            .ok_or_else(|| SyathirError::Validation("Crop Y bounds overflow".into()))?;
        if end_x > self.width || end_y > self.height {
            return Err(SyathirError::Validation(format!(
                "Crop region ({x},{y} {width}x{height}) exceeds image bounds ({}x{})",
                self.width, self.height
            )));
        }

        let mut out = Vec::with_capacity((width as usize) * (height as usize) * 4);
        let row_stride = (self.width as usize) * 4;
        for row in y..end_y {
            let start = (row as usize) * row_stride + (x as usize) * 4;
            let end = start + (width as usize) * 4;
            out.extend_from_slice(&self.pixels[start..end]);
        }

        Ok(Self {
            width,
            height,
            pixels: out,
            limits: self.limits,
        })
    }

    /// Convert to perceptual luminance grayscale (ITU-R BT.601) while preserving alpha.
    pub fn grayscale(mut self) -> Self {
        for px in self.pixels.as_chunks_mut::<4>().0 {
            let lum = ((px[0] as u32 * 299 + px[1] as u32 * 587 + px[2] as u32 * 114) / 1000) as u8;
            px[0] = lum;
            px[1] = lum;
            px[2] = lum;
        }
        self
    }

    /// Mirror the image horizontally (left-to-right).
    pub fn flip_horizontal(mut self) -> Self {
        let w = self.width as usize;
        for y in 0..self.height as usize {
            for x in 0..w / 2 {
                let left = (y * w + x) * 4;
                let right = (y * w + (w - 1 - x)) * 4;
                for c in 0..4 {
                    self.pixels.swap(left + c, right + c);
                }
            }
        }
        self
    }

    /// Mirror the image vertically (top-to-bottom).
    pub fn flip_vertical(mut self) -> Self {
        let stride = (self.width as usize) * 4;
        let h = self.height as usize;
        for y in 0..h / 2 {
            let top = y * stride;
            let bot = (h - 1 - y) * stride;
            for i in 0..stride {
                self.pixels.swap(top + i, bot + i);
            }
        }
        self
    }

    /// Rotate the image 90 degrees clockwise.
    pub fn rotate_90(self) -> Self {
        let new_w = self.height;
        let new_h = self.width;
        let mut out = vec![0u8; self.pixels.len()];
        for y in 0..self.height {
            for x in 0..self.width {
                let src = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
                let dst_x = self.height - 1 - y;
                let dst_y = x;
                let dst = ((dst_y as usize) * (new_w as usize) + (dst_x as usize)) * 4;
                out[dst..dst + 4].copy_from_slice(&self.pixels[src..src + 4]);
            }
        }
        Self {
            width: new_w,
            height: new_h,
            pixels: out,
            limits: self.limits,
        }
    }

    /// Alpha-composite a watermark image onto this image at `position` with `margin_px` and `opacity` (`0.0..=1.0`).
    pub fn watermark(
        mut self,
        overlay: &ImageEditor,
        position: WatermarkPosition,
        margin_px: u32,
        opacity: f32,
    ) -> Self {
        let alpha_scale = opacity.clamp(0.0, 1.0);
        if alpha_scale <= 0.0 || overlay.width == 0 || overlay.height == 0 {
            return self;
        }
        let ox: i64 = match position {
            WatermarkPosition::TopLeft | WatermarkPosition::BottomLeft => margin_px as i64,
            WatermarkPosition::TopRight | WatermarkPosition::BottomRight => {
                (self.width as i64) - (overlay.width as i64) - (margin_px as i64)
            }
            WatermarkPosition::Center => ((self.width as i64) - (overlay.width as i64)) / 2,
        };
        let oy: i64 = match position {
            WatermarkPosition::TopLeft | WatermarkPosition::TopRight => margin_px as i64,
            WatermarkPosition::BottomLeft | WatermarkPosition::BottomRight => {
                (self.height as i64) - (overlay.height as i64) - (margin_px as i64)
            }
            WatermarkPosition::Center => ((self.height as i64) - (overlay.height as i64)) / 2,
        };

        for wy in 0..overlay.height {
            let dy = oy + (wy as i64);
            if dy < 0 || dy >= self.height as i64 {
                continue;
            }
            for wx in 0..overlay.width {
                let dx = ox + (wx as i64);
                if dx < 0 || dx >= self.width as i64 {
                    continue;
                }
                let src = overlay.pixel_at(wx, wy);
                let src_a = (src[3] as f32 / 255.0) * alpha_scale;
                if src_a <= 0.0 {
                    continue;
                }
                let dst_idx = ((dy as usize) * (self.width as usize) + (dx as usize)) * 4;
                let dst_a = self.pixels[dst_idx + 3] as f32 / 255.0;
                let out_a = src_a + dst_a * (1.0 - src_a);
                if out_a > 0.0 {
                    for c in 0..3 {
                        let blended = ((src[c] as f32) * src_a
                            + (self.pixels[dst_idx + c] as f32) * dst_a * (1.0 - src_a))
                            / out_a;
                        self.pixels[dst_idx + c] = blended.round().clamp(0.0, 255.0) as u8;
                    }
                    self.pixels[dst_idx + 3] = (out_a * 255.0).round().clamp(0.0, 255.0) as u8;
                }
            }
        }
        self
    }

    /// Encode the current RGBA image as a valid 8-bit RGBA PNG (`image/png`).
    pub fn encode_png(&self) -> Result<Vec<u8>> {
        let stride = (self.width as usize) * 4;
        let mut raw = Vec::with_capacity((stride + 1) * (self.height as usize));
        for y in 0..self.height as usize {
            raw.push(0u8); // PNG filter 0 (None)
            raw.extend_from_slice(&self.pixels[y * stride..(y + 1) * stride]);
        }

        let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
        enc.write_all(&raw)
            .map_err(|e| SyathirError::Internal(format!("PNG zlib compression failed: {e}")))?;
        let idat = enc
            .finish()
            .map_err(|e| SyathirError::Internal(format!("PNG zlib finish failed: {e}")))?;

        let mut png = Vec::with_capacity(idat.len() + 64);
        png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

        let mut ihdr = Vec::with_capacity(13);
        ihdr.extend_from_slice(&self.width.to_be_bytes());
        ihdr.extend_from_slice(&self.height.to_be_bytes());
        ihdr.push(8); // bit depth
        ihdr.push(6); // color type RGBA
        ihdr.push(0); // deflate
        ihdr.push(0); // filter
        ihdr.push(0); // non-interlaced
        write_png_chunk(&mut png, b"IHDR", &ihdr);
        write_png_chunk(&mut png, b"IDAT", &idat);
        write_png_chunk(&mut png, b"IEND", &[]);
        Ok(png)
    }

    /// Encode the current image as a 32-bit BGRA BMP (`image/bmp`).
    pub fn encode_bmp(&self) -> Result<Vec<u8>> {
        let pixel_bytes = (self.width as usize)
            .checked_mul(self.height as usize)
            .and_then(|n| n.checked_mul(4))
            .ok_or_else(|| SyathirError::Validation("BMP size overflow".into()))?;
        let file_size = 54usize
            .checked_add(pixel_bytes)
            .ok_or_else(|| SyathirError::Validation("BMP file size overflow".into()))?;
        let mut out = Vec::with_capacity(file_size);
        out.extend_from_slice(b"BM");
        out.extend_from_slice(&(file_size as u32).to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&54u32.to_le_bytes());
        // BITMAPINFOHEADER (40 bytes)
        out.extend_from_slice(&40u32.to_le_bytes());
        out.extend_from_slice(&(self.width as i32).to_le_bytes());
        out.extend_from_slice(&(self.height as i32).to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes()); // planes
        out.extend_from_slice(&32u16.to_le_bytes()); // bpp
        out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
        out.extend_from_slice(&2835i32.to_le_bytes());
        out.extend_from_slice(&2835i32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());

        // Bottom-up BGRA rows
        for y in (0..self.height).rev() {
            for x in 0..self.width {
                let px = self.pixel_at(x, y);
                out.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        }
        Ok(out)
    }

    fn pixel_at(&self, x: u32, y: u32) -> [u8; 4] {
        let idx = ((y as usize) * (self.width as usize) + (x as usize)) * 4;
        [
            self.pixels[idx],
            self.pixels[idx + 1],
            self.pixels[idx + 2],
            self.pixels[idx + 3],
        ]
    }
}

const MAX_IMAGE_EDITOR_PIXELS: u64 = 64_000_000;

fn validate_target_dimensions(width: u32, height: u32, limits: UploadScanOptions) -> Result<()> {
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

fn decode_png_rgba(bytes: &[u8], limits: UploadScanOptions) -> Result<(u32, u32, Vec<u8>)> {
    if bytes.len() < 33 || &bytes[..8] != b"\x89PNG\r\n\x1a\n" {
        return Err(SyathirError::Validation("Invalid PNG header".into()));
    }
    let mut pos = 8usize;
    let mut width = 0u32;
    let mut height = 0u32;
    let mut bit_depth = 0u8;
    let mut color_type = 0u8;
    let mut interlace = 0u8;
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
            b"IDAT" => idat_data.extend_from_slice(chunk_data),
            b"IEND" => break,
            _ => {}
        }
        pos = data_end + 4;
    }

    validate_target_dimensions(width, height, limits)?;
    if bit_depth != 8 || interlace != 0 {
        return Err(SyathirError::Validation(
            "Native PNG decoder supports 8-bit non-interlaced PNGs (Grayscale, RGB, Grayscale+Alpha, RGBA)".into(),
        ));
    }
    let bpp: usize = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => {
            return Err(SyathirError::Validation(format!(
                "Unsupported PNG color type ({color_type})"
            )));
        }
    };

    let row_bytes = (width as usize) * bpp;
    let expected_raw = (row_bytes + 1) * (height as usize);
    let mut decoder = ZlibDecoder::new(idat_data.as_slice()).take((expected_raw as u64) + 1);
    let mut raw = Vec::with_capacity(expected_raw);
    decoder
        .read_to_end(&mut raw)
        .map_err(|e| SyathirError::Validation(format!("Corrupted PNG IDAT stream: {e}")))?;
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

fn paeth_predictor(a: u8, b: u8, c: u8) -> u8 {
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

fn decode_bmp_rgba(bytes: &[u8], limits: UploadScanOptions) -> Result<(u32, u32, Vec<u8>)> {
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

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xFFFF_FFFF, chunk_type);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    fn solid_rgba(w: u32, h: u32, rgba: [u8; 4]) -> ImageEditor {
        let mut pixels = Vec::with_capacity((w * h * 4) as usize);
        for _ in 0..(w * h) {
            pixels.extend_from_slice(&rgba);
        }
        ImageEditor::from_rgba(w, h, pixels).unwrap()
    }

    #[test]
    fn image_editor_png_and_bmp_round_trip_resize_thumbnail_crop_and_watermark() {
        // 80x40 red image -> PNG -> decode -> thumbnail 20x20 -> watermark 4x4 blue at BottomRight.
        let red = solid_rgba(80, 40, [220, 20, 20, 255]);
        let png = red.encode_png().unwrap();
        assert_eq!(detect_magic_bytes(&png), Some(MagicKind::Png));

        let decoded = ImageEditor::from_bytes(&png).unwrap();
        assert_eq!((decoded.width(), decoded.height()), (80, 40));

        // resize_fit(40, 40) preserves 2:1 aspect ratio -> 40x20.
        let fitted = decoded.clone().resize_fit(40, 40).unwrap();
        assert_eq!((fitted.width(), fitted.height()), (40, 20));

        // thumbnail(20, 20) produces exact 20x20 square.
        let thumb = decoded.clone().thumbnail(20, 20).unwrap();
        assert_eq!((thumb.width(), thumb.height()), (20, 20));

        // watermark alpha blend at BottomRight with 50% opacity should shift bottom-right pixel toward blue.
        let wm = solid_rgba(4, 4, [0, 0, 255, 255]);
        let stamped = thumb.watermark(&wm, WatermarkPosition::BottomRight, 1, 0.5);
        let corner = stamped.pixel_at(17, 17);
        assert!(corner[2] > 100 && corner[0] < 150, "watermark must alpha-blend blue onto red, got {corner:?}");

        // grayscale + rotate_90 + BMP round-trip
        let gray = stamped.grayscale().rotate_90();
        let bmp = gray.encode_bmp().unwrap();
        assert_eq!(detect_magic_bytes(&bmp), Some(MagicKind::Bmp));
        let bmp_back = ImageEditor::from_bytes(&bmp).unwrap();
        assert_eq!((bmp_back.width(), bmp_back.height()), (20, 20));
    }

    #[test]
    fn image_editor_rejects_out_of_bounds_crop_and_oversized_resize() {
        let img = solid_rgba(10, 10, [10, 20, 30, 255]);
        assert!(img.clone().crop(8, 8, 5, 5).is_err());
        assert!(img.clone().crop(0, 0, 0, 5).is_err());
        // Exceeding default max_image_width (10_000) must fail closed.
        assert!(img.resize(50_000, 50_000).is_err());
    }
}
