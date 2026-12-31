use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

/// Enumeration of `XlsxCell` variants for document.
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

#[derive(Debug, Clone)]
struct XlsxSheetData {
    name: String,
    has_header: bool,
    col_widths: Vec<f64>,
    rows: Vec<Vec<XlsxCell>>,
}

fn sanitize_sheet_name(raw: &str, fallback_idx: usize) -> String {
    let clean: String = raw
        .chars()
        .filter(|c| !matches!(c, '\\' | '/' | '?' | '*' | '[' | ']' | ':'))
        .take(31)
        .collect();
    if clean.is_empty() {
        format!("Sheet{fallback_idx}")
    } else {
        clean
    }
}

/// Builder for constructing `XlsxBuilder` in document.
#[derive(Debug, Clone)]
pub struct XlsxBuilder {
    sheets: Vec<XlsxSheetData>,
}

impl Default for XlsxBuilder {
    fn default() -> Self {
        Self::new("Sheet1")
    }
}

impl XlsxBuilder {
    pub fn new(sheet_name: impl Into<String>) -> Self {
        let name = sanitize_sheet_name(&sheet_name.into(), 1);
        Self {
            sheets: vec![XlsxSheetData {
                name,
                has_header: false,
                col_widths: Vec::new(),
                rows: Vec::new(),
            }],
        }
    }

    /// Append a new worksheet and make it the active sheet for subsequent `.headers()`, `.row()`,
    /// `.typed_row()`, and `.col_widths()` calls.
    pub fn add_sheet(&mut self, sheet_name: impl Into<String>) -> &mut Self {
        let next_idx = self.sheets.len() + 1;
        let name = sanitize_sheet_name(&sheet_name.into(), next_idx);
        self.sheets.push(XlsxSheetData {
            name,
            has_header: false,
            col_widths: Vec::new(),
            rows: Vec::new(),
        });
        self
    }

    /// Set custom column widths (in Excel character units) for the active worksheet.
    pub fn col_widths(&mut self, widths: &[f64]) -> &mut Self {
        if let Some(sheet) = self.sheets.last_mut() {
            sheet.col_widths = widths
                .iter()
                .map(|w| {
                    if w.is_finite() {
                        w.clamp(4.0, 255.0)
                    } else {
                        12.0
                    }
                })
                .collect();
        }
        self
    }

    /// Add a styled (bold + shaded) header row to the active worksheet (builder style).
    pub fn headers<I, S>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.set_headers(cols);
        self
    }

    /// Add a styled (bold + shaded) header row to the active worksheet (`&mut self` style for multi-sheet).
    pub fn set_headers<I, S>(&mut self, cols: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        if let Some(sheet) = self.sheets.last_mut() {
            if sheet.rows.is_empty() {
                sheet.has_header = true;
            }
            sheet
                .rows
                .push(cols.into_iter().map(|s| XlsxCell::Text(s.into())).collect());
        }
        self
    }

    pub fn row<I, S>(&mut self, cols: I) -> &mut Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        if let Some(sheet) = self.sheets.last_mut() {
            sheet
                .rows
                .push(cols.into_iter().map(|s| XlsxCell::Text(s.into())).collect());
        }
        self
    }

    pub fn typed_row<I, C>(&mut self, cols: I) -> &mut Self
    where
        I: IntoIterator<Item = C>,
        C: Into<XlsxCell>,
    {
        if let Some(sheet) = self.sheets.last_mut() {
            sheet.rows.push(cols.into_iter().map(Into::into).collect());
        }
        self
    }

    pub fn finish(&self) -> Vec<u8> {
        let mut sheet_overrides = String::new();
        let mut workbook_sheets = String::new();
        let mut wb_rels_entries = String::new();
        let mut sheet_xmls: Vec<(String, Vec<u8>)> = Vec::with_capacity(self.sheets.len());

        for (idx, sheet) in self.sheets.iter().enumerate() {
            let num = idx + 1;
            let escaped_name = xml_escape(&sheet.name);
            sheet_overrides.push_str(&format!(
                "\n  <Override PartName=\"/xl/worksheets/sheet{num}.xml\" ContentType=\"application/vnd.openxmlformats-officedocument.spreadsheetml.worksheet+xml\"/>"
            ));
            workbook_sheets.push_str(&format!(
                "\n    <sheet name=\"{escaped_name}\" sheetId=\"{num}\" r:id=\"rId{num}\"/>"
            ));
            wb_rels_entries.push_str(&format!(
                "\n  <Relationship Id=\"rId{num}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/worksheet\" Target=\"worksheets/sheet{num}.xml\"/>"
            ));
            sheet_xmls.push((
                format!("xl/worksheets/sheet{num}.xml"),
                Self::render_sheet_xml(sheet).into_bytes(),
            ));
        }

        let style_rid = self.sheets.len() + 1;
        wb_rels_entries.push_str(&format!(
            "\n  <Relationship Id=\"rId{style_rid}\" Type=\"http://schemas.openxmlformats.org/officeDocument/2006/relationships/styles\" Target=\"styles.xml\"/>"
        ));

        let content_types = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types">
  <Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/>
  <Default Extension="xml" ContentType="application/xml"/>
  <Override PartName="/xl/workbook.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.sheet.main+xml"/>
  <Override PartName="/xl/styles.xml" ContentType="application/vnd.openxmlformats-officedocument.spreadsheetml.styles+xml"/>{sheet_overrides}
</Types>"#
        );

        let rels = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">
  <Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="xl/workbook.xml"/>
