use axum::http::header::{self, HeaderName};

pub fn escape_html(input: &str) -> String {
    syathir_core::escape_html(input)
}

pub(crate) fn extract_cookie_value(
    headers: &axum::http::HeaderMap,
    cookie_name: &str,
) -> Option<String> {
    for cookie_header in headers.get_all(header::COOKIE) {
        let Ok(cookie_str) = cookie_header.to_str() else {
            continue;
        };
        for pair in cookie_str.split(';') {
            let mut parts = pair.trim().splitn(2, '=');
            if let (Some(name), Some(val)) = (parts.next(), parts.next()) {
                if name.trim() == cookie_name {
                    let val = val.trim().trim_matches('"');
                    if !val.is_empty() {
                        return Some(val.to_string());
                    }
                }
            }
        }
    }
    None
}

pub(crate) fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ValidatedUpload {
    pub extension: &'static str,
    pub mime_type: &'static str,
}

pub fn validate_upload_bytes(
    orig_name: &str,
    bytes: &[u8],
) -> Result<ValidatedUpload, &'static str> {
    if bytes.is_empty() {
        return Err("Uploaded file is empty");
    }

    let ext = std::path::Path::new(orig_name)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .unwrap_or_default();

    let opts = syathir_core::upload::UploadScanOptions::default();

    let (canonical_ext, mime, expected_magic): (
        &'static str,
        &'static str,
        Option<syathir_core::upload::MagicKind>,
    ) =
        match ext.as_str() {
            "jpg" | "jpeg" => (
                "jpg",
                "image/jpeg",
                Some(syathir_core::upload::MagicKind::Jpeg),
            ),
            "png" => (
                "png",
                "image/png",
                Some(syathir_core::upload::MagicKind::Png),
            ),
            "webp" => (
                "webp",
                "image/webp",
                Some(syathir_core::upload::MagicKind::Webp),
            ),
            "pdf" => (
                "pdf",
                "application/pdf",
                Some(syathir_core::upload::MagicKind::Pdf),
            ),
            "xlsx" => (
                "xlsx",
                "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
                Some(syathir_core::upload::MagicKind::Zip),
            ),
            "docx" => (
                "docx",
                "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
                Some(syathir_core::upload::MagicKind::Zip),
            ),
            "pptx" => (
                "pptx",
                "application/vnd.openxmlformats-officedocument.presentationml.presentation",
                Some(syathir_core::upload::MagicKind::Zip),
            ),
            "csv" => ("csv", "text/csv; charset=utf-8", None),
            _ => return Err(
                "Unsupported file type. Allowed: jpg, jpeg, png, webp, pdf, xlsx, docx, pptx, csv",
            ),
        };

    if let Some(kind) = expected_magic {
        if syathir_core::upload::detect_magic_bytes(bytes) != Some(kind) {
            return Err("Invalid file signature for declared extension");
        }
        syathir_core::upload::validate_magic_structure(bytes, kind, Some(canonical_ext), opts)?;
    } else if std::str::from_utf8(bytes).is_err() {
        return Err("Invalid UTF-8 CSV file");
    }

    Ok(ValidatedUpload {
        extension: canonical_ext,
        mime_type: mime,
    })
}

pub fn safe_upload_headers(ext: &str) -> [(HeaderName, &'static str); 3] {
    let safe_mime = match ext.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "pdf" => "application/pdf",
        "csv" => "text/csv; charset=utf-8",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        _ => "application/octet-stream",
    };
    [
        (header::CONTENT_TYPE, safe_mime),
        (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        (header::CONTENT_SECURITY_POLICY, "sandbox"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn png_chunk(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        let c = syathir_core::crc32_ieee(&out[4..]);
        out.extend_from_slice(&c.to_be_bytes());
        out
    }

    fn minimal_png() -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&1u32.to_be_bytes());
        ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
        out.extend(png_chunk(b"IHDR", &ihdr));
        out.extend(png_chunk(b"IDAT", b"\x78\x9c\x63\x00\x00\x00\x02\x00\x01"));
        out.extend(png_chunk(b"IEND", b""));
        out
    }

    fn minimal_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut body = Vec::new();
        let mut cd = Vec::new();
        for &(name, data) in entries {
            let offset = body.len() as u32;
            body.extend_from_slice(
                b"PK\x03\x04\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
            );
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(&(data.len() as u32).to_le_bytes());
            body.extend_from_slice(&(name.len() as u16).to_le_bytes());
            body.extend_from_slice(&0u16.to_le_bytes());
            body.extend_from_slice(name.as_bytes());
            body.extend_from_slice(data);

            cd.extend_from_slice(
                b"PK\x01\x02\x14\x00\x14\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00\x00",
            );
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(data.len() as u32).to_le_bytes());
            cd.extend_from_slice(&(name.len() as u16).to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u16.to_le_bytes());
            cd.extend_from_slice(&0u32.to_le_bytes());
            cd.extend_from_slice(&offset.to_le_bytes());
            cd.extend_from_slice(name.as_bytes());
        }
        let cd_offset = body.len() as u32;
        let cd_size = cd.len() as u32;
        body.extend(cd);
        body.extend_from_slice(b"PK\x05\x06\x00\x00\x00\x00");
        body.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        body.extend_from_slice(&(entries.len() as u16).to_le_bytes());
        body.extend_from_slice(&cd_size.to_le_bytes());
        body.extend_from_slice(&cd_offset.to_le_bytes());
        body.extend_from_slice(&0u16.to_le_bytes());
        body
    }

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
        assert!(validate_upload_bytes("truncated.png", b"\x89PNG\r\n\x1a\n\x00").is_err());
        assert!(validate_upload_bytes("empty.png", b"").is_err());

        let png_bytes = minimal_png();
        let png = validate_upload_bytes("photo.PNG", &png_bytes).unwrap();
        assert_eq!(png.extension, "png");
        assert_eq!(png.mime_type, "image/png");

        let pdf = validate_upload_bytes("doc.pdf", b"%PDF-1.7\n1 0 obj<<>>endobj\n%%EOF").unwrap();
        assert_eq!(pdf.extension, "pdf");
        assert_eq!(pdf.mime_type, "application/pdf");

        assert!(validate_upload_bytes(
            "js.pdf",
            b"%PDF-1.7\n/OpenAction << /JS (alert(1)) >>\n%%EOF"
        )
        .is_err());
        assert!(validate_upload_bytes("raw.xlsx", b"PK\x03\x04arbitrary").is_err());

        let valid_xlsx = minimal_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("xl/workbook.xml", b"<workbook/>"),
        ]);
        let xlsx = validate_upload_bytes("sheet.xlsx", &valid_xlsx).unwrap();
        assert_eq!(xlsx.extension, "xlsx");

        let macro_xlsx = minimal_zip(&[
            ("[Content_Types].xml", b"<Types/>"),
            ("xl/vbaProject.bin", b"macro"),
        ]);
        assert!(validate_upload_bytes("macro.xlsx", &macro_xlsx).is_err());
    }

    #[test]
    fn test_safe_upload_headers_sandboxes_unknown_types() {
        let hdrs = safe_upload_headers("html");
        assert_eq!(hdrs[0].1, "application/octet-stream");
        assert_eq!(hdrs[1].1, "nosniff");
        assert_eq!(hdrs[2].1, "sandbox");
    }
}
