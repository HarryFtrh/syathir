use axum::body::Body;
use axum::http::{header, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};
use futures_util::{stream, Stream, StreamExt};

fn format_csv_row<S: AsRef<str>>(cols: &[S], neutralize_formulas: bool) -> String {
    let mut out = String::new();
    for (i, col) in cols.iter().enumerate() {
        if i > 0 {
            out.push(',');
        }
        let raw = col.as_ref();
        let trimmed = raw.trim_start();
        let safe = if neutralize_formulas
            && (raw
                .chars()
                .next()
                .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@' | '\t' | '\r' | '\n'))
                || trimmed
                    .chars()
                    .next()
                    .is_some_and(|c| matches!(c, '=' | '+' | '-' | '@')))
        {
            format!("'{raw}")
        } else {
            raw.to_string()
        };
        let escaped = safe.replace('"', "\"\"");
        out.push('"');
        out.push_str(&escaped);
        out.push('"');
    }
    out.push('\n');
    out
}

fn sanitize_csv_filename(filename: &str) -> String {
    let safe_name: String = filename
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        .collect();
    if safe_name.is_empty() {
        "export.csv".to_string()
    } else {
        safe_name
    }
}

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
    pub fn new() -> Self {
        Self {
            buf: String::new(),
            neutralize_formulas: true,
        }
    }

    pub fn neutralize_formulas(mut self, enabled: bool) -> Self {
        self.neutralize_formulas = enabled;
        self
    }

    pub fn headers<S: AsRef<str>>(&mut self, cols: &[S]) -> &mut Self {
        self.push_row(cols)
    }

    pub fn push_row<S: AsRef<str>>(&mut self, cols: &[S]) -> &mut Self {
        self.buf
            .push_str(&format_csv_row(cols, self.neutralize_formulas));
        self
    }

    pub fn finish(self) -> String {
        self.buf
    }

    pub fn into_response(self, filename: &str) -> Response {
        csv_response(filename, self.buf)
    }
}

