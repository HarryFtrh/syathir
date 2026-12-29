use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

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
    Divider,
    Spacer(f32),
}

/// Pure-Rust server-side binary PDF 1.4 generator (`application/pdf`).
///
/// Produces standards-compliant multi-page PDFs with zero external binaries or
/// headless browsers required — suitable for invoices, purchase orders,
/// receipts, BPOM reports, email/WhatsApp attachments, and S3/R2 archiving.
#[derive(Debug, Clone)]
pub struct PdfDocument {
    title: String,
    page_size: PdfPageSize,
    margin_pt: f32,
    footer_text: Option<String>,
    show_page_numbers: bool,
    blocks: Vec<PdfBlock>,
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

    pub fn divider(mut self) -> Self {
        self.blocks.push(PdfBlock::Divider);
        self
    }

    pub fn spacer(mut self, height_pt: f32) -> Self {
        self.blocks.push(PdfBlock::Spacer(height_pt.clamp(0.0, 200.0)));
        self
    }

    /// Render the document into a valid binary `%PDF-1.4` byte buffer.
    pub fn render(&self) -> Vec<u8> {
        let (page_w, page_h) = self.page_size.dimensions_pt();
        let margin = self.margin_pt.min((page_w / 4.0).max(12.0));
        let content_w = (page_w - margin * 2.0).max(48.0);
        let bottom_limit = margin + 24.0;

        let mut pages: Vec<String> = vec![String::new()];
        let mut cursor_y = page_h - margin;

        let ensure_space = |needed: f32, pages: &mut Vec<String>, cursor_y: &mut f32| {
            if *cursor_y - needed < bottom_limit && !pages.last().is_none_or(String::is_empty) {
                pages.push(String::new());
                *cursor_y = page_h - margin;
            }
        };

        for block in &self.blocks {
            match block {
                PdfBlock::Title(text) => {
                    let lines = wrap_text(text, content_w, 16.0);
                    let needed = (lines.len() as f32) * 21.0 + 4.0;
                    ensure_space(needed, &mut pages, &mut cursor_y);
                    let stream = pages.last_mut().expect("at least one page");
                    for line in lines {
                        cursor_y -= 18.0;
                        write_text_line(stream, "F2", 16.0, margin, cursor_y, &line);
                    }
                    cursor_y -= 4.0;
                }
                PdfBlock::Subtitle(text) => {
                    let lines = wrap_text(text, content_w, 10.0);
                    let needed = (lines.len() as f32) * 14.0 + 6.0;
                    ensure_space(needed, &mut pages, &mut cursor_y);
                    let stream = pages.last_mut().expect("at least one page");
                    stream.push_str("0.35 0.38 0.42 rg\n");
                    for line in lines {
                        cursor_y -= 13.0;
                        write_text_line(stream, "F1", 10.0, margin, cursor_y, &line);
                    }
                    stream.push_str("0 0 0 rg\n");
                    cursor_y -= 6.0;
                }
                PdfBlock::Heading(text) => {
                    let lines = wrap_text(text, content_w, 12.0);
                    let needed = (lines.len() as f32) * 16.0 + 6.0;
                    ensure_space(needed, &mut pages, &mut cursor_y);
                    cursor_y -= 4.0;
                    let stream = pages.last_mut().expect("at least one page");
                    for line in lines {
                        cursor_y -= 15.0;
                        write_text_line(stream, "F2", 12.0, margin, cursor_y, &line);
                    }
                    cursor_y -= 4.0;
                }
                PdfBlock::Paragraph(text) => {
                    for raw_para in text.split('\n') {
                        let lines = wrap_text(raw_para, content_w, 9.5);
                        for line in lines {
                            ensure_space(13.5, &mut pages, &mut cursor_y);
                            let stream = pages.last_mut().expect("at least one page");
                            cursor_y -= 13.0;
                            write_text_line(stream, "F1", 9.5, margin, cursor_y, &line);
                        }
                    }
                    cursor_y -= 4.0;
                }
                PdfBlock::KeyValues(pairs) => {
                    let label_w = (content_w * 0.32).min(150.0);
                    let value_x = margin + label_w + 8.0;
                    let value_w = (content_w - label_w - 8.0).max(40.0);
                    for (k, v) in pairs {
                        let val_lines = wrap_text(v, value_w, 9.5);
                        let row_h = (val_lines.len().max(1) as f32) * 13.5;
                        ensure_space(row_h, &mut pages, &mut cursor_y);
                        let stream = pages.last_mut().expect("at least one page");
                        let start_y = cursor_y - 12.0;
                        let key_clipped = clip_text(k, label_w, 9.5);
                        write_text_line(stream, "F2", 9.5, margin, start_y, &key_clipped);
                        for (idx, line) in val_lines.iter().enumerate() {
                            let y = start_y - (idx as f32) * 13.0;
                            write_text_line(stream, "F1", 9.5, value_x, y, line);
                        }
                        cursor_y -= row_h;
                    }
                    cursor_y -= 4.0;
                }
                PdfBlock::Table { headers, rows } => {
                    let col_count = headers
                        .len()
                        .max(rows.iter().map(Vec::len).max().unwrap_or(0));
                    if col_count == 0 {
                        continue;
                    }
                    let col_w = content_w / (col_count as f32);
                    let header_h = 20.0;

                    let draw_table_header = |stream: &mut String, y_top: &mut f32| {
                        let y_bot = *y_top - header_h;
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
                        *y_top = y_bot;
                    };

                    ensure_space(header_h + 18.0, &mut pages, &mut cursor_y);
                    draw_table_header(pages.last_mut().expect("page"), &mut cursor_y);

                    for row in rows {
                        let mut wrapped_cols = Vec::with_capacity(col_count);
                        let mut max_lines = 1usize;
                        for c_idx in 0..col_count {
                            let cell = row.get(c_idx).map(String::as_str).unwrap_or("");
                            let lines = wrap_text(cell, (col_w - 8.0).max(12.0), 8.5);
                            max_lines = max_lines.max(lines.len().max(1));
                            wrapped_cols.push(lines);
                        }
                        let row_h = (max_lines as f32) * 11.5 + 7.0;

                        if cursor_y - row_h < bottom_limit {
                            pages.push(String::new());
                            cursor_y = page_h - margin;
                            draw_table_header(pages.last_mut().expect("page"), &mut cursor_y);
                        }

                        let stream = pages.last_mut().expect("page");
                        let y_bot = cursor_y - row_h;
                        stream.push_str(&format!(
                            "0.84 0.86 0.89 RG 0.4 w {margin:.2} {y_bot:.2} {content_w:.2} {row_h:.2} re S\n"
                        ));
                        stream.push_str("0 0 0 rg\n");
                        for (c_idx, lines) in wrapped_cols.iter().enumerate() {
                            let x = margin + (c_idx as f32) * col_w + 4.0;
                            for (l_idx, line) in lines.iter().enumerate() {
                                let y = cursor_y - 11.5 - (l_idx as f32) * 11.5;
                                write_text_line(stream, "F1", 8.5, x, y, line);
                            }
                        }
                        cursor_y = y_bot;
                    }
                    cursor_y -= 8.0;
                }
                PdfBlock::QrMatrix {
                    matrix,
                    size_pt,
                    caption,
                } => {
                    let dim = matrix.len();
                    if dim == 0 {
                        continue;
                    }
                    let caption_h = if caption.is_some() { 14.0 } else { 0.0 };
                    let needed = *size_pt + caption_h + 8.0;
                    ensure_space(needed, &mut pages, &mut cursor_y);
                    let stream = pages.last_mut().expect("page");
                    let cell = *size_pt / (dim as f32);
                    let top_y = cursor_y;
                    stream.push_str("0 0 0 rg\n");
                    for (r_idx, row) in matrix.iter().enumerate() {
                        for (c_idx, &dark) in row.iter().enumerate() {
                            if dark {
                                let x = margin + (c_idx as f32) * cell;
                                let y = top_y - ((r_idx + 1) as f32) * cell;
                                stream.push_str(&format!(
                                    "{x:.2} {y:.2} {cell:.2} {cell:.2} re f\n"
                                ));
                            }
                        }
                    }
                    cursor_y -= *size_pt + 4.0;
                    if let Some(cap) = caption {
                        cursor_y -= 10.0;
                        write_text_line(stream, "F1", 8.5, margin, cursor_y, cap);
                    }
                    cursor_y -= 6.0;
                }
                PdfBlock::Divider => {
                    ensure_space(10.0, &mut pages, &mut cursor_y);
                    cursor_y -= 5.0;
                    let stream = pages.last_mut().expect("page");
                    let x2 = margin + content_w;
                    stream.push_str(&format!(
                        "0.80 0.82 0.85 RG 0.6 w {margin:.2} {cursor_y:.2} m {x2:.2} {cursor_y:.2} l S\n"
                    ));
                    cursor_y -= 5.0;
                }
                PdfBlock::Spacer(h) => {
                    cursor_y = (cursor_y - *h).max(bottom_limit);
                }
            }
        }

        // Draw footers & page numbers onto every page.
        let total_pages = pages.len();
        for (idx, stream) in pages.iter_mut().enumerate() {
            let footer_y = (margin * 0.5).max(14.0);
            stream.push_str("0.45 0.48 0.52 rg\n");
            if let Some(ref ftext) = self.footer_text {
                let clipped = clip_text(ftext, content_w * 0.72, 8.0);
                write_text_line(stream, "F1", 8.0, margin, footer_y, &clipped);
            }
            if self.show_page_numbers {
                let label = format!("Page {} / {}", idx + 1, total_pages);
                let est_w = (label.len() as f32) * 4.6;
                let x = (margin + content_w - est_w).max(margin);
                write_text_line(stream, "F1", 8.0, x, footer_y, &label);
            }
            stream.push_str("0 0 0 rg\n");
        }

        assemble_pdf_1_4(&self.title, page_w, page_h, &pages)
    }

