//! QR codes (ISO/IEC 18004) for linking a device: byte mode, error
//! correction level M, the smallest version 1 to 40 that holds the data,
//! and the mask with the lowest penalty score.

use thiserror::Error;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum QrError {
    /// More than a version 40 symbol holds at level M in byte mode
    /// (2,331 bytes).
    #[error("too long for a QR code")]
    TooLong,
}

/// A QR symbol: `size` × `size` modules, row by row, `true` dark. The
/// quiet zone (4 modules on every side) is not included.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QrCode {
    version: u8,
    size: usize,
    mask: u8,
    modules: Vec<bool>,
}

impl QrCode {
    /// The symbol's version, 1 to 40.
    pub fn version(&self) -> u8 {
        self.version
    }

    /// Modules on a side, without the quiet zone.
    pub fn size(&self) -> usize {
        self.size
    }

    /// The data mask applied, 0 to 7.
    pub fn mask(&self) -> u8 {
        self.mask
    }

    /// Whether the module at column `x`, row `y` is dark.
    ///
    /// # Panics
    /// When `x` or `y` is `size` or more.
    pub fn dark(&self, x: usize, y: usize) -> bool {
        assert!(x < self.size && y < self.size, "module outside the symbol");
        self.modules[y * self.size + x]
    }

    /// The symbol as SVG, a 4-module quiet zone around it, scaled by the
    /// viewer (one unit per module).
    pub fn svg(&self) -> String {
        let full = self.size + 8;
        let mut path = String::new();
        for y in 0..self.size {
            for x in 0..self.size {
                if self.dark(x, y) {
                    path.push_str(&format!("M{},{}h1v1h-1z", x + 4, y + 4));
                }
            }
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {full} {full}\" shape-rendering=\"crispEdges\"><rect width=\"{full}\" height=\"{full}\" fill=\"#fff\"/><path d=\"{path}\" fill=\"#000\"/></svg>"
        )
    }
}

/// Error-correction codewords per block at level M, by version.
const ECC_PER_BLOCK: [usize; 41] = [
    0, 10, 16, 26, 18, 24, 16, 18, 22, 22, 26, 30, 22, 22, 24, 24, 28, 28, 26, 26, 26, 26, 28, 28,
    28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28, 28,
];
/// Error-correction blocks at level M, by version.
const BLOCKS: [usize; 41] = [
    0, 1, 1, 1, 2, 2, 4, 4, 4, 5, 5, 5, 8, 9, 9, 10, 10, 11, 13, 14, 16, 17, 17, 18, 20, 21, 23,
    25, 26, 28, 29, 31, 33, 35, 37, 38, 40, 43, 45, 47, 49,
];

/// Level M's two format bits.
const LEVEL_M: u32 = 0b00;

fn side(version: u8) -> usize {
    version as usize * 4 + 17
}

/// Modules left for codewords and remainder bits once function patterns
/// are placed.
fn raw_modules(version: u8) -> usize {
    let v = version as usize;
    let mut n = (16 * v + 128) * v + 64;
    if v >= 2 {
        let align = v / 7 + 2;
        n -= (25 * align - 10) * align - 55;
        if v >= 7 {
            n -= 36;
        }
    }
    n
}

fn data_codewords(version: u8) -> usize {
    let v = version as usize;
    raw_modules(version) / 8 - ECC_PER_BLOCK[v] * BLOCKS[v]
}

/// Centres of alignment patterns, the same list for rows and columns.
pub(crate) fn alignment_positions(version: u8) -> Vec<usize> {
    if version == 1 {
        return Vec::new();
    }
    let v = version as usize;
    let count = v / 7 + 2;
    let step = if v == 32 {
        26
    } else {
        (v * 4 + count * 2 + 1) / (count * 2 - 2) * 2
    };
    let mut positions: Vec<usize> = (0..count - 1)
        .map(|i| side(version) - 7 - i * step)
        .collect();
    positions.push(6);
    positions.reverse();
    positions
}

