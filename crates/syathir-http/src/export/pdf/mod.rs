use std::io::{Read, Write};

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;
use syathir_core::{Result, SyathirError};

/// Standard PDF page sizes in PostScript points (`1 pt = 1/72 inch`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum PdfPageSize {
    A4,
    A5,
    Letter,
    Thermal80mm,
    Custom { width_pt: f32, height_pt: f32 },
}

impl PdfPageSize {
    pub fn dimensions_pt(self) -> (f32, f32) {
        match self {
            Self::A4 => (595.28, 841.89),
            Self::A5 => (419.53, 595.28),
            Self::Letter => (612.0, 792.0),
            Self::Thermal80mm => (226.77, 841.89),
            Self::Custom {
                width_pt,
                height_pt,
            } => (width_pt.max(72.0), height_pt.max(72.0)),
        }
    }
}

#[derive(Debug, Clone)]
enum PdfImagePayload {
    Jpeg {
        bytes: Vec<u8>,
        color_space: &'static str,
    },
    RgbFlate {
        compressed_rgb: Vec<u8>,
        compressed_alpha: Option<Vec<u8>>,
    },
}

#[derive(Debug, Clone)]
struct PdfEmbeddedImage {
    width_px: u32,
    height_px: u32,
    payload: PdfImagePayload,
}

#[derive(Debug, Clone)]
enum PdfBlock {
    Title(String),
    Subtitle(String),
    Heading(String),
    Paragraph(String),
    KeyValues(Vec<(String, String)>),
    Table {
        headers: Vec<String>,
        rows: Vec<Vec<String>>,
    },
    QrMatrix {
        matrix: Vec<Vec<bool>>,
        size_pt: f32,
        caption: Option<String>,
    },
    Image {
        image_index: usize,
        width_pt: f32,
        height_pt: f32,
        caption: Option<String>,
    },
    Divider,
    Spacer(f32),
}

/// Pure-Rust server-side binary PDF 1.4 generator (`application/pdf`).
///
/// Produces standards-compliant multi-page PDFs with zero external binaries or
/// headless browsers required — suitable for invoices, purchase orders,
/// receipts, compliance reports, email/messaging attachments, and S3/R2 archiving.
#[derive(Debug, Clone)]
pub struct PdfDocument {
    title: String,
    page_size: PdfPageSize,
    margin_pt: f32,
    footer_text: Option<String>,
    show_page_numbers: bool,
    blocks: Vec<PdfBlock>,
    images: Vec<PdfEmbeddedImage>,
}

impl PdfDocument {
    pub fn new(title: impl Into<String>) -> Self {
        let title = title.into();
        Self {
            title,
            page_size: PdfPageSize::A4,
            margin_pt: 42.0,
            footer_text: None,
            show_page_numbers: true,
            blocks: Vec::new(),
            images: Vec::new(),
        }
    }

    pub fn page_size(mut self, size: PdfPageSize) -> Self {
        self.page_size = size;
        self
    }

    pub fn margin_pt(mut self, margin_pt: f32) -> Self {
        self.margin_pt = margin_pt.clamp(12.0, 144.0);
        self
    }

    pub fn footer(mut self, text: impl Into<String>) -> Self {
        self.footer_text = Some(text.into());
        self
    }

    pub fn show_page_numbers(mut self, enabled: bool) -> Self {
        self.show_page_numbers = enabled;
        self
    }

    pub fn title(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(PdfBlock::Title(text.into()));
        self
    }

    pub fn subtitle(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(PdfBlock::Subtitle(text.into()));
        self
    }

    pub fn heading(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(PdfBlock::Heading(text.into()));
        self
    }

    pub fn paragraph(mut self, text: impl Into<String>) -> Self {
        self.blocks.push(PdfBlock::Paragraph(text.into()));
        self
    }

    pub fn key_values<I, K, V>(mut self, pairs: I) -> Self
    where
        I: IntoIterator<Item = (K, V)>,
        K: Into<String>,
        V: Into<String>,
    {
        self.blocks.push(PdfBlock::KeyValues(
            pairs
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        ));
        self
    }

