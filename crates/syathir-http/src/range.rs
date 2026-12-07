//! RFC 9110 Section 14 & RFC 7233 HTTP Range Requests and RFC 6266 Content-Disposition.
//!
//! Provides comprehensive support for:
//! - Resumable downloads & seeking in media/video/audio players via `206 Partial Content`.
//! - Out-of-bounds rejection via `416 Range Not Satisfiable` (`Content-Range: bytes */total`).
//! - RFC 6266 & RFC 5987 `Content-Disposition` with UTF-8 filename encoding (`filename*=UTF-8''...`).
//! - Integration with RFC 9110 ETag caching (`If-None-Match` and `If-Range`).

use axum::body::Body;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    IF_NONE_MATCH, IF_RANGE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::etag::{compute_etag, matches_if_none_match};

/// Standard header name for HTTP range requests.
pub const HEADER_RANGE: &str = "range";

/// Standard header value to signal byte-range capability.
pub const ACCEPT_RANGES_BYTES: &str = "bytes";

/// Disposition type for file transfers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispositionType {
    /// Render resource inline in browser window.
    Inline,
    /// Prompt save dialog in browser.
    Attachment,
}

/// Content-Disposition header builder complying with RFC 6266 and RFC 5987.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentDisposition {
    pub disposition: DispositionType,
    pub filename: Option<String>,
}

impl ContentDisposition {
    /// Create an inline disposition.
    pub fn inline() -> Self {
        Self {
            disposition: DispositionType::Inline,
            filename: None,
        }
    }

    /// Create an attachment disposition with a target filename.
    pub fn attachment(filename: impl Into<String>) -> Self {
        Self {
            disposition: DispositionType::Attachment,
            filename: Some(filename.into()),
        }
    }

    /// Format as standard RFC 6266 header string.
    /// Dual-emits ASCII fallback `filename="..."` and RFC 5987 `filename*=UTF-8''...`.
    pub fn to_header_value(&self) -> String {
        let disp_str = match self.disposition {
            DispositionType::Inline => "inline",
            DispositionType::Attachment => "attachment",
        };

        if let Some(ref filename) = self.filename {
            // Strip any path traversal components
            let clean_name = std::path::Path::new(filename)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(filename.as_str());

            // ASCII fallback: keep only safe ASCII alphanumeric, dot, hyphen, underscore
            let ascii_fallback: String = clean_name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_' || *c == '-')
                .collect();
            let fallback = if ascii_fallback.is_empty() {
                "download".to_string()
            } else {
                ascii_fallback
            };

            // Percent-encode UTF-8 filename according to RFC 5987 Section 3.2.1
            let mut encoded = String::new();
            for b in clean_name.as_bytes() {
                match *b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                        encoded.push(*b as char);
                    }
                    _ => {
                        use std::fmt::Write;
                        let _ = write!(encoded, "%{:02X}", b);
                    }
                }
            }

            format!(
                r#"{disp_str}; filename="{fallback}"; filename*=UTF-8''{encoded}"#
            )
        } else {
            disp_str.to_string()
        }
    }
}

/// Parsed HTTP byte range from `Range: bytes=...`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    /// `bytes=start-end` (inclusive)
    FromTo(u64, u64),
    /// `bytes=start-` (start through end of resource)
    From(u64),
    /// `bytes=-suffix` (last suffix bytes of resource)
    Suffix(u64),
}

impl ByteRange {
    /// Parse a `Range` HTTP header value according to RFC 9110 Section 14.1.2.
    pub fn parse(header_val: &str) -> Option<Self> {
        let trimmed = header_val.trim();
        let bytes_part = trimmed.strip_prefix("bytes=")?;
        // If multiple ranges (comma-separated), evaluate the first range
        let first_range = bytes_part.split(',').next()?.trim();

        if let Some(suffix) = first_range.strip_prefix('-') {
            let n = suffix.trim().parse::<u64>().ok()?;
            if n == 0 {
                return None;
            }
            Some(ByteRange::Suffix(n))
        } else if let Some((start_s, end_s)) = first_range.split_once('-') {
            let start = start_s.trim().parse::<u64>().ok()?;
            let end_s = end_s.trim();
            if end_s.is_empty() {
                Some(ByteRange::From(start))
            } else {
                let end = end_s.parse::<u64>().ok()?;
                if end < start {
                    return None;
                }
                Some(ByteRange::FromTo(start, end))
            }
        } else {
            None
        }
    }

