use base64::engine::general_purpose::STANDARD;
use base64::Engine;
use syathir_core::{Result, SyathirError};

use super::encode_monochrome_png;

/// ISO/IEC 18004 QR Code Error Correction Level.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EcLevel {
    /// ~7% recovery capacity (highest data density, great for long structured payment payloads).
    L,
    /// ~15% recovery capacity (recommended default).
    M,
    /// ~25% recovery capacity.
    Q,
    /// ~30% recovery capacity (best for printed labels / slight damage).
    H,
}

impl EcLevel {
    fn format_bits(self) -> u16 {
        match self {
            Self::L => 0b01,
            Self::M => 0b00,
            Self::Q => 0b11,
            Self::H => 0b10,
        }
    }

    fn index(self) -> usize {
        match self {
            Self::L => 0,
            Self::M => 1,
            Self::Q => 2,
            Self::H => 3,
        }
    }
}

/// Version parameters: `(total_data_codewords, ec_codewords_per_block, num_blocks_g1, data_cw_g1, num_blocks_g2, data_cw_g2)`.
type VersionSpec = (usize, usize, usize, usize, usize, usize);

// ISO/IEC 18004 Table 9 for Versions 1..=15, indexed by [version - 1][ec_level.index()].
const VERSION_SPECS: [[VersionSpec; 4]; 15] = [
    // V1 (21x21)
    [
        (19, 7, 1, 19, 0, 0),
        (16, 10, 1, 16, 0, 0),
        (13, 13, 1, 13, 0, 0),
        (9, 17, 1, 9, 0, 0),
    ],
    // V2 (25x25)
    [
        (34, 10, 1, 34, 0, 0),
        (28, 16, 1, 28, 0, 0),
        (22, 22, 1, 22, 0, 0),
        (16, 28, 1, 16, 0, 0),
    ],
    // V3 (29x29)
    [
        (55, 15, 1, 55, 0, 0),
        (44, 26, 1, 44, 0, 0),
        (34, 18, 2, 17, 0, 0),
        (26, 22, 2, 13, 0, 0),
    ],
    // V4 (33x33)
    [
        (80, 20, 1, 80, 0, 0),
        (64, 18, 2, 32, 0, 0),
        (48, 26, 2, 24, 0, 0),
        (36, 16, 4, 9, 0, 0),
    ],
    // V5 (37x37)
    [
        (108, 26, 1, 108, 0, 0),
        (86, 24, 2, 43, 0, 0),
        (62, 18, 2, 15, 2, 16),
        (46, 22, 2, 11, 2, 12),
    ],
    // V6 (41x41)
    [
        (136, 18, 2, 68, 0, 0),
        (108, 16, 4, 27, 0, 0),
        (76, 24, 4, 19, 0, 0),
        (60, 28, 4, 15, 0, 0),
    ],
    // V7 (45x45)
    [
        (156, 20, 2, 78, 0, 0),
        (124, 18, 4, 31, 0, 0),
        (88, 18, 2, 14, 4, 15),
        (66, 26, 4, 13, 1, 14),
    ],
    // V8 (49x49)
    [
        (194, 24, 2, 97, 0, 0),
        (154, 22, 2, 38, 2, 39),
        (110, 22, 4, 18, 2, 19),
        (86, 26, 4, 14, 2, 15),
    ],
    // V9 (53x53)
    [
        (232, 30, 2, 116, 0, 0),
        (182, 22, 3, 36, 2, 37),
        (132, 20, 4, 16, 4, 17),
        (100, 24, 4, 12, 4, 13),
    ],
    // V10 (57x57)
    [
        (274, 18, 2, 68, 2, 69),
        (216, 26, 4, 43, 1, 44),
        (154, 24, 6, 19, 2, 20),
        (122, 28, 6, 15, 2, 16),
    ],
    // V11 (61x61)
    [
        (324, 20, 4, 81, 0, 0),
        (254, 30, 1, 50, 4, 51),
        (180, 28, 4, 22, 4, 23),
        (140, 24, 3, 12, 8, 13),
    ],
    // V12 (65x65)
    [
        (370, 24, 2, 92, 2, 93),
        (290, 22, 6, 36, 2, 37),
        (206, 26, 4, 20, 6, 21),
        (158, 28, 7, 14, 4, 15),
    ],
    // V13 (69x69)
    [
        (428, 26, 4, 107, 0, 0),
        (334, 22, 8, 37, 1, 38),
        (244, 24, 8, 20, 4, 21),
        (180, 22, 12, 11, 4, 12),
    ],
    // V14 (73x73)
    [
        (461, 30, 3, 115, 1, 116),
        (365, 24, 4, 40, 5, 41),
        (261, 20, 11, 16, 5, 17),
        (197, 24, 11, 12, 5, 13),
    ],
    // V15 (77x77)
    [
        (523, 22, 5, 87, 1, 88),
        (415, 24, 5, 41, 5, 42),
        (295, 30, 5, 24, 7, 25),
        (223, 24, 11, 12, 7, 13),
    ],
];

