//! Zero-dependency ISO/IEC 18004 QR Code encoder (Byte mode, Error Correction Level M,
//! Versions 1–10, capacity up to 213 UTF-8 bytes) for rendering crisp native GPUI pairing QR codes.

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct QrMatrix {
    pub size: usize,
    pub modules: Vec<bool>,
}

impl QrMatrix {
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.modules[y * self.size + x]
    }
}

struct VersionSpec {
    version: u8,
    ec_per_block: usize,
    g1_blocks: usize,
    g1_data: usize,
    g2_blocks: usize,
    g2_data: usize,
    align: &'static [usize],
}

impl VersionSpec {
    const fn total_data_bytes(&self) -> usize {
        self.g1_blocks * self.g1_data + self.g2_blocks * self.g2_data
    }

    const fn char_count_bits(&self) -> usize {
        if self.version <= 9 {
            8
        } else {
            16
        }
    }
}

/// ISO/IEC 18004 Table 9 parameters for Error Correction Level M (Versions 1–10).
const VERSION_SPECS_M: &[VersionSpec] = &[
    VersionSpec {
        version: 1,
        ec_per_block: 10,
        g1_blocks: 1,
        g1_data: 16,
        g2_blocks: 0,
        g2_data: 0,
        align: &[],
    },
    VersionSpec {
        version: 2,
        ec_per_block: 16,
        g1_blocks: 1,
        g1_data: 28,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 18],
    },
    VersionSpec {
        version: 3,
        ec_per_block: 26,
        g1_blocks: 1,
        g1_data: 44,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 22],
    },
    VersionSpec {
        version: 4,
        ec_per_block: 18,
        g1_blocks: 2,
        g1_data: 32,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 26],
    },
    VersionSpec {
        version: 5,
        ec_per_block: 24,
        g1_blocks: 2,
        g1_data: 43,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 30],
    },
    VersionSpec {
        version: 6,
        ec_per_block: 16,
        g1_blocks: 4,
        g1_data: 27,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 34],
    },
    VersionSpec {
        version: 7,
        ec_per_block: 18,
        g1_blocks: 4,
        g1_data: 31,
        g2_blocks: 0,
        g2_data: 0,
        align: &[6, 22, 38],
    },
    VersionSpec {
        version: 8,
        ec_per_block: 22,
        g1_blocks: 2,
        g1_data: 38,
        g2_blocks: 2,
        g2_data: 39,
        align: &[6, 24, 42],
    },
    VersionSpec {
        version: 9,
        ec_per_block: 22,
        g1_blocks: 3,
        g1_data: 36,
        g2_blocks: 2,
        g2_data: 37,
        align: &[6, 26, 46],
    },
    VersionSpec {
        version: 10,
        ec_per_block: 26,
        g1_blocks: 4,
        g1_data: 43,
        g2_blocks: 1,
        g2_data: 44,
        align: &[6, 28, 50],
    },
];

/// Encodes a UTF-8 string (e.g. a pairing URL up to 213 bytes) into a standard QR matrix.
pub fn encode_qr(text: &str) -> Result<QrMatrix, String> {
    let bytes = text.as_bytes();
    let spec = VERSION_SPECS_M
        .iter()
        .find(|s| {
            let overhead_bits = 4 + s.char_count_bits();
            let capacity_bits = s.total_data_bytes() * 8;
            overhead_bits + bytes.len() * 8 <= capacity_bits
        })
        .ok_or_else(|| format!("QR payload too long ({} bytes, max 213)", bytes.len()))?;

    let data_codewords = build_data_codewords(bytes, spec);
    let final_codewords = interleave_with_ecc(&data_codewords, spec);

    let size = (spec.version as usize) * 4 + 17;
    let mut base_modules = vec![false; size * size];
    let mut is_function = vec![false; size * size];

    draw_function_patterns(spec, size, &mut base_modules, &mut is_function);
    draw_codewords(&final_codewords, size, &mut base_modules, &is_function);

    // Evaluate all 8 ISO mask patterns and select the minimum-penalty matrix
    let mut best_modules = base_modules.clone();
    let mut best_penalty = u32::MAX;
    for mask in 0..8u8 {
        let mut candidate = base_modules.clone();
        apply_mask(mask, size, &mut candidate, &is_function);
        draw_format_bits(mask, size, &mut candidate);
        let penalty = compute_penalty(size, &candidate);
        if penalty < best_penalty {
            best_penalty = penalty;
            best_modules = candidate;
        }
    }

    Ok(QrMatrix {
        size,
        modules: best_modules,
    })
}