pub fn csv_response(filename: &str, body: String) -> Response {
    let final_name = sanitize_csv_filename(filename);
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

/// Constant-memory streaming CSV response for large exports.
pub struct CsvStream<S> {
    filename: String,
    headers: Option<Vec<String>>,
    neutralize_formulas: bool,
    stream: S,
}

impl<S> CsvStream<S> {
    pub fn new(filename: impl Into<String>, stream: S) -> Self {
        Self {
            filename: filename.into(),
            headers: None,
            neutralize_formulas: true,
            stream,
        }
    }

    pub fn headers<I, T>(mut self, cols: I) -> Self
    where
        I: IntoIterator<Item = T>,
        T: Into<String>,
    {
        self.headers = Some(cols.into_iter().map(Into::into).collect());
        self
    }

    pub fn neutralize_formulas(mut self, enabled: bool) -> Self {
        self.neutralize_formulas = enabled;
        self
    }
}

/// Create a streaming CSV HTTP response with formula neutralization enabled by default.
pub fn csv_stream<S, R, E>(filename: impl Into<String>, stream: S) -> CsvStream<S>
where
    S: Stream<Item = std::result::Result<Vec<R>, E>> + Send + 'static,
    R: AsRef<str> + Send + 'static,
    E: std::fmt::Display + Send + Sync + 'static,
{
    CsvStream::new(filename, stream)
}

impl<S, R, E> IntoResponse for CsvStream<S>
where
    S: Stream<Item = std::result::Result<Vec<R>, E>> + Send + 'static,
    R: AsRef<str> + Send + 'static,
    E: std::fmt::Display + Send + Sync + 'static,
{
    fn into_response(self) -> Response {
        let neutralize = self.neutralize_formulas;
        let final_name = sanitize_csv_filename(&self.filename);
        let disp = format!("attachment; filename=\"{final_name}\"");

        let header_chunk = self
            .headers
            .map(|h| Ok::<_, std::io::Error>(format_csv_row(&h, neutralize)));
        let rows_stream = self.stream.map(move |item| match item {
            Ok(cols) => Ok::<_, std::io::Error>(format_csv_row(&cols, neutralize)),
            Err(e) => {
                tracing::error!(error = %e, "CSV stream interrupted");
                Err(std::io::Error::other("CSV stream interrupted"))
            }
        });
        let body_stream = stream::iter(header_chunk).chain(rows_stream);

        Response::builder()
            .status(StatusCode::OK)
            .header(
                header::CONTENT_TYPE,
                HeaderValue::from_static("text/csv; charset=utf-8"),
            )
            .header(
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&disp)
                    .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"export.csv\"")),
            )
            .header(
                header::X_CONTENT_TYPE_OPTIONS,
                HeaderValue::from_static("nosniff"),
            )
            .header(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-cache, no-transform"),
            )
            .header("x-accel-buffering", HeaderValue::from_static("no"))
            .body(Body::from_stream(body_stream))
            .unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_csv_builder_escaping_and_formula_neutralization() {
        let mut csv = CsvBuilder::new();
        csv.headers(&["Invoice", "Customer", "Formula"]);
        csv.push_row(&["INV-001", "Acme \"Quoted\", Corp", "=CMD|' /C calc'!A0"]);
        csv.push_row(&["INV-002", "Newline Formula", "\n=1+1"]);
        let out = csv.finish();
        assert!(out.contains("\"Acme \"\"Quoted\"\", Corp\""));
        assert!(out.contains("\"'=CMD|' /C calc'!A0\""));
        assert!(out.contains("\"'\n=1+1\""));
    }

    #[tokio::test]
    async fn test_csv_stream_headers_and_formula_neutralization() {
        let rows = vec![
            Ok::<Vec<&str>, &str>(vec!["INV-001", "Acme", "=SUM(A1:A2)"]),
            Ok(vec!["INV-002", "Beta", "+123"]),
        ];
        let resp = csv_stream("ledger.csv", stream::iter(rows))
            .headers(["Ref", "Account", "Note"])
            .into_response();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
            "nosniff"
        );
        let body = axum::body::to_bytes(resp.into_body(), 1024 * 64)
            .await
            .unwrap();
        let text = String::from_utf8(body.to_vec()).unwrap();
        assert!(text.starts_with("\"Ref\",\"Account\",\"Note\"\n"));
        assert!(text.contains("\"'=SUM(A1:A2)\""));
        assert!(text.contains("\"'+123\""));
    }

    #[tokio::test]
    async fn test_csv_stream_propagates_mid_stream_error() {
        let rows = vec![
            Ok::<Vec<&str>, &str>(vec!["INV-001", "Acme"]),
            Err("database connection lost"),
            Ok(vec!["INV-002", "Beta"]),
        ];
        let resp = csv_stream("ledger.csv", stream::iter(rows))
            .headers(["Ref", "Account"])
            .into_response();
        assert_eq!(resp.status(), StatusCode::OK);
        let result = axum::body::to_bytes(resp.into_body(), 1024 * 64).await;
        assert!(
            result.is_err(),
            "mid-stream error must propagate to abort chunked response"
        );
    }

    #[test]
    fn test_csv_formula_neutralization_all_prefixes_and_opt_out() {
        let mut csv = CsvBuilder::new();
        csv.push_row(&[
            "=1+1",
            "+cmd",
            "-2+3",
            "@SUM(A1)",
            "\t=tab",
            "\r=cr",
            "\n=lf",
            "   =spaced",
            "safe, \"quoted\"\nmultiline",
        ]);
        let out = csv.finish();
        for expected in [
            "\"'=1+1\"",
            "\"'+cmd\"",
            "\"'-2+3\"",
            "\"'@SUM(A1)\"",
            "\"'\t=tab\"",
            "\"'\r=cr\"",
            "\"'\n=lf\"",
            "\"'   =spaced\"",
            "\"safe, \"\"quoted\"\"\nmultiline\"",
        ] {
            assert!(out.contains(expected), "missing expected cell {expected} in {out}");
        }

        let mut raw_csv = CsvBuilder::new().neutralize_formulas(false);
        raw_csv.push_row(&["=SUM(A1:A2)"]);
        assert_eq!(raw_csv.finish(), "\"=SUM(A1:A2)\"\n");
    }

    #[test]
    fn test_csv_filename_sanitization_blocks_header_injection_and_empty_fallback() {
        assert_eq!(sanitize_csv_filename(""), "export.csv");
        assert_eq!(sanitize_csv_filename("   ///:::"), "export.csv");
        let sanitized = sanitize_csv_filename("../../etc/passwd\r\nX-Injected: evil.csv");
        assert!(!sanitized.contains('/'));
        assert!(!sanitized.contains('\r'));
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains(':'));
        assert!(!sanitized.contains(' '));

        let resp = csv_response("bad\r\nname.csv", "\"a\"\n".to_string());
        let disp = resp
            .headers()
            .get(header::CONTENT_DISPOSITION)
            .unwrap()
            .to_str()
            .unwrap();
        assert_eq!(disp, "attachment; filename=\"badname.csv\"");
    }

    #[tokio::test]
    async fn test_csv_stream_empty_and_streaming_headers() {
        let empty: Vec<std::result::Result<Vec<&str>, &str>> = Vec::new();
        let resp = csv_stream("", stream::iter(empty))
            .headers(["ColA", "ColB"])
            .into_response();
        assert_eq!(resp.status(), StatusCode::OK);
        assert_eq!(
            resp.headers().get(header::CONTENT_TYPE).unwrap(),
            "text/csv; charset=utf-8"
        );
        assert_eq!(
            resp.headers().get(header::CONTENT_DISPOSITION).unwrap(),
            "attachment; filename=\"export.csv\""
        );
        assert_eq!(
            resp.headers().get(header::CACHE_CONTROL).unwrap(),
            "no-cache, no-transform"
        );
        assert_eq!(resp.headers().get("x-accel-buffering").unwrap(), "no");
        let body = axum::body::to_bytes(resp.into_body(), 1024).await.unwrap();
        assert_eq!(String::from_utf8(body.to_vec()).unwrap(), "\"ColA\",\"ColB\"\n");

        // Headerless stream should still emit rows cleanly.
        let rows = vec![Ok::<Vec<&str>, &str>(vec!["only-row", "42"])];
        let resp2 = csv_stream("no_hdr.csv", stream::iter(rows)).into_response();
        let body2 = axum::body::to_bytes(resp2.into_body(), 1024).await.unwrap();
        assert_eq!(String::from_utf8(body2.to_vec()).unwrap(), "\"only-row\",\"42\"\n");
    }
}