</Relationships>"#;

        let workbook = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<workbook xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships">
  <sheets>{workbook_sheets}
  </sheets>
</workbook>"#
        );

        let wb_rels = format!(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships">{wb_rels_entries}
</Relationships>"#
        );

        // Minimal OOXML styles.xml: xf 0 = default, xf 1 = bold + light slate fill (header row).
        let styles = r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?>
<styleSheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">
  <fonts count="2">
    <font><sz val="11"/><name val="Calibri"/></font>
    <font><b/><sz val="11"/><name val="Calibri"/></font>
  </fonts>
  <fills count="3">
    <fill><patternFill patternType="none"/></fill>
    <fill><patternFill patternType="gray125"/></fill>
    <fill><patternFill patternType="solid"><fgColor rgb="FFE2E8F0"/></patternFill></fill>
  </fills>
  <borders count="1"><border><left/><right/><top/><bottom/><diagonal/></border></borders>
  <cellStyleXfs count="1"><xf numFmtId="0" fontId="0" fillId="0" borderId="0"/></cellStyleXfs>
  <cellXfs count="2">
    <xf numFmtId="0" fontId="0" fillId="0" borderId="0" xfId="0"/>
    <xf numFmtId="0" fontId="1" fillId="2" borderId="0" xfId="0" applyFont="1" applyFill="1"/>
  </cellXfs>