fn build_data_codewords(bytes: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let mut bits: Vec<bool> = Vec::with_capacity(spec.total_data_bytes() * 8);
    // Byte mode indicator: 0100
    push_bits(&mut bits, 0b0100, 4);
    push_bits(&mut bits, bytes.len() as u32, spec.char_count_bits());
    for &b in bytes {
        push_bits(&mut bits, b as u32, 8);
    }

    let capacity_bits = spec.total_data_bytes() * 8;
    // Terminator (up to 4 zero bits)
    let term_len = (capacity_bits - bits.len()).min(4);
    push_bits(&mut bits, 0, term_len);
    // Pad to byte boundary
    while !bits.len().is_multiple_of(8) {
        bits.push(false);
    }

    let mut codewords = Vec::with_capacity(spec.total_data_bytes());
    for chunk in bits.as_chunks::<8>().0 {
        let mut val = 0u8;
        for &bit in chunk {
            val = (val << 1) | u8::from(bit);
        }
        codewords.push(val);
    }

    // Pad with alternating 0xEC, 0x11
    let mut pad_idx = 0usize;
    while codewords.len() < spec.total_data_bytes() {
        codewords.push(if pad_idx.is_multiple_of(2) {
            0xEC
        } else {
            0x11
        });
        pad_idx += 1;
    }
    codewords
}

fn push_bits(bits: &mut Vec<bool>, val: u32, count: usize) {
    for shift in (0..count).rev() {
        bits.push(((val >> shift) & 1) != 0);
    }
}

fn interleave_with_ecc(data: &[u8], spec: &VersionSpec) -> Vec<u8> {
    let gen_poly = rs_generator_poly(spec.ec_per_block);
    let total_blocks = spec.g1_blocks + spec.g2_blocks;
    let mut data_blocks: Vec<Vec<u8>> = Vec::with_capacity(total_blocks);
    let mut ec_blocks: Vec<Vec<u8>> = Vec::with_capacity(total_blocks);

    let mut offset = 0usize;
    for i in 0..total_blocks {
        let block_len = if i < spec.g1_blocks {
            spec.g1_data
        } else {
            spec.g2_data
        };
        let slice = &data[offset..offset + block_len];
        offset += block_len;
        ec_blocks.push(rs_compute_remainder(slice, &gen_poly));
        data_blocks.push(slice.to_vec());
    }

    let max_data = spec.g1_data.max(spec.g2_data);
    let mut out = Vec::with_capacity(data.len() + total_blocks * spec.ec_per_block);
    for i in 0..max_data {
        for block in &data_blocks {
            if i < block.len() {
                out.push(block[i]);
            }
        }
    }
    for i in 0..spec.ec_per_block {
        for block in &ec_blocks {
            out.push(block[i]);
        }
    }
    out
}

fn gf_mul(mut a: u8, mut b: u8) -> u8 {
    let mut res = 0u8;
    for _ in 0..8 {
        if (b & 1) != 0 {
            res ^= a;
        }
        let hi = (a & 0x80) != 0;
        a <<= 1;
        if hi {
            a ^= 0x1D;
        }
        b >>= 1;
    }
    res
}

fn rs_generator_poly(degree: usize) -> Vec<u8> {
    // Returns coefficients excluding leading 1 (big-endian powers)
    let mut poly = vec![0u8; degree];
    poly[degree - 1] = 1;
    let mut root = 1u8;
    for _ in 0..degree {
        for j in 0..degree {
            poly[j] = gf_mul(poly[j], root);
            if j + 1 < degree {
                poly[j] ^= poly[j + 1];
            }
        }
        root = gf_mul(root, 0x02);
    }
    poly
}

fn rs_compute_remainder(data: &[u8], gen: &[u8]) -> Vec<u8> {
    let mut rem = vec![0u8; gen.len()];
    for &b in data {
        let factor = b ^ rem[0];
        rem.rotate_left(1);
        rem[gen.len() - 1] = 0;
        for (r, &g) in rem.iter_mut().zip(gen.iter()) {
            *r ^= gf_mul(g, factor);
        }
    }
    rem
}

fn set_func(
    size: usize,
    modules: &mut [bool],
    is_func: &mut [bool],
    x: usize,
    y: usize,
    dark: bool,
) {
    let idx = y * size + x;
    modules[idx] = dark;
    is_func[idx] = true;
}

