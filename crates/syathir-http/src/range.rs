use axum::body::Body;
use axum::http::header::{
    ACCEPT_RANGES, CONTENT_DISPOSITION, CONTENT_LENGTH, CONTENT_RANGE, CONTENT_TYPE, ETAG,
    IF_NONE_MATCH, IF_RANGE, RANGE,
};
use axum::http::{HeaderMap, HeaderValue, StatusCode};
use axum::response::{IntoResponse, Response};

use crate::etag::{compute_etag, matches_if_none_match};

pub const HEADER_RANGE: &str = "range";

pub const ACCEPT_RANGES_BYTES: &str = "bytes";

/// Variants representing `DispositionType` in range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DispositionType {
    Inline,

    Attachment,
}

/// `ContentDisposition` type for range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ContentDisposition {
    pub disposition: DispositionType,
    pub filename: Option<String>,
}

impl ContentDisposition {
    pub fn inline() -> Self {
        Self {
            disposition: DispositionType::Inline,
            filename: None,
        }
    }

    pub fn attachment(filename: impl Into<String>) -> Self {
        Self {
            disposition: DispositionType::Attachment,
            filename: Some(filename.into()),
        }
    }

    pub fn to_header_value(&self) -> String {
        let disp_str = match self.disposition {
            DispositionType::Inline => "inline",
            DispositionType::Attachment => "attachment",
        };

        if let Some(ref filename) = self.filename {
            let clean_name = std::path::Path::new(filename)
                .file_name()
                .and_then(|f| f.to_str())
                .unwrap_or(filename.as_str());

            let ascii_fallback: String = clean_name
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '.' || *c == '_' || *c == '-')
                .collect();
            let fallback = if ascii_fallback.is_empty() {
                "download".to_string()
            } else {
                ascii_fallback
            };

            let mut encoded = String::new();
            for b in clean_name.as_bytes() {
                match *b {
                    b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'.' | b'-' | b'_' | b'~' => {
                        encoded.push(*b as char);
                    }
                    _ => {
                        use std::fmt::Write;
                        let _ = write!(encoded, "%{b:02X}");
                    }
                }
            }

            format!(r#"{disp_str}; filename="{fallback}"; filename*=UTF-8''{encoded}"#)
        } else {
            disp_str.to_string()
        }
    }
}

/// Enumeration of `ByteRange` variants for range.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ByteRange {
    FromTo(u64, u64),

    From(u64),

    Suffix(u64),
}

impl ByteRange {
    pub fn parse(header_val: &str) -> Option<Self> {
        let trimmed = header_val.trim();
        let bytes_part = trimmed.strip_prefix("bytes=")?;

        let first_range = bytes_part.split(',').next()?.trim();

        if let Some(suffix) = first_range.strip_prefix('-') {
            let n = suffix.trim().parse::<u64>().ok()?;
            if n == 0 {
                return None;
            }
            Some(Self::Suffix(n))
        } else if let Some((start_s, end_s)) = first_range.split_once('-') {
            let start = start_s.trim().parse::<u64>().ok()?;
            let end_s = end_s.trim();
            if end_s.is_empty() {
                Some(Self::From(start))
            } else {
                let end = end_s.parse::<u64>().ok()?;
                if end < start {
                    return None;
                }
                Some(Self::FromTo(start, end))
            }
        } else {
            None
        }
    }

