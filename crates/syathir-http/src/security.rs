//! Reusable OWASP / Cloudflare-grade application security primitives:
//! - [`escape_html`] for safe HTML output encoding (anti-XSS)
//! - [`validate_upload_bytes`] & [`safe_upload_headers`] for allowlist + magic-byte upload validation and sandboxed static serving
//! - [`LoginThrottle`] for sliding-window brute-force login protection

use axum::http::header::{self, HeaderName};
use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Escapes HTML special characters (`&`, `<`, `>`, `"`, `'`) to prevent XSS when rendering HTML strings.
pub fn escape_html(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    for ch in input.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#x27;"),
            _ => out.push(ch),
        }
    }
    out
}

/// Result of validating an uploaded file's extension and magic bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedUpload {
    pub extension: &'static str,
    pub mime_type: &'static str,
}

/// Validates an uploaded file against a strict extension allowlist and magic-byte signatures.
/// Blocks Stored XSS vectors (`.html`, `.svg`, `.js`, etc.) and spoofed/polyglot files.
pub fn validate_upload_bytes(orig_name: &str, bytes: &[u8]) -> Result<ValidatedUpload, &'static str> {
    if bytes.is_empty() {
        return Err("Uploaded file is empty");
    }

    let ext = std::path::Path::new(orig_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "jpg" | "jpeg" => {
            if bytes.len() >= 3 && bytes[0] == 0xFF && bytes[1] == 0xD8 && bytes[2] == 0xFF {
                Ok(ValidatedUpload {
                    extension: "jpg",
                    mime_type: "image/jpeg",
                })
            } else {
                Err("Invalid JPEG file signature")
            }
        }
        "png" => {
            if bytes.len() >= 8 && &bytes[..8] == b"\x89PNG\r\n\x1a\n" {
                Ok(ValidatedUpload {
                    extension: "png",
                    mime_type: "image/png",
                })
            } else {
                Err("Invalid PNG file signature")
            }
        }
        "webp" => {
            if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
                Ok(ValidatedUpload {
                    extension: "webp",
                    mime_type: "image/webp",
                })
            } else {
                Err("Invalid WebP file signature")
            }
        }
        "pdf" => {
            if bytes.len() >= 4 && &bytes[..4] == b"%PDF" {
                Ok(ValidatedUpload {
                    extension: "pdf",
                    mime_type: "application/pdf",
                })
            } else {
                Err("Invalid PDF file signature")
            }
        }
        "xlsx" => {
            if bytes.len() >= 4 && &bytes[..4] == b"PK\x03\x04" {
                Ok(ValidatedUpload {
                    extension: "xlsx",
                    mime_type: "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                })
            } else {
                Err("Invalid XLSX file signature")
            }
        }
        "csv" => {
            if std::str::from_utf8(bytes).is_ok() {
                Ok(ValidatedUpload {
                    extension: "csv",
                    mime_type: "text/csv; charset=utf-8",
                })
            } else {
                Err("Invalid UTF-8 CSV file")
            }
        }
        _ => Err("Unsupported file type. Allowed: jpg, jpeg, png, webp, pdf, xlsx, csv"),
    }
}

/// Returns hardened response headers for serving user-uploaded files safely:
/// forces a safe MIME type (never `text/html`, `image/svg+xml`, or JS), `nosniff`, and `CSP: sandbox`.
pub fn safe_upload_headers(ext: &str) -> [(HeaderName, &'static str); 3] {
    let safe_mime = match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "csv" => "text/csv; charset=utf-8",
        _ => "application/octet-stream",
    };
    [
        (header::CONTENT_TYPE, safe_mime),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "sandbox"),
    ]
}

/// Sliding-window in-memory brute-force throttle keyed by identifier (e.g. email or IP).
#[derive(Debug)]
pub struct LoginThrottle {
    max_failures: usize,
    window: Duration,
    failures: Mutex<HashMap<String, Vec<Instant>>>,
}

impl LoginThrottle {
    /// Creates a new throttle that blocks after `max_failures` failed attempts within `window`.
    pub fn new(max_failures: usize, window: Duration) -> Self {
        Self {
            max_failures,
            window,
            failures: Mutex::new(HashMap::new()),
        }
    }

    fn normalize(key: &str) -> String {
        key.trim().to_ascii_lowercase()
    }

    /// Returns `true` if `key` has reached or exceeded the allowed failure count in the window.
    pub fn is_throttled(&self, key: &str) -> bool {
        let k = Self::normalize(key);
        let mut guard = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let entry = guard.entry(k).or_default();
        entry.retain(|t| now.duration_since(*t) < self.window);
        entry.len() >= self.max_failures
    }

    /// Records a failed authentication attempt for `key`.
    pub fn record_failure(&self, key: &str) {
        let k = Self::normalize(key);
        let mut guard = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let entry = guard.entry(k).or_default();
        entry.retain(|t| now.duration_since(*t) < self.window);
        entry.push(now);
    }

    /// Clears recorded failures for `key` (call on successful authentication).
    pub fn clear(&self, key: &str) {
        let k = Self::normalize(key);
        let mut guard = self.failures.lock().unwrap_or_else(|e| e.into_inner());
        guard.remove(&k);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_escape_html_prevents_xss() {
        let raw = r#"<script>alert("x" & 'y')</script>"#;
        assert_eq!(
            escape_html(raw),
            "&lt;script&gt;alert(&quot;x&quot; &amp; &#x27;y&#x27;)&lt;/script&gt;"
        );
    }

    #[test]
    fn test_validate_upload_bytes_allowlist_and_magic() {
        assert!(validate_upload_bytes("evil.html", b"<script>1</script>").is_err());
        assert!(validate_upload_bytes("evil.svg", b"<svg onload=alert(1)>").is_err());
        assert!(validate_upload_bytes("evil.js", b"alert(1)").is_err());
        assert!(validate_upload_bytes("spoof.png", b"not-a-png").is_err());
        assert!(validate_upload_bytes("empty.png", b"").is_err());

        let png = validate_upload_bytes("photo.PNG", b"\x89PNG\r\n\x1a\n\x00").unwrap();
        assert_eq!(png.extension, "png");
        assert_eq!(png.mime_type, "image/png");

        let pdf = validate_upload_bytes("doc.pdf", b"%PDF-1.7").unwrap();
        assert_eq!(pdf.extension, "pdf");
        assert_eq!(pdf.mime_type, "application/pdf");
    }

    #[test]
    fn test_safe_upload_headers_sandboxes_unknown_types() {
        let hdrs = safe_upload_headers("html");
        assert_eq!(hdrs[0].1, "application/octet-stream");
        assert_eq!(hdrs[1].1, "nosniff");
        assert_eq!(hdrs[2].1, "sandbox");
    }

    #[test]
    fn test_login_throttle_blocks_after_limit() {
        let throttle = LoginThrottle::new(3, Duration::from_secs(60));
        assert!(!throttle.is_throttled("User@Example.com"));
        throttle.record_failure("user@example.com");
        throttle.record_failure("USER@EXAMPLE.COM");
        assert!(!throttle.is_throttled("user@example.com"));
        throttle.record_failure("user@example.com");
        assert!(throttle.is_throttled("user@example.com"));
        throttle.clear("user@example.com");
        assert!(!throttle.is_throttled("user@example.com"));
    }
}
