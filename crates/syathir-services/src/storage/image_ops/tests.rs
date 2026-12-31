use super::codec::paeth_predictor;
use super::*;

fn solid_rgba(w: u32, h: u32, rgba: [u8; 4]) -> ImageEditor {
    let mut pixels = Vec::with_capacity((w * h * 4) as usize);
    for _ in 0..(w * h) {
        pixels.extend_from_slice(&rgba);
    }
    ImageEditor::from_rgba(w, h, pixels).unwrap()
}

#[test]
fn image_editor_png_and_bmp_round_trip_resize_thumbnail_crop_and_watermark() {
    // 80x40 red image -> PNG -> decode -> thumbnail 20x20 -> watermark 4x4 blue at BottomRight.
    let red = solid_rgba(80, 40, [220, 20, 20, 255]);
    let png = red.encode_png().unwrap();
    assert_eq!(detect_magic_bytes(&png), Some(MagicKind::Png));

    let decoded = ImageEditor::from_bytes(&png).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (80, 40));

    // resize_fit(40, 40) preserves 2:1 aspect ratio -> 40x20.
    let fitted = decoded.clone().resize_fit(40, 40).unwrap();
    assert_eq!((fitted.width(), fitted.height()), (40, 20));

    // thumbnail(20, 20) produces exact 20x20 square.
    let thumb = decoded.clone().thumbnail(20, 20).unwrap();
    assert_eq!((thumb.width(), thumb.height()), (20, 20));

    // watermark alpha blend at BottomRight with 50% opacity should shift bottom-right pixel toward blue.
    let wm = solid_rgba(4, 4, [0, 0, 255, 255]);
    let stamped = thumb.watermark(&wm, WatermarkPosition::BottomRight, 1, 0.5);
    let corner = stamped.pixel_at(17, 17);
    assert!(
        corner[2] > 100 && corner[0] < 150,
        "watermark must alpha-blend blue onto red, got {corner:?}"
    );

    // grayscale + rotate_90 + BMP round-trip
    let gray = stamped.grayscale().rotate_90();
    let bmp = gray.encode_bmp().unwrap();
    assert_eq!(detect_magic_bytes(&bmp), Some(MagicKind::Bmp));
    let bmp_back = ImageEditor::from_bytes(&bmp).unwrap();
    assert_eq!((bmp_back.width(), bmp_back.height()), (20, 20));
}

#[test]
fn image_editor_rejects_out_of_bounds_crop_and_oversized_resize() {
    let img = solid_rgba(10, 10, [10, 20, 30, 255]);
    assert!(img.clone().crop(8, 8, 5, 5).is_err());
    assert!(img.clone().crop(0, 0, 0, 5).is_err());
    // Exceeding default max_image_width (10_000) must fail closed.
    assert!(img.resize(50_000, 50_000).is_err());
}