</styleSheet>"#;

        let mut entries: Vec<(&str, &[u8])> = Vec::with_capacity(6 + sheet_xmls.len());
        entries.push(("[Content_Types].xml", content_types.as_bytes()));
        entries.push(("_rels/.rels", rels.as_bytes()));
        entries.push(("xl/workbook.xml", workbook.as_bytes()));
        entries.push(("xl/_rels/workbook.xml.rels", wb_rels.as_bytes()));
        entries.push(("xl/styles.xml", styles.as_bytes()));
        for (path, bytes) in &sheet_xmls {
            entries.push((path.as_str(), bytes.as_slice()));
        }

        build_stored_zip(&entries)
    }

    fn render_sheet_xml(sheet: &XlsxSheetData) -> String {
        let mut xml = String::from(
            r#"<?xml version="1.0" encoding="UTF-8" standalone="yes"?><worksheet xmlns="http://schemas.openxmlformats.org/spreadsheetml/2006/main">"#,
        );
        if !sheet.col_widths.is_empty() {
            xml.push_str("<cols>");
            for (idx, &w) in sheet.col_widths.iter().enumerate() {
                let col_num = idx + 1;
                xml.push_str(&format!(
                    r#"<col min="{col_num}" max="{col_num}" width="{w:.2}" customWidth="1"/>"#
                ));
            }
            xml.push_str("</cols>");
        }
        xml.push_str("<sheetData>");
        for (r_idx, row) in sheet.rows.iter().enumerate() {
            let row_num = r_idx + 1;
            let style_attr = if r_idx == 0 && sheet.has_header {
                r#" s="1""#
            } else {
                ""
            };
            xml.push_str(&format!(r#"<row r="{row_num}">"#));
            for (c_idx, cell) in row.iter().enumerate() {
                let col_ref = format!("{}{row_num}", col_index_to_letters(c_idx));
                match cell {
                    XlsxCell::Number(n) if n.is_finite() => {
                        xml.push_str(&format!(r#"<c r="{col_ref}"{style_attr}><v>{n}</v></c>"#));
                    }
                    XlsxCell::Number(_) => {
                        xml.push_str(&format!(
                            r#"<c r="{col_ref}"{style_attr} t="inlineStr"><is><t></t></is></c>"#
                        ));
                    }
                    XlsxCell::Text(s) => {
                        let safe = super::neutralize_spreadsheet_formula(s);
                        let escaped = xml_escape(&safe);
                        xml.push_str(&format!(
                            r#"<c r="{col_ref}"{style_attr} t="inlineStr"><is><t>{escaped}</t></is></c>"#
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

pub fn xlsx_response(filename: &str, bytes: Vec<u8>) -> Response {
    let final_name = super::sanitize_attachment_filename(filename, "export", Some(".xlsx"));

    let mut res = (StatusCode::OK, bytes).into_response();
    res.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static(
            "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        ),
    );
    res.headers_mut().insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    if let Ok(cd) = HeaderValue::from_str(&format!("attachment; filename=\"{final_name}\"")) {
        res.headers_mut().insert(header::CONTENT_DISPOSITION, cd);
    }
    res
}

/// Enumeration of `PageSize` variants for document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PageSize {
    A4,
    A5,
    Thermal80mm,
    Thermal58mm,
}

/// `PrintDocument` type for document.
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

    pub fn render_html(&self) -> String {
        let page_css = match self.page_size {
            PageSize::A4 => "@page { size: A4; margin: 14mm; } body { max-width: 210mm; }",
            PageSize::A5 => "@page { size: A5; margin: 10mm; } body { max-width: 148mm; }",
            PageSize::Thermal80mm => {
                "@page { size: 80mm auto; margin: 3mm; } body { max-width: 80mm; font-size: 11px; }"
            }
            PageSize::Thermal58mm => {
                "@page { size: 58mm auto; margin: 2mm; } body { max-width: 58mm; font-size: 10px; }"
            }
        };

        let mut html = format!(
            r#"<!doctype html><html lang="en"><head><meta charset="utf-8"><title>{}</title><style>{page_css} body{{font-family:system-ui,-apple-system,sans-serif;margin:0 auto;color:#111}}h1{{margin:0 0 4px;font-size:1.35rem}}table{{width:100%;border-collapse:collapse;margin-top:12px}}th,td{{border-bottom:1px solid #e5e7eb;padding:6px 8px;text-align:left}}th{{background:#f9fafb;font-weight:600}}.meta{{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:4px 16px;margin:10px 0;font-size:.9rem}}.footer{{margin-top:18px;font-size:.82rem;color:#555}}</style></head><body><h1>{}</h1>"#,
            xml_escape(&self.title),
            xml_escape(&self.title),
        );
        if let Some(ref sub) = self.subtitle {
            html.push_str(&format!(
                "<p style=\"margin:0 0 10px;color:#555\">{}</p>",
                xml_escape(sub)
            ));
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

use crate::security::xml_escape;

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

fn build_stored_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in entries {
        let offset = out.len() as u32;
        let name_bytes = name.as_bytes();
        let crc = syathir_core::crc32_ieee(data);
        let size = data.len() as u32;

        out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);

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
            XlsxCell::from("SKU-101"),
            XlsxCell::from(25_i64),
            XlsxCell::from("=CMD|' /C calc'!A0"),
        ]);
        let bytes = wb.finish();
        assert_eq!(&bytes[..4], b"PK\x03\x04");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("xl/worksheets/sheet1.xml"));
        assert!(text.contains("&apos;=CMD"));
        assert!(text.contains("<v>25</v>"));

        let resp = xlsx_response("sales_report", bytes);
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"sales_report.xlsx\""
        );
    }

    #[test]
    fn xlsx_builder_supports_multi_sheet_col_widths_and_styled_headers() {
        let mut wb = XlsxBuilder::new("Summary").headers(["Month", "Revenue"]);
        wb.col_widths(&[20.0, 16.5])
            .typed_row([XlsxCell::from("January"), XlsxCell::from(150_000_000_i64)]);
        wb.add_sheet("Detail Item")
            .col_widths(&[14.0, 32.0, 10.0])
            .set_headers(["SKU", "Product Name", "Qty"])
            .typed_row([
                XlsxCell::from("ITEM-001"),
                XlsxCell::from("Widget Pro"),
                XlsxCell::from(42_i64),
            ]);

        let bytes = wb.finish();
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("xl/styles.xml"));
        assert!(text.contains("xl/worksheets/sheet1.xml"));
        assert!(text.contains("xl/worksheets/sheet2.xml"));
        assert!(
            text.contains(r#"s="1""#),
            "header row must reference bold/shaded style 1"
        );
        assert!(text.contains(r#"<col min="1" max="1" width="20.00" customWidth="1"/>"#));
        assert!(text.contains(r#"<col min="2" max="2" width="32.00" customWidth="1"/>"#));

        #[cfg(feature = "import")]
        {
            let parsed =
                crate::import::parse_xlsx(&bytes, &crate::import::XlsxImportOptions::default())
                    .unwrap();
            assert_eq!(parsed.sheets.len(), 2);
            assert_eq!(parsed.sheet("Summary").unwrap().rows[1][0], "January");
            assert_eq!(
                parsed.sheet("Detail Item").unwrap().rows[1][1],
                "Widget Pro"
            );
        }
    }

    #[test]
    fn print_document_escapes_html_and_sets_page_size() {
        let doc = PrintDocument::new("Invoice #001")
            .subtitle("Acme Corp")
            .page_size(PageSize::Thermal80mm)
            .meta("Customer", "<script>alert(1)</script>")
            .headers(["Item", "Total"])
            .row(["Widget 48mm", "$75.00"])
            .footer("Thank you");
        let html = doc.render_html();
        assert!(html.contains("80mm"));
        assert!(!html.contains("<script>"));
        assert!(html.contains("&lt;script&gt;"));
        assert!(html.contains("$75.00"));
    }
}
