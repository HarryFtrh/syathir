//! Safe RFC-4180 CSV Builder with Excel Formula-Injection Neutralization.
//!
//! Designed for ERP/BI exports (`Content-Type: text/csv; charset=utf-8` + `Content-Disposition: attachment`).

use axum::http::header;
use axum::response::{IntoResponse, Response};

/// Builds an RFC-4180 compliant CSV document with optional formula-injection protection.
#[derive(Debug, Clone)]
pub struct CsvBuilder {
    buf: String,
    neutralize_formulas: bool,
}

impl Default for CsvBuilder {
    fn default() -> Self {
        Self::new()
    }
}

impl CsvBuilder {
    /// Creates a new CSV builder with formula-injection neutralization enabled by default.
    pub fn new() -> Self {
        Self {
            buf: String::new(),
            neutralize_formulas: true,
        }
    }

    /// Toggles neutralization of leading `=`, `+`, `-`, `@`, `\t`, `\r` (prevents Excel CSV injection).
    pub fn neutralize_formulas(mut self, enabled: bool) -> Self {
        self.neutralize_formulas = enabled;
        self
    }

    /// Writes the CSV header row.
    pub fn headers<S: AsRef<str>>(&mut self, cols: &[S]) -> &mut Self {
        self.push_row(cols)
    }

    /// Appends one data row, quoting and escaping every cell per RFC-4180.
    pub fn push_row<S: AsRef<str>>(&mut self, cols: &[S]) -> &mut Self {
        for (i, col) in cols.iter().enumerate() {
            if i > 0 {
                self.buf.push(',');
            }
            let raw = col.as_ref();
            let trimmed = raw.trim_start_matches(' ');
            let safe = if self.neutralize_formulas
                && (raw
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r'))
                    || trimmed
                        .chars()
                        .next()
                        .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r')))
            {
                format!("'{raw}")
            } else {
                raw.to_string()
            };
            let escaped = safe.replace('"', "\"\"");
            self.buf.push('"');
            self.buf.push_str(&escaped);
            self.buf.push('"');
        }
        self.buf.push('\n');
        self
    }

    /// Returns the built CSV string.
    pub fn finish(self) -> String {
        self.buf
    }

    /// Converts the CSV into an Axum HTTP download response with safe headers.
    pub fn into_response(self, filename: &str) -> Response {
        csv_response(filename, self.buf)
    }
}

/// Wraps a CSV payload in an Axum response with `text/csv`, `nosniff`, and `attachment` disposition.
pub fn csv_response(filename: &str, body: String) -> Response {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    let final_name = if safe_name.is_empty() {
        "export.csv".to_string()
    } else {
        safe_name
    };
    let disp = format!("attachment; filename=\"{final_name}\"");
    (
        [
            (header::CONTENT_TYPE, "text/csv; charset=utf-8".to_string()),
            (header::CONTENT_DISPOSITION, disp),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff".to_string()),
        ],
        body,
    )
        .into_response()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_csv_builder_escaping_and_formula_neutralization() {
        let mut csv = CsvBuilder::new();
        csv.headers(&["Invoice", "Customer", "Formula"]);
        csv.push_row(&["INV-001", "Acme \"Quoted\", Corp", "=CMD|' /C calc'!A0"]);
        let out = csv.finish();
        assert!(out.contains("\"Acme \"\"Quoted\"\", Corp\""));
        assert!(out.contains("\"'=CMD|' /C calc'!A0\""));
    }
}