#[test]
fn image_editor_decodes_real_jpeg_and_creates_png_thumbnail() {
    // Minimal valid 1x1 baseline RGB JPEG (SOI + APP0 + DQT + SOF0 + DHT + SOS + EOI).
    const MINIMAL_1X1_JPEG: &[u8] = &[
        0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10, 0x4A, 0x46, 0x49, 0x46, 0x00, 0x01, 0x01, 0x01, 0x00,
        0x48, 0x00, 0x48, 0x00, 0x00, 0xFF, 0xDB, 0x00, 0x43, 0x00, 0x03, 0x02, 0x02, 0x03, 0x02,
        0x02, 0x03, 0x03, 0x03, 0x03, 0x04, 0x03, 0x03, 0x04, 0x05, 0x08, 0x05, 0x05, 0x04, 0x04,
        0x05, 0x0A, 0x07, 0x07, 0x06, 0x08, 0x0C, 0x0A, 0x0C, 0x0C, 0x0B, 0x0A, 0x0B, 0x0B, 0x0D,
        0x0E, 0x12, 0x10, 0x0D, 0x0E, 0x11, 0x0E, 0x0B, 0x0B, 0x10, 0x16, 0x10, 0x11, 0x13, 0x14,
        0x15, 0x15, 0x15, 0x0C, 0x0F, 0x17, 0x18, 0x16, 0x14, 0x18, 0x12, 0x14, 0x15, 0x14, 0xFF,
        0xDB, 0x00, 0x43, 0x01, 0x03, 0x04, 0x04, 0x05, 0x04, 0x05, 0x09, 0x05, 0x05, 0x09, 0x14,
        0x0D, 0x0B, 0x0D, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14,
        0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0x14, 0xFF, 0xC0, 0x00, 0x11, 0x08, 0x00, 0x01,
        0x00, 0x01, 0x03, 0x01, 0x11, 0x00, 0x02, 0x11, 0x01, 0x03, 0x11, 0x01, 0xFF, 0xC4, 0x00,
        0x14, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x09, 0xFF, 0xC4, 0x00, 0x14, 0x10, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xC4, 0x00, 0x14,
        0x01, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0xFF, 0xC4, 0x00, 0x14, 0x11, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0xFF, 0xDA, 0x00, 0x0C, 0x03,
        0x01, 0x00, 0x02, 0x11, 0x03, 0x11, 0x00, 0x3F, 0x00, 0xBF, 0x00, 0xFF, 0xD9,
    ];

    assert_eq!(detect_magic_bytes(MINIMAL_1X1_JPEG), Some(MagicKind::Jpeg));
    let img = ImageEditor::from_bytes(MINIMAL_1X1_JPEG).unwrap();
    assert_eq!((img.width(), img.height()), (1, 1));
    assert_eq!(img.rgba_pixels().len(), 4);

    let resized = img.thumbnail(16, 16).unwrap();
    assert_eq!((resized.width(), resized.height()), (16, 16));
    let png = resized.encode_png().unwrap();
    assert_eq!(detect_magic_bytes(&png), Some(MagicKind::Png));
}

fn build_png(width: u32, height: u32, color_type: u8, rows: &[Vec<u8>], filters: &[u8]) -> Vec<u8> {
    let bpp: usize = match color_type {
        0 => 1,
        2 => 3,
        4 => 2,
        6 => 4,
        _ => panic!("unsupported test color type"),
    };
    let row_bytes = (width as usize) * bpp;
    assert_eq!(rows.len(), height as usize);
    assert_eq!(filters.len(), height as usize);

    let mut raw = Vec::with_capacity((row_bytes + 1) * (height as usize));
    let zero_row = vec![0u8; row_bytes];
    for y in 0..height as usize {
        let filter = filters[y];
        let curr = &rows[y];
        let prev = if y == 0 { &zero_row } else { &rows[y - 1] };
        raw.push(filter);
        for i in 0..row_bytes {
            let a = if i >= bpp { curr[i - bpp] } else { 0 };
            let b = prev[i];
            let c = if i >= bpp { prev[i - bpp] } else { 0 };
            let encoded = match filter {
                0 => curr[i],
                1 => curr[i].wrapping_sub(a),
                2 => curr[i].wrapping_sub(b),
                3 => curr[i].wrapping_sub(((a as u16 + b as u16) / 2) as u8),
                4 => curr[i].wrapping_sub(paeth_predictor(a, b, c)),
                other => panic!("unexpected filter {other}"),
            };
            raw.push(encoded);
        }
    }

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    enc.write_all(&raw).unwrap();
    let idat = enc.finish().unwrap();

    let mut png = Vec::new();
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth
    ihdr.push(color_type);
    ihdr.push(0); // deflate
    ihdr.push(0); // filter
    ihdr.push(0); // non-interlaced
    write_png_chunk(&mut png, *b"IHDR", &ihdr);
    write_png_chunk(&mut png, *b"IDAT", &idat);
    write_png_chunk(&mut png, *b"IEND", &[]);
    png
}

