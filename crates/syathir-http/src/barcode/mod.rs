pub mod code128;
pub mod qr;

use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};
use flate2::write::ZlibEncoder;
use flate2::Compression;
use std::io::Write;

pub use code128::{Barcode, BarcodeKind};
pub use qr::{EcLevel, QrCode};

/// Return an Axum HTTP response serving `image/svg+xml`.
pub fn svg_response(svg: String) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/svg+xml; charset=utf-8"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        svg,
    )
        .into_response()
}

/// Return an Axum HTTP response serving binary `image/png`.
pub fn png_response(png: Vec<u8>) -> Response {
    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, "image/png"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        png,
    )
        .into_response()
}

/// Encode a monochrome (black/white) pixel grid as a valid 8-bit Grayscale PNG.
pub(crate) fn encode_monochrome_png(width: u32, height: u32, is_dark: impl Fn(u32, u32) -> bool) -> Vec<u8> {
    let mut raw = Vec::with_capacity(((width as usize) + 1) * (height as usize));
    for y in 0..height {
        raw.push(0u8); // PNG filter type 0 (None)
        for x in 0..width {
            raw.push(if is_dark(x, y) { 0x00 } else { 0xFF });
        }
    }

    let mut enc = ZlibEncoder::new(Vec::new(), Compression::default());
    let _ = enc.write_all(&raw);
    let idat = enc.finish().unwrap_or_default();

    let mut png = Vec::with_capacity(idat.len() + 64);
    png.extend_from_slice(b"\x89PNG\r\n\x1a\n");

    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend_from_slice(&width.to_be_bytes());
    ihdr.extend_from_slice(&height.to_be_bytes());
    ihdr.push(8); // bit depth = 8
    ihdr.push(0); // color type = 0 (grayscale)
    ihdr.push(0); // compression = deflate
    ihdr.push(0); // filter = standard
    ihdr.push(0); // interlace = none
    write_png_chunk(&mut png, b"IHDR", &ihdr);
    write_png_chunk(&mut png, b"IDAT", &idat);
    write_png_chunk(&mut png, b"IEND", &[]);
    png
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xFFFF_FFFF, chunk_type);
    crc = crc32_update(crc, data);
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn crc32_update(mut crc: u32, bytes: &[u8]) -> u32 {
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            if (crc & 1) != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}
