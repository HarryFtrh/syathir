use syathir_core::{Result, SyathirError};

use super::encode_monochrome_png;

/// Supported 1D linear barcode symbologies.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BarcodeKind {
    /// Code 128B — supports all printable ASCII characters (SKUs, lot/batch numbers, invoices).
    Code128,
    /// EAN-13 — 12 or 13 numeric digits (retail and inventory product barcodes).
    Ean13,
}

/// Pure-Rust 1D barcode encoder producing SVG and binary PNG outputs.
#[derive(Debug, Clone)]
pub struct Barcode {
    kind: BarcodeKind,
    text: String,
    modules: Vec<bool>,
}

impl Barcode {
    /// Encode a Code 128B barcode from any printable ASCII string (`0x20..=0x7E`).
    pub fn code128(value: impl AsRef<str>) -> Result<Self> {
        let s = value.as_ref();
        if s.is_empty() || s.len() > 80 {
            return Err(SyathirError::Validation(
                "Code128 value must be between 1 and 80 printable ASCII characters".into(),
            ));
        }
        if !s.bytes().all(|b| (32..=126).contains(&b)) {
            return Err(SyathirError::Validation(
                "Code128B only supports printable ASCII characters (0x20..=0x7E)".into(),
            ));
        }

        let mut codes: Vec<usize> = Vec::with_capacity(s.len() + 3);
        codes.push(104); // Start Code B
        let mut checksum: usize = 104;
        for (idx, b) in s.bytes().enumerate() {
            let val = (b - 32) as usize;
            codes.push(val);
            checksum += val * (idx + 1);
        }
        codes.push(checksum % 103);

        let mut modules = Vec::with_capacity(codes.len() * 11 + 13);
        for code in codes {
            append_pattern(&mut modules, CODE128_PATTERNS[code]);
        }
        append_pattern(&mut modules, CODE128_STOP_PATTERN);

        Ok(Self {
            kind: BarcodeKind::Code128,
            text: s.to_string(),
            modules,
        })
    }

    /// Encode an EAN-13 barcode from 12 digits (auto-computes check digit) or 13 digits (validates check digit).
    pub fn ean13(value: impl AsRef<str>) -> Result<Self> {
        let s = value.as_ref().trim();
        if (s.len() != 12 && s.len() != 13) || !s.bytes().all(|b| b.is_ascii_digit()) {
            return Err(SyathirError::Validation(
                "EAN-13 requires 12 or 13 ASCII digits".into(),
            ));
        }
        let mut digits: Vec<usize> = s.bytes().map(|b| (b - b'0') as usize).collect();
        let expected_check = ean13_check_digit(&digits[..12]);
        if digits.len() == 12 {
            digits.push(expected_check);
        } else if digits[12] != expected_check {
            return Err(SyathirError::Validation(format!(
                "Invalid EAN-13 check digit: expected {expected_check}, got {}",
                digits[12]
            )));
        }

        let parity_mask = EAN13_PARITY[digits[0]];
        let mut modules = Vec::with_capacity(95);
        // Left guard: 101
        modules.extend_from_slice(&[true, false, true]);
        // Left 6 digits (indices 1..=6)
        for i in 0..6 {
            let d = digits[i + 1];
            let pat = if (parity_mask >> (5 - i)) & 1 == 1 {
                EAN13_G[d]
            } else {
                EAN13_L[d]
            };
            append_bits7(&mut modules, pat);
        }
        // Center guard: 01010
        modules.extend_from_slice(&[false, true, false, true, false]);
        // Right 6 digits (indices 7..=12)
        for &d in &digits[7..13] {
            append_bits7(&mut modules, EAN13_R[d]);
        }
        // Right guard: 101
        modules.extend_from_slice(&[true, false, true]);

        let canonical: String = digits.iter().map(|d| (b'0' + *d as u8) as char).collect();
        Ok(Self {
            kind: BarcodeKind::Ean13,
            text: canonical,
            modules,
        })
    }

