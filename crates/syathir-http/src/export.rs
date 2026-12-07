//! Business document export helpers:
//! - [`XlsxBuilder`] & [`xlsx_response`] — zero-dependency valid OpenXML `.xlsx` workbook generator
//!   with automatic Excel formula-injection neutralization (`=`, `+`, `-`, `@`, `\t`, `\r`).
//! - [`PrintDocument`] & [`PageSize`] — XSS-safe A4 / A5 / Thermal-80mm printable HTML/PDF report builder.

use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

/// Cell value in an [`XlsxBuilder`] worksheet.
#[derive(Debug, Clone)]
pub enum XlsxCell {
    Text(String),
    Number(f64),
}

impl From<&str> for XlsxCell {
    fn from(s: &str) -> Self {
        Self::Text(s.to_string())
    }
}
impl From<String> for XlsxCell {
    fn from(s: String) -> Self {
        Self::Text(s)
    }
}
impl From<i64> for XlsxCell {
    fn from(n: i64) -> Self {
        Self::Number(n as f64)
    }
}
impl From<f64> for XlsxCell {
    fn from(n: f64) -> Self {
        Self::Number(n)
    }
}

/// Zero-dependency OpenXML `.xlsx` generator with built-in spreadsheet formula-injection protection.
#[derive(Debug, Clone)]
pub struct XlsxBuilder {
    sheet_name: String,
    rows: Vec<Vec<XlsxCell>>,
}

impl Default for XlsxBuilder {
    fn default() -> Self {
        Self::new("Sheet1")
    }
}

impl XlsxBuilder {
    pub fn new(sheet_name: impl Into<String>) -> Self {
        let raw = sheet_name.into();
        let clean: String = raw
            .chars()
            .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
            .take(31)
            .collect();
        Self {
            sheet_name: if clean.is_empty() {
                "Sheet1".to_string()
            } else {
                clean
            },
            rows: Vec::new(),
        }
    }

    /// Add header row (strings).
    pub fn headers<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.rows
            .push(cols.into_iter().map(|s| XlsxCell::Text(s.into())).collect());
        self
    }

    /// Append a row of strings.
    pub fn row<I, S>(&mut self, cols: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.rows
            .push(cols.into_iter().map(|s| XlsxCell::Text(s.into())).collect());
        self
    }

    /// Append a row of typed [`XlsxCell`] values (supports native Excel numbers + text).
    pub fn typed_row<I, C>(&mut self, cols: I) -> &mut Self
    where
        I: IntoIterator<Item = C>,
        C: Into<XlsxCell>,
    {
        self.rows.push(cols.into_iter().map(Into::into).collect());
        self
    }

    /// Build the valid OpenXML `.xlsx` archive bytes.
    pub fn finish(&self) -> Vec<u8> {
        let sheet_xml = self.render_sheet_xml();
        let sheet_name_escaped = xml_escape(&self.sheet_name);

        let content_types = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/worksheets/sheet1.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml"/>
</Types>"#;

        let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

        let workbook = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>
    <sheet name="{sheet_name_escaped}" sheetId="1" r:id="rId1"/>
  </sheets>
</workbook>"#
        );

        let wb_rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet" Target="worksheets/sheet1.xml"/>