fn build_bmp(width: i32, height: i32, bpp: u16, pixel_rows_in_file_order: &[Vec<u8>]) -> Vec<u8> {
    let bytes_per_px = (bpp / 8) as usize;
    let row_stride = ((width as usize) * bytes_per_px).div_ceil(4) * 4;
    let pixel_bytes = row_stride * pixel_rows_in_file_order.len();
    let file_size = 54 + pixel_bytes;

    let mut out = Vec::with_capacity(file_size);
    out.extend_from_slice(b"BM");
    out.extend_from_slice(&(file_size as u32).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&54u32.to_le_bytes());
    // BITMAPINFOHEADER
    out.extend_from_slice(&40u32.to_le_bytes());
    out.extend_from_slice(&width.to_le_bytes());
    out.extend_from_slice(&height.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&bpp.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    out.extend_from_slice(&(pixel_bytes as u32).to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&2835i32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());

    for row in pixel_rows_in_file_order {
        out.extend_from_slice(row);
        let pad = row_stride - row.len();
        out.extend(std::iter::repeat_n(0u8, pad));
    }
    out
}

#[test]
fn flip_and_rotate_90_exact_pixel_coordinates_on_asymmetric_2x3() {
    // 2x3 image:
    // y=0: [A, B]
    // y=1: [C, D]
    // y=2: [E, F]
    let a = [10, 20, 30, 255];
    let b = [40, 50, 60, 254];
    let c = [70, 80, 90, 253];
    let d = [100, 110, 120, 252];
    let e = [130, 140, 150, 251];
    let f = [160, 170, 180, 250];
    let mut pixels = Vec::with_capacity(2 * 3 * 4);
    for px in [a, b, c, d, e, f] {
        pixels.extend_from_slice(&px);
    }
    let img = ImageEditor::from_rgba(2, 3, pixels).unwrap();

    // flip_horizontal ->
    // y=0: [B, A]
    // y=1: [D, C]
    // y=2: [F, E]
    let fh = img.clone().flip_horizontal();
    assert_eq!((fh.width(), fh.height()), (2, 3));
    assert_eq!(fh.pixel_at(0, 0), b);
    assert_eq!(fh.pixel_at(1, 0), a);
    assert_eq!(fh.pixel_at(0, 1), d);
    assert_eq!(fh.pixel_at(1, 1), c);
    assert_eq!(fh.pixel_at(0, 2), f);
    assert_eq!(fh.pixel_at(1, 2), e);

    // flip_vertical ->
    // y=0: [E, F]
    // y=1: [C, D]
    // y=2: [A, B]
    let fv = img.clone().flip_vertical();
    assert_eq!((fv.width(), fv.height()), (2, 3));
    assert_eq!(fv.pixel_at(0, 0), e);
    assert_eq!(fv.pixel_at(1, 0), f);
    assert_eq!(fv.pixel_at(0, 1), c);
    assert_eq!(fv.pixel_at(1, 1), d);
    assert_eq!(fv.pixel_at(0, 2), a);
    assert_eq!(fv.pixel_at(1, 2), b);

    // rotate_90 (clockwise) -> 3x2:
    // y=0: [E, C, A]
    // y=1: [F, D, B]
    let rot = img.rotate_90();
    assert_eq!((rot.width(), rot.height()), (3, 2));
    assert_eq!(rot.pixel_at(0, 0), e);
    assert_eq!(rot.pixel_at(1, 0), c);
    assert_eq!(rot.pixel_at(2, 0), a);
    assert_eq!(rot.pixel_at(0, 1), f);
    assert_eq!(rot.pixel_at(1, 1), d);
    assert_eq!(rot.pixel_at(2, 1), b);
}

#[test]
fn png_decode_supports_all_scanline_filters_and_color_types() {
    // 3x5 RGBA image exercising filters 0 (None), 1 (Sub), 2 (Up), 3 (Average), 4 (Paeth).
    let rgba_rows: Vec<Vec<u8>> = vec![
        vec![10, 250, 100, 255, 200, 5, 180, 128, 30, 90, 240, 64],
        vec![240, 15, 200, 200, 50, 220, 10, 255, 170, 140, 80, 192],
        vec![5, 100, 250, 128, 255, 0, 127, 255, 88, 177, 44, 210],
        vec![123, 234, 45, 255, 67, 89, 210, 100, 250, 12, 34, 56],
        vec![200, 199, 198, 255, 1, 2, 3, 254, 150, 75, 225, 180],
    ];
    let png_all_filters = build_png(3, 5, 6, &rgba_rows, &[0, 1, 2, 3, 4]);
    let decoded = ImageEditor::from_bytes(&png_all_filters).unwrap();
    assert_eq!((decoded.width(), decoded.height()), (3, 5));
    for (y, row) in rgba_rows.iter().enumerate() {
        for x in 0..3 {
            let expected = [row[x * 4], row[x * 4 + 1], row[x * 4 + 2], row[x * 4 + 3]];
            assert_eq!(
                decoded.pixel_at(x as u32, y as u32),
                expected,
                "RGBA mismatch at ({x},{y})"
            );
        }
    }

    // Color type 0: Grayscale (1 bpp) with Sub & Paeth filters.
    let gray_rows = vec![vec![10, 120, 250], vec![200, 40, 95]];
    let png_gray = build_png(3, 2, 0, &gray_rows, &[1, 4]);
    let dec_gray = ImageEditor::from_bytes(&png_gray).unwrap();
    assert_eq!((dec_gray.width(), dec_gray.height()), (3, 2));
    for (y, row) in gray_rows.iter().enumerate() {
        for (x, &g) in row.iter().enumerate() {
            assert_eq!(dec_gray.pixel_at(x as u32, y as u32), [g, g, g, 255]);
        }
    }

    // Color type 2: RGB (3 bpp) with Up & Average filters.
    let rgb_rows = vec![
        vec![12, 34, 56, 200, 100, 50],
        vec![255, 0, 128, 10, 240, 77],
    ];
    let png_rgb = build_png(2, 2, 2, &rgb_rows, &[2, 3]);
    let dec_rgb = ImageEditor::from_bytes(&png_rgb).unwrap();
    assert_eq!((dec_rgb.width(), dec_rgb.height()), (2, 2));
    assert_eq!(dec_rgb.pixel_at(0, 0), [12, 34, 56, 255]);
    assert_eq!(dec_rgb.pixel_at(1, 0), [200, 100, 50, 255]);
    assert_eq!(dec_rgb.pixel_at(0, 1), [255, 0, 128, 255]);
    assert_eq!(dec_rgb.pixel_at(1, 1), [10, 240, 77, 255]);

    // Color type 4: Grayscale+Alpha (2 bpp) with Paeth & Sub filters.
    let ga_rows = vec![vec![50, 128, 220, 255], vec![15, 0, 180, 90]];
    let png_ga = build_png(2, 2, 4, &ga_rows, &[4, 1]);
    let dec_ga = ImageEditor::from_bytes(&png_ga).unwrap();
    assert_eq!((dec_ga.width(), dec_ga.height()), (2, 2));
    assert_eq!(dec_ga.pixel_at(0, 0), [50, 50, 50, 128]);
    assert_eq!(dec_ga.pixel_at(1, 0), [220, 220, 220, 255]);
    assert_eq!(dec_ga.pixel_at(0, 1), [15, 15, 15, 0]);
    assert_eq!(dec_ga.pixel_at(1, 1), [180, 180, 180, 90]);
}

#[test]
fn bmp_decode_supports_24bit_and_top_down_and_rejects_corrupt_or_truncated_images() {
    // 24-bit bottom-up 3x2 BMP (row byte width = 9, padded to 12 bytes per row).
    // File order: row 0 in file is bottom row (y=1), row 1 in file is top row (y=0).
    // Pixels stored as BGR.
    let bottom_row_bgr = vec![
        10, 20, 30, // (0,1) -> RGB [30, 20, 10]
        40, 50, 60, // (1,1) -> RGB [60, 50, 40]
        70, 80, 90, // (2,1) -> RGB [90, 80, 70]
    ];
    let top_row_bgr = vec![
        100, 110, 120, // (0,0) -> RGB [120, 110, 100]
        130, 140, 150, // (1,0) -> RGB [150, 140, 130]
        160, 170, 180, // (2,0) -> RGB [180, 170, 160]
    ];
    let bmp24 = build_bmp(3, 2, 24, &[bottom_row_bgr, top_row_bgr]);
    let dec24 = ImageEditor::from_bytes(&bmp24).unwrap();
    assert_eq!((dec24.width(), dec24.height()), (3, 2));
    assert_eq!(dec24.pixel_at(0, 0), [120, 110, 100, 255]);
    assert_eq!(dec24.pixel_at(1, 0), [150, 140, 130, 255]);
    assert_eq!(dec24.pixel_at(2, 0), [180, 170, 160, 255]);
    assert_eq!(dec24.pixel_at(0, 1), [30, 20, 10, 255]);
    assert_eq!(dec24.pixel_at(1, 1), [60, 50, 40, 255]);
    assert_eq!(dec24.pixel_at(2, 1), [90, 80, 70, 255]);

    // Top-down 2x2 32-bit BMP (height = -2): file row 0 is y=0, file row 1 is y=1.
    let td_row0 = vec![1, 2, 3, 250, 4, 5, 6, 200]; // BGRA
    let td_row1 = vec![7, 8, 9, 150, 10, 11, 12, 100];
    let bmp_top_down = build_bmp(2, -2, 32, &[td_row0, td_row1]);
    let dec_td = ImageEditor::from_bytes(&bmp_top_down).unwrap();
    assert_eq!((dec_td.width(), dec_td.height()), (2, 2));
    assert_eq!(dec_td.pixel_at(0, 0), [3, 2, 1, 250]);
    assert_eq!(dec_td.pixel_at(1, 0), [6, 5, 4, 200]);
    assert_eq!(dec_td.pixel_at(0, 1), [9, 8, 7, 150]);
    assert_eq!(dec_td.pixel_at(1, 1), [12, 11, 10, 100]);

    // Corrupt / truncated JPEG rejection.
    assert!(ImageEditor::from_bytes(&[0xFF, 0xD8, 0xFF, 0xE0, 0x00, 0x10]).is_err());
    assert!(ImageEditor::from_bytes(&[0xFF, 0xD8, 0xFF, 0xDA, 0x00, 0x02, 0xFF, 0xD9]).is_err());

    // Corrupt / truncated PNG rejection.
    let valid_png = solid_rgba(2, 2, [1, 2, 3, 255]).encode_png().unwrap();
    assert!(ImageEditor::from_bytes(&valid_png[..20]).is_err());
    let mut corrupt_png = Vec::new();
    corrupt_png.extend_from_slice(b"\x89PNG\r\n\x1a\n");
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&2u32.to_be_bytes());
    ihdr.extend_from_slice(&2u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
    write_png_chunk(&mut corrupt_png, *b"IHDR", &ihdr);
    write_png_chunk(&mut corrupt_png, *b"IDAT", b"not-valid-zlib-data");
    write_png_chunk(&mut corrupt_png, *b"IEND", &[]);
    assert!(ImageEditor::from_bytes(&corrupt_png).is_err());

    // Corrupt / truncated BMP rejection.
    assert!(ImageEditor::from_bytes(&bmp24[..54]).is_err());
    let mut bad_bpp_bmp = bmp24.clone();
    bad_bpp_bmp[28..30].copy_from_slice(&16u16.to_le_bytes());
    assert!(ImageEditor::from_bytes(&bad_bpp_bmp).is_err());

    // Unrecognized format rejection.
    assert!(ImageEditor::from_bytes(b"plain text is not an image").is_err());
}

#[test]
fn watermark_all_positions_and_opacity_extremes() {
    let base_color = [100, 100, 100, 255];
    let wm_color = [255, 0, 0, 255];
    let base = solid_rgba(10, 10, base_color);
    let wm = solid_rgba(2, 2, wm_color);

    // opacity = 0.0 must be a complete no-op.
    let noop = base
        .clone()
        .watermark(&wm, WatermarkPosition::Center, 1, 0.0);
    assert_eq!(noop.rgba_pixels(), base.rgba_pixels());

    // All 5 positions with opacity = 1.0 (full overwrite) and margin_px = 1.
    let cases: [(WatermarkPosition, (u32, u32)); 5] = [
        (WatermarkPosition::TopLeft, (1, 1)),
        (WatermarkPosition::TopRight, (7, 1)),
        (WatermarkPosition::BottomLeft, (1, 7)),
        (WatermarkPosition::BottomRight, (7, 7)),
        (WatermarkPosition::Center, (4, 4)),
    ];

    for (pos, (ox, oy)) in cases {
        let stamped = base.clone().watermark(&wm, pos, 1, 1.0);
        for y in 0..10 {
            for x in 0..10 {
                let inside = x >= ox && x < ox + 2 && y >= oy && y < oy + 2;
                let expected = if inside { wm_color } else { base_color };
                assert_eq!(
                    stamped.pixel_at(x, y),
                    expected,
                    "WatermarkPosition::{pos:?} mismatch at ({x},{y})"
                );
            }
        }
    }
}