    pub fn into_response(self, filename: &str) -> Response {
        pdf_response(filename, self.render())
    }
}

/// Build an Axum HTTP response serving binary `application/pdf`.
pub fn pdf_response(filename: &str, bytes: Vec<u8>) -> Response {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let final_name = if safe_name.is_empty() {
        "document.pdf".to_string()
    } else if safe_name.to_ascii_lowercase().ends_with(".pdf") {
        safe_name
    } else {
        format!("{safe_name}.pdf")
    };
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

fn assemble_pdf_1_4(title: &str, page_w: f32, page_h: f32, page_streams: &[String]) -> Vec<u8> {
    // Object layout:
    // 1: Catalog
    // 2: Pages
    // 3: Font F1 (Helvetica)
    // 4: Font F2 (Helvetica-Bold)
    // 5: Info dictionary
    // 6 + 2*i: Page object i
    // 7 + 2*i: Content stream object i
    let page_count = page_streams.len();
    let total_objects = 5 + page_count * 2;
    let mut objects: Vec<Vec<u8>> = Vec::with_capacity(total_objects);

    objects.push(b"<< /Type /Catalog /Pages 2 0 R >>".to_vec());

    let kids: Vec<String> = (0..page_count)
        .map(|i| format!("{} 0 R", 6 + i * 2))
        .collect();
    objects.push(
        format!(
            "<< /Type /Pages /Kids [{}] /Count {} >>",
            kids.join(" "),
            page_count
        )
        .into_bytes(),
    );

    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    objects.push(
        b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>"
            .to_vec(),
    );
    objects.push(
        format!(
            "<< /Title ({}) /Producer (Syathir PDF 1.4) >>",
            escape_pdf_string(title)
        )
        .into_bytes(),
    );

    for (i, stream) in page_streams.iter().enumerate() {
        let content_obj_num = 7 + i * 2;
        objects.push(
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_w:.2} {page_h:.2}] /Resources << /Font << /F1 3 0 R /F2 4 0 R >> >> /Contents {content_obj_num} 0 R >>"
            )
            .into_bytes(),
        );
        let stream_bytes = stream.as_bytes();
        let mut content_obj = format!("<< /Length {} >>\nstream\n", stream_bytes.len()).into_bytes();
        content_obj.extend_from_slice(stream_bytes);
        content_obj.extend_from_slice(b"\nendstream");
        objects.push(content_obj);
    }

    let mut out = Vec::with_capacity(4096);
    out.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");

    let mut offsets: Vec<usize> = Vec::with_capacity(objects.len() + 1);
    offsets.push(0);

    for (idx, body) in objects.iter().enumerate() {
        let obj_num = idx + 1;
        offsets.push(out.len());
        out.extend_from_slice(format!("{obj_num} 0 obj\n").as_bytes());
        out.extend_from_slice(body);
        out.extend_from_slice(b"\nendobj\n");
    }

    let xref_offset = out.len();
    out.extend_from_slice(format!("xref\n0 {}\n", objects.len() + 1).as_bytes());
    out.extend_from_slice(b"0000000000 65535 f \n");
    for &off in &offsets[1..] {
        out.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
    }
    out.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R /Info 5 0 R >>\nstartxref\n{}\n%%EOF\n",
            objects.len() + 1,
            xref_offset
        )
        .as_bytes(),
    );
    out
}