/// The 15 format bits for level M and `mask`, BCH-coded and masked.
pub(crate) fn format_bits(mask: u8) -> u32 {
    let data = (LEVEL_M << 3) | mask as u32;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((data << 10) | rem) ^ 0x5412
}

/// The 18 version bits, for versions 7 and up.
pub(crate) fn version_bits(version: u8) -> u32 {
    let mut rem = version as u32;
    for _ in 0..12 {
        rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
    }
    ((version as u32) << 12) | rem
}

/// GF(256) product, reduced by x^8 + x^4 + x^3 + x^2 + 1.
fn gf_mul(a: u8, b: u8) -> u8 {
    let mut z: u16 = 0;
    for i in (0..8).rev() {
        z = (z << 1) ^ ((z >> 7) * 0x11D);
        z ^= ((b as u16 >> i) & 1) * a as u16;
    }
    z as u8
}

/// Reed–Solomon error-correction codewords for `data`, with the generator
/// whose roots are α^0 … α^(n-1).
pub(crate) fn reed_solomon(data: &[u8], n: usize) -> Vec<u8> {
    // The generator's coefficients, highest power first, leading 1 dropped.
    let mut generator = vec![0u8; n];
    generator[n - 1] = 1;
    let mut root = 1u8;
    for _ in 0..n {
        for j in 0..n {
            generator[j] = gf_mul(generator[j], root);
            if j + 1 < n {
                generator[j] ^= generator[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    let mut rem = vec![0u8; n];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[n - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(&generator) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

/// The data codewords for `data` in byte mode at `version`, padded.
fn encode_data(data: &[u8], version: u8) -> Vec<u8> {
    let capacity = data_codewords(version) * 8;
    let mut bits: Vec<bool> = Vec::with_capacity(capacity);
    let push = |value: u32, len: usize, bits: &mut Vec<bool>| {
        for i in (0..len).rev() {
            bits.push((value >> i) & 1 == 1);
        }
    };
    push(0b0100, 4, &mut bits);
    push(data.len() as u32, count_bits(version), &mut bits);
    for &b in data {
        push(b as u32, 8, &mut bits);
    }
    let terminator = (capacity - bits.len()).min(4);
    push(0, terminator, &mut bits);
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }
    let mut bytes: Vec<u8> = bits
        .chunks(8)
        .map(|c| c.iter().fold(0u8, |acc, &b| (acc << 1) | b as u8))
        .collect();
    for pad in [0xEC, 0x11].into_iter().cycle() {
        if bytes.len() * 8 >= capacity {
            break;
        }
        bytes.push(pad);
    }
    bytes
}

fn count_bits(version: u8) -> usize {
    if version <= 9 { 8 } else { 16 }
}

/// Splits the data codewords into blocks, adds each block's
/// error-correction codewords, and interleaves them.
fn codewords(data: &[u8], version: u8) -> Vec<u8> {
    let v = version as usize;
    let blocks = BLOCKS[v];
    let ecc = ECC_PER_BLOCK[v];
    let raw = raw_modules(version) / 8;
    let short_blocks = blocks - raw % blocks;
    let short_data = raw / blocks - ecc;
    let mut split = Vec::with_capacity(blocks);
    let mut at = 0;
    for i in 0..blocks {
        let len = short_data + usize::from(i >= short_blocks);
        split.push(&data[at..at + len]);
        at += len;
    }
    let eccs: Vec<Vec<u8>> = split.iter().map(|b| reed_solomon(b, ecc)).collect();
    let mut out = Vec::with_capacity(raw);
    for i in 0..=short_data {
        for block in &split {
            if let Some(&b) = block.get(i) {
                out.push(b);
            }
        }
    }
    for i in 0..ecc {
        for e in &eccs {
            out.push(e[i]);
        }
    }
    out
}

struct Grid {
    size: usize,
    dark: Vec<bool>,
    function: Vec<bool>,
}

impl Grid {
    fn set(&mut self, x: usize, y: usize, dark: bool) {
        let i = y * self.size + x;
        self.dark[i] = dark;
        self.function[i] = true;
    }

    fn finder(&mut self, cx: usize, cy: usize) {
        for dy in -4i32..=4 {
            for dx in -4i32..=4 {
                let (x, y) = (cx as i32 + dx, cy as i32 + dy);
                if (0..self.size as i32).contains(&x) && (0..self.size as i32).contains(&y) {
                    let distance = dx.abs().max(dy.abs());
                    self.set(x as usize, y as usize, distance != 2 && distance != 4);
                }
            }
        }
    }

    fn alignment(&mut self, cx: usize, cy: usize) {
        for dy in -2i32..=2 {
            for dx in -2i32..=2 {
                let dark = dx.abs().max(dy.abs()) != 1;
                self.set((cx as i32 + dx) as usize, (cy as i32 + dy) as usize, dark);
            }
        }
    }

    fn format(&mut self, mask: u8) {
        let bits = format_bits(mask);
        let bit = |i: usize| (bits >> i) & 1 == 1;
        let size = self.size;
        for i in 0..=5 {
            self.set(8, i, bit(i));
        }
        self.set(8, 7, bit(6));
        self.set(8, 8, bit(7));
        self.set(7, 8, bit(8));
        for i in 9..15 {
            self.set(14 - i, 8, bit(i));
        }
        for i in 0..8 {
            self.set(size - 1 - i, 8, bit(i));
        }
        for i in 8..15 {
            self.set(8, size - 15 + i, bit(i));
        }
        self.set(8, size - 8, true);
    }

    fn function_patterns(&mut self, version: u8) {
        let size = self.size;
        for i in 0..size {
            self.set(6, i, i % 2 == 0);
            self.set(i, 6, i % 2 == 0);
        }
        self.finder(3, 3);
        self.finder(size - 4, 3);
        self.finder(3, size - 4);
        let positions = alignment_positions(version);
        let last = positions.len().saturating_sub(1);
        for (i, &x) in positions.iter().enumerate() {
            for (j, &y) in positions.iter().enumerate() {
                let corner = (i == 0 && j == 0) || (i == 0 && j == last) || (i == last && j == 0);
                if !corner {
                    self.alignment(x, y);
                }
            }
        }
        // Reserved now, written once the mask is chosen.
        self.format(0);
        if version >= 7 {
            let bits = version_bits(version);
            for i in 0..18 {
                let dark = (bits >> i) & 1 == 1;
                let (a, b) = (size - 11 + i % 3, i / 3);
                self.set(a, b, dark);
                self.set(b, a, dark);
            }
        }
    }

    fn place(&mut self, codewords: &[u8]) {
        let size = self.size;
        let total = codewords.len() * 8;
        let mut i = 0;
        let mut right = size - 1;
        loop {
            if right == 6 {
                right = 5;
            }
            for vertical in 0..size {
                for j in 0..2 {
                    let x = right - j;
                    let upward = (right + 1) & 2 == 0;
                    let y = if upward {
                        size - 1 - vertical
                    } else {
                        vertical
                    };
                    let at = y * size + x;
                    if !self.function[at] && i < total {
                        self.dark[at] = (codewords[i / 8] >> (7 - i % 8)) & 1 == 1;
                        i += 1;
                    }
                }
            }
            if right < 2 {
                break;
            }
            right -= 2;
        }
    }

    fn apply_mask(&mut self, mask: u8) {
        for y in 0..self.size {
            for x in 0..self.size {
                let at = y * self.size + x;
                if !self.function[at] && masked(mask, x, y) {
                    self.dark[at] = !self.dark[at];
                }
            }
        }
    }
}

// Written as ISO/IEC 18004 Table 10 states them, to read against it.
#[allow(clippy::manual_is_multiple_of)]
fn masked(mask: u8, x: usize, y: usize) -> bool {
    match mask {
        0 => (x + y) % 2 == 0,
        1 => y % 2 == 0,
        2 => x % 3 == 0,
        3 => (x + y) % 3 == 0,
        4 => (x / 3 + y / 2) % 2 == 0,
        5 => (x * y) % 2 + (x * y) % 3 == 0,
        6 => ((x * y) % 2 + (x * y) % 3) % 2 == 0,
        _ => ((x + y) % 2 + (x * y) % 3) % 2 == 0,
    }
}

/// The penalty score of ISO/IEC 18004 §7.8.3: runs of five or more,
/// 2×2 blocks, finder-like patterns, and the share of dark modules.
pub(crate) fn penalty(size: usize, dark: &[bool]) -> u32 {
    let at = |x: usize, y: usize| dark[y * size + x];
    let mut score = 0u32;
    let lines = |transpose: bool| -> Vec<Vec<bool>> {
        (0..size)
            .map(|a| {
                (0..size)
                    .map(|b| if transpose { at(a, b) } else { at(b, a) })
                    .collect()
            })
            .collect()
    };
    const FINDER: [bool; 7] = [true, false, true, true, true, false, true];
    for line in lines(false).into_iter().chain(lines(true)) {
        let mut run = 1;
        for i in 1..=size {
            if i < size && line[i] == line[i - 1] {
                run += 1;
            } else {
                if run >= 5 {
                    score += 3 + (run - 5);
                }
                run = 1;
            }
        }
        // 1:1:3:1:1 with four light modules on either side; outside the
        // symbol counts as light (the quiet zone).
        let light = |i: isize| i < 0 || i >= size as isize || !line[i as usize];
        for start in 0..=size.saturating_sub(7) {
            if line[start..start + 7] != FINDER {
                continue;
            }
            let s = start as isize;
            if (1..=4).all(|k| light(s - k)) {
                score += 40;
            }
            if (7..=10).all(|k| light(s + k)) {
                score += 40;
            }
        }
    }
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = at(x, y);
            if at(x + 1, y) == c && at(x, y + 1) == c && at(x + 1, y + 1) == c {
                score += 3;
            }
        }
    }
    let total = size * size;
    let darks = dark.iter().filter(|&&d| d).count();
    // 10 points for each full 5% step away from half.
    let deviation = (darks * 20).abs_diff(total * 10);
    score += 10 * (deviation / total) as u32;
    score
}

/// Encodes `data` as the smallest level-M QR symbol that holds it.
pub fn encode(data: &[u8]) -> Result<QrCode, QrError> {
    encode_with(data, None)
}

/// `encode`, with the mask given rather than chosen.
fn encode_with(data: &[u8], forced: Option<u8>) -> Result<QrCode, QrError> {
    let version = (1..=40u8)
        .find(|&v| 4 + count_bits(v) + data.len() * 8 <= data_codewords(v) * 8)
        .ok_or(QrError::TooLong)?;
    let size = side(version);
    let mut grid = Grid {
        size,
        dark: vec![false; size * size],
        function: vec![false; size * size],
    };
    grid.function_patterns(version);
    grid.place(&codewords(&encode_data(data, version), version));
    let mut best: Option<(u32, u8, Vec<bool>)> = None;
    for mask in forced.map_or(0..8u8, |m| m..m + 1) {
        grid.apply_mask(mask);
        grid.format(mask);
        let score = penalty(size, &grid.dark);
        if best.as_ref().is_none_or(|(s, _, _)| score < *s) {
            best = Some((score, mask, grid.dark.clone()));
        }
        grid.apply_mask(mask);
    }
    let (_, mask, modules) = best.expect("a mask was scored");
    Ok(QrCode {
        version,
        size,
        mask,
        modules,
    })
}

#[cfg(test)]
mod tests;