    pub fn table<H, HC, R, RC>(mut self, headers: H, rows: R) -> Self
    where
        H: IntoIterator<Item = HC>,
        HC: Into<String>,
        R: IntoIterator<Item = Vec<RC>>,
        RC: Into<String>,
    {
        self.blocks.push(PdfBlock::Table {
            headers: headers.into_iter().map(Into::into).collect(),
            rows: rows
                .into_iter()
                .map(|r| r.into_iter().map(Into::into).collect())
                .collect(),
        });
        self
    }

    /// Embed a QR code boolean matrix directly as crisp vector rectangles.
    pub fn qr_matrix(
        mut self,
        matrix: Vec<Vec<bool>>,
        size_pt: f32,
        caption: Option<String>,
    ) -> Self {
        self.blocks.push(PdfBlock::QrMatrix {
            matrix,
            size_pt: size_pt.clamp(24.0, 300.0),
            caption,
        });
        self
    }

    /// Embed a JPEG image/logo directly as a native PDF `/DCTDecode` XObject (zero re-encoding).
    pub fn image_jpeg(
        mut self,
        jpeg_bytes: impl Into<Vec<u8>>,
        width_pt: f32,
        caption: Option<String>,
    ) -> Result<Self> {
        let bytes = jpeg_bytes.into();
        let (width_px, height_px, components) = parse_jpeg_sof(&bytes)?;
        let color_space = match components {
            1 => "/DeviceGray",
            3 => "/DeviceRGB",
            4 => "/DeviceCMYK",
            other => {
                return Err(SyathirError::Validation(format!(
                    "Unsupported JPEG component count ({other}) for PDF embedding"
                )));
            }
        };
        let draw_w = width_pt.clamp(16.0, 520.0);
        let draw_h = (draw_w * (height_px as f32) / (width_px as f32)).clamp(8.0, 680.0);
        let idx = self.images.len();
        self.images.push(PdfEmbeddedImage {
            width_px,
            height_px,
            payload: PdfImagePayload::Jpeg { bytes, color_space },
        });
        self.blocks.push(PdfBlock::Image {
            image_index: idx,
            width_pt: draw_w,
            height_pt: draw_h,
            caption,
        });
        Ok(self)
    }

    /// Embed a PNG image/logo (8-bit non-interlaced Grayscale/RGB/GA/RGBA, including transparency).
    pub fn image_png(
        self,
        png_bytes: &[u8],
        width_pt: f32,
        caption: Option<String>,
    ) -> Result<Self> {
        let (w, h, rgba) = decode_png_rgba_for_pdf(png_bytes)?;
        self.image_rgba(w, h, &rgba, width_pt, caption)
    }

    /// Embed raw RGBA8888 pixel data (compressed via `/FlateDecode`, with `/SMask` when transparent).
    pub fn image_rgba(
        mut self,
        width_px: u32,
        height_px: u32,
        rgba: &[u8],
        width_pt: f32,
        caption: Option<String>,
    ) -> Result<Self> {
        if width_px == 0
            || height_px == 0
            || width_px > 4_096
            || height_px > 4_096
            || (width_px as u64).saturating_mul(height_px as u64) > 4_000_000
        {
            return Err(SyathirError::Validation(
                "PDF image dimensions exceed embedding bounds (max 4096x4096 / 4M pixels)".into(),
            ));
        }
        let pixel_count = (width_px as usize)
            .checked_mul(height_px as usize)
            .ok_or_else(|| SyathirError::Validation("PDF image dimensions overflow".into()))?;
        let expected = pixel_count
            .checked_mul(4)
            .ok_or_else(|| SyathirError::Validation("PDF image buffer size overflow".into()))?;
        if rgba.len() != expected {
            return Err(SyathirError::Validation(format!(
                "PDF RGBA buffer length ({}) does not match {}x{}x4 ({expected})",
                rgba.len(),
                width_px,
                height_px
            )));
        }

        let mut rgb = Vec::with_capacity(pixel_count * 3);
        let mut alpha = Vec::with_capacity(pixel_count);
        let mut has_transparency = false;
        for px in rgba.as_chunks::<4>().0 {
            rgb.extend_from_slice(&px[..3]);
            alpha.push(px[3]);
            if px[3] != 255 {
                has_transparency = true;
            }
        }

        let mut rgb_enc = ZlibEncoder::new(Vec::new(), Compression::default());
        rgb_enc
            .write_all(&rgb)
            .map_err(|e| SyathirError::Internal(format!("PDF image compression failed: {e}")))?;
        let compressed_rgb = rgb_enc
            .finish()
            .map_err(|e| SyathirError::Internal(format!("PDF image finish failed: {e}")))?;

        let compressed_alpha = if has_transparency {
            let mut a_enc = ZlibEncoder::new(Vec::new(), Compression::default());
            a_enc.write_all(&alpha).map_err(|e| {
                SyathirError::Internal(format!("PDF alpha mask compression failed: {e}"))
            })?;
            Some(a_enc.finish().map_err(|e| {
                SyathirError::Internal(format!("PDF alpha mask finish failed: {e}"))
            })?)
        } else {
            None
        };

        let draw_w = width_pt.clamp(16.0, 520.0);
        let draw_h = (draw_w * (height_px as f32) / (width_px as f32)).clamp(8.0, 680.0);
        let idx = self.images.len();
        self.images.push(PdfEmbeddedImage {
            width_px,
            height_px,
            payload: PdfImagePayload::RgbFlate {
                compressed_rgb,
                compressed_alpha,
            },
        });
        self.blocks.push(PdfBlock::Image {
            image_index: idx,
            width_pt: draw_w,
            height_pt: draw_h,
            caption,
        });
        Ok(self)
    }