    /// Resolve range against total content length. Returns `Some((start, end))` (both inclusive)
    /// or `None` if the range is unsatisfiable.
    pub fn resolve(&self, total_len: u64) -> Option<(u64, u64)> {
        if total_len == 0 {
            return None;
        }
        match *self {
            ByteRange::FromTo(start, end) => {
                if start >= total_len || start > end {
                    None
                } else {
                    Some((start, std::cmp::min(end, total_len - 1)))
                }
            }
            ByteRange::From(start) => {
                if start >= total_len {
                    None
                } else {
                    Some((start, total_len - 1))
                }
            }
            ByteRange::Suffix(len) => {
                if len == 0 {
                    None
                } else if len >= total_len {
                    Some((0, total_len - 1))
                } else {
                    Some((total_len - len, total_len - 1))
                }
            }
        }
    }
}

/// An HTTP response for files and binary payloads supporting RFC 9110 Range Requests,
/// RFC 6266 Content-Disposition, and ETag precondition caching.
#[derive(Debug, Clone)]
pub struct FileResponse {
    data: Vec<u8>,
    content_type: String,
    disposition: Option<ContentDisposition>,
    etag: Option<String>,
}

impl FileResponse {
    /// Create a new file response from raw bytes.
    pub fn new(data: impl Into<Vec<u8>>) -> Self {
        let bytes = data.into();
        let etag = compute_etag(&bytes);
        Self {
            data: bytes,
            content_type: "application/octet-stream".to_string(),
            disposition: None,
            etag: Some(etag),
        }
    }

    /// Set explicit MIME content type (e.g. `application/pdf`, `video/mp4`).
    pub fn content_type(mut self, mime: impl Into<String>) -> Self {
        self.content_type = mime.into();
        self
    }

    /// Configure response as an attachment download with the given filename.
    pub fn download(mut self, filename: impl Into<String>) -> Self {
        self.disposition = Some(ContentDisposition::attachment(filename));
        self
    }

    /// Configure response for inline browser rendering.
    pub fn inline(mut self) -> Self {
        self.disposition = Some(ContentDisposition::inline());
        self
    }

    /// Override the automatically computed ETag.
    pub fn etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }

    /// Process incoming request headers (`Range`, `If-Range`, `If-None-Match`) and build
    /// the appropriate HTTP response (`200 OK`, `206 Partial Content`, `304 Not Modified`, or `416 Range Not Satisfiable`).
    pub fn for_headers(&self, headers: &HeaderMap) -> Response {
        let total_len = self.data.len() as u64;

        // 1. Check RFC 9110 If-None-Match condition for 304 Not Modified
        if let (Some(ref etag), Some(client_inm)) = (
            &self.etag,
            headers.get(IF_NONE_MATCH).and_then(|v| v.to_str().ok()),
        ) {
            if matches_if_none_match(client_inm, etag) {
                let mut res = Response::builder()
                    .status(StatusCode::NOT_MODIFIED)
                    .body(Body::empty())
                    .unwrap_or_default();
                if let Ok(v) = HeaderValue::from_str(etag) {
                    res.headers_mut().insert(ETAG, v);
                }
                return res;
            }
        }

        // 2. Check RFC 9110 Section 14.1 Range header
        let range_header = headers.get(RANGE).and_then(|v| v.to_str().ok());

        // Check If-Range precondition: if present and doesn't match ETag, ignore Range and return 200
        let range_applicable = if let (Some(ref etag), Some(if_range)) = (
            &self.etag,
            headers.get(IF_RANGE).and_then(|v| v.to_str().ok()),
        ) {
            matches_if_none_match(if_range, etag)
        } else {
            true
        };

        if let (Some(range_str), true) = (range_header, range_applicable) {
            if let Some(parsed_range) = ByteRange::parse(range_str) {
                if let Some((start, end)) = parsed_range.resolve(total_len) {
                    // HTTP 206 Partial Content
                    let slice_len = end - start + 1;
                    let slice = self.data[start as usize..=end as usize].to_vec();

                    let mut res = Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            CONTENT_TYPE,
                            HeaderValue::from_str(&self.content_type)
                                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
                        )
                        .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES))
                        .header(
                            CONTENT_RANGE,
                            HeaderValue::from_str(&format!("bytes {start}-{end}/{total_len}"))
                                .unwrap_or_else(|_| HeaderValue::from_static("bytes */0")),
                        )
                        .header(CONTENT_LENGTH, slice_len.to_string())
                        .body(Body::from(slice))
                        .unwrap_or_default();

                    self.attach_common_headers(&mut res);
                    return res;
                } else {
                    // HTTP 416 Range Not Satisfiable
                    let mut res = Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(
                            CONTENT_RANGE,
                            HeaderValue::from_str(&format!("bytes */{total_len}"))
                                .unwrap_or_else(|_| HeaderValue::from_static("bytes */0")),
                        )
                        .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES))
                        .body(Body::empty())
                        .unwrap_or_default();

                    self.attach_common_headers(&mut res);
                    return res;
                }
            }
        }

        // 3. Full content (HTTP 200 OK)
        let mut res = Response::builder()
            .status(StatusCode::OK)
            .header(
                CONTENT_TYPE,
                HeaderValue::from_str(&self.content_type)
                    .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
            )
            .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES))
            .header(CONTENT_LENGTH, total_len.to_string())
            .body(Body::from(self.data.clone()))
            .unwrap_or_default();

        self.attach_common_headers(&mut res);
        res
    }

    fn attach_common_headers(&self, res: &mut Response) {
        if let Some(ref disp) = self.disposition {
            if let Ok(v) = HeaderValue::from_str(&disp.to_header_value()) {
                res.headers_mut().insert(CONTENT_DISPOSITION, v);
            }
        }
        if let Some(ref etag) = self.etag {
            if let Ok(v) = HeaderValue::from_str(etag) {
                res.headers_mut().insert(ETAG, v);
            }
        }
    }
}