</Relationships>"#;

        build_stored_zip(&[
            ("[Content_Types].xml", content_types.as_bytes()),
            ("_rels/.rels", rels.as_bytes()),
            ("xl/workbook.xml", workbook.as_bytes()),
            ("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()),
            ("xl/worksheets/sheet1.xml", sheet_xml.as_bytes()),
        ])
    }

    fn render_sheet_xml(&self) -> String {
        let mut xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main"><sheetData>"#,
        );
        for (r_idx, row) in self.rows.iter().enumerate() {
            let row_num = r_idx + 1;
            xml.push_str(&format!(r#"<row r="{row_num}">"#));
            for (c_idx, cell) in row.iter().enumerate() {
                let col_ref = format!("{}{row_num}", col_index_to_letters(c_idx));
                match cell {
                    XlsxCell::Number(n) if n.is_finite() => {
                        xml.push_str(&format!(r#"<c r="{col_ref}"><v>{n}</v></c>"#));
                    }
                    XlsxCell::Number(_) => {
                        xml.push_str(&format!(r#"<c r="{col_ref}" t="inlineStr"><is><t></t></is></c>"#));
                    }
                    XlsxCell::Text(s) => {
                        let safe = neutralize_formula(s);
                        let escaped = xml_escape(&safe);
                        xml.push_str(&format!(
                            r#"<c r="{col_ref}" t="inlineStr"><is><t>{escaped}</t></is></c>"#
                        ));
                    }
                }
            }
            xml.push_str("</row>");
        }
        xml.push_str("</sheetData></worksheet>");
        xml
    }
}

/// Build an HTTP download response for an `.xlsx` file.
pub fn xlsx_response(filename: &str, bytes: Vec<u8>) -> Response {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let final_name = if safe_name.is_empty() {
        "export.xlsx".to_string()
    } else if safe_name.ends_with(".xlsx") {
        safe_name
    } else {
        format!("{safe_name}.xlsx")
    };

    let mut res = (StatusCode::OK, bytes).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{final_name}\"")) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    res
}

/// Paper size presets for [`PrintDocument`] (printable HTML / PDF invoices & receipts).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSize {
    A4,
    A5,
    Thermal80mm,
    Thermal58mm,
}

/// Clean XSS-safe printable HTML/PDF business document builder (Invoices, PO, Delivery Notes, Receipts).
#[derive(Debug, Clone)]
pub struct PrintDocument {
    title: String,
    subtitle: Option<String>,
    page_size: PageSize,
    meta: Vec<(String, String)>,
    headers: Vec<String>,
    rows: Vec<Vec<String>>,
    footer_note: Option<String>,
}

impl PrintDocument {
    pub fn new(title: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            page_size: PageSize::A4,
            meta: Vec::new(),
            headers: Vec::new(),
            rows: Vec::new(),
            footer_note: None,
        }
    }

    pub fn subtitle(mut self, s: impl Into<String>) -> Self {
        self.subtitle = Some(s.into());
        self
    }

    pub fn page_size(mut self, size: PageSize) -> Self {
        self.page_size = size;
        self
    }

    pub fn meta(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.meta.push((label.into(), value.into()));
        self
    }

    pub fn headers<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.headers = cols.into_iter().map(Into::into).collect();
        self
    }

    pub fn row<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.rows.push(cols.into_iter().map(Into::into).collect());
        self
    }

    pub fn footer(mut self, note: impl Into<String>) -> Self {
        self.footer_note = Some(note.into());
        self
    }

    /// Render a print-ready HTML document with `@page` CSS (ready for browser Print-to-PDF or headless Chrome).
    pub fn render_html(&self) -> String {
        let page_css = match self.page_size {
            PageSize::A4 => "@page { size: A4; margin: 14mm; } body { max-width: 210mm; }",
            PageSize::A5 => "@page { size: A5; margin: 10mm; } body { max-width: 148mm; }",
            PageSize::Thermal80mm => "@page { size: 80mm auto; margin: 3mm; } body { max-width: 80mm; font-size: 11px; }",
            PageSize::Thermal58mm => "@page { size: 58mm auto; margin: 2mm; } body { max-width: 58mm; font-size: 10px; }",
        };

        let mut html = format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>{}</title><style>{page_css} body{{font-family:system-ui,-apple-system,sans-serif;margin:0 auto;color:#111}}h1{{margin:0 0 4px;font-size:1.35rem}}table{{width:100%;border-collapse:collapse;margin-top:12px}}th,td{{border-bottom:1px solid #e5e7eb;padding:6px 8px;text-align:left}}th{{background:#f9fafb;font-weight:600}}.meta{{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:4px 16px;margin:10px 0;font-size:.9rem}}.footer{{margin-top:18px;font-size:.82rem;color:#555}}</style></head><body><h1>{}</h1>"#,
            xml_escape(&self.title),
            xml_escape(&self.title),
        );
        if let Some(ref sub) = self.subtitle {
            html.push_str(&format!("<p style=\"margin:0 0 10px;color:#555\">{}</p>", xml_escape(sub)));
        }
        if !self.meta.is_empty() {
            html.push_str("<div class=\"meta\">");
            for (k, v) in &self.meta {
                html.push_str(&format!(
                    "<div><strong>{}:</strong> {}</div>",
                    xml_escape(k),
                    xml_escape(v)
                ));
            }
            html.push_str("</div>");
        }
        if !self.headers.is_empty() || !self.rows.is_empty() {
            html.push_str("<table>");
            if !self.headers.is_empty() {
                html.push_str("<thead><tr>");
                for h in &self.headers {
                    html.push_str(&format!("<th>{}</th>", xml_escape(h)));
                }
                html.push_str("</tr></thead>");
            }
            html.push_str("<tbody>");
            for r in &self.rows {
                html.push_str("<tr>");
                for c in r {
                    html.push_str(&format!("<td>{}</td>", xml_escape(c)));
                }
                html.push_str("</tr>");
            }
            html.push_str("</tbody></table>");
        }
        if let Some(ref foot) = self.footer_note {
            html.push_str(&format!("<div class=\"footer\">{}</div>", xml_escape(foot)));
        }
        html.push_str("</body></html>");
        html
    }
}