    pub fn divider(mut self) -> Self {
        self.blocks.push(PdfBlock::Divider);
        self
    }

    pub fn spacer(mut self, height_pt: f32) -> Self {
        self.blocks
            .push(PdfBlock::Spacer(height_pt.clamp(0.0, 200.0)));
        self
    }

    /// Render the document into a valid binary `%PDF-1.4` byte buffer.
    pub fn render(&self) -> Vec<u8> {
        let (page_w, page_h) = self.page_size.dimensions_pt();
        let margin = self.margin_pt.min((page_w / 4.0).max(12.0));
        let content_w = (page_w - margin * 2.0).max(48.0);
        let bottom_limit = margin + 24.0;

        let mut state = PdfLayoutState {
            pages: vec![String::new()],
            cursor_y: page_h - margin,
            page_h,
            margin,
            content_w,
            bottom_limit,
        };

        for block in &self.blocks {
            match block {
                PdfBlock::Title(text) => render_title_block(&mut state, text),
                PdfBlock::Subtitle(text) => render_subtitle_block(&mut state, text),
                PdfBlock::Heading(text) => render_heading_block(&mut state, text),
                PdfBlock::Paragraph(text) => render_paragraph_block(&mut state, text),
                PdfBlock::KeyValues(pairs) => render_key_values_block(&mut state, pairs),
                PdfBlock::Table { headers, rows } => render_table_block(&mut state, headers, rows),
                PdfBlock::QrMatrix {
                    matrix,
                    size_pt,
                    caption,
                } => render_qr_block(&mut state, matrix, *size_pt, caption.as_deref()),
                PdfBlock::Image {
                    image_index,
                    width_pt,
                    height_pt,
                    caption,
                } => render_image_block(
                    &mut state,
                    *image_index,
                    *width_pt,
                    *height_pt,
                    caption.as_deref(),
                ),
                PdfBlock::Divider => render_divider_block(&mut state),
                PdfBlock::Spacer(h) => {
                    state.cursor_y = (state.cursor_y - *h).max(state.bottom_limit);
                }
            }
        }

        render_footers(
            &mut state.pages,
            margin,
            content_w,
            self.footer_text.as_deref(),
            self.show_page_numbers,
        );

        assemble_pdf_1_4(&self.title, page_w, page_h, &state.pages, &self.images)
    }

    pub fn into_response(self, filename: &str) -> Response {
        pdf_response(filename, self.render())
    }

    /// Async variant of [`Self::render`] that offloads PDF layout & assembly to `spawn_blocking`.
    pub async fn render_async(self) -> syathir_core::Result<Vec<u8>> {
        tokio::task::spawn_blocking(move || self.render())
            .await
            .map_err(|e| syathir_core::SyathirError::Internal(format!("PDF render failed: {e}")))
    }

