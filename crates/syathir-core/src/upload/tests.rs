use super::*;

fn build_png(width: u32, height: u32) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    push_png_chunk(&mut out, *b"IHDR", &ihdr);
    push_png_chunk(
        &mut out,
        *b"IDAT",
        &[0x78, 0x9C, 0x03, 0x00, 0x00, 0x00, 0x00, 0x01],
    );
    push_png_chunk(&mut out, *b"IEND", &[]);
    out
}

fn push_png_chunk(out: &mut Vec<u8>, chunk_type: [u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    let crc_start = out.len();
    out.extend_from_slice(&chunk_type);
    out.extend_from_slice(data);
    let crc = crate::crc32_ieee(&out[crc_start..]);
    out.extend_from_slice(&crc.to_be_bytes());
}

fn build_jpeg(width: u16, height: u16, trailing: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    // SOI
    out.extend_from_slice(&[0xFF, 0xD8]);
    // SOF0 (length = 11)
    out.extend_from_slice(&[0xFF, 0xC0, 0x00, 0x0B, 0x08]);
    out.extend_from_slice(&height.to_be_bytes());
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&[0x01, 0x01, 0x11, 0x00]);
    // SOS + dummy entropy data + EOI
    out.extend_from_slice(&[0xFF, 0xDA, 0x00, 0x08, 0x01, 0x01, 0x00, 0x00, 0x3F, 0x00]);
    out.extend_from_slice(&[0x00, 0x01, 0x02]);
    out.extend_from_slice(&[0xFF, 0xD9]);
    out.extend_from_slice(trailing);
    out
}

fn build_gif(width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(14);
    out.extend_from_slice(b"GIF89a");
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&[0x00, 0x00, 0x00, 0x3B]);
    out
}

fn build_webp_vp8(width: u16, height: u16) -> Vec<u8> {
    let mut payload = vec![0x00, 0x00, 0x00, 0x9D, 0x01, 0x2A];
    payload.extend_from_slice(&width.to_le_bytes());
    payload.extend_from_slice(&height.to_le_bytes());
    let riff_size = (4 + 8 + payload.len()) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8 ");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn build_webp_vp8x(width: u32, height: u32) -> Vec<u8> {
    let w_minus_1 = width.saturating_sub(1);
    let h_minus_1 = height.saturating_sub(1);
    let payload = vec![
        0x00,
        0x00,
        0x00,
        0x00,
        (w_minus_1 & 0xFF) as u8,
        ((w_minus_1 >> 8) & 0xFF) as u8,
        ((w_minus_1 >> 16) & 0xFF) as u8,
        (h_minus_1 & 0xFF) as u8,
        ((h_minus_1 >> 8) & 0xFF) as u8,
        ((h_minus_1 >> 16) & 0xFF) as u8,
    ];
    let riff_size = (4 + 8 + payload.len()) as u32;
    let mut out = Vec::new();
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&riff_size.to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend_from_slice(b"VP8X");
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn build_bmp(width: i32, height: i32) -> Vec<u8> {
    let mut out = vec![0u8; 54];
    out[0..2].copy_from_slice(b"BM");
    out[2..6].copy_from_slice(&54u32.to_le_bytes());
    out[14..18].copy_from_slice(&40u32.to_le_bytes());
    out[18..22].copy_from_slice(&width.to_le_bytes());
    out[22..26].copy_from_slice(&height.to_le_bytes());
    out
}

struct ZipSpec<'a> {
    name: &'a str,
    method: u16,
    comp_data: &'a [u8],
    uncomp_size: u32,
}