    pub fn kind(&self) -> BarcodeKind {
        self.kind
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn modules(&self) -> &[bool] {
        &self.modules
    }

    /// Render the barcode as crisp SVG with optional human-readable text label beneath.
    pub fn to_svg(&self, bar_width_px: u32, height_px: u32, show_text: bool) -> String {
        let bw = bar_width_px.clamp(1, 16);
        let bh = height_px.clamp(16, 400);
        let quiet = bw * 10;
        let bars_w = (self.modules.len() as u32) * bw;
        let total_w = bars_w + quiet * 2;
        let text_h = if show_text { 18 } else { 0 };
        let total_h = bh + text_h + 8;

        let mut rects = String::new();
        for (idx, &dark) in self.modules.iter().enumerate() {
            if dark {
                let x = quiet + (idx as u32) * bw;
                rects.push_str(&format!(
                    r#"<rect x="{x}" y="4" width="{bw}" height="{bh}"/>"#
                ));
            }
        }

        let label = if show_text {
            let escaped = self
                .text
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
                .replace('"', "&quot;")
                .replace('\'', "&#39;");
            let cx = total_w / 2;
            let ty = bh + 18;
            format!(
                r##"<text x="{cx}" y="{ty}" text-anchor="middle" font-family="monospace" font-size="12" fill="#000000">{escaped}</text>"##
            )
        } else {
            String::new()
        };

        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total_w} {total_h}" width="{total_w}" height="{total_h}" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#ffffff"/><g fill="#000000">{rects}</g>{label}</svg>"##
        )
    }

    /// Render the barcode as a binary PNG (`image/png`).
    pub fn to_png(&self, bar_width_px: u32, height_px: u32) -> Vec<u8> {
        let bw = bar_width_px.clamp(1, 16);
        let bh = height_px.clamp(16, 400);
        let quiet_mods = 10u32;
        let total_w = (self.modules.len() as u32 + quiet_mods * 2) * bw;
        let pad_y = 4u32;
        let total_h = bh + pad_y * 2;
        encode_monochrome_png(total_w, total_h, |x, y| {
            if y < pad_y || y >= pad_y + bh {
                return false;
            }
            let mod_idx = x / bw;
            if mod_idx < quiet_mods {
                return false;
            }
            let idx = (mod_idx - quiet_mods) as usize;
            idx < self.modules.len() && self.modules[idx]
        })
    }
}

fn ean13_check_digit(first_12: &[usize]) -> usize {
    let sum: usize = first_12
        .iter()
        .enumerate()
        .map(|(i, &d)| if i % 2 == 0 { d } else { d * 3 })
        .sum();
    (10 - (sum % 10)) % 10
}

fn append_bits7(out: &mut Vec<bool>, bits: u8) {
    for i in (0..7).rev() {
        out.push(((bits >> i) & 1) != 0);
    }
}

fn append_pattern(out: &mut Vec<bool>, widths: &[u8]) {
    let mut dark = true;
    for &w in widths {
        for _ in 0..w {
            out.push(dark);
        }
        dark = !dark;
    }
}

// Parity mask for EAN-13 left 6 digits (0 = L-code, 1 = G-code).
const EAN13_PARITY: [u8; 10] = [
    0b000000, 0b001011, 0b001101, 0b001110, 0b010011, 0b011001, 0b011100, 0b010101, 0b010110,
    0b011010,
];
const EAN13_L: [u8; 10] = [
    0b0001101, 0b0011001, 0b0010011, 0b0111101, 0b0100011, 0b0110001, 0b0101111, 0b0111011,
    0b0110111, 0b0001011,
];
const EAN13_G: [u8; 10] = [
    0b0100111, 0b0110011, 0b0011011, 0b0100001, 0b0011101, 0b0111001, 0b0000101, 0b0010001,
    0b0001001, 0b0010111,
];
const EAN13_R: [u8; 10] = [
    0b1110010, 0b1100110, 0b1101100, 0b1000010, 0b1011100, 0b1001110, 0b1010000, 0b1000100,
    0b1001000, 0b1110100,
];

const CODE128_STOP_PATTERN: &[u8] = &[2, 3, 3, 1, 1, 1, 2];

