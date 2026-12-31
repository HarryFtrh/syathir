use std::borrow::Cow;

pub mod csv;
pub mod document;
pub mod ndjson;
#[cfg(feature = "pdf")]
pub mod pdf;

pub use csv::{csv_response, csv_stream, CsvBuilder, CsvStream};
pub use document::{xlsx_response, PageSize, PrintDocument, XlsxBuilder, XlsxCell};
pub use ndjson::{ndjson, Ndjson, NdjsonStream, JSONLINES_MIME, NDJSON_MIME};
#[cfg(all(feature = "pdf", feature = "client"))]
pub use pdf::GotenbergPdfRenderer;
#[cfg(feature = "pdf")]
pub use pdf::{pdf_response, PdfDocument, PdfPageSize};

pub(crate) fn sanitize_attachment_filename(
    filename: &str,
    default_stem: &str,
    ext: Option<&str>,
) -> String {
    let filtered: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        .collect();
    let trimmed = filtered.trim_start_matches('.');
    let safe = if trimmed.is_empty() {
        default_stem.to_string()
    } else {
        trimmed.to_string()
    };
    match ext {
        Some(e) if !safe.to_ascii_lowercase().ends_with(&e.to_ascii_lowercase()) => {
            format!("{safe}{e}")
        }
        _ => safe,
    }
}

pub(crate) fn neutralize_spreadsheet_formula(s: &str) -> Cow<'_, str> {
    let trimmed = s.trim_start();
    if s.chars()
        .next()
        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r' | '\n'))
        || trimmed
            .chars()
            .next()
            .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@'))
    {
        Cow::Owned(format!("'{s}"))
    } else {
        Cow::Borrowed(s)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_attachment_filename_handles_case_dots_and_header_injection() {
        assert_eq!(
            sanitize_attachment_filename("REPORT.XLSX", "export", Some(".xlsx")),
            "REPORT.XLSX"
        );
        assert_eq!(
            sanitize_attachment_filename("sales_2026", "export", Some(".xlsx")),
            "sales_2026.xlsx"
        );
        assert_eq!(
            sanitize_attachment_filename("...hidden.csv", "export.csv", None),
            "hidden.csv"
        );
        assert_eq!(
            sanitize_attachment_filename("...", "export", Some(".pdf")),
            "export.pdf"
        );
        assert_eq!(
            sanitize_attachment_filename("a\"\r\nSet-Cookie: evil.xlsx", "export", Some(".xlsx")),
            "aSet-Cookieevil.xlsx"
        );
    }

    #[test]
    fn neutralize_spreadsheet_formula_handles_unicode_whitespace_and_normal_text() {
        assert_eq!(
            neutralize_spreadsheet_formula("\u{00A0}=1+1").as_ref(),
            "'\u{00A0}=1+1"
        );
        assert_eq!(
            neutralize_spreadsheet_formula("\u{2003}+CMD|' /C calc'!A0").as_ref(),
            "'\u{2003}+CMD|' /C calc'!A0"
        );
        assert_eq!(
            neutralize_spreadsheet_formula("\t=SUM(A1)").as_ref(),
            "'\t=SUM(A1)"
        );
        assert!(matches!(
            neutralize_spreadsheet_formula("Regular Product 123"),
            Cow::Borrowed("Regular Product 123")
        ));
    }
}