fn draw_function_patterns(
    spec: &VersionSpec,
    size: usize,
    modules: &mut [bool],
    is_func: &mut [bool],
) {
    // Timing patterns
    for i in 0..size {
        set_func(size, modules, is_func, 6, i, i % 2 == 0);
        set_func(size, modules, is_func, i, 6, i % 2 == 0);
    }

    // 3 Finder patterns + 1-module white separators
    for &(fx, fy) in &[(0usize, 0usize), (size - 7, 0), (0, size - 7)] {
        for dy in -1i32..=7 {
            for dx in -1i32..=7 {
                let xx = fx as i32 + dx;
                let yy = fy as i32 + dy;
                if xx < 0 || yy < 0 || xx >= size as i32 || yy >= size as i32 {
                    continue;
                }
                let dist = (dx - 3).abs().max((dy - 3).abs());
                let dark = (0..=6).contains(&dx)
                    && (0..=6).contains(&dy)
                    && (dist == 0 || dist == 1 || dist == 3);
                set_func(size, modules, is_func, xx as usize, yy as usize, dark);
            }
        }
    }

    // Alignment patterns (Versions >= 2)
    let align = spec.align;
    for (i, &ax) in align.iter().enumerate() {
        for (j, &ay) in align.iter().enumerate() {
            // Skip corners overlapping the 3 finder patterns
            let overlaps_finder = (i == 0 && j == 0)
                || (i == 0 && j + 1 == align.len())
                || (i + 1 == align.len() && j == 0);
            if overlaps_finder {
                continue;
            }
            for dy in -2i32..=2 {
                for dx in -2i32..=2 {
                    let dist = dx.abs().max(dy.abs());
                    let dark = dist != 1;
                    set_func(
                        size,
                        modules,
                        is_func,
                        (ax as i32 + dx) as usize,
                        (ay as i32 + dy) as usize,
                        dark,
                    );
                }
            }
        }
    }

    // Reserve format information strips + dark module
    for i in 0..=5 {
        set_func(size, modules, is_func, 8, i, false);
        set_func(size, modules, is_func, i, 8, false);
    }
    set_func(size, modules, is_func, 8, 7, false);
    set_func(size, modules, is_func, 8, 8, false);
    set_func(size, modules, is_func, 7, 8, false);
    for i in 0..8 {
        set_func(size, modules, is_func, size - 1 - i, 8, false);
    }
    for i in 0..7 {
        set_func(size, modules, is_func, 8, size - 1 - i, false);
    }
    // Always-dark module at (8, 4*version + 9)
    set_func(size, modules, is_func, 8, size - 8, true);

    // Version information blocks (Versions >= 7)
    if spec.version >= 7 {
        let bits = version_info_bits(spec.version);
        for i in 0..18 {
            let dark = ((bits >> i) & 1) != 0;
            let a = size - 11 + (i % 3);
            let b = i / 3;
            set_func(size, modules, is_func, a, b, dark);
            set_func(size, modules, is_func, b, a, dark);
        }
    }
}

fn version_info_bits(version: u8) -> u32 {
    let mut rem = version as u32;
    for _ in 0..12 {
        rem = (rem << 1) ^ ((rem >> 11) * 0x1F25);
    }
    ((version as u32) << 12) | rem
}

fn format_info_bits_m(mask: u8) -> u32 {
    // EC level M = 0b00
    let data = mask as u32;
    let mut rem = data;
    for _ in 0..10 {
        rem = (rem << 1) ^ ((rem >> 9) * 0x537);
    }
    ((data << 10) | rem) ^ 0x5412
}

fn draw_format_bits(mask: u8, size: usize, modules: &mut [bool]) {
    let bits = format_info_bits_m(mask);
    // Copy 1: around top-left finder
    for i in 0..=5 {
        modules[i * size + 8] = ((bits >> i) & 1) != 0;
    }
    modules[7 * size + 8] = ((bits >> 6) & 1) != 0;
    modules[8 * size + 8] = ((bits >> 7) & 1) != 0;
    modules[8 * size + 7] = ((bits >> 8) & 1) != 0;
    for i in 9..15 {
        modules[8 * size + (14 - i)] = ((bits >> i) & 1) != 0;
    }
    // Copy 2: bottom-left & top-right strips
    for i in 0..8 {
        modules[8 * size + (size - 1 - i)] = ((bits >> i) & 1) != 0;
    }
    for i in 8..15 {
        modules[(size - 15 + i) * size + 8] = ((bits >> i) & 1) != 0;
    }
    modules[(size - 8) * size + 8] = true;
}