    pub fn resolve(&self, total_len: u64) -> Option<(u64, u64)> {
        if total_len == 0 {
            return None;
        }
        match *self {
            Self::FromTo(start, end) => {
                if start >= total_len || start > end {
                    None
                } else {
                    Some((start, std::cmp::min(end, total_len - 1)))
                }
            }
            Self::From(start) => {
                if start >= total_len {
                    None
                } else {
                    Some((start, total_len - 1))
                }
            }
            Self::Suffix(len) => {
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

/// Response or result type `FileResponse` for range.
#[derive(Debug, Clone)]
pub struct FileResponse {
    data: Vec<u8>,
    content_type: String,
    disposition: Option<ContentDisposition>,
    etag: Option<String>,
}

impl FileResponse {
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

    pub fn content_type(mut self, mime: impl Into<String>) -> Self {
        self.content_type = mime.into();
        self
    }

    pub fn download(mut self, filename: impl Into<String>) -> Self {
        self.disposition = Some(ContentDisposition::attachment(filename));
        self
    }

    pub fn inline(mut self) -> Self {
        self.disposition = Some(ContentDisposition::inline());
        self
    }

    pub fn etag(mut self, etag: impl Into<String>) -> Self {
        self.etag = Some(etag.into());
        self
    }

    pub fn for_headers(&self, headers: &HeaderMap) -> Response {
        let total_len = self.data.len() as u64;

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

        let range_header = headers.get(RANGE).and_then(|v| v.to_str().ok());

        let range_applicable = if let (Some(ref etag), Some(if_range)) = (
            &self.etag,
            headers.get(IF_RANGE).and_then(|v| v.to_str().ok()),
        ) {
            // RFC 9110 §13.1.5: If-Range requires strong ETag comparison (weak ETags W/ must not match).
            let req_tag = if_range.trim();
            !req_tag.starts_with("W/") && !etag.trim().starts_with("W/") && req_tag == etag.trim()
        } else {
            true
        };

        if let (Some(range_str), true) = (range_header, range_applicable) {
            if let Some(parsed_range) = ByteRange::parse(range_str) {
                if let Some((start, end)) = parsed_range.resolve(total_len) {
                    let slice_len = end - start + 1;
                    let slice = self.data[start as usize..=end as usize].to_vec();

                    let mut res = Response::builder()
                        .status(StatusCode::PARTIAL_CONTENT)
                        .header(
                            CONTENT_TYPE,
                            HeaderValue::from_str(&self.content_type).unwrap_or_else(|_| {
                                HeaderValue::from_static("application/octet-stream")
                            }),
                        )
                        .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES))
                        .header(
                            axum::http::header::X_CONTENT_TYPE_OPTIONS,
                            HeaderValue::from_static("nosniff"),
                        )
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
                }
                let mut res = Response::builder()
                    .status(StatusCode::RANGE_NOT_SATISFIABLE)
                    .header(
                        CONTENT_RANGE,
                        HeaderValue::from_str(&format!("bytes */{total_len}"))
                            .unwrap_or_else(|_| HeaderValue::from_static("bytes */0")),
                    )
                    .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES))
                    .header(
                        axum::http::header::X_CONTENT_TYPE_OPTIONS,
                        HeaderValue::from_static("nosniff"),
                    )
                    .body(Body::empty())
                    .unwrap_or_default();

                self.attach_common_headers(&mut res);
                return res;
            }
        }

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
        res.headers_mut().insert(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        );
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
    fn into_response(self) -> Response {
        let headers = HeaderMap::new();
        self.for_headers(&headers)
    }
}

/// Stream a file from disk with RFC 9110 `Range` support (`200 OK`, `206 Partial Content`,
/// `416 Range Not Satisfiable`) in bounded 64 KiB chunks without loading the whole file into RAM.
pub async fn serve_file_with_range(
    headers: &HeaderMap,
    path: impl AsRef<std::path::Path>,
    content_type: &str,
    disposition: Option<ContentDisposition>,
) -> std::io::Result<Response> {
    use std::io::SeekFrom;
    use tokio::io::{AsyncReadExt, AsyncSeekExt};

    let mut file = tokio::fs::File::open(path).await?;
    let meta = file.metadata().await?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    let total_len = meta.len();

    let (status, start, remaining, content_range_hdr) =
        if let Some(range_str) = headers.get(RANGE).and_then(|v| v.to_str().ok()) {
            if let Some(parsed) = ByteRange::parse(range_str) {
                if let Some((start, end)) = parsed.resolve(total_len) {
                    let len = end - start + 1;
                    (
                        StatusCode::PARTIAL_CONTENT,
                        start,
                        len,
                        Some(format!("bytes {start}-{end}/{total_len}")),
                    )
                } else {
                    let mut res = Response::builder()
                        .status(StatusCode::RANGE_NOT_SATISFIABLE)
                        .header(
                            CONTENT_RANGE,
                            HeaderValue::from_str(&format!("bytes */{total_len}"))
                                .unwrap_or_else(|_| HeaderValue::from_static("bytes */0")),
                        )
                        .body(Body::empty())
                        .unwrap_or_default();
                    res.headers_mut()
                        .insert(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES));
                    return Ok(res);
                }
            } else {
                (StatusCode::OK, 0, total_len, None)
            }
        } else {
            (StatusCode::OK, 0, total_len, None)
        };

    if start > 0 {
        file.seek(SeekFrom::Start(start)).await?;
    }

    let stream = futures_util::stream::try_unfold((file, remaining), |(mut f, rem)| async move {
        if rem == 0 {
            return Ok(None);
        }
        let to_read = std::cmp::min(rem, 64 * 1024) as usize;
        let mut buf = vec![0u8; to_read];
        let n = f.read(&mut buf).await?;
        if n == 0 {
            return Ok(None);
        }
        buf.truncate(n);
        Ok::<_, std::io::Error>(Some((buf, (f, rem - n as u64))))
    });

    let mut builder = Response::builder()
        .status(status)
        .header(
            CONTENT_TYPE,
            HeaderValue::from_str(content_type)
                .unwrap_or_else(|_| HeaderValue::from_static("application/octet-stream")),
        )
        .header(ACCEPT_RANGES, HeaderValue::from_static(ACCEPT_RANGES_BYTES))
        .header(
            axum::http::header::X_CONTENT_TYPE_OPTIONS,
            HeaderValue::from_static("nosniff"),
        )
        .header(CONTENT_LENGTH, remaining.to_string());