impl IntoResponse for FileResponse {
    /// Default IntoResponse returns 200 OK with full content and range advertisement.
    fn into_response(self) -> Response {
        let headers = HeaderMap::new();
        self.for_headers(&headers)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_disposition_rfc6266_and_rfc5987() {
        let disp = ContentDisposition::attachment("laporan bulanan (oktober).pdf");
        let hdr = disp.to_header_value();
        assert!(hdr.starts_with("attachment; filename="));
        assert!(hdr.contains("filename*=UTF-8''laporan%20bulanan%20%28oktober%29.pdf"));

        let inline = ContentDisposition::inline();
        assert_eq!(inline.to_header_value(), "inline");
    }

    #[test]
    fn test_byte_range_parsing() {
        assert_eq!(ByteRange::parse("bytes=0-499"), Some(ByteRange::FromTo(0, 499)));
        assert_eq!(ByteRange::parse("bytes=500-"), Some(ByteRange::From(500)));
        assert_eq!(ByteRange::parse("bytes=-500"), Some(ByteRange::Suffix(500)));
        assert_eq!(ByteRange::parse("bytes=invalid"), None);
        assert_eq!(ByteRange::parse("bytes=500-100"), None);
    }

    #[test]
    fn test_byte_range_resolution() {
        let total = 1000;
        assert_eq!(ByteRange::FromTo(0, 499).resolve(total), Some((0, 499)));
        assert_eq!(ByteRange::From(500).resolve(total), Some((500, 999)));
        assert_eq!(ByteRange::Suffix(200).resolve(total), Some((800, 999)));
        assert_eq!(ByteRange::From(1000).resolve(total), None);
        assert_eq!(ByteRange::FromTo(1000, 1500).resolve(total), None);
    }

    #[tokio::test]
    async fn test_file_response_full_content_and_partial_range() {
        let data = b"Hello, Syathir Framework RFC 9110 Range Testing!".to_vec();
        let file_res = FileResponse::new(data.clone())
            .content_type("text/plain")
            .download("test.txt");

        // 1. Full request without Range
        let mut headers = HeaderMap::new();
        let res200 = file_res.for_headers(&headers);
        assert_eq!(res200.status(), StatusCode::OK);
        assert_eq!(res200.headers().get(ACCEPT_RANGES).unwrap(), "bytes");
        let body200 = axum::body::to_bytes(res200.into_body(), 1024).await.unwrap();
        assert_eq!(body200, data.as_slice());

        // 2. Range request: bytes=0-4 ("Hello")
        headers.insert(RANGE, HeaderValue::from_static("bytes=0-4"));
        let res206 = file_res.for_headers(&headers);
        assert_eq!(res206.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            res206.headers().get(CONTENT_RANGE).unwrap(),
            format!("bytes 0-4/{}", data.len()).as_str()
        );
        let body206 = axum::body::to_bytes(res206.into_body(), 1024).await.unwrap();
        assert_eq!(body206, b"Hello".as_slice());

        // 3. Out-of-bounds Range request: bytes=9999-
        headers.insert(RANGE, HeaderValue::from_static("bytes=9999-"));
        let res416 = file_res.for_headers(&headers);
        assert_eq!(res416.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            res416.headers().get(CONTENT_RANGE).unwrap(),
            format!("bytes */{}", data.len()).as_str()
        );

        // 4. ETag 304 Not Modified
        headers.remove(RANGE);
        let etag = file_res.etag.clone().unwrap();
        headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&etag).unwrap());
        let res304 = file_res.for_headers(&headers);
        assert_eq!(res304.status(), StatusCode::NOT_MODIFIED);
    }
}
