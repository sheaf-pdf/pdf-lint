//! Two witnesses to the code list that don't read it: the run codes and
//! the mode codes typed again, apart and in another form, from T.6's Tables
//! 1 to 3, and an outside decoder reading each run code and each mode code
//! as the writer puts it.

extern crate std;

use std::vec;
use std::vec::Vec;

use crate::bits::Writer;
use crate::codes::{self, Code, Mode};
use crate::tables::{BLACK_ENCODE, HORIZONTAL, PASS, RunCodes, VERTICAL, WHITE_ENCODE};

/// A run code as `(run, bits, length)`: the code word read as a binary
/// number, and how many digits it has.
type Typed = (u16, u16, u8);

/// A table of the code list, its rows as `codes` has them.
type Listed = &'static [(u16, &'static [u8])];

/// T.6, Table 2, white: terminating codes for runs 0 to 63.
const WHITE_TERMINATING: [Typed; 64] = [
    (0, 0x35, 8),
    (1, 0x07, 6),
    (2, 0x7, 4),
    (3, 0x8, 4),
    (4, 0xB, 4),
    (5, 0xC, 4),
    (6, 0xE, 4),
    (7, 0xF, 4),
    (8, 0x13, 5),
    (9, 0x14, 5),
    (10, 0x07, 5),
    (11, 0x08, 5),
    (12, 0x08, 6),
    (13, 0x03, 6),
    (14, 0x34, 6),
    (15, 0x35, 6),
    (16, 0x2A, 6),
    (17, 0x2B, 6),
    (18, 0x27, 7),
    (19, 0x0C, 7),
    (20, 0x08, 7),
    (21, 0x17, 7),
    (22, 0x03, 7),
    (23, 0x04, 7),
    (24, 0x28, 7),
    (25, 0x2B, 7),
    (26, 0x13, 7),
    (27, 0x24, 7),
    (28, 0x18, 7),
    (29, 0x02, 8),
    (30, 0x03, 8),
    (31, 0x1A, 8),
    (32, 0x1B, 8),
    (33, 0x12, 8),
    (34, 0x13, 8),
    (35, 0x14, 8),
    (36, 0x15, 8),
    (37, 0x16, 8),
    (38, 0x17, 8),
    (39, 0x28, 8),
    (40, 0x29, 8),
    (41, 0x2A, 8),
    (42, 0x2B, 8),
    (43, 0x2C, 8),
    (44, 0x2D, 8),
    (45, 0x04, 8),
    (46, 0x05, 8),
    (47, 0x0A, 8),
    (48, 0x0B, 8),
    (49, 0x52, 8),
    (50, 0x53, 8),
    (51, 0x54, 8),
    (52, 0x55, 8),
    (53, 0x24, 8),
    (54, 0x25, 8),
    (55, 0x58, 8),
    (56, 0x59, 8),
    (57, 0x5A, 8),
    (58, 0x5B, 8),
    (59, 0x4A, 8),
    (60, 0x4B, 8),
    (61, 0x32, 8),
    (62, 0x33, 8),
    (63, 0x34, 8),
];

/// T.6, Table 2, black: terminating codes for runs 0 to 63.
const BLACK_TERMINATING: [Typed; 64] = [
    (0, 0x037, 10),
    (1, 0x2, 3),
    (2, 0x3, 2),
    (3, 0x2, 2),
    (4, 0x3, 3),
    (5, 0x3, 4),
    (6, 0x2, 4),
    (7, 0x03, 5),
    (8, 0x05, 6),
    (9, 0x04, 6),
    (10, 0x04, 7),
    (11, 0x05, 7),
    (12, 0x07, 7),
    (13, 0x04, 8),
    (14, 0x07, 8),
    (15, 0x018, 9),
    (16, 0x017, 10),
    (17, 0x018, 10),
    (18, 0x008, 10),
    (19, 0x067, 11),
    (20, 0x068, 11),
    (21, 0x06C, 11),
    (22, 0x037, 11),
    (23, 0x028, 11),
    (24, 0x017, 11),
    (25, 0x018, 11),
    (26, 0x0CA, 12),
    (27, 0x0CB, 12),
    (28, 0x0CC, 12),
    (29, 0x0CD, 12),
    (30, 0x068, 12),
    (31, 0x069, 12),
    (32, 0x06A, 12),
    (33, 0x06B, 12),
    (34, 0x0D2, 12),
    (35, 0x0D3, 12),
    (36, 0x0D4, 12),
    (37, 0x0D5, 12),
    (38, 0x0D6, 12),
    (39, 0x0D7, 12),
    (40, 0x06C, 12),
    (41, 0x06D, 12),
    (42, 0x0DA, 12),
    (43, 0x0DB, 12),
    (44, 0x054, 12),
    (45, 0x055, 12),
    (46, 0x056, 12),
    (47, 0x057, 12),
    (48, 0x064, 12),
    (49, 0x065, 12),
    (50, 0x052, 12),
    (51, 0x053, 12),
    (52, 0x024, 12),
    (53, 0x037, 12),
    (54, 0x038, 12),
    (55, 0x027, 12),
    (56, 0x028, 12),
    (57, 0x058, 12),
    (58, 0x059, 12),
    (59, 0x02B, 12),
    (60, 0x02C, 12),
    (61, 0x05A, 12),
    (62, 0x066, 12),
    (63, 0x067, 12),
];