    /// Async variant of [`Self::into_response`] that offloads PDF rendering to `spawn_blocking`.
    pub async fn into_response_async(self, filename: String) -> syathir_core::Result<Response> {
        let bytes = self.render_async().await?;
        Ok(pdf_response(&filename, bytes))
    }
}

struct PdfLayoutState {
    pages: Vec<String>,
    cursor_y: f32,
    page_h: f32,
    margin: f32,
    content_w: f32,
    bottom_limit: f32,
}

impl PdfLayoutState {
    fn current_page(&mut self) -> &mut String {
        if self.pages.is_empty() {
            self.pages.push(String::new());
        }
        let last_idx = self.pages.len() - 1;
        &mut self.pages[last_idx]
    }

    fn ensure_space(&mut self, needed: f32) {
        if self.cursor_y - needed < self.bottom_limit
            && !self.pages.last().is_none_or(String::is_empty)
        {
            self.pages.push(String::new());
            self.cursor_y = self.page_h - self.margin;
        }
    }
}

fn render_title_block(state: &mut PdfLayoutState, text: &str) {
    let lines = wrap_text(text, state.content_w, 16.0);
    let needed = (lines.len() as f32) * 21.0 + 4.0;
    state.ensure_space(needed);
    let margin = state.margin;
    for line in lines {
        state.cursor_y -= 18.0;
        let y = state.cursor_y;
        write_text_line(state.current_page(), "F2", 16.0, margin, y, &line);
    }
    state.cursor_y -= 4.0;
}

fn render_subtitle_block(state: &mut PdfLayoutState, text: &str) {
    let lines = wrap_text(text, state.content_w, 10.0);
    let needed = (lines.len() as f32) * 14.0 + 6.0;
    state.ensure_space(needed);
    let margin = state.margin;
    state.current_page().push_str("0.35 0.38 0.42 rg\n");
    for line in lines {
        state.cursor_y -= 13.0;
        let y = state.cursor_y;
        write_text_line(state.current_page(), "F1", 10.0, margin, y, &line);
    }
    state.current_page().push_str("0 0 0 rg\n");
    state.cursor_y -= 6.0;
}

fn render_heading_block(state: &mut PdfLayoutState, text: &str) {
    let lines = wrap_text(text, state.content_w, 12.0);
    let needed = (lines.len() as f32) * 16.0 + 6.0;
    state.ensure_space(needed);
    let margin = state.margin;
    state.cursor_y -= 4.0;
    for line in lines {
        state.cursor_y -= 15.0;
        let y = state.cursor_y;
        write_text_line(state.current_page(), "F2", 12.0, margin, y, &line);
    }
    state.cursor_y -= 4.0;
}

fn render_paragraph_block(state: &mut PdfLayoutState, text: &str) {
    let margin = state.margin;
    let content_w = state.content_w;
    for raw_para in text.split('\n') {
        let lines = wrap_text(raw_para, content_w, 9.5);
        for line in lines {
            state.ensure_space(13.5);
            state.cursor_y -= 13.0;
            let y = state.cursor_y;
            write_text_line(state.current_page(), "F1", 9.5, margin, y, &line);
        }
    }
    state.cursor_y -= 4.0;
}

fn render_key_values_block(state: &mut PdfLayoutState, pairs: &[(String, String)]) {
    let margin = state.margin;
    let label_w = (state.content_w * 0.32).min(150.0);
    let value_x = margin + label_w + 8.0;
    let value_w = (state.content_w - label_w - 8.0).max(40.0);
    for (k, v) in pairs {
        let val_lines = wrap_text(v, value_w, 9.5);
        let row_h = (val_lines.len().max(1) as f32) * 13.5;
        state.ensure_space(row_h);
        let start_y = state.cursor_y - 12.0;
        let key_clipped = clip_text(k, label_w, 9.5);
        let stream = state.current_page();
        write_text_line(stream, "F2", 9.5, margin, start_y, &key_clipped);
        for (idx, line) in val_lines.iter().enumerate() {
            let y = start_y - (idx as f32) * 13.0;
            write_text_line(stream, "F1", 9.5, value_x, y, line);
        }
        state.cursor_y -= row_h;
    }
    state.cursor_y -= 4.0;
}