fn draw_codewords(codewords: &[u8], size: usize, modules: &mut [bool], is_func: &[bool]) {
    let mut bit_idx = 0usize;
    let total_bits = codewords.len() * 8;
    let mut right = size as i32 - 1;
    let mut upward = true;

    while right >= 1 {
        if right == 6 {
            right -= 1;
        }
        for step in 0..size {
            let y = if upward { size - 1 - step } else { step };
            for dx in 0..2 {
                let x = (right - dx) as usize;
                let idx = y * size + x;
                if !is_func[idx] {
                    let dark = if bit_idx < total_bits {
                        ((codewords[bit_idx >> 3] >> (7 - (bit_idx & 7))) & 1) != 0
                    } else {
                        false
                    };
                    modules[idx] = dark;
                    bit_idx += 1;
                }
            }
        }
        right -= 2;
        upward = !upward;
    }
}

fn apply_mask(mask: u8, size: usize, modules: &mut [bool], is_func: &[bool]) {
    for y in 0..size {
        for x in 0..size {
            let idx = y * size + x;
            if is_func[idx] {
                continue;
            }
            let invert = match mask {
                0 => (x + y).is_multiple_of(2),
                1 => y.is_multiple_of(2),
                2 => x.is_multiple_of(3),
                3 => (x + y).is_multiple_of(3),
                4 => (x / 3 + y / 2).is_multiple_of(2),
                5 => ((x * y) % 2) + ((x * y) % 3) == 0,
                6 => (((x * y) % 2) + ((x * y) % 3)).is_multiple_of(2),
                7 => (((x + y) % 2) + ((x * y) % 3)).is_multiple_of(2),
                _ => false,
            };
            if invert {
                modules[idx] = !modules[idx];
            }
        }
    }
}

fn compute_penalty(size: usize, modules: &[bool]) -> u32 {
    let mut penalty = 0u32;

    // Rule 1: adjacent same-color runs >= 5 in rows and columns
    for y in 0..size {
        let mut run_col = modules[y * size];
        let mut run_len = 1u32;
        for x in 1..size {
            let c = modules[y * size + x];
            if c == run_col {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_col = c;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }
    for x in 0..size {
        let mut run_col = modules[x];
        let mut run_len = 1u32;
        for y in 1..size {
            let c = modules[y * size + x];
            if c == run_col {
                run_len += 1;
            } else {
                if run_len >= 5 {
                    penalty += 3 + (run_len - 5);
                }
                run_col = c;
                run_len = 1;
            }
        }
        if run_len >= 5 {
            penalty += 3 + (run_len - 5);
        }
    }

    // Rule 2: 2x2 same-color blocks
    for y in 0..size - 1 {
        for x in 0..size - 1 {
            let c = modules[y * size + x];
            if c == modules[y * size + x + 1]
                && c == modules[(y + 1) * size + x]
                && c == modules[(y + 1) * size + x + 1]
            {
                penalty += 3;
            }
        }
    }

    // Rule 4: dark/light balance
    let dark_count = modules.iter().filter(|&&b| b).count() as i32;
    let total = (size * size) as i32;
    let diff = (dark_count * 20 - total * 10).abs();
    let k = (diff + total - 1) / total;
    penalty += (k.saturating_sub(1) as u32) * 10;

    penalty
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_short_and_cloudflare_pairing_urls_with_valid_finders_and_format() {
        let qr1 = encode_qr("https://breso.dev").expect("encodes V1/V2");
        assert!(qr1.size >= 21);
        // Top-left finder corners must be dark
        assert!(qr1.get(0, 0));
        assert!(qr1.get(6, 0));
        assert!(qr1.get(0, 6));
        assert!(qr1.get(3, 3));
        assert!(!qr1.get(1, 1));
        // Always-dark module
        assert!(qr1.get(8, qr1.size - 8));

        let cf_url = "https://bright-ocean-terminal-runner.trycloudflare.com/?pair=0123456789abcdef0123456789abcdef";
        let qr2 = encode_qr(cf_url).expect("encodes cloudflare pairing URL cleanly");
        assert!(qr2.size >= 37 && qr2.size <= 57);
        assert!(qr2.get(0, 0));
        assert!(qr2.get(qr2.size - 1, 0));
        assert!(qr2.get(0, qr2.size - 1));
    }

    #[test]
    fn format_and_version_bch_bits_match_iso_spec() {
        // ISO/IEC 18004 Annex C: EC Level M (00), Mask 0 => 0x5412
        assert_eq!(format_info_bits_m(0), 0x5412);
        // Version 7 BCH(18,6) => 0x07C94
        assert_eq!(version_info_bits(7), 0x07C94);
    }
}