/// T.6, Table 3, white: make-up codes for runs 64 to 1728.
const WHITE_MAKE_UP: [Typed; 27] = [
    (64, 0x1B, 5),
    (128, 0x12, 5),
    (192, 0x17, 6),
    (256, 0x37, 7),
    (320, 0x36, 8),
    (384, 0x37, 8),
    (448, 0x64, 8),
    (512, 0x65, 8),
    (576, 0x68, 8),
    (640, 0x67, 8),
    (704, 0x0CC, 9),
    (768, 0x0CD, 9),
    (832, 0x0D2, 9),
    (896, 0x0D3, 9),
    (960, 0x0D4, 9),
    (1024, 0x0D5, 9),
    (1088, 0x0D6, 9),
    (1152, 0x0D7, 9),
    (1216, 0x0D8, 9),
    (1280, 0x0D9, 9),
    (1344, 0x0DA, 9),
    (1408, 0x0DB, 9),
    (1472, 0x098, 9),
    (1536, 0x099, 9),
    (1600, 0x09A, 9),
    (1664, 0x18, 6),
    (1728, 0x09B, 9),
];

/// T.6, Table 3, black: make-up codes for runs 64 to 1728.
const BLACK_MAKE_UP: [Typed; 27] = [
    (64, 0x00F, 10),
    (128, 0x0C8, 12),
    (192, 0x0C9, 12),
    (256, 0x05B, 12),
    (320, 0x033, 12),
    (384, 0x034, 12),
    (448, 0x035, 12),
    (512, 0x06C, 13),
    (576, 0x06D, 13),
    (640, 0x04A, 13),
    (704, 0x04B, 13),
    (768, 0x04C, 13),
    (832, 0x04D, 13),
    (896, 0x072, 13),
    (960, 0x073, 13),
    (1024, 0x074, 13),
    (1088, 0x075, 13),
    (1152, 0x076, 13),
    (1216, 0x077, 13),
    (1280, 0x052, 13),
    (1344, 0x053, 13),
    (1408, 0x054, 13),
    (1472, 0x055, 13),
    (1536, 0x05A, 13),
    (1600, 0x05B, 13),
    (1664, 0x064, 13),
    (1728, 0x065, 13),
];

/// T.6, Table 3: the make-up codes for runs 1792 to 2560, the same for
/// both colors.
const SHARED_MAKE_UP: [Typed; 13] = [
    (1792, 0x008, 11),
    (1856, 0x00C, 11),
    (1920, 0x00D, 11),
    (1984, 0x012, 12),
    (2048, 0x013, 12),
    (2112, 0x014, 12),
    (2176, 0x015, 12),
    (2240, 0x016, 12),
    (2304, 0x017, 12),
    (2368, 0x01C, 12),
    (2432, 0x01D, 12),
    (2496, 0x01E, 12),
    (2560, 0x01F, 12),
];

/// T.6, Table 1: the mode codes as `(mode, bits, length)`, in the table's
/// order. `V(0)` is `Vertical(0)`, `VR(n)` is `Vertical(n)` and `VL(n)` is
/// `Vertical(-n)`.
const MODES: [(Mode, u16, u8); 9] = [
    (Mode::Pass, 0x1, 4),
    (Mode::Horizontal, 0x1, 3),
    (Mode::Vertical(0), 0x1, 1),
    (Mode::Vertical(1), 0x3, 3),
    (Mode::Vertical(2), 0x03, 6),
    (Mode::Vertical(3), 0x03, 7),
    (Mode::Vertical(-1), 0x2, 3),
    (Mode::Vertical(-2), 0x02, 6),
    (Mode::Vertical(-3), 0x02, 7),
];