fn draw_table_header(state: &mut PdfLayoutState, headers: &[String], col_w: f32, header_h: f32) {
    let margin = state.margin;
    let content_w = state.content_w;
    let y_bot = state.cursor_y - header_h;
    let stream = state.current_page();
    stream.push_str(&format!(
        "0.93 0.94 0.96 rg {margin:.2} {y_bot:.2} {content_w:.2} {header_h:.2} re f\n"
    ));
    stream.push_str(&format!(
        "0.75 0.78 0.82 RG 0.5 w {margin:.2} {y_bot:.2} {content_w:.2} {header_h:.2} re S\n"
    ));
    stream.push_str("0 0 0 rg\n");
    for (c_idx, h) in headers.iter().enumerate() {
        let x = margin + (c_idx as f32) * col_w + 4.0;
        let text = clip_text(h, (col_w - 8.0).max(12.0), 9.0);
        write_text_line(stream, "F2", 9.0, x, y_bot + 6.0, &text);
    }
    state.cursor_y = y_bot;
}

fn render_table_block(state: &mut PdfLayoutState, headers: &[String], rows: &[Vec<String>]) {
    let col_count = headers
        .len()
        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
    if col_count == 0 {
        return;
    }
    let margin = state.margin;
    let content_w = state.content_w;
    let col_w = content_w / (col_count as f32);
    let header_h = 20.0;

    state.ensure_space(header_h + 18.0);
    draw_table_header(state, headers, col_w, header_h);
    let mut has_rows_on_page = false;

    let line_h = 11.5f32;
    let pad_h = 7.0f32;

    for row in rows {
        let mut wrapped_cols = Vec::with_capacity(col_count);
        let mut max_lines = 1usize;
        for c_idx in 0..col_count {
            let cell = row.get(c_idx).map_or("", String::as_str);
            let lines = wrap_text(cell, (col_w - 8.0).max(12.0), 8.5);
            max_lines = max_lines.max(lines.len().max(1));
            wrapped_cols.push(lines);
        }

        let mut line_offset = 0usize;
        while line_offset < max_lines {
            let remaining_lines = max_lines - line_offset;
            let remaining_h = (remaining_lines as f32) * line_h + pad_h;
            if state.cursor_y - remaining_h < state.bottom_limit && has_rows_on_page {
                state.pages.push(String::new());
                state.cursor_y = state.page_h - margin;
                draw_table_header(state, headers, col_w, header_h);
            }

            let avail_h = (state.cursor_y - state.bottom_limit - pad_h).max(line_h);
            let max_fit_lines = ((avail_h / line_h).floor() as usize).max(1);
            let chunk_lines = remaining_lines.min(max_fit_lines);
            let chunk_h = (chunk_lines as f32) * line_h + pad_h;

            let y_top = state.cursor_y;
            let y_bot = y_top - chunk_h;
            let stream = state.current_page();
            stream.push_str(&format!(
                "0.84 0.86 0.89 RG 0.4 w {margin:.2} {y_bot:.2} {content_w:.2} {chunk_h:.2} re S\n"
            ));
            stream.push_str("0 0 0 rg\n");
            for (c_idx, lines) in wrapped_cols.iter().enumerate() {
                let x = margin + (c_idx as f32) * col_w + 4.0;
                for l_idx in 0..chunk_lines {
                    if let Some(line) = lines.get(line_offset + l_idx) {
                        let y = y_top - line_h - (l_idx as f32) * line_h;
                        write_text_line(stream, "F1", 8.5, x, y, line);
                    }
                }
            }
            state.cursor_y = y_bot;
            has_rows_on_page = true;
            line_offset += chunk_lines;
        }
    }
    state.cursor_y -= 8.0;
}