const ALIGNMENT_CENTERS: [&[usize]; 15] = [
    &[],
    &[6, 18],
    &[6, 22],
    &[6, 26],
    &[6, 30],
    &[6, 34],
    &[6, 22, 38],
    &[6, 24, 42],
    &[6, 26, 46],
    &[6, 28, 50],
    &[6, 30, 54],
    &[6, 32, 58],
    &[6, 34, 62],
    &[6, 26, 46, 66],
    &[6, 26, 48, 70],
];

/// Pure-Rust ISO/IEC 18004 QR Code encoder (Byte mode, Versions 1..=15, EC levels L/M/Q/H).
#[derive(Debug, Clone)]
pub struct QrCode {
    version: usize,
    size: usize,
    modules: Vec<Vec<bool>>,
}

impl QrCode {
    /// Encode `data` using Error Correction Level `M` (~15% recovery).
    pub fn new(data: impl AsRef<[u8]>) -> Result<Self> {
        Self::with_ec_level(data, EcLevel::M)
    }

    /// Encode `data` with an explicit [`EcLevel`] (`L`, `M`, `Q`, or `H`).
    pub fn with_ec_level(data: impl AsRef<[u8]>, ec: EcLevel) -> Result<Self> {
        let bytes = data.as_ref();
        if bytes.is_empty() {
            return Err(SyathirError::Validation(
                "QR code payload must not be empty".into(),
            ));
        }

        // Select smallest version 1..=15 whose byte-mode capacity fits `bytes`.
        let mut chosen_version = None;
        for ver in 1..=15usize {
            let (total_data_cw, _, _, _, _, _) = VERSION_SPECS[ver - 1][ec.index()];
            let count_bits = if ver <= 9 { 8 } else { 16 };
            let total_bits = 4 + count_bits + bytes.len() * 8;
            if total_bits <= total_data_cw * 8 {
                chosen_version = Some(ver);
                break;
            }
        }
        let version = chosen_version.ok_or_else(|| {
            SyathirError::Validation(format!(
                "QR code payload ({} bytes) exceeds Version 15 capacity for EC level {:?}",
                bytes.len(),
                ec
            ))
        })?;

        let spec = VERSION_SPECS[version - 1][ec.index()];
        let data_codewords = encode_byte_mode(bytes, version, spec.0);
        let interleaved = interleave_with_ecc(&data_codewords, spec);

        let size = version * 4 + 17;
        let mut base = vec![vec![false; size]; size];
        let mut reserved = vec![vec![false; size]; size];

        place_function_patterns(version, size, &mut base, &mut reserved);
        place_data_bits(size, &interleaved, &mut base, &reserved);

        // Pick best mask pattern (0..=7) with lowest ISO penalty score.
        let mut best_mask = 0u8;
        let mut best_score = u32::MAX;
        let mut best_grid = base.clone();

        for mask in 0..8u8 {
            let mut candidate = base.clone();
            apply_mask(size, mask, &mut candidate, &reserved);
            place_format_info(size, ec, mask, &mut candidate);
            if version >= 7 {
                place_version_info(version, size, &mut candidate);
            }
            let score = penalty_score(&candidate);
            if score < best_score {
                best_score = score;
                best_mask = mask;
                best_grid = candidate;
            }
        }
        let _ = best_mask;

        Ok(Self {
            version,
            size,
            modules: best_grid,
        })
    }

    pub fn version(&self) -> usize {
        self.version
    }

    pub fn size(&self) -> usize {
        self.size
    }