fn build_zip(entries: &[ZipSpec<'_>]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut cd = Vec::new();

    for entry in entries {
        let local_off = out.len() as u32;
        let name_bytes = entry.name.as_bytes();
        let comp_size = entry.comp_data.len() as u32;

        // Local File Header (30 bytes + name + data)
        out.extend_from_slice(b"PK\x03\x04");
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u16.to_le_bytes()); // flags
        out.extend_from_slice(&entry.method.to_le_bytes());
        out.extend_from_slice(&[0u8; 8]); // time, date, crc32
        out.extend_from_slice(&comp_size.to_le_bytes());
        out.extend_from_slice(&entry.uncomp_size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(entry.comp_data);

        // Central Directory Header (46 bytes + name)
        cd.extend_from_slice(b"PK\x01\x02");
        cd.extend_from_slice(&20u16.to_le_bytes()); // version made by
        cd.extend_from_slice(&20u16.to_le_bytes()); // version needed
        cd.extend_from_slice(&0u16.to_le_bytes()); // flags
        cd.extend_from_slice(&entry.method.to_le_bytes());
        cd.extend_from_slice(&[0u8; 8]); // time, date, crc32
        cd.extend_from_slice(&comp_size.to_le_bytes());
        cd.extend_from_slice(&entry.uncomp_size.to_le_bytes());
        cd.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        cd.extend_from_slice(&0u16.to_le_bytes()); // extra len
        cd.extend_from_slice(&0u16.to_le_bytes()); // comment len
        cd.extend_from_slice(&0u16.to_le_bytes()); // disk start
        cd.extend_from_slice(&0u16.to_le_bytes()); // internal attrs
        cd.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        cd.extend_from_slice(&local_off.to_le_bytes());
        cd.extend_from_slice(name_bytes);
    }

    let cd_offset = out.len() as u32;
    let cd_size = cd.len() as u32;
    out.extend_from_slice(&cd);

    // End of Central Directory (22 bytes)
    let count = entries.len() as u16;
    out.extend_from_slice(b"PK\x05\x06");
    out.extend_from_slice(&0u16.to_le_bytes()); // disk no
    out.extend_from_slice(&0u16.to_le_bytes()); // cd disk
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment len
    out
}

#[test]
fn detect_magic_bytes_positive_all_seven_formats() {
    assert_eq!(
        detect_magic_bytes(b"RIFF\x10\x00\x00\x00WEBPextra"),
        Some(MagicKind::Webp)
    );
    assert_eq!(
        detect_magic_bytes(&[0xFF, 0xD8, 0xFF, 0xE0]),
        Some(MagicKind::Jpeg)
    );
    assert_eq!(
        detect_magic_bytes(b"\x89PNG\r\n\x1a\nrest"),
        Some(MagicKind::Png)
    );
    assert_eq!(detect_magic_bytes(b"GIF87a..."), Some(MagicKind::Gif));
    assert_eq!(detect_magic_bytes(b"GIF89a..."), Some(MagicKind::Gif));
    assert_eq!(detect_magic_bytes(b"BM\x36\x00"), Some(MagicKind::Bmp));
    assert_eq!(detect_magic_bytes(b"%PDF-1.7"), Some(MagicKind::Pdf));
    assert_eq!(
        detect_magic_bytes(b"PK\x03\x04\x14\x00"),
        Some(MagicKind::Zip)
    );
}

#[test]
fn detect_magic_bytes_negative_empty_and_truncated() {
    assert_eq!(detect_magic_bytes(&[]), None);
    assert_eq!(detect_magic_bytes(b"hello world"), None);
    // Truncated WebP / non-WEBP RIFF
    assert_eq!(detect_magic_bytes(b"RIFF\x00\x00\x00\x00WEB"), None);
    assert_eq!(detect_magic_bytes(b"RIFF\x00\x00\x00\x00WAVE"), None);
    // Truncated JPEG
    assert_eq!(detect_magic_bytes(&[0xFF, 0xD8]), None);
    assert_eq!(detect_magic_bytes(&[0xFF, 0xD8, 0x00]), None);
    // Truncated PNG
    assert_eq!(detect_magic_bytes(b"\x89PNG\r\n\x1a"), None);
    // Truncated / invalid GIF
    assert_eq!(detect_magic_bytes(b"GIF89"), None);
    assert_eq!(detect_magic_bytes(b"GIF90a"), None);
    // Truncated BMP
    assert_eq!(detect_magic_bytes(b"B"), None);
    // Truncated PDF
    assert_eq!(detect_magic_bytes(b"%PDF"), None);
    // Truncated ZIP
    assert_eq!(detect_magic_bytes(b"PK\x03"), None);
    assert_eq!(detect_magic_bytes(b"PK\x05\x06"), None);
}

#[test]
fn validate_pdf_valid_and_missing_eof_tail() {
    let opts = UploadScanOptions::default();
    let valid_pdf = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n";
    assert!(validate_magic_structure(valid_pdf, MagicKind::Pdf, None, opts).is_ok());

    let missing_eof = b"%PDF-1.7\n1 0 obj\n<< /Type /Catalog >>\nendobj\n";
    assert!(validate_magic_structure(missing_eof, MagicKind::Pdf, None, opts).is_err());

    // %%EOF outside pdf_eof_tail_bytes window should also fail
    let mut far_eof = b"%PDF-1.7\n%%EOF\n".to_vec();
    far_eof.extend(std::iter::repeat_n(
        b' ',
        DEFAULT_UPLOAD_PDF_EOF_TAIL_BYTES + 16,
    ));
    assert!(validate_magic_structure(&far_eof, MagicKind::Pdf, None, opts).is_err());
}

#[test]
fn validate_pdf_active_content_rejected_by_default_and_allowed_when_enabled() {
    let strict = UploadScanOptions::default();
    let permissive = UploadScanOptions {
        allow_pdf_active_content: true,
        ..UploadScanOptions::default()
    };

    let payloads: &[&[u8]] = &[
        b"%PDF-1.7\n1 0 obj << /JavaScript (app.alert(1)) >> endobj\n%%EOF",
        b"%PDF-1.7\n1 0 obj << /JS (app.alert(1)) >> endobj\n%%EOF",
        b"%PDF-1.7\n1 0 obj << /OpenAction 2 0 R >> endobj\n%%EOF",
        b"%PDF-1.7\n1 0 obj << /Launch << /F (cmd.exe) >> >> endobj\n%%EOF",
        b"%PDF-1.7\n1 0 obj << /EmbeddedFile << >> >> endobj\n%%EOF",
        b"%PDF-1.7\n1 0 obj << /#4A#53 (alert) >> endobj\n%%EOF",
    ];

    for pdf in payloads {
        assert!(
            validate_magic_structure(pdf, MagicKind::Pdf, None, strict).is_err(),
            "expected active PDF payload to be rejected by default: {:?}",
            String::from_utf8_lossy(pdf)
        );
        assert!(
            validate_magic_structure(pdf, MagicKind::Pdf, None, permissive).is_ok(),
            "expected active PDF payload to be allowed when allow_pdf_active_content=true"
        );
    }
}

#[test]
fn validate_jpeg_trailing_bytes_polyglot_guard() {
    let opts = UploadScanOptions::default();

    let clean = build_jpeg(32, 32, &[]);
    assert!(validate_magic_structure(&clean, MagicKind::Jpeg, None, opts).is_ok());

    let at_limit = build_jpeg(32, 32, &[0x41; DEFAULT_UPLOAD_MAX_JPEG_TRAILING_BYTES]);
    assert!(validate_magic_structure(&at_limit, MagicKind::Jpeg, None, opts).is_ok());

    let over_limit = build_jpeg(32, 32, &[0x41; DEFAULT_UPLOAD_MAX_JPEG_TRAILING_BYTES + 1]);
    let err = validate_magic_structure(&over_limit, MagicKind::Jpeg, None, opts).unwrap_err();
    assert!(err.contains("trailing payload"), "unexpected error: {err}");
}

#[test]
fn validate_zip_bomb_ratio_and_uncompressed_bytes() {
    let valid = build_zip(&[ZipSpec {
        name: "hello.txt",
        method: 0,
        comp_data: b"hello world",
        uncomp_size: 11,
    }]);
    assert!(
        validate_magic_structure(&valid, MagicKind::Zip, None, UploadScanOptions::default())
            .is_ok()
    );

    // Compression ratio > DEFAULT_UPLOAD_MAX_ZIP_COMPRESSION_RATIO (100)
    let ratio_bomb = build_zip(&[ZipSpec {
        name: "bomb.txt",
        method: 8,
        comp_data: &[0u8; 10],
        uncomp_size: 2_000, // ratio 200 > 100
    }]);
    let err = validate_magic_structure(
        &ratio_bomb,
        MagicKind::Zip,
        None,
        UploadScanOptions::default(),
    )
    .unwrap_err();
    assert!(err.contains("ratio"), "unexpected error: {err}");

    // Total uncompressed bytes exceeding max_zip_uncompressed_bytes (within ratio limit)
    let tight_bytes = UploadScanOptions {
        max_zip_uncompressed_bytes: 1_000,
        ..UploadScanOptions::default()
    };
    let size_bomb = build_zip(&[ZipSpec {
        name: "big.txt",
        method: 8,
        comp_data: &[0u8; 500],
        uncomp_size: 1_500, // ratio 3 <= 100, but 1500 > 1000
    }]);
    let err = validate_magic_structure(&size_bomb, MagicKind::Zip, None, tight_bytes).unwrap_err();
    assert!(err.contains("uncompressed"), "unexpected error: {err}");
}

#[test]
fn validate_zip_max_entries_path_traversal_and_office_macros() {
    // max_zip_entries
    let three_entries = build_zip(&[
        ZipSpec {
            name: "a.txt",
            method: 0,
            comp_data: b"a",
            uncomp_size: 1,
        },
        ZipSpec {
            name: "b.txt",
            method: 0,
            comp_data: b"b",
            uncomp_size: 1,
        },
        ZipSpec {
            name: "c.txt",
            method: 0,
            comp_data: b"c",
            uncomp_size: 1,
        },
    ]);
    let max_two = UploadScanOptions {
        max_zip_entries: 2,
        ..UploadScanOptions::default()
    };
    assert!(validate_magic_structure(&three_entries, MagicKind::Zip, None, max_two).is_err());

    // Path traversal (../)
    let traversal = build_zip(&[ZipSpec {
        name: "../escape.txt",
        method: 0,
        comp_data: b"x",
        uncomp_size: 1,
    }]);
    let err = validate_magic_structure(
        &traversal,
        MagicKind::Zip,
        None,
        UploadScanOptions::default(),
    )
    .unwrap_err();
    assert!(err.contains("path traversal"), "unexpected error: {err}");

    // Office VBA macro (vbaProject.bin)
    let macro_xlsx = build_zip(&[
        ZipSpec {
            name: "[Content_Types].xml",
            method: 0,
            comp_data: b"<Types/>",
            uncomp_size: 8,
        },
        ZipSpec {
            name: "xl/vbaProject.bin",
            method: 0,
            comp_data: b"macro-bytes",
            uncomp_size: 11,
        },
    ]);
    let strict = UploadScanOptions {
        allow_office_macros: false,
        ..UploadScanOptions::default()
    };
    let err =
        validate_magic_structure(&macro_xlsx, MagicKind::Zip, Some("xlsx"), strict).unwrap_err();
    assert!(err.contains("vbaProject.bin"), "unexpected error: {err}");

    let allow_macros = UploadScanOptions {
        allow_office_macros: true,
        ..UploadScanOptions::default()
    };
    assert!(
        validate_magic_structure(&macro_xlsx, MagicKind::Zip, Some("xlsx"), allow_macros).is_ok()
    );
}

#[test]
fn validate_image_dimensions_zero_and_oversized() {
    let opts = UploadScanOptions {
        max_image_width: 1_000,
        max_image_height: 1_000,
        ..UploadScanOptions::default()
    };

    // PNG
    assert!(validate_magic_structure(&build_png(64, 64), MagicKind::Png, None, opts).is_ok());
    assert!(validate_magic_structure(&build_png(0, 0), MagicKind::Png, None, opts).is_err());
    assert!(validate_magic_structure(&build_png(1_001, 64), MagicKind::Png, None, opts).is_err());
    assert!(validate_magic_structure(&build_png(64, 1_001), MagicKind::Png, None, opts).is_err());

    // GIF
    assert!(validate_magic_structure(&build_gif(64, 64), MagicKind::Gif, None, opts).is_ok());
    assert!(validate_magic_structure(&build_gif(0, 0), MagicKind::Gif, None, opts).is_err());
    assert!(validate_magic_structure(&build_gif(1_001, 64), MagicKind::Gif, None, opts).is_err());
    assert!(validate_magic_structure(&build_gif(64, 1_001), MagicKind::Gif, None, opts).is_err());

    // WebP (VP8 & VP8X)
    assert!(validate_magic_structure(&build_webp_vp8(64, 64), MagicKind::Webp, None, opts).is_ok());
    assert!(validate_magic_structure(&build_webp_vp8(0, 0), MagicKind::Webp, None, opts).is_err());
    assert!(
        validate_magic_structure(&build_webp_vp8(1_001, 64), MagicKind::Webp, None, opts).is_err()
    );
    assert!(validate_magic_structure(
        &build_webp_vp8x(DEFAULT_UPLOAD_MAX_IMAGE_WIDTH + 1, 64),
        MagicKind::Webp,
        None,
        UploadScanOptions::default(),
    )
    .is_err());

    // BMP
    assert!(validate_magic_structure(&build_bmp(64, 64), MagicKind::Bmp, None, opts).is_ok());
    assert!(validate_magic_structure(&build_bmp(0, 0), MagicKind::Bmp, None, opts).is_err());
    assert!(validate_magic_structure(&build_bmp(1_001, 64), MagicKind::Bmp, None, opts).is_err());
    assert!(validate_magic_structure(&build_bmp(64, 1_001), MagicKind::Bmp, None, opts).is_err());
}
