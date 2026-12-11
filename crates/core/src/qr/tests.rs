use super::*;

/// Decodes `code` with rqrr, a decoder written apart from this encoder,
/// from a bitmap of it as a camera would see it: 3 pixels a module, with
/// the quiet zone.
fn decoded(code: &QrCode) -> (rqrr::MetaData, String) {
    let scale = 3;
    let full = (code.size + 8) * scale;
    let mut image = rqrr::PreparedImage::prepare_from_bitmap(full, full, |x, y| {
        let (mx, my) = (x / scale, y / scale);
        (4..code.size + 4).contains(&mx)
            && (4..code.size + 4).contains(&my)
            && code.dark(mx - 4, my - 4)
    });
    let grids = image.detect_grids();
    assert_eq!(
        grids.len(),
        1,
        "version {} found {} symbols",
        code.version,
        grids.len()
    );
    grids[0].decode().expect("decodes")
}

#[test]
fn error_correction_matches_the_standards_worked_example() {
    // ISO/IEC 18004, Annex I: "01234567" at version 1-M.
    // Its 16 data codewords: the numeric segment, terminator, padding.
    let data = [
        0x10, 0x20, 0x0C, 0x56, 0x61, 0x80, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC, 0x11, 0xEC,
        0x11,
    ];
    assert_eq!(
        reed_solomon(&data, 10),
        [0xA5, 0x24, 0xD4, 0xC1, 0xED, 0x36, 0xC7, 0x87, 0x2C, 0x55]
    );
}

#[test]
fn format_bits_match_the_standards_table_for_level_m() {
    // ISO/IEC 18004, Table C.1, level M, masks 0 to 7.
    let table = [
        0x5412, 0x5125, 0x5E7C, 0x5B4B, 0x45F9, 0x40CE, 0x4F97, 0x4AA0,
    ];
    for (mask, bits) in table.into_iter().enumerate() {
        assert_eq!(format_bits(mask as u8), bits, "mask {mask}");
    }
}

#[test]
fn version_bits_match_the_standards_table() {
    // ISO/IEC 18004, Table D.1.
    for (version, bits) in [(7, 0x07C94), (8, 0x085BC), (21, 0x15683), (40, 0x28C69)] {
        assert_eq!(version_bits(version), bits, "version {version}");
    }
}

#[test]
fn alignment_patterns_sit_where_the_standards_table_puts_them() {
    // ISO/IEC 18004, Table E.1.
    assert_eq!(alignment_positions(1), Vec::<usize>::new());
    assert_eq!(alignment_positions(2), [6, 18]);
    assert_eq!(alignment_positions(7), [6, 22, 38]);
    assert_eq!(alignment_positions(15), [6, 26, 48, 70]);
    assert_eq!(alignment_positions(32), [6, 34, 60, 86, 112, 138]);
    assert_eq!(alignment_positions(36), [6, 24, 50, 76, 102, 128, 154]);
    assert_eq!(alignment_positions(40), [6, 30, 58, 86, 114, 142, 170]);
}

#[test]
fn byte_capacity_at_level_m_is_the_standards() {
    // ISO/IEC 18004, Table 7: byte mode, level M.
    for (version, capacity) in [(1u8, 14usize), (2, 26), (9, 180), (10, 213), (40, 2331)] {
        let fits = encode(&vec![b'a'; capacity]).unwrap();
        assert_eq!(fits.version, version, "{capacity} bytes");
        let over = encode(&vec![b'a'; capacity + 1]);
        if version < 40 {
            assert_eq!(over.unwrap().version, version + 1, "{} bytes", capacity + 1);
        } else {
            assert_eq!(over, Err(QrError::TooLong));
        }
    }
}

#[test]
fn finder_timing_and_dark_module_are_drawn() {
    let code = encode(b"hello").unwrap();
    assert_eq!((code.version, code.size), (1, 21));
    // A finder's top row, its separator, then the format bit column.
    let row: Vec<bool> = (0..8).map(|x| code.dark(x, 0)).collect();
    assert_eq!(row, [true, true, true, true, true, true, true, false]);
    let ring: Vec<bool> = (0..7).map(|x| code.dark(x, 1)).collect();
    assert_eq!(ring, [true, false, false, false, false, false, true]);
    let core: Vec<bool> = (0..7).map(|x| code.dark(x, 3)).collect();
    assert_eq!(core, [true, false, true, true, true, false, true]);
    for (cx, cy) in [(code.size - 7, 0), (0, code.size - 7)] {
        assert!((0..7).all(|i| code.dark(cx + i, cy) && code.dark(cx, cy + i)));
    }
    let timing: Vec<bool> = (8..code.size - 8).map(|x| code.dark(x, 6)).collect();
    assert!(timing.iter().enumerate().all(|(i, &d)| d == (i % 2 == 0)));
    let timing: Vec<bool> = (8..code.size - 8).map(|y| code.dark(6, y)).collect();
    assert!(timing.iter().enumerate().all(|(i, &d)| d == (i % 2 == 0)));
    assert!(code.dark(8, code.size - 8));
}

#[test]
fn penalty_scores_an_all_light_symbol_by_hand() {
    // 42 lines of one run of 21: 3 + 16 each. 400 2×2 blocks: 3 each.
    // No dark module: 50% from half, 10 points a 5% step.
    assert_eq!(penalty(21, &[false; 441]), 42 * 19 + 400 * 3 + 100);
}