fn render_qr_block(
    state: &mut PdfLayoutState,
    matrix: &[Vec<bool>],
    size_pt: f32,
    caption: Option<&str>,
) {
    let dim = matrix.len();
    if dim == 0 {
        return;
    }
    let margin = state.margin;
    let draw_size = size_pt.min(state.content_w);
    let caption_h = if caption.is_some() { 14.0 } else { 0.0 };
    let needed = draw_size + caption_h + 8.0;
    state.ensure_space(needed);
    let cell = draw_size / (dim as f32);
    let top_y = state.cursor_y;
    {
        let stream = state.current_page();
        stream.push_str("0 0 0 rg\n");
        for (r_idx, row) in matrix.iter().enumerate() {
            for (c_idx, &dark) in row.iter().enumerate() {
                if dark {
                    let x = margin + (c_idx as f32) * cell;
                    let y = top_y - ((r_idx + 1) as f32) * cell;
                    stream.push_str(&format!("{x:.2} {y:.2} {cell:.2} {cell:.2} re f\n"));
                }
            }
        }
    }
    state.cursor_y -= draw_size + 4.0;
    if let Some(cap) = caption {
        state.cursor_y -= 10.0;
        let y = state.cursor_y;
        write_text_line(state.current_page(), "F1", 8.5, margin, y, cap);
    }
    state.cursor_y -= 6.0;
}

fn render_image_block(
    state: &mut PdfLayoutState,
    image_index: usize,
    width_pt: f32,
    height_pt: f32,
    caption: Option<&str>,
) {
    let margin = state.margin;
    let draw_w = width_pt.min(state.content_w);
    let scale = if width_pt > 0.0 {
        draw_w / width_pt
    } else {
        1.0
    };
    let draw_h = (height_pt * scale).max(8.0);
    let caption_h = if caption.is_some() { 14.0 } else { 0.0 };
    state.ensure_space(draw_h + caption_h + 8.0);
    let y_bot = state.cursor_y - draw_h;
    state.current_page().push_str(&format!(
        "q {draw_w:.2} 0 0 {draw_h:.2} {margin:.2} {y_bot:.2} cm /Im{image_index} Do Q\n"
    ));
    state.cursor_y = y_bot - 4.0;
    if let Some(cap) = caption {
        state.cursor_y -= 10.0;
        let y = state.cursor_y;
        write_text_line(state.current_page(), "F1", 8.5, margin, y, cap);
    }
    state.cursor_y -= 6.0;
}

fn render_divider_block(state: &mut PdfLayoutState) {
    state.ensure_space(10.0);
    state.cursor_y -= 5.0;
    let margin = state.margin;
    let x2 = margin + state.content_w;
    let y = state.cursor_y;
    state.current_page().push_str(&format!(
        "0.80 0.82 0.85 RG 0.6 w {margin:.2} {y:.2} m {x2:.2} {y:.2} l S\n"
    ));
    state.cursor_y -= 5.0;
}

fn render_footers(
    pages: &mut [String],
    margin: f32,
    content_w: f32,
    footer_text: Option<&str>,
    show_page_numbers: bool,
) {
    let total_pages = pages.len();
    for (idx, stream) in pages.iter_mut().enumerate() {
        let footer_y = (margin * 0.5).max(14.0);
        stream.push_str("0.45 0.48 0.52 rg\n");
        if let Some(ftext) = footer_text {
            let clipped = clip_text(ftext, content_w * 0.72, 8.0);
            write_text_line(stream, "F1", 8.0, margin, footer_y, &clipped);
        }
        if show_page_numbers {
            let label = format!("Page {} / {}", idx + 1, total_pages);
            let est_w = (label.len() as f32) * 4.6;
            let x = (margin + content_w - est_w).max(margin);
            write_text_line(stream, "F1", 8.0, x, footer_y, &label);
        }
        stream.push_str("0 0 0 rg\n");
    }
}

/// Build an Axum HTTP response serving binary `application/pdf`.
pub fn pdf_response(filename: &str, bytes: Vec<u8>) -> Response {
    let final_name = super::sanitize_attachment_filename(filename, "document", Some(".pdf"));
    let disp = format!("attachment; filename=\"{final_name}\"");
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "application/pdf".to_string()),
            (header::CONTENT_DISPOSITION, disp),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        bytes,
    )
        .into_response()
}

#[cfg(feature = "client")]
mod gotenberg;
mod images;
#[cfg(test)]
mod tests;
mod writer;

#[cfg(feature = "client")]
pub use gotenberg::GotenbergPdfRenderer;
use images::{decode_png_rgba_for_pdf, parse_jpeg_sof};
use writer::{assemble_pdf_1_4, clip_text, wrap_text, write_text_line};
