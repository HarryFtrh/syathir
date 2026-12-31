use super::*;

#[test]
fn pdf_document_generates_valid_pdf_1_4_with_tables_and_pagination() {
    let mut rows = Vec::new();
    for i in 1..=65 {
        rows.push(vec![
            format!("SKU-{i:04}"),
            format!("Widget Standard X (Box #{i}) \\ Batch"),
            format!("{i}"),
            format!("${}", i * 12_500),
        ]);
    }

    let qr = vec![
        vec![true, false, true],
        vec![false, true, false],
        vec![true, true, true],
    ];

    let pdf = PdfDocument::new("Sales Invoice #INV-2026-001")
        .page_size(PdfPageSize::A4)
        .title("Acme Corporation")
        .subtitle("Official Sales Invoice — Archive Copy")
        .key_values([
            ("Invoice Number", "INV-2026-001"),
            ("Customer", "Northside Trading Co (Branch #1)"),
        ])
        .divider()
        .heading("Line Items")
        .table(vec!["Code", "Product", "Qty", "Subtotal"], rows)
        .qr_matrix(qr, 60.0, Some("Scan to verify invoice".into()))
        .footer("Generated automatically by Syathir")
        .render();

    assert!(pdf.starts_with(b"%PDF-1.4\n"), "must start with %PDF-1.4");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.contains("xref\n"), "must contain xref table");
    assert!(text.contains("trailer\n"), "must contain trailer");
    assert!(text.trim_end().ends_with("%%EOF"), "must end with %%EOF");
    // 65 rows on A4 must paginate into at least 2 pages.
    assert!(text.contains("Page 1 / 2") || text.contains("Page 2 / "));
    // Special PDF string characters must be escaped (even across wrapped table lines).
    assert!(text.contains("\\(Box #1\\)"));
    assert!(text.contains("\\\\ Batch"));
    assert!(text.contains("\\(Branch #1\\)"));
    // Verify upload magic-byte detector recognizes it as a valid PDF.
    assert_eq!(
        syathir_core::upload::detect_magic_bytes(&pdf),
        Some(syathir_core::upload::MagicKind::Pdf)
    );
}

#[test]
fn pdf_response_sanitizes_filename_and_sets_security_headers() {
    let resp = pdf_response("../../evil\r\ninvoice", b"%PDF-1.4\n%%EOF".to_vec());
    assert_eq!(resp.status(), StatusCode::OK);
    assert_eq!(
        resp.headers().get(header::CONTENT_TYPE).unwrap(),
        "application/pdf"
    );
    assert_eq!(
        resp.headers().get(header::X_CONTENT_TYPE_OPTIONS).unwrap(),
        "nosniff"
    );
    let disp = resp
        .headers()
        .get(header::CONTENT_DISPOSITION)
        .unwrap()
        .to_str()
        .unwrap();
    assert!(!disp.contains('\r') && !disp.contains('\n') && !disp.contains('/'));
    assert!(disp.ends_with(".pdf\""));
}

#[test]
fn pdf_document_embeds_jpeg_and_rgba_png_logos_as_xobjects() {
    // Minimal valid 2x2 JPEG header with SOF0 marker (width=2, height=2, 3 components RGB)
    let fake_jpeg = vec![
        0xFF, 0xD8, // SOI
        0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x02, 0x00, 0x02, 0x03, 0x01, 0x11, 0x00, 0x02, 0x11,
        0x01, 0x03, 0x11, 0x01, // SOF0
        0xFF, 0xD9, // EOI
    ];
    // 2x2 RGBA logo with partial transparency (triggers /SMask)
    let rgba = vec![
        255, 0, 0, 255, 0, 255, 0, 128, //
        0, 0, 255, 255, 255, 255, 0, 64,
    ];

    let pdf = PdfDocument::new("Invoice With Logo")
        .image_jpeg(fake_jpeg, 80.0, Some("Company Logo (JPEG)".into()))
        .unwrap()
        .image_rgba(2, 2, &rgba, 48.0, Some("Draft Watermark (RGBA)".into()))
        .unwrap()
        .title("Invoice #001")
        .render();

    assert!(pdf.starts_with(b"%PDF-1.4\n"));
    let text = String::from_utf8_lossy(&pdf);
    assert!(
        text.contains("/XObject << /Im0 "),
        "must declare XObject resources"
    );
    assert!(text.contains("/Im0 Do"), "must draw JPEG XObject");
    assert!(text.contains("/Im1 Do"), "must draw RGBA XObject");
    assert!(
        text.contains("/Filter /DCTDecode"),
        "JPEG must use DCTDecode"
    );
    assert!(
        text.contains("/Filter /FlateDecode"),
        "RGBA must use FlateDecode"
    );
    assert!(text.contains("/SMask "), "transparent RGBA must emit SMask");
    assert!(text.trim_end().ends_with("%%EOF"));

    // Invalid JPEG must fail validation cleanly.
    assert!(PdfDocument::new("Bad")
        .image_jpeg(b"not-a-jpeg".to_vec(), 50.0, None)
        .is_err());
}