// Standard Code 128 bar/space widths (values 0..=105).
const CODE128_PATTERNS: [&[u8]; 106] = [
    &[2, 1, 2, 2, 2, 2],
    &[2, 2, 2, 1, 2, 2],
    &[2, 2, 2, 2, 2, 1],
    &[1, 2, 1, 2, 2, 3],
    &[1, 2, 1, 3, 2, 2],
    &[1, 3, 1, 2, 2, 2],
    &[1, 2, 2, 2, 1, 3],
    &[1, 2, 2, 3, 1, 2],
    &[1, 3, 2, 2, 1, 2],
    &[2, 2, 1, 2, 1, 3],
    &[2, 2, 1, 3, 1, 2],
    &[2, 3, 1, 2, 1, 2],
    &[1, 1, 2, 2, 3, 2],
    &[1, 2, 2, 1, 3, 2],
    &[1, 2, 2, 2, 3, 1],
    &[1, 1, 3, 2, 2, 2],
    &[1, 2, 3, 1, 2, 2],
    &[1, 2, 3, 2, 2, 1],
    &[2, 2, 3, 2, 1, 1],
    &[2, 2, 1, 1, 3, 2],
    &[2, 2, 1, 2, 3, 1],
    &[2, 1, 3, 2, 1, 2],
    &[2, 2, 3, 1, 1, 2],
    &[3, 1, 2, 1, 3, 1],
    &[3, 1, 1, 2, 2, 2],
    &[3, 2, 1, 1, 2, 2],
    &[3, 2, 1, 2, 2, 1],
    &[3, 1, 2, 2, 1, 2],
    &[3, 2, 2, 1, 1, 2],
    &[3, 2, 2, 2, 1, 1],
    &[2, 1, 2, 1, 2, 3],
    &[2, 1, 2, 3, 2, 1],
    &[2, 3, 2, 1, 2, 1],
    &[1, 1, 1, 3, 2, 3],
    &[1, 3, 1, 1, 2, 3],
    &[1, 3, 1, 3, 2, 1],
    &[1, 1, 2, 3, 1, 3],
    &[1, 3, 2, 1, 1, 3],
    &[1, 3, 2, 3, 1, 1],
    &[2, 1, 1, 3, 1, 3],
    &[2, 3, 1, 1, 1, 3],
    &[2, 3, 1, 3, 1, 1],
    &[1, 1, 2, 1, 3, 3],
    &[1, 1, 2, 3, 3, 1],
    &[1, 3, 2, 1, 3, 1],
    &[1, 1, 3, 1, 2, 3],
    &[1, 1, 3, 3, 2, 1],
    &[1, 3, 3, 1, 2, 1],
    &[3, 1, 3, 1, 2, 1],
    &[2, 1, 1, 3, 3, 1],
    &[2, 3, 1, 1, 3, 1],
    &[2, 1, 3, 1, 1, 3],
    &[2, 1, 3, 3, 1, 1],
    &[2, 1, 3, 1, 3, 1],
    &[3, 1, 1, 1, 2, 3],
    &[3, 1, 1, 3, 2, 1],
    &[3, 3, 1, 1, 2, 1],
    &[3, 1, 2, 1, 1, 3],
    &[3, 1, 2, 3, 1, 1],
    &[3, 3, 2, 1, 1, 1],
    &[3, 1, 4, 1, 1, 1],
    &[2, 2, 1, 4, 1, 1],
    &[4, 3, 1, 1, 1, 1],
    &[1, 1, 1, 2, 2, 4],
    &[1, 1, 1, 4, 2, 2],
    &[1, 2, 1, 1, 2, 4],
    &[1, 2, 1, 4, 2, 1],
    &[1, 4, 1, 1, 2, 2],
    &[1, 4, 1, 2, 2, 1],
    &[1, 1, 2, 2, 1, 4],
    &[1, 1, 2, 4, 1, 2],
    &[1, 2, 2, 1, 1, 4],
    &[1, 2, 2, 4, 1, 1],
    &[1, 4, 2, 1, 1, 2],
    &[1, 4, 2, 2, 1, 1],
    &[2, 4, 1, 2, 1, 1],
    &[2, 2, 1, 1, 1, 4],
    &[4, 1, 3, 1, 1, 1],
    &[2, 4, 1, 1, 1, 2],
    &[1, 3, 4, 1, 1, 1],
    &[1, 1, 1, 2, 4, 2],
    &[1, 2, 1, 1, 4, 2],
    &[1, 2, 1, 2, 4, 1],
    &[1, 1, 4, 2, 1, 2],
    &[1, 2, 4, 1, 1, 2],
    &[1, 2, 4, 2, 1, 1],
    &[4, 1, 1, 2, 1, 2],
    &[4, 2, 1, 1, 1, 2],
    &[4, 2, 1, 2, 1, 1],
    &[2, 1, 2, 1, 4, 1],
    &[2, 1, 4, 1, 2, 1],
    &[4, 1, 2, 1, 2, 1],
    &[1, 1, 1, 1, 4, 3],
    &[1, 1, 1, 3, 4, 1],
    &[1, 3, 1, 1, 4, 1],
    &[1, 1, 4, 1, 1, 3],
    &[1, 1, 4, 3, 1, 1],
    &[4, 1, 1, 1, 1, 3],
    &[4, 1, 1, 3, 1, 1],
    &[1, 1, 3, 1, 4, 1],
    &[1, 1, 4, 1, 3, 1],
    &[3, 1, 1, 1, 4, 1],
    &[4, 1, 1, 1, 3, 1],
    &[2, 1, 1, 4, 1, 2],
    &[2, 1, 1, 2, 1, 4],
    &[2, 1, 1, 2, 3, 2],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code128_and_ean13_render_valid_svg_and_png() {
        let c128 = Barcode::code128("SKU-ITEM-2026").unwrap();
        assert_eq!(c128.kind(), BarcodeKind::Code128);
        assert_eq!(c128.modules().len(), (13 + 2) * 11 + 13);
        let svg = c128.to_svg(2, 60, true);
        assert!(svg.contains("SKU-ITEM-2026"));
        let png = c128.to_png(2, 60);
        assert_eq!(
            syathir_core::upload::detect_magic_bytes(&png),
            Some(syathir_core::upload::MagicKind::Png)
        );

        // EAN-13 auto-computes check digit for 12-digit EAN-13 prefix
        let ean = Barcode::ean13("899276111121").unwrap();
        assert_eq!(ean.text().len(), 13);
        assert_eq!(ean.modules().len(), 95);
        // Valid 13-digit round-trip succeeds; wrong check digit fails.
        assert!(Barcode::ean13(ean.text()).is_ok());
        let mut bad = ean.text().as_bytes().to_vec();
        bad[12] = if bad[12] == b'0' { b'1' } else { b'0' };
        assert!(Barcode::ean13(std::str::from_utf8(&bad).unwrap()).is_err());
    }

    #[test]
    fn code128_validation_and_svg_xss_escaping() {
        // Empty, >80 chars, control chars, and non-ASCII must be rejected
        assert!(Barcode::code128("").is_err());
        assert!(Barcode::code128("A".repeat(81)).is_err());
        assert!(Barcode::code128("A".repeat(80)).is_ok());
        assert!(Barcode::code128("SKU\n01").is_err());
        assert!(Barcode::code128("SKU\t01").is_err());
        assert!(Barcode::code128("SKU\x7F01").is_err());
        assert!(Barcode::code128("SKU-É-01").is_err());

        // SVG label must escape <, >, &, ", '
        let xss = Barcode::code128("<script>&\"'").unwrap();
        let svg = xss.to_svg(2, 40, true);
        assert!(svg.contains("&lt;script&gt;&amp;&quot;&#39;"));
        assert!(!svg.contains("<script>"));

        let svg_no_text = xss.to_svg(2, 40, false);
        assert!(!svg_no_text.contains("<text "));
    }

    #[test]
    fn ean13_rejects_invalid_length_and_non_digits() {
        for bad in [
            "",
            "12345",
            "12345678901",
            "12345678901234",
            "89927611112A",
            "899-276-1111",
        ] {
            let err = Barcode::ean13(bad).unwrap_err();
            assert!(
                matches!(err, SyathirError::Validation(_)),
                "expected Validation error for `{bad}`, got {err:?}"
            );
        }
    }
}