impl IntoResponse for PrintDocument {
    fn into_response(self) -> Response {
        let mut res = (StatusCode::OK, self.render_html()).into_response();
        res.headers_mut().insert(
            header::CONTENT_TYPE,
            HeaderValue::from_static("text/html; charset=utf-8"),
        );
        res
    }
}

fn neutralize_formula(s: &str) -> String {
    if matches!(s.as_bytes().first(), Some(b'=' | b'+' | b'-' | b'@' | b'\t' | b'\r')) {
        format!("'{s}")
    } else {
        s.to_string()
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

fn col_index_to_letters(mut idx: usize) -> String {
    let mut chars = Vec::new();
    loop {
        chars.push((b'A' + (idx % 26) as u8) as char);
        if idx < 26 {
            break;
        }
        idx = idx / 26 - 1;
    }
    chars.into_iter().rev().collect()
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Minimal standard ZIP (STORED, method 0) writer for zero-dependency `.xlsx` generation.
fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in entries {
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let size = data.len() as u32;

        // Local file header
        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&0u16.to_le_bytes()); // method: STORED
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0u16.to_le_bytes()); // flags
        central.extend_from_slice(&0u16.to_le_bytes()); // method: STORED
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes()); // extra len
        central.extend_from_slice(&0u16.to_le_bytes()); // comment len
        central.extend_from_slice(&0u16.to_le_bytes()); // disk start
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

    // End of central directory record
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xlsx_builder_produces_valid_zip_with_formula_protection() {
        let mut wb = XlsxBuilder::new("Sales 2026").headers(["SKU", "Qty", "Notes"]);
        wb.typed_row([
            XlsxCell::from("LKB-48"),
            XlsxCell::from(25_i64),
            XlsxCell::from("=CMD|' /C calc'!A0"),
        ]);
        let bytes = wb.finish();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("xl/worksheets/sheet1.xml"));
        assert!(text.contains("&apos;=CMD")); // formula neutralized!
        assert!(text.contains("<v>25</v>")); // native numeric cell!

        let resp = xlsx_response("sales_report", bytes);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"sales_report.xlsx\""
        );
    }

    #[test]
    fn print_document_escapes_html_and_sets_page_size() {
        let doc = PrintDocument::new("Invoice #001")
            .subtitle("PT Butuh Lakban")
            .page_size(PageSize::Thermal80mm)
            .meta("Customer", "<script>alert(1)</script>")
            .headers(["Item", "Total"])
            .row(["Lakban 48mm", "Rp 75.000"])
            .footer("Terima kasih");
        let html = doc.render_html();
        assert!(html.contains("80mm"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("Rp 75.000"));
    }
}