    /// Return the raw boolean matrix (`true` = dark module) for custom rendering or `PdfDocument::qr_matrix`.
    pub fn to_matrix(&self) -> Vec<Vec<bool>> {
        self.modules.clone()
    }

    /// Render the QR code as a crisp vector SVG string.
    pub fn to_svg(&self, module_px: u32, quiet_zone: u32) -> String {
        let m = module_px.clamp(1, 64);
        let qz = quiet_zone.min(16);
        let total = (self.size as u32 + qz * 2) * m;
        let mut path = String::with_capacity(self.size * self.size * 6);
        for (r, row) in self.modules.iter().enumerate() {
            for (c, &dark) in row.iter().enumerate() {
                if dark {
                    let x = (c as u32 + qz) * m;
                    let y = (r as u32 + qz) * m;
                    path.push_str(&format!("M{x},{y}h{m}v{m}h-{m}z"));
                }
            }
        }
        format!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {total} {total}" width="{total}" height="{total}" shape-rendering="crispEdges"><rect width="100%" height="100%" fill="#ffffff"/><path d="{path}" fill="#000000"/></svg>"##
        )
    }

    /// Render the QR code as a binary PNG (`image/png`).
    pub fn to_png(&self, module_px: u32, quiet_zone: u32) -> Vec<u8> {
        let m = module_px.clamp(1, 32);
        let qz = quiet_zone.min(16);
        let total = (self.size as u32 + qz * 2) * m;
        encode_monochrome_png(total, total, |x, y| {
            let cx = x / m;
            let cy = y / m;
            if cx < qz || cy < qz {
                return false;
            }
            let gx = (cx - qz) as usize;
            let gy = (cy - qz) as usize;
            gx < self.size && gy < self.size && self.modules[gy][gx]
        })
    }

    /// Return a `data:image/svg+xml;base64,...` URI ready for HTML/JSON embedding.
    pub fn to_data_uri_svg(&self, module_px: u32, quiet_zone: u32) -> String {
        let svg = self.to_svg(module_px, quiet_zone);
        format!(
            "data:image/svg+xml;base64,{}",
            STANDARD.encode(svg.as_bytes())
        )
    }

    /// Return a `data:image/png;base64,...` URI ready for HTML/JSON embedding.
    pub fn to_data_uri_png(&self, module_px: u32, quiet_zone: u32) -> String {
        let png = self.to_png(module_px, quiet_zone);
        format!("data:image/png;base64,{}", STANDARD.encode(&png))
    }
}

fn encode_byte_mode(bytes: &[u8], version: usize, total_data_cw: usize) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::with_capacity(total_data_cw * 8);
    let push_bits = |bits: &mut Vec<bool>, val: u32, len: usize| {
        for i in (0..len).rev() {
            bits.push(((val >> i) & 1) != 0);
        }
    };

    push_bits(&mut bits, 0b0100, 4); // Byte mode indicator
    let count_bits = if version <= 9 { 8 } else { 16 };
    push_bits(&mut bits, bytes.len() as u32, count_bits);
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }

    let capacity_bits = total_data_cw * 8;
    let terminator = (capacity_bits - bits.len()).min(4);
    bits.extend(std::iter::repeat_n(false, terminator));
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }

    let mut codewords = Vec::with_capacity(total_data_cw);
    for chunk in bits.chunks(8) {
        let mut byte = 0u8;
        for &bit in chunk {
            byte = (byte << 1) | u8::from(bit);
        }
        codewords.push(byte);
    }

    let pad_bytes = [0xECu8, 0x11u8];
    let mut pad_idx = 0;
    while codewords.len() < total_data_cw {
        codewords.push(pad_bytes[pad_idx % 2]);
        pad_idx += 1;
    }
    codewords
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    while b > 0 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = a & 0x80;
        a <<= 1;
        if hi != 0 {
            a ^= 0x1D; // GF(256) primitive polynomial x^8 + x^4 + x^3 + x^2 + 1
        }
        b >>= 1;
    }
    res
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    let mut poly = vec![1u8];
    let mut root = 1u8;
    for _ in 0..degree {
        let mut next = vec![0u8; poly.len() + 1];
        for (i, &c) in poly.iter().enumerate() {
            next[i] ^= c;
            next[i + 1] ^= gf_mul(c, root);
        }
        poly = next;
        root = gf_mul(root, 2);
    }
    poly
}