    if let Some(cr) = content_range_hdr {
        if let Ok(v) = HeaderValue::from_str(&cr) {
            builder = builder.header(CONTENT_RANGE, v);
        }
    }
    if let Some(disp) = disposition {
        if let Ok(v) = HeaderValue::from_str(&disp.to_header_value()) {
            builder = builder.header(CONTENT_DISPOSITION, v);
        }
    }

    Ok(builder.body(Body::from_stream(stream)).unwrap_or_default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_content_disposition_rfc6266_and_rfc5987() {
        let disp = ContentDisposition::attachment("monthly report (october).pdf");
        let hdr = disp.to_header_value();
        assert!(hdr.starts_with("attachment; filename="));
        assert!(hdr.contains("filename*=UTF-8''monthly%20report%20%28october%29.pdf"));

        let inline = ContentDisposition::inline();
        assert_eq!(inline.to_header_value(), "inline");
    }

    #[test]
    fn test_byte_range_parsing() {
        assert_eq!(
            ByteRange::parse("bytes=0-499"),
            Some(ByteRange::FromTo(0, 499))
        );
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

        let mut headers = HeaderMap::new();
        let res200 = file_res.for_headers(&headers);
        assert_eq!(res200.status(), StatusCode::OK);
        assert_eq!(res200.headers().get(ACCEPT_RANGES).unwrap(), "bytes");
        let body200 = axum::body::to_bytes(res200.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body200, data.as_slice());

        headers.insert(RANGE, HeaderValue::from_static("bytes=0-4"));
        let res206 = file_res.for_headers(&headers);
        assert_eq!(res206.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            res206.headers().get(CONTENT_RANGE).unwrap(),
            format!("bytes 0-4/{}", data.len()).as_str()
        );
        let body206 = axum::body::to_bytes(res206.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(body206, b"Hello".as_slice());

        headers.insert(RANGE, HeaderValue::from_static("bytes=9999-"));
        let res416 = file_res.for_headers(&headers);
        assert_eq!(res416.status(), StatusCode::RANGE_NOT_SATISFIABLE);
        assert_eq!(
            res416.headers().get(CONTENT_RANGE).unwrap(),
            format!("bytes */{}", data.len()).as_str()
        );

        headers.remove(RANGE);
        let etag = file_res.etag.clone().unwrap();
        headers.insert(IF_NONE_MATCH, HeaderValue::from_str(&etag).unwrap());
        let res304 = file_res.for_headers(&headers);
        assert_eq!(res304.status(), StatusCode::NOT_MODIFIED);
    }

    #[tokio::test]
    async fn test_serve_file_with_range_streaming_from_disk() {
        let dir = tempfile::tempdir().unwrap();
        let file_path = dir.path().join("sample.bin");
        let payload = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ";
        tokio::fs::write(&file_path, payload).await.unwrap();

        let mut headers = HeaderMap::new();
        let r200 = serve_file_with_range(&headers, &file_path, "application/octet-stream", None)
            .await
            .unwrap();
        assert_eq!(r200.status(), StatusCode::OK);
        assert_eq!(r200.headers().get(ACCEPT_RANGES).unwrap(), "bytes");
        let b200 = axum::body::to_bytes(r200.into_body(), 1024).await.unwrap();
        assert_eq!(b200, payload.as_slice());

        headers.insert(RANGE, HeaderValue::from_static("bytes=10-15"));
        let r206 = serve_file_with_range(
            &headers,
            &file_path,
            "application/octet-stream",
            Some(ContentDisposition::attachment("sample.bin")),
        )
        .await
        .unwrap();
        assert_eq!(r206.status(), StatusCode::PARTIAL_CONTENT);
        assert_eq!(
            r206.headers().get(CONTENT_RANGE).unwrap(),
            format!("bytes 10-15/{}", payload.len()).as_str()
        );
        let b206 = axum::body::to_bytes(r206.into_body(), 1024).await.unwrap();
        assert_eq!(b206, b"ABCDEF".as_slice());

        headers.insert(RANGE, HeaderValue::from_static("bytes=-4"));
        let r_suffix =
            serve_file_with_range(&headers, &file_path, "application/octet-stream", None)
                .await
                .unwrap();
        assert_eq!(r_suffix.status(), StatusCode::PARTIAL_CONTENT);
        let b_suffix = axum::body::to_bytes(r_suffix.into_body(), 1024)
            .await
            .unwrap();
        assert_eq!(b_suffix, b"WXYZ".as_slice());

        headers.insert(RANGE, HeaderValue::from_static("bytes=9999-"));
        let r416 = serve_file_with_range(&headers, &file_path, "application/octet-stream", None)
            .await
            .unwrap();
        assert_eq!(r416.status(), StatusCode::RANGE_NOT_SATISFIABLE);
    }
}