/// T.6, Table 1: what begins an extension, without the three bits that
/// say which, as `(bits, length)`.
const EXTENSION: (u16, u8) = (0x01, 7);

/// T.6, 2.4.1.1: the end-of-facsimile block, two end-of-line codes, as
/// `(bits, length)`.
const END_OF_BLOCK: (u32, u8) = (0x00_1001, 24);

/// Each run code of the list is the second typing's, its run, bits and
/// length, row for row and table for table.
#[test]
fn the_second_typing_is_the_lists() {
    let typings: [(&str, &[Typed], Listed); 5] = [
        (
            "white terminating",
            &WHITE_TERMINATING,
            codes::WHITE_TERMINATING,
        ),
        (
            "black terminating",
            &BLACK_TERMINATING,
            codes::BLACK_TERMINATING,
        ),
        ("white make-up", &WHITE_MAKE_UP, codes::WHITE_MAKE_UP),
        ("black make-up", &BLACK_MAKE_UP, codes::BLACK_MAKE_UP),
        ("shared make-up", &SHARED_MAKE_UP, codes::SHARED_MAKE_UP),
    ];
    for (name, typed, list) in typings {
        assert_eq!(typed.len(), list.len(), "{name}");
        for (&(run, bits, len), &(listed, digits)) in typed.iter().zip(list) {
            let code = codes::code(digits);
            assert_eq!(
                (listed, code.bits, code.len),
                (run, bits, len),
                "{name} {run}"
            );
        }
    }
}

/// Each mode code of the list is the second typing's, its mode, bits and
/// length, row for row; the two-dimensional extension prefix is; and two
/// of the end-of-line code are the end-of-facsimile block.
#[test]
fn the_second_typing_is_the_lists_modes() {
    assert_eq!(MODES.len(), codes::MODES.len());
    for (&(mode, bits, len), &(listed, digits)) in MODES.iter().zip(codes::MODES) {
        let code = codes::code(digits);
        assert_eq!((listed, code.bits, code.len), (mode, bits, len), "{mode:?}");
    }
    let extension = codes::code(codes::EXTENSION_2D);
    assert_eq!((extension.bits, extension.len), EXTENSION);
    let end_of_line = codes::code(codes::END_OF_LINE);
    let twice = u32::from(end_of_line.bits) << end_of_line.len | u32::from(end_of_line.bits);
    assert_eq!((twice, 2 * end_of_line.len), END_OF_BLOCK);
}

/// The rows an outside decoder gives, each as its changes.
struct Rows(Vec<Vec<u32>>);

impl hayro_ccitt::Decoder for Rows {
    fn push_row(&mut self, changes: &[u32]) {
        self.0.push(changes.to_vec());
    }
}

/// `codes`, written by [`Writer`] and padded to a byte.
fn written(codes: &[Code]) -> Vec<u8> {
    let mut writer = Writer::new();
    let mut out = Vec::new();
    for code in codes {
        writer.put(code.bits.into(), code.len.into(), &mut out);
    }
    writer.pad(&mut out);
    out
}