fn rs_compute_ecc(data: &[u8], ec_len: usize) -> Vec<u8> {
    let gen = rs_generator_poly(ec_len);
    let mut rem = vec![0u8; ec_len];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[ec_len - 1] = 0;
        for i in 0..ec_len {
            rem[i] ^= gf_mul(gen[i + 1], factor);
        }
    }
    rem
}

fn interleave_with_ecc(data: &[u8], spec: VersionSpec) -> Vec<u8> {
    let (_, ec_len, g1_blocks, g1_cw, g2_blocks, g2_cw) = spec;
    let mut data_blocks: Vec<&[u8]> = Vec::with_capacity(g1_blocks + g2_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(g1_blocks + g2_blocks);

    let mut offset = 0;
    for _ in 0..g1_blocks {
        let blk = &data[offset..offset + g1_cw];
        ec_blocks.push(rs_compute_ecc(blk, ec_len));
        data_blocks.push(blk);
        offset += g1_cw;
    }
    for _ in 0..g2_blocks {
        let blk = &data[offset..offset + g2_cw];
        ec_blocks.push(rs_compute_ecc(blk, ec_len));
        data_blocks.push(blk);
        offset += g2_cw;
    }

    let max_data_len = g1_cw.max(g2_cw);
    let mut out = Vec::with_capacity(data.len() + (g1_blocks + g2_blocks) * ec_len);
    for i in 0..max_data_len {
        for blk in &data_blocks {
            if let Some(&b) = blk.get(i) {
                out.push(b);
            }
        }
    }
    for i in 0..ec_len {
        for blk in &ec_blocks {
            out.push(blk[i]);
        }
    }
    out
}

fn place_finder(
    size: usize,
    top: isize,
    left: isize,
    grid: &mut [Vec<bool>],
    res: &mut [Vec<bool>],
) {
    for dy in -1..=7isize {
        for dx in -1..=7isize {
            let y = top + dy;
            let x = left + dx;
            if y < 0 || x < 0 || y >= size as isize || x >= size as isize {
                continue;
            }
            let in_sep = dy == -1 || dy == 7 || dx == -1 || dx == 7;
            let dark = !in_sep
                && (dy == 0
                    || dy == 6
                    || dx == 0
                    || dx == 6
                    || ((2..=4).contains(&dy) && (2..=4).contains(&dx)));
            grid[y as usize][x as usize] = dark;
            res[y as usize][x as usize] = true;
        }
    }
}

fn place_alignment(cy: usize, cx: usize, grid: &mut [Vec<bool>], res: &mut [Vec<bool>]) {
    for dy in -2..=2isize {
        for dx in -2..=2isize {
            let y = (cy as isize + dy) as usize;
            let x = (cx as isize + dx) as usize;
            let dist = dy.abs().max(dx.abs());
            grid[y][x] = dist != 1;
            res[y][x] = true;
        }
    }
}

fn place_function_patterns(
    version: usize,
    size: usize,
    grid: &mut [Vec<bool>],
    res: &mut [Vec<bool>],
) {
    place_finder(size, 0, 0, grid, res);
    place_finder(size, 0, size as isize - 7, grid, res);
    place_finder(size, size as isize - 7, 0, grid, res);

    // Alignment patterns
    let centers = ALIGNMENT_CENTERS[version - 1];
    for &cy in centers {
        for &cx in centers {
            if !res[cy][cx] {
                place_alignment(cy, cx, grid, res);
            }
        }
    }

    // Timing patterns
    for i in 8..size - 8 {
        if !res[6][i] {
            grid[6][i] = i % 2 == 0;
            res[6][i] = true;
        }
        if !res[i][6] {
            grid[i][6] = i % 2 == 0;
            res[i][6] = true;
        }
    }

    // Reserve format info areas + dark module
    for i in 0..=8 {
        res[8][i] = true;
        res[i][8] = true;
    }
    for i in 0..8 {
        res[8][size - 1 - i] = true;
        res[size - 1 - i][8] = true;
    }
    grid[size - 8][8] = true;
    res[size - 8][8] = true;

    // Reserve version info areas for V7..=V10
    if version >= 7 {
        for i in 0..6 {
            for j in 0..3 {
                res[i][size - 11 + j] = true;
                res[size - 11 + j][i] = true;
            }
        }
    }
}

fn place_data_bits(size: usize, data: &[u8], grid: &mut [Vec<bool>], res: &[Vec<bool>]) {
    let mut bit_idx = 0usize;
    let total_bits = data.len() * 8;
    let mut upward = true;
    let mut col = (size - 1) as isize;

    while col > 0 {
        if col == 6 {
            col -= 1; // skip vertical timing column
        }
        for step in 0..size {
            let row = if upward { size - 1 - step } else { step };
            for dx in 0..2isize {
                let c = (col - dx) as usize;
                if !res[row][c] {
                    let bit = if bit_idx < total_bits {
                        ((data[bit_idx / 8] >> (7 - (bit_idx % 8))) & 1) != 0
                    } else {
                        false
                    };
                    grid[row][c] = bit;
                    bit_idx += 1;
                }
            }
        }
        upward = !upward;
        col -= 2;
    }
}

fn apply_mask(size: usize, mask: u8, grid: &mut [Vec<bool>], res: &[Vec<bool>]) {
    for r in 0..size {
        for c in 0..size {
            if res[r][c] {
                continue;
            }
            let invert = match mask {
                0 => (r + c) % 2 == 0,
                1 => r % 2 == 0,
                2 => c % 3 == 0,
                3 => (r + c) % 3 == 0,
                4 => ((r / 2) + (c / 3)) % 2 == 0,
                5 => (r * c) % 2 + (r * c) % 3 == 0,
                6 => ((r * c) % 2 + (r * c) % 3) % 2 == 0,
                _ => ((r + c) % 2 + (r * c) % 3) % 2 == 0,
            };
            if invert {
                grid[r][c] = !grid[r][c];
            }
        }
    }
}

fn compute_format_bits(ec: EcLevel, mask: u8) -> u16 {
    let data = (ec.format_bits() << 3) | (mask as u16 & 0x07);
    let mut rem = data << 10;
    for i in (0..5).rev() {
        if (rem & (1 << (i + 10))) != 0 {
            rem ^= 0x537 << i;
        }
    }
    ((data << 10) | rem) ^ 0x5412
}

fn place_format_info(size: usize, ec: EcLevel, mask: u8, grid: &mut [Vec<bool>]) {
    let bits = compute_format_bits(ec, mask);
    let bit = |i: usize| ((bits >> i) & 1) != 0;

    // Copy 1 (around top-left finder)
    for (i, cell) in grid[8].iter_mut().enumerate().take(6) {
        *cell = bit(14 - i);
    }
    grid[8][7] = bit(8);
    grid[8][8] = bit(7);
    grid[7][8] = bit(6);
    for i in 0..6 {
        grid[5 - i][8] = bit(5 - i);
    }

    // Copy 2 (bottom-left vertical + top-right horizontal)
    for i in 0..7 {
        grid[size - 1 - i][8] = bit(14 - i);
    }
    for i in 0..8 {
        grid[8][size - 8 + i] = bit(7 - i);
    }
}

fn place_version_info(version: usize, size: usize, grid: &mut [Vec<bool>]) {
    let mut rem = (version as u32) << 12;
    for i in (0..6).rev() {
        if (rem & (1 << (i + 12))) != 0 {
            rem ^= 0x1F25 << i;
        }
    }
    let bits = ((version as u32) << 12) | rem;
    for i in 0..18 {
        let dark = ((bits >> i) & 1) != 0;
        let a = size - 11 + (i % 3);
        let b = i / 3;
        grid[b][a] = dark;
        grid[a][b] = dark;
    }
}

fn penalty_score(grid: &[Vec<bool>]) -> u32 {
    let n = grid.len();
    let mut score = 0u32;

    // Rule 1: 5+ consecutive same-colored modules in rows & cols
    for row in grid {
        let mut run = 1u32;
        for c in 1..n {
            if row[c] == row[c - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }
    for c in 0..n {
        let mut run = 1u32;
        for r in 1..n {
            if grid[r][c] == grid[r - 1][c] {
                run += 1;
            } else {
                if run >= 5 {
                    score += run - 2;
                }
                run = 1;
            }
        }
        if run >= 5 {
            score += run - 2;
        }
    }

    // Rule 2: 2x2 blocks of same color
    for r in 0..n - 1 {
        for c in 0..n - 1 {
            let v = grid[r][c];
            if grid[r][c + 1] == v && grid[r + 1][c] == v && grid[r + 1][c + 1] == v {
                score += 3;
            }
        }
    }

    // Rule 3: finder-like 1:1:3:1:1 patterns preceded or followed by 4 light modules (+40 each)
    const PAT_A: [bool; 11] = [
        true, false, true, true, true, false, true, false, false, false, false,
    ];
    const PAT_B: [bool; 11] = [
        false, false, false, false, true, false, true, true, true, false, true,
    ];
    if n >= 11 {
        for row in grid {
            for c in 0..=n - 11 {
                let slice = &row[c..c + 11];
                if slice == PAT_A || slice == PAT_B {
                    score += 40;
                }
            }
        }
        #[allow(clippy::needless_range_loop)]
        for c in 0..n {
            for r in 0..=n - 11 {
                let mut match_a = true;
                let mut match_b = true;
                for k in 0..11 {
                    let v = grid[r + k][c];
                    if v != PAT_A[k] {
                        match_a = false;
                    }
                    if v != PAT_B[k] {
                        match_b = false;
                    }
                    if !match_a && !match_b {
                        break;
                    }
                }
                if match_a || match_b {
                    score += 40;
                }
            }
        }
    }

    // Rule 4: dark module balance around 50%
    let dark: usize = grid.iter().flatten().filter(|&&b| b).count();
    let total = n * n;
    let pct = (dark * 100) / total;
    let diff = pct.abs_diff(50) / 5;
    score += (diff as u32) * 10;

    score
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qr_code_encodes_short_and_long_qris_payloads_to_svg_and_valid_png() {
        let qr = QrCode::new("https://example.com/inv/INV-2026-001").unwrap();
        assert_eq!(qr.version(), 3);
        assert_eq!(qr.size(), 29);

        let svg = qr.to_svg(4, 2);
        assert!(svg.starts_with("<svg ") && svg.ends_with("</svg>"));
        assert!(qr
            .to_data_uri_svg(4, 2)
            .starts_with("data:image/svg+xml;base64,"));

        let png = qr.to_png(4, 2);
        assert_eq!(
            syathir_core::upload::detect_magic_bytes(&png),
            Some(syathir_core::upload::MagicKind::Png)
        );
        assert!(syathir_core::upload::validate_magic_structure(
            &png,
            syathir_core::upload::MagicKind::Png,
            None,
            syathir_core::upload::UploadScanOptions::default(),
        )
        .is_ok());

        // Realistic EMVCo payment payload (~190 bytes) -> Version 8/9 with EC Level L.
        let qris_payload = "00020101021226670016COM.EXAMPLEBANK.WWW01189360050300000879140214520100000000010303UMI51440014COM.EMVCO.PAY.WWW0215ID10200211817450303UMI52045912530336054061500005802ID5912MERCHANT ONE6010METRO CITY6105121906304ABCD";
        let qris = QrCode::with_ec_level(qris_payload, EcLevel::L).unwrap();
        assert!(qris.version() >= 7 && qris.version() <= 10);
        let matrix = qris.to_matrix();
        assert_eq!(matrix.len(), qris.size());
        // Finder pattern top-left 7x7 outer border must be dark.
        assert!(matrix[0][0] && matrix[0][6] && matrix[6][0] && matrix[6][6]);
    }

    #[test]
    fn qr_code_supports_long_dynamic_qris_up_to_version_15() {
        // 340-byte dynamic EMVCo payment payload with merchant name + invoice reference + terminal ID.
        let dynamic_qris = format!(
            "00020101021226670016COM.EXAMPLEBANK.WWW01189360050300000879140214520100000000010303UMI51440014COM.EMVCO.PAY.WWW0215ID10200211817450303UMI5204591253033605408125000005802ID5921MERCHANT EXAMPLE CORP6010METRO CITY61051219062460118INV-2026-0001234560512TERM-POS-0010706POS-01{}6304ABCD",
            "0".repeat(70)
        );
        assert!(dynamic_qris.len() >= 320);
        let qr_m = QrCode::with_ec_level(&dynamic_qris, EcLevel::M).unwrap();
        assert!((13..=15).contains(&qr_m.version()));
        assert_eq!(qr_m.size(), qr_m.version() * 4 + 17);

        // Near-max Version 15-L capacity (515 bytes) must succeed.
        let max_v15 = "Q".repeat(515);
        let qr_v15 = QrCode::with_ec_level(&max_v15, EcLevel::L).unwrap();
        assert_eq!(qr_v15.version(), 15);
        assert_eq!(qr_v15.size(), 77);
    }

    #[test]
    fn qr_code_rejects_empty_and_oversized_payloads() {
        assert!(QrCode::new("").is_err());
        let too_big = "A".repeat(600);
        assert!(QrCode::with_ec_level(&too_big, EcLevel::L).is_err());
    }

    #[test]
    fn qr_code_covers_all_ec_levels_version_transitions_data_uri_png_and_zero_quiet_zone() {
        // All 4 EC levels on the same payload: higher EC requires equal or larger version.
        let sample = "SYATHIR-QR-TEST-01"; // 18 bytes
        let l = QrCode::with_ec_level(sample, EcLevel::L).unwrap();
        let m = QrCode::with_ec_level(sample, EcLevel::M).unwrap();
        let q = QrCode::with_ec_level(sample, EcLevel::Q).unwrap();
        let h = QrCode::with_ec_level(sample, EcLevel::H).unwrap();
        assert!(l.version() <= m.version());
        assert!(m.version() <= q.version());
        assert!(q.version() <= h.version());

        // Exact version transitions for EcLevel::L:
        // V1 max = 17 bytes -> 18 bytes transitions to V2
        assert_eq!(
            QrCode::with_ec_level("A".repeat(17), EcLevel::L)
                .unwrap()
                .version(),
            1
        );
        assert_eq!(
            QrCode::with_ec_level("A".repeat(18), EcLevel::L)
                .unwrap()
                .version(),
            2
        );

        // V6 max = 134 bytes -> 135 bytes transitions to V7 (45x45, introduces version info)
        assert_eq!(
            QrCode::with_ec_level("A".repeat(134), EcLevel::L)
                .unwrap()
                .version(),
            6
        );
        let v7 = QrCode::with_ec_level("A".repeat(135), EcLevel::L).unwrap();
        assert_eq!(v7.version(), 7);
        assert_eq!(v7.size(), 45);

        // V9 max = 230 bytes -> 231 bytes transitions to V10 (57x57, 16-bit byte count)
        assert_eq!(
            QrCode::with_ec_level("A".repeat(230), EcLevel::L)
                .unwrap()
                .version(),
            9
        );
        let v10 = QrCode::with_ec_level("A".repeat(231), EcLevel::L).unwrap();
        assert_eq!(v10.version(), 10);
        assert_eq!(v10.size(), 57);

        // V14 max = 458 bytes -> 459..=520 bytes is V15 (77x77); 521 bytes exceeds V15
        assert_eq!(
            QrCode::with_ec_level("A".repeat(458), EcLevel::L)
                .unwrap()
                .version(),
            14
        );
        let v15 = QrCode::with_ec_level("A".repeat(520), EcLevel::L).unwrap();
        assert_eq!(v15.version(), 15);
        assert_eq!(v15.size(), 77);
        assert!(QrCode::with_ec_level("A".repeat(521), EcLevel::L).is_err());

        // to_data_uri_png() produces a valid base64 PNG data URI
        let data_uri = l.to_data_uri_png(3, 1);
        let b64 = data_uri
            .strip_prefix("data:image/png;base64,")
            .expect("PNG data URI prefix");
        let decoded = STANDARD.decode(b64).expect("valid base64");
        assert_eq!(
            syathir_core::upload::detect_magic_bytes(&decoded),
            Some(syathir_core::upload::MagicKind::Png)
        );

        // quiet_zone = 0 renders exact module dimensions without border padding
        let v1 = QrCode::with_ec_level("HI", EcLevel::L).unwrap();
        assert_eq!(v1.size(), 21);
        let svg_no_qz = v1.to_svg(3, 0);
        assert!(svg_no_qz.contains(r#"width="63" height="63""#));
        let png_no_qz = v1.to_png(3, 0);
        let png_w =
            u32::from_be_bytes([png_no_qz[16], png_no_qz[17], png_no_qz[18], png_no_qz[19]]);
        let png_h =
            u32::from_be_bytes([png_no_qz[20], png_no_qz[21], png_no_qz[22], png_no_qz[23]]);
        assert_eq!((png_w, png_h), (63, 63));
    }
}