fn encode_test_png(width: u32, height: u32, color_type: u8, pixels: &[u8]) -> Vec<u8> {
    let bpp: usize = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => panic!("unsupported test color_type"),
    };
    let row_len = (width as usize) * bpp;
    assert_eq!(pixels.len(), row_len * (height as usize));

    let mut scanlines = Vec::with_capacity((row_len + 1) * (height as usize));
    for y in 0..height as usize {
        scanlines.push(0u8); // filter type None
        scanlines.extend_from_slice(&pixels[y * row_len..(y + 1) * row_len]);
    }

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&scanlines).unwrap();
    let compressed = enc.finish().unwrap();

    let push_chunk = |out: &mut Vec<u8>, ctype: &[u8; 4], data: &[u8]| {
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());
        out.extend_from_slice(ctype);
        out.extend_from_slice(data);
        out.extend_from_slice(&0u32.to_be_bytes());
    };

    let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(color_type);
    ihdr.push(0); // compression
    ihdr.push(0); // filter
    ihdr.push(0); // interlace
    push_chunk(&mut out, b"IHDR", &ihdr);
    push_chunk(&mut out, b"IDAT", &compressed);
    push_chunk(&mut out, b"IEND", &[]);
    out
}

#[test]
fn pdf_image_png_supports_grayscale_rgb_rgba_and_rejects_corrupt_png() {
    let gray_png = encode_test_png(2, 2, 0, &[0, 85, 170, 255]);
    let pdf_gray = PdfDocument::new("Gray PNG")
        .image_png(&gray_png, 64.0, Some("Grayscale".into()))
        .unwrap()
        .render();
    let gray_text = String::from_utf8_lossy(&pdf_gray);
    assert!(gray_text.contains("/Filter /FlateDecode"));
    assert!(gray_text.contains("/Im0 Do"));
    assert!(
        !gray_text.contains("/SMask "),
        "opaque grayscale PNG should not emit SMask"
    );

    let rgb_png = encode_test_png(2, 1, 2, &[255, 0, 0, 0, 128, 255]);
    let pdf_rgb = PdfDocument::new("RGB PNG")
        .image_png(&rgb_png, 64.0, None)
        .unwrap()
        .render();
    let rgb_text = String::from_utf8_lossy(&pdf_rgb);
    assert!(rgb_text.contains("/ColorSpace /DeviceRGB"));
    assert!(rgb_text.contains("/Filter /FlateDecode"));
    assert!(
        !rgb_text.contains("/SMask "),
        "opaque RGB PNG should not emit SMask"
    );

    let rgba_png = encode_test_png(2, 1, 6, &[255, 0, 0, 255, 0, 255, 0, 120]);
    let pdf_rgba = PdfDocument::new("RGBA PNG")
        .image_png(&rgba_png, 64.0, Some("Alpha".into()))
        .unwrap()
        .render();
    let rgba_text = String::from_utf8_lossy(&pdf_rgba);
    assert!(rgba_text.contains("/Filter /FlateDecode"));
    assert!(
        rgba_text.contains("/SMask "),
        "transparent RGBA PNG must emit SMask"
    );
    assert!(
        rgba_text.contains("/ColorSpace /DeviceGray"),
        "SMask must be DeviceGray"
    );

    // Invalid / corrupt PNGs must be rejected cleanly.
    assert!(PdfDocument::new("BadSig")
        .image_png(b"not-a-png-file-at-all-0123456789012345", 40.0, None)
        .is_err());

    // Corrupt IDAT payload
    let mut corrupt_idat = b"\x89PNG\r\n\x1a\n".to_vec();
    let ihdr = [0, 0, 0, 2, 0, 0, 0, 2, 8, 2, 0, 0, 0];
    corrupt_idat.extend_from_slice(&13u32.to_be_bytes());
    corrupt_idat.extend_from_slice(b"IHDR");
    corrupt_idat.extend_from_slice(&ihdr);
    corrupt_idat.extend_from_slice(&0u32.to_be_bytes());
    corrupt_idat.extend_from_slice(&4u32.to_be_bytes());
    corrupt_idat.extend_from_slice(b"IDAT");
    corrupt_idat.extend_from_slice(b"XXXX");
    corrupt_idat.extend_from_slice(&0u32.to_be_bytes());
    corrupt_idat.extend_from_slice(&0u32.to_be_bytes());
    corrupt_idat.extend_from_slice(b"IEND");
    corrupt_idat.extend_from_slice(&0u32.to_be_bytes());
    assert!(PdfDocument::new("CorruptIDAT")
        .image_png(&corrupt_idat, 40.0, None)
        .is_err());
}