/// Each color's run codes, all 2 x 104, written by [`Writer`] as one row
/// of a Group 3 one-dimensional stream (one row, no end-of-line code, no
/// end of block), read by hayro-ccitt, strict, as a row whose changes name
/// the run. A row of all white has no change whatever its width, so each
/// row is the run and then one pixel of the other color: `[n]` for a
/// white run of `n`, and `[0, n]` for a black one, after a white run of
/// none. A make-up code is followed by a terminating code (T.4, 4.1.1).
/// The two codes for a run of none are met where they're lawful: white's
/// opening a row that starts black, black's after a black make-up code.
#[test]
fn an_outside_decoder_reads_each_run_code_as_its_run() {
    let (white, black): (&RunCodes, &RunCodes) = (&WHITE_ENCODE, &BLACK_ENCODE);
    // Each row's color and run, its codes, and the changes it reads as.
    let mut rows: Vec<(&str, u16, Vec<Code>, Vec<u32>)> = Vec::new();
    for run in 0..64 {
        let i = usize::from(run);
        let codes = vec![white.terminating[i], black.terminating[1]];
        rows.push(("white", run, codes, vec![run.into()]));
        // Black's code for none, after a black make-up code.
        let (runs, changes) = if run == 0 {
            (vec![black.make_up[1], black.terminating[0]], vec![0, 64])
        } else {
            (vec![black.terminating[i]], vec![0, run.into()])
        };
        let codes = [&[white.terminating[0]], &runs[..], &[white.terminating[1]]];
        rows.push(("black", run, codes.concat(), changes));
    }
    for n in 1..=40 {
        let run = 64 * n;
        let n = usize::from(n);
        let codes = vec![white.make_up[n], white.terminating[0], black.terminating[1]];
        rows.push(("white", run, codes, vec![run.into()]));
        let codes = [
            white.terminating[0],
            black.make_up[n],
            black.terminating[0],
            white.terminating[1],
        ];
        rows.push(("black", run, codes.to_vec(), vec![0, run.into()]));
    }
    assert_eq!(rows.len(), 2 * 104);

    for (color, run, codes, changes) in rows {
        let data = written(&codes);
        // One pixel past the run's last change.
        let columns = changes.last().map_or(1, |last| last + 1);
        let settings = hayro_ccitt::DecodeSettings {
            columns,
            rows: 1,
            end_of_block: false,
            end_of_line: false,
            rows_are_byte_aligned: false,
            encoding: hayro_ccitt::EncodingMode::Group3_1D,
            strict: true,
        };
        let mut read = Rows(Vec::new());
        let mut context = hayro_ccitt::DecoderContext::new(settings);
        let used = hayro_ccitt::decode(&data, &mut read, &mut context)
            .unwrap_or_else(|e| panic!("{color} {run}: {e}"));
        assert_eq!(read.0, [changes], "{color} {run}");
        assert_eq!(used, data.len(), "{color} {run}: the bytes read");
    }
}

/// `data` read by hayro-ccitt, strict, as Group 4: `rows` rows of 16
/// pixels, no end of block. Each row as its changes, and every byte read.
fn group4_rows(data: &[u8], rows: u32, name: &str) -> Vec<Vec<u32>> {
    let settings = hayro_ccitt::DecodeSettings {
        columns: 16,
        rows,
        end_of_block: false,
        end_of_line: false,
        rows_are_byte_aligned: false,
        encoding: hayro_ccitt::EncodingMode::Group4,
        strict: true,
    };
    let mut read = Rows(Vec::new());
    let mut context = hayro_ccitt::DecoderContext::new(settings);
    let used = hayro_ccitt::decode(data, &mut read, &mut context)
        .unwrap_or_else(|e| panic!("{name}: {e}"));
    assert_eq!(used, data.len(), "{name}: the bytes read");
    read.0
}

/// Each of the nine mode codes, as the encode tables have it and
/// [`Writer`] puts it, read by hayro-ccitt, strict, as its mode: Group 4,
/// two rows of 16 pixels, no end of block. The first row is horizontal
/// mode, white 8 and black 4, then `V(0)` to the row's end, so its changes
/// are 8 and 12. A second row of `V(d)`, `V(0)`, `V(0)` changes at `8 + d`
/// and 12, for each `d` from 3 left to 3 right; and one of pass, then
/// horizontal mode, white 2 and black 1, then `V(0)`, goes on from under
/// 12 and changes at 14 and 15.
#[test]
fn an_outside_decoder_reads_each_mode_code_as_its_mode() {
    let (white, black): (&RunCodes, &RunCodes) = (&WHITE_ENCODE, &BLACK_ENCODE);
    let first = [
        HORIZONTAL,
        white.terminating[8],
        black.terminating[4],
        VERTICAL[3],
    ];
    for (i, d) in (-3i32..=3).enumerate() {
        let codes = [&first[..], &[VERTICAL[i], VERTICAL[3], VERTICAL[3]]].concat();
        let rows = group4_rows(&written(&codes), 2, "vertical");
        assert_eq!(rows, [vec![8, 12], vec![(8 + d) as u32, 12]], "V({d})");
    }
    let second = [
        PASS,
        HORIZONTAL,
        white.terminating[2],
        black.terminating[1],
        VERTICAL[3],
    ];
    let codes = [&first[..], &second[..]].concat();
    let rows = group4_rows(&written(&codes), 2, "pass");
    assert_eq!(rows, [vec![8, 12], vec![14, 15]], "P");
}