#[test]
fn penalty_counts_a_finder_like_pattern_with_light_on_either_side() {
    let size = 21;
    let mut modules = vec![false; size * size];
    let all_light = penalty(size, &modules);
    for (i, d) in [true, false, true, true, true, false, true]
        .into_iter()
        .enumerate()
    {
        modules[10 * size + 7 + i] = d;
    }
    let before_run = penalty(size, &modules);
    // Light on both sides along its row, so 2 × 40, plus what the dark
    // modules change in runs, blocks and balance.
    let mut without = modules.clone();
    without[10 * size + 9] = false;
    assert!(before_run >= all_light.min(penalty(size, &without)) + 40);
}

#[test]
fn an_independent_decoder_reads_every_version_at_full_capacity() {
    for version in 1..=40u8 {
        // The most bytes this version holds; one more needs the next.
        let capacity = (data_codewords(version) * 8 - 4 - count_bits(version)) / 8;
        assert_ne!(
            encode(&vec![b'x'; capacity + 1]).map(|c| c.version),
            Ok(version)
        );
        let text: String = (0..capacity)
            .map(|i| (b'!' + (i % 90) as u8) as char)
            .collect();
        let code = encode(text.as_bytes()).unwrap();
        assert_eq!(code.version, version);
        let (meta, content) = decoded(&code);
        assert_eq!(meta.version.0, version as usize);
        assert_eq!(meta.mask, code.mask as u16);
        assert_eq!(content, text, "version {version}");
    }
}

#[test]
fn an_independent_decoder_reads_a_link_under_each_mask() {
    let link = "https://chat.example.com/link#Zx3k9QwErTyUiOp1aSdF.pQ8hX2mL0vB7nC4zJ6tY1rW3eK5uA9sD0fG2hJ4kL6";
    for mask in 0..8u8 {
        let code = encode_with(link.as_bytes(), Some(mask)).unwrap();
        let (meta, content) = decoded(&code);
        assert_eq!((meta.mask, meta.ecc_level), (mask as u16, 0), "mask {mask}");
        assert_eq!(content, link);
    }
}

#[test]
fn the_mask_chosen_has_the_lowest_penalty() {
    let text = b"https://b.example/link#abc.def";
    let chosen = encode(text).unwrap();
    for mask in 0..8u8 {
        let other = encode_with(text, Some(mask)).unwrap();
        assert!(penalty(chosen.size, &chosen.modules) <= penalty(other.size, &other.modules));
    }
}

#[test]
fn the_svg_draws_each_dark_module_inside_a_quiet_zone() {
    let code = encode(b"hi").unwrap();
    let svg = code.svg();
    assert!(svg.contains("viewBox=\"0 0 29 29\""));
    // Each square the path starts, as a module, is a dark module moved
    // past the quiet zone.
    let starts: std::collections::BTreeSet<(usize, usize)> = svg
        .split('M')
        .skip(1)
        .map(|square| {
            let (x, rest) = square.split_once(',').unwrap();
            let y: String = rest.chars().take_while(char::is_ascii_digit).collect();
            (x.parse().unwrap(), y.parse().unwrap())
        })
        .collect();
    let darks: std::collections::BTreeSet<(usize, usize)> = (0..21)
        .flat_map(|y| (0..21).map(move |x| (x, y)))
        .filter(|&(x, y)| code.dark(x, y))
        .map(|(x, y)| (x + 4, y + 4))
        .collect();
    assert_eq!(starts, darks);
}

#[test]
fn version_information_sits_in_both_blocks_least_significant_bit_first() {
    // ISO/IEC 18004 §7.10: bit 0 at the top left of the 3×6 block above
    // the bottom-left finder, down each column of 3, then to the next
    // column; the block left of the top-right finder is its transpose.
    let code = encode(&[b'v'; 110]).unwrap();
    assert_eq!(code.version, 7);
    let bits = version_bits(7);
    for i in 0..18 {
        let bit = (bits >> i) & 1 == 1;
        let (column, row) = (i / 3, code.size - 11 + i % 3);
        assert_eq!(code.dark(column, row), bit, "bottom-left bit {i}");
        assert_eq!(code.dark(row, column), bit, "top-right bit {i}");
    }
}

#[test]
fn the_second_format_copy_matches_the_first() {
    // ISO/IEC 18004 §7.9.1: bit i of the format information, least
    // significant first, in each copy.
    let code = encode(b"https://b.example/link#abc.def").unwrap();
    let n = code.size;
    let first = [
        (8, 0),
        (8, 1),
        (8, 2),
        (8, 3),
        (8, 4),
        (8, 5),
        (8, 7),
        (8, 8),
        (7, 8),
        (5, 8),
        (4, 8),
        (3, 8),
        (2, 8),
        (1, 8),
        (0, 8),
    ];
    let second: Vec<(usize, usize)> = (0..8)
        .map(|i| (n - 1 - i, 8))
        .chain((n - 7..n).map(|y| (8, y)))
        .collect();
    for i in 0..15 {
        let (a, b) = (first[i], second[i]);
        assert_eq!(code.dark(b.0, b.1), code.dark(a.0, a.1), "format bit {i}");
    }
    // And the first copy is the format word of the mask chosen.
    let bits = format_bits(code.mask);
    for (i, &(x, y)) in first.iter().enumerate() {
        assert_eq!(code.dark(x, y), (bits >> i) & 1 == 1, "first copy bit {i}");
    }
}