#[test]
fn pdf_image_jpeg_supports_grayscale_cmyk_and_rejects_missing_sof() {
    let make_jpeg = |comps: u8| -> Vec<u8> {
        let seg_len = 8u16 + 3 * (comps as u16);
        let mut out = vec![0xFF, 0xD8, 0xFF, 0xC0];
        out.extend_from_slice(&seg_len.to_be_bytes());
        out.push(8); // precision
        out.extend_from_slice(&4u16.to_be_bytes()); // height
        out.extend_from_slice(&6u16.to_be_bytes()); // width
        out.push(comps);
        for i in 1..=comps {
            out.extend_from_slice(&[i, 0x11, 0x00]);
        }
        out.extend_from_slice(&[0xFF, 0xD9]);
        out
    };

    let pdf_gray = PdfDocument::new("Gray JPEG")
        .image_jpeg(make_jpeg(1), 60.0, None)
        .unwrap()
        .render();
    let gray_text = String::from_utf8_lossy(&pdf_gray);
    assert!(gray_text.contains("/ColorSpace /DeviceGray"));
    assert!(gray_text.contains("/Filter /DCTDecode"));

    let pdf_cmyk = PdfDocument::new("CMYK JPEG")
        .image_jpeg(make_jpeg(4), 60.0, None)
        .unwrap()
        .render();
    let cmyk_text = String::from_utf8_lossy(&pdf_cmyk);
    assert!(cmyk_text.contains("/ColorSpace /DeviceCMYK"));
    assert!(cmyk_text.contains("/Filter /DCTDecode"));

    // Valid SOI + APP0 + EOI without any SOF marker must be rejected.
    let no_sof = vec![
        0xFF, 0xD8, // SOI
        0xFF, 0xE0, 0x00, 0x10, // APP0 length 16
        b'J', b'F', b'I', b'F', 0x00, 0x01, 0x01, 0x00, 0x00, 0x01, 0x00, 0x01, 0x00, 0x00, 0xFF,
        0xD9, // EOI
    ];
    let err = PdfDocument::new("NoSOF")
        .image_jpeg(no_sof, 60.0, None)
        .unwrap_err();
    assert!(matches!(err, SyathirError::Validation(_)));
}

#[test]
fn pdf_page_sizes_spacer_and_multiline_paragraph_render_correctly() {
    let cases = [
        (PdfPageSize::A4, (595.28, 841.89)),
        (PdfPageSize::A5, (419.53, 595.28)),
        (PdfPageSize::Letter, (612.0, 792.0)),
        (PdfPageSize::Thermal80mm, (226.77, 841.89)),
        (
            PdfPageSize::Custom {
                width_pt: 300.0,
                height_pt: 420.0,
            },
            (300.0, 420.0),
        ),
        (
            PdfPageSize::Custom {
                width_pt: 10.0,
                height_pt: 20.0,
            },
            (72.0, 72.0),
        ),
    ];

    for (size, (expected_w, expected_h)) in cases {
        assert_eq!(size.dimensions_pt(), (expected_w, expected_h));
        let pdf = PdfDocument::new("Page Size Check")
            .page_size(size)
            .paragraph("Line 1\nLine 2\nLine 3")
            .spacer(24.0)
            .paragraph("Done")
            .render();
        let text = String::from_utf8_lossy(&pdf);
        let expected_box = format!("/MediaBox [0 0 {expected_w:.2} {expected_h:.2}]");
        assert!(text.contains(&expected_box), "missing {expected_box}");
        assert!(text.contains("(Line 1) Tj"));
        assert!(text.contains("(Line 2) Tj"));
        assert!(text.contains("(Line 3) Tj"));
        assert!(text.contains("(Done) Tj"));
    }
}

#[cfg(feature = "client")]
#[tokio::test]
async fn gotenberg_renderer_rejects_empty_and_non_http_base_urls() {
    for bad_url in [
        "",
        "   ",
        "ftp://gotenberg:3000",
        "file:///etc/passwd",
        "gotenberg:3000",
    ] {
        let renderer = GotenbergPdfRenderer::new(bad_url);
        let err = renderer.render_html("<h1>Invoice</h1>").await.unwrap_err();
        assert!(
            matches!(err, SyathirError::Config(_)),
            "expected Config error for `{bad_url}`, got {err:?}"
        );
    }
}