fn write_text_line(stream: &mut String, font: &str, size: f32, x: f32, y: f32, text: &str) {
    stream.push_str(&format!(
        "BT /{font} {size:.2} Tf 1 0 0 1 {x:.2} {y:.2} Tm ({}) Tj ET\n",
        escape_pdf_string(text)
    ));
}

fn escape_pdf_string(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '(' => out.push_str("\\("),
            ')' => out.push_str("\\)"),
            '\r' | '\n' | '\t' => out.push(' '),
            c if (0x20..=0x7E).contains(&(c as u32)) => out.push(c),
            '–' | '—' => out.push('-'),
            '“' | '”' => out.push('"'),
            '‘' | '’' => out.push('\''),
            '•' => out.push('*'),
            _ => out.push('?'),
        }
    }
    out
}

fn wrap_text(text: &str, max_width_pt: f32, font_size: f32) -> Vec<String> {
    let char_w = (font_size * 0.54).max(1.0);
    let max_chars = ((max_width_pt / char_w).floor() as usize).max(4);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return vec![String::new()];
    }
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in trimmed.split_whitespace() {
        if word.chars().count() > max_chars {
            if !current.is_empty() {
                lines.push(std::mem::take(&mut current));
            }
            let mut chunk = String::new();
            for ch in word.chars() {
                if chunk.chars().count() >= max_chars {
                    lines.push(std::mem::take(&mut chunk));
                }
                chunk.push(ch);
            }
            if !chunk.is_empty() {
                current = chunk;
            }
            continue;
        }
        let needed = if current.is_empty() {
            word.chars().count()
        } else {
            current.chars().count() + 1 + word.chars().count()
        };
        if needed > max_chars && !current.is_empty() {
            lines.push(std::mem::take(&mut current));
            current.push_str(word);
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

fn clip_text(text: &str, max_width_pt: f32, font_size: f32) -> String {
    let char_w = (font_size * 0.54).max(1.0);
    let max_chars = ((max_width_pt / char_w).floor() as usize).max(3);
    let chars: Vec<char> = text.chars().collect();
    if chars.len() <= max_chars {
        text.to_string()
    } else if max_chars > 3 {
        let mut s: String = chars[..max_chars - 3].iter().collect();
        s.push_str("...");
        s
    } else {
        chars[..max_chars].iter().collect()
    }
}

/// Optional HTML-to-PDF adapter using a Gotenberg sidecar (`/forms/chromium/convert/html`).
///
/// Use this when you need pixel-exact HTML+CSS `@page` rendering (e.g., migrating
/// existing Dompdf / Browsershot templates from Laravel).
#[cfg(feature = "client")]
#[derive(Debug, Clone)]
pub struct GotenbergPdfRenderer {
    base_url: String,
    timeout: std::time::Duration,
    max_pdf_bytes: usize,
    bearer_token: Option<String>,
}

#[cfg(feature = "client")]
impl GotenbergPdfRenderer {
    pub fn new(base_url: impl Into<String>) -> Self {
        Self {
            base_url: base_url.into().trim_end_matches('/').to_string(),
            timeout: std::time::Duration::from_secs(30),
            max_pdf_bytes: 25 * 1024 * 1024,
            bearer_token: None,
        }
    }

    pub fn timeout(mut self, timeout: std::time::Duration) -> Self {
        self.timeout = timeout.max(std::time::Duration::from_secs(1));
        self
    }

    pub fn max_pdf_bytes(mut self, max_bytes: usize) -> Self {
        self.max_pdf_bytes = max_bytes.max(1024);
        self
    }

    pub fn bearer_token(mut self, token: impl Into<String>) -> Self {
        let trimmed = token.into().trim().to_string();
        self.bearer_token = if trimmed.is_empty() {
            None
        } else {
            Some(trimmed)
        };
        self
    }

    /// Render a [`crate::export::document::PrintDocument`] to binary PDF via Gotenberg.
    pub async fn render_print_document(
        &self,
        doc: &crate::export::document::PrintDocument,
    ) -> syathir_core::Result<Vec<u8>> {
        self.render_html(&doc.render_html()).await
    }

    /// Render raw HTML+CSS to binary `application/pdf` via Gotenberg Chromium endpoint.
    pub async fn render_html(&self, html: &str) -> syathir_core::Result<Vec<u8>> {
        use syathir_core::SyathirError;

        if self.base_url.is_empty()
            || (!self.base_url.starts_with("http://") && !self.base_url.starts_with("https://"))
        {
            return Err(SyathirError::Config(
                "Gotenberg base_url must start with http:// or https://".into(),
            ));
        }

        let boundary = format!("----syathir-pdf-{}", uuid::Uuid::new_v4().simple());
        let mut body = Vec::with_capacity(html.len() + 256);
        body.extend_from_slice(
            format!(
                "--{boundary}\r\nContent-Disposition: form-data; name=\"files\"; filename=\"index.html\"\r\nContent-Type: text/html; charset=utf-8\r\n\r\n"
            )
            .as_bytes(),
        );
        body.extend_from_slice(html.as_bytes());
        body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());

        let client = reqwest::Client::builder()
            .timeout(self.timeout)
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| SyathirError::Config(format!("Failed to build Gotenberg client: {e}")))?;

        let url = format!("{}/forms/chromium/convert/html", self.base_url);
        let mut req = client
            .post(url)
            .header(
                header::CONTENT_TYPE,
                format!("multipart/form-data; boundary={boundary}"),
            )
            .body(body);
        if let Some(ref tok) = self.bearer_token {
            req = req.header(header::AUTHORIZATION, format!("Bearer {tok}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| SyathirError::Internal(format!("Gotenberg request failed: {}", e.without_url())))?;

        if !resp.status().is_success() {
            return Err(SyathirError::Internal(format!(
                "Gotenberg PDF render returned HTTP {}",
                resp.status().as_u16()
            )));
        }

        let mut pdf_bytes = Vec::new();
        let mut stream = resp.bytes_stream();
        use futures_util::StreamExt;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|e| {
                SyathirError::Internal(format!("Failed reading Gotenberg PDF stream: {e}"))
            })?;
            if pdf_bytes.len().saturating_add(chunk.len()) > self.max_pdf_bytes {
                return Err(SyathirError::Validation(format!(
                    "Rendered PDF exceeds maximum allowed size of {} bytes",
                    self.max_pdf_bytes
                )));
            }
            pdf_bytes.extend_from_slice(&chunk);
        }

        if !pdf_bytes.starts_with(b"%PDF-") {
            return Err(SyathirError::Internal(
                "Gotenberg response did not contain a valid %PDF- binary header".into(),
            ));
        }
        Ok(pdf_bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pdf_document_generates_valid_pdf_1_4_with_tables_and_pagination() {
        let mut rows = Vec::new();
        for i in 1..=65 {
            rows.push(vec![
                format!("SKU-{i:04}"),
                format!("Paracetamol 500mg (Box #{i}) \\ Batch"),
                format!("{i}"),
                format!("Rp {}", i * 12_500),
            ]);
        }

        let qr = vec![
            vec![true, false, true],
            vec![false, true, false],
            vec![true, true, true],
        ];

        let pdf = PdfDocument::new("Faktur Penjualan #INV-2026-001")
            .page_size(PdfPageSize::A4)
            .title("PT Velora Medika Nusantara")
            .subtitle("Faktur Penjualan Resmi — Arsip R2")
            .key_values([
                ("Nomor Faktur", "INV-2026-001"),
                ("Pelanggan", "Apotek Sehat Sentosa (Cabang #1)"),
            ])
            .divider()
            .heading("Rincian Item")
            .table(vec!["Kode", "Produk", "Qty", "Subtotal"], rows)
            .qr_matrix(qr, 60.0, Some("Scan untuk verifikasi faktur".into()))
            .footer("Dicetak otomatis oleh Syathir ERP")
            .render();

        assert!(pdf.starts_with(b"%PDF-1.4\n"), "must start with %PDF-1.4");
        let text = String::from_utf8_lossy(&pdf);
        assert!(text.contains("xref\n"), "must contain xref table");
        assert!(text.contains("trailer\n"), "must contain trailer");
        assert!(text.trim_end().ends_with("%%EOF"), "must end with %%EOF");
        // 65 rows on A4 must paginate into at least 2 pages.
        assert!(text.contains("Page 1 / 2") || text.contains("Page 2 / "));
        // Special PDF string characters must be escaped (even across wrapped table lines).
        assert!(text.contains("\\(Box #1\\)"));
        assert!(text.contains("\\\\ Batch"));
        assert!(text.contains("\\(Cabang #1\\)"));
        // Verify upload magic-byte detector recognizes it as a valid PDF.
        assert_eq!(
            syathir_core::upload::detect_magic_bytes(&pdf),
            Some(syathir_core::upload::MagicKind::Pdf)
        );
    }

    #[test]
    fn pdf_response_sanitizes_filename_and_sets_security_headers() {
        let resp = pdf_response("../../evil\r\ninvoice", b"%PDF-1.4\n%%EOF".to_vec());
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "application/pdf"
        );
        assert_eq!(
            resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        let disp = resp
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap();
        assert!(!disp.contains('\r') && !disp.contains('\n') && !disp.contains('/'));
        assert!(disp.ends_with(".pdf\""));
    }
}
