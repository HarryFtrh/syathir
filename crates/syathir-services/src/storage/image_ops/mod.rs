use std::io::{Read, Write};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use syathir_core::upload::{
    detect_magic_bytes, validate_magic_structure, MagicKind, UploadScanOptions,
};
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
/// Supports native pure-Rust JPEG (baseline & progressive), PNG, and BMP decode, plus PNG/BMP encode.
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
            .ok_or_else(|| {
                SyathirError::Validation("Image dimensions overflow buffer size".into())
            })?;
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

    /// Decode JPEG, PNG, or BMP image bytes using default [`UploadScanOptions`] anti-decompression-bomb limits.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        Self::from_bytes_with_options(bytes, UploadScanOptions::default())
    }

    /// Decode JPEG, PNG, or BMP image bytes with custom [`UploadScanOptions`] bounds.
    pub fn from_bytes_with_options(bytes: &[u8], limits: UploadScanOptions) -> Result<Self> {
        let kind = detect_magic_bytes(bytes).ok_or_else(|| {
            SyathirError::Validation("Unsupported or unrecognized image format".into())
        })?;
        validate_magic_structure(bytes, kind, None, limits)
            .map_err(|msg| SyathirError::Validation(msg.to_string()))?;

        let (width, height, pixels) = match kind {
            MagicKind::Jpeg => decode_jpeg_rgba(bytes, limits)?,
            MagicKind::Png => decode_png_rgba(bytes, limits)?,
            MagicKind::Bmp => decode_bmp_rgba(bytes, limits)?,
            other => {
                return Err(SyathirError::Validation(format!(
                    "Native ImageEditor decode supports JPEG, PNG, and BMP directly (got {other:?})"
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
        overlay: &Self,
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
        write_png_chunk(&mut png, *b"IHDR", &ihdr);
        write_png_chunk(&mut png, *b"IDAT", &idat);
        write_png_chunk(&mut png, *b"IEND", &[]);
        Ok(png)
    }

    /// Encode the current image as WebP (`image/webp`) using the hardened `cwebp` pipeline
    /// (`quality` clamped to `1..=100`, metadata stripped, bounded output & timeout).
    pub async fn encode_webp(&self, quality: u8) -> Result<Vec<u8>> {
        let png = self.encode_png()?;
        crate::storage::policy::convert_to_webp_via_cwebp(&png, quality.clamp(1, 100)).await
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

mod codec;
#[cfg(test)]
mod tests;

use codec::{
    decode_bmp_rgba, decode_jpeg_rgba, decode_png_rgba, validate_target_dimensions, write_png_chunk,
};
