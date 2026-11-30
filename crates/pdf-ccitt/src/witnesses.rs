//! Witnesses that share nothing with what they hold. To the code list: the
//! run codes and the mode codes typed again, apart and in another form,
//! from T.6's Tables 1 to 3, and an outside decoder reading each run code
//! and each mode code as the writer puts it. To the encoder: another
//! encoder's bytes (the `fax` crate's) on generated pages, the lengths those
//! pages code to, the outside decoder reading the pages back, a page 70,000
//! pixels wide among them, and T.4's worked examples of the coding (its
//! Figures 10 to 12), as the Recommendation draws them; and in Group 3, the
//! lengths the pages code to, and the outside decoder, strict and not,
//! reading each page back in each framing the encoder writes, a block of no
//! rows the one it can't be told the count of. To the decoder: the
//! outside decoder's rows of each page, painted a pixel at a time, and the
//! pixels of each page the encoder codes, read back; and in Group 3, the
//! outside decoder's rows of each page in each coding and framing, and
//! where the two decoders read the same data otherwise, each place pinned.

extern crate std;

use std::format;
use std::string::{String, ToString};
use std::vec;
use std::vec::Vec;

use crate::bits::Writer;
use crate::codes::{self, Code, Mode};
use crate::encoder::two_dimensional;
use crate::fuzz::{Frame, OnByte, Outside, RowCoding, group3_framed};
use crate::line::Line;
use crate::pages::{self, Page};
use crate::params::{Align, Coding, Params, Polarity};
use crate::reference::{self, Framing, Tags};
use crate::tables::{BLACK_ENCODE, HORIZONTAL, PASS, RunCodes, VERTICAL, WHITE_ENCODE};
use crate::{
    End, Fault, FaultKind, Options, PDFIUM_MAX_DIMENSION, decode, decode_into_with, encode,
};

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

/// `data` read by hayro-ccitt, strict, under `params`: its rows as their
/// changes, and the bytes read. Of `params` it's given the coding (Group 4,
/// or Group 3 one-dimensional or mixed), the columns, the rows (where
/// stated, else to the end-of-block pattern or the end), whether the
/// pattern may end the data, whether end-of-line codes are promised, and
/// whether rows start on a byte. The fuzz bodies' outside decoder in the
/// unit tests, as the fuzz targets' is there.
pub(crate) fn decoded(data: &[u8], params: &Params) -> Outside {
    decoded_as(data, params, true)
}

/// [`decoded`], strict or not: not strict as pdf-images reads fax images
/// with it, given what `params` say.
fn decoded_as(data: &[u8], params: &Params, strict: bool) -> Outside {
    let encoding = match params.coding {
        Coding::Group4 => hayro_ccitt::EncodingMode::Group4,
        Coding::Group3 => hayro_ccitt::EncodingMode::Group3_1D,
        Coding::Group3Mixed { .. } => hayro_ccitt::EncodingMode::Group3_2D,
    };
    let settings = hayro_ccitt::DecodeSettings {
        columns: params.columns,
        rows: params.rows.unwrap_or(0),
        end_of_block: params.end_of_block,
        end_of_line: params.end_of_line,
        rows_are_byte_aligned: params.align == Align::RowStart,
        encoding,
        strict,
    };
    let mut read = Rows(Vec::new());
    let mut context = hayro_ccitt::DecoderContext::new(settings);
    let used = hayro_ccitt::decode(data, &mut read, &mut context).map_err(|e| e.to_string())?;
    Ok((read.0, used))
}

/// A page's rows as their changes, a pixel at a time.
fn changes(page: &Page) -> Vec<Vec<u32>> {
    (0..page.height as usize)
        .map(|y| {
            let mut before = false;
            let mut changes = Vec::new();
            for x in 0..page.width as usize {
                if page.get(x, y) != before {
                    changes.push(x as u32);
                    before = !before;
                }
            }
            changes
        })
        .collect()
}

/// `page` coded by the `fax` crate's encoder, the end-of-facsimile block
/// after it: each row given as the colors of its pixels, no more than the
/// width (its encoder would read the bits past it), and no wider than
/// 32,767 (where two positions straddle 32,767 it takes the difference of
/// two `i16`s, which overflows).
fn by_fax(page: &Page) -> Vec<u8> {
    use fax::encoder::Encoder;
    use fax::{Color, VecWriter, slice_bits};
    assert!(page.width <= 32_767, "{}: too wide for fax", page.name);
    let mut encoder = Encoder::new(VecWriter::new());
    for row in page.data.chunks(page.stride) {
        let pixels = (slice_bits(row).take(page.width as usize))
            .map(|black| if black { Color::Black } else { Color::White });
        encoder.encode_line(pixels, page.width).unwrap();
    }
    encoder.finish().unwrap().finish()
}

/// A page of each kind at a size a test takes, some of them an odd width,
/// so that a row's last byte has bits past it; and text as wide as the
/// `fax` crate takes.
fn pages_of_each_kind() -> Vec<Page> {
    vec![
        pages::blank(1728, 40),
        pages::text(2550, 330, 300, 11),
        pages::text(1701, 700, 600, 12),
        pages::halftone(1001, 240),
        pages::alternating(999, 48),
        pages::checker(1000, 48),
        pages::noise(1003, 48, 13),
        pages::text(32_767, 160, 300, 14),
    ]
}

/// On a page of each kind, the encoder's bytes are those of the `fax`
/// crate's encoder, written apart from it; the same with every bit
/// complemented under the other polarity; and hayro-ccitt, strict, reads
/// every byte and gives each row back.
#[test]
fn a_page_of_each_kind_codes_as_fax_does_and_reads_back() {
    for page in pages_of_each_kind() {
        let what = format!("{} {}x{}", page.name, page.width, page.height);
        let params = Params::group4(page.width, Polarity::BlackIs1);
        let mut ours = Vec::new();
        let written = encode(&page.data, &params, &mut ours).unwrap();
        assert_eq!(ours, by_fax(&page), "{what}");

        let complement: Vec<u8> = page.data.iter().map(|b| !b).collect();
        let mut theirs = Vec::new();
        let white_is_1 = params.with_polarity(Polarity::WhiteIs1);
        encode(&complement, &white_is_1, &mut theirs).unwrap();
        assert_eq!(theirs, ours, "{what}: the complement");

        let (rows, used) = decoded(&ours, &written).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(used, ours.len(), "{what}: the bytes read");
        assert!(rows == changes(&page), "{what}: the rows read back");
    }
}

/// The pages the benchmarks time, and text 100,000 pixels wide, code to
/// the lengths recorded beside them: the pages are made as they were, and
/// the encoder's bytes, which libtiff's and another encoder's were, are
/// unmoved. The halftone has none recorded, its screen drawn by `sin` and
/// `cos`, which may round otherwise elsewhere.
#[test]
fn the_standard_pages_and_the_wide_one_code_to_their_recorded_lengths() {
    let mut coded = 0;
    let mut out = Vec::new();
    for page in pages::standard().into_iter().chain([pages::wide()]) {
        out.clear();
        let params = Params::group4(page.width, Polarity::BlackIs1);
        encode(&page.data, &params, &mut out).unwrap();
        if let Some(want) = page.coded {
            assert_eq!(out.len(), want, "{}", page.name);
            coded += 1;
        }
    }
    assert_eq!(coded, 7);
}

/// `row`'s pixels from `from` to `to` made black or white, black 1.
fn paint(row: &mut [u8], from: usize, to: usize, black: bool) {
    for x in from..to {
        let bit = 0x80 >> (x % 8);
        if black {
            row[x / 8] |= bit;
        } else {
            row[x / 8] &= !bit;
        }
    }
}

/// A page 70,000 pixels wide, past what PDFium draws, encoded with
/// overflow checks on (the tests' profile has them) and read back whole by
/// hayro-ccitt: 100 rows of text, every tenth row noise, and in each row a
/// black run of 4 near 32,767 and another near 65,535, each row's moved 3
/// or less from the row above's, so that vertical codes cross where a
/// position overflows an `i16` and a `u16`.
#[test]
fn a_page_70_000_wide_round_trips_through_an_outside_decoder() {
    const WIDTH: u32 = 70_000;
    const MOVES: [i64; 10] = [-2, 1, -1, 2, 0, 3, 1, -1, -3, 0];
    const { assert!(WIDTH > PDFIUM_MAX_DIMENSION) };
    let text = pages::text(WIDTH, 300, 300, 70_000);
    let stride = text.stride;
    let mut page = Page::new("wide", WIDTH, 100);
    // Rows 60 to 159 of it, which hold two lines of glyphs.
    page.data = text.data[60 * stride..160 * stride].to_vec();
    let mut draws = pages::Rng::new(7);
    for (y, row) in page.data.chunks_mut(stride).enumerate() {
        if y % 10 == 9 {
            row.iter_mut().for_each(|b| *b = draws.draw() as u8);
        }
        for edge in [32_767, 65_535] {
            let at = (edge + MOVES[y % MOVES.len()]) as usize;
            paint(row, edge as usize - 16, edge as usize + 16, false);
            paint(row, at, at + 4, true);
        }
    }
    let params = Params::group4(WIDTH, Polarity::BlackIs1);
    let mut ours = Vec::new();
    let written = encode(&page.data, &params, &mut ours).unwrap();
    assert_eq!(written.rows, Some(100));
    let (rows, used) = decoded(&ours, &written).unwrap();
    assert_eq!(used, ours.len(), "the bytes read");
    let want = changes(&page);
    // The first row's run starts 2 left of 32,767, the second's at 32,768.
    assert!(want[0].contains(&32_765) && want[1].contains(&32_768));
    assert!(rows == want, "the rows read back");
    assert!(painted(&page, &rows) == page.data, "their rows painted");
    read_back(&page, &ours, &written);
}

/// `rows`, each as its changes, painted a pixel at a time into rows of
/// `page`'s size, black 1, the bits past the width 0.
fn painted(page: &Page, rows: &[Vec<u32>]) -> Vec<u8> {
    let mut pixels = vec![0; page.data.len()];
    for (y, changes) in rows.iter().enumerate() {
        let row = &mut pixels[y * page.stride..(y + 1) * page.stride];
        // Black from each even change to the next, or to the row's end.
        for pair in changes.chunks(2) {
            let to = pair.get(1).copied().unwrap_or(page.width);
            paint(row, pair[0] as usize, to as usize, true);
        }
    }
    pixels
}

/// `coded`, the encoder's bytes of `page` under `written`, the parameters
/// it gave back, read back by this crate's decoder: the page's pixels,
/// every byte read and every row given, with no fault, by [`decode`] and
/// by `decode_into_with` a sink that keeps every fault.
fn read_back(page: &Page, coded: &[u8], written: &Params) {
    let what = format!("{} {}x{}", page.name, page.width, page.height);
    let decoded = decode(coded, written, &Options::DEFAULT);
    assert!(decoded.as_ref() == Ok(&page.data), "{what}: decoded");
    let mut pixels = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let got = decode_into_with(coded, written, &Options::DEFAULT, &mut pixels, &mut faults);
    let got = got.unwrap();
    assert!(pixels == page.data, "{what}: decoded into a buffer");
    assert_eq!(faults, [], "{what}");
    assert_eq!((got.rows, got.read), (page.height, coded.len()), "{what}");
    assert!(got.is_complete(), "{what}: {got:?}");
}

/// The pages the encoder is held to here: a page of each kind, and the
/// pages the benchmarks time with the wide one.
fn every_page() -> Vec<Page> {
    let mut every = pages_of_each_kind();
    every.extend(pages::standard());
    every.push(pages::wide());
    every
}

/// Every page the encoder codes here (each kind, the standard ones, text
/// 100,000 pixels wide; the page 70,000 wide is read back where it's made)
/// decodes back to its pixels, every byte read, every row given, no fault.
#[test]
fn every_page_the_encoder_codes_decodes_back_to_its_pixels() {
    let mut coded = Vec::new();
    for page in every_page() {
        coded.clear();
        let params = Params::group4(page.width, Polarity::BlackIs1);
        let written = encode(&page.data, &params, &mut coded).unwrap();
        read_back(&page, &coded, &written);
    }
}

/// On every page, hayro-ccitt's rows, strict, painted a pixel at a time,
/// are this crate's decoder's rows: two decoders and two painters, written
/// apart, on the same bytes.
#[test]
fn an_outside_decoders_rows_painted_are_the_decoders_on_every_page() {
    let mut coded = Vec::new();
    for page in every_page() {
        let what = format!("{} {}x{}", page.name, page.width, page.height);
        coded.clear();
        let params = Params::group4(page.width, Polarity::BlackIs1);
        let written = encode(&page.data, &params, &mut coded).unwrap();
        let (rows, _) = decoded(&coded, &written).unwrap_or_else(|e| panic!("{what}: {e}"));
        let ours = decode(&coded, &written, &Options::DEFAULT).unwrap();
        assert!(painted(&page, &rows) == ours, "{what}: their rows painted");
    }
}

/// The twelve framings the encoder writes in Group 3, `columns` wide, a 1
/// bit black, the mixed coding's by a cadence of `k`, each with its
/// number: in the one-dimensional coding (1 to 8) rows one after another,
/// each on a byte, each after an end-of-line code, and each after a code
/// that ends on a byte; in the mixed coding (9 to 12) the last two; each
/// without the return to control, then with it.
fn group3_written(columns: u32, k: u32) -> Vec<(u8, Params)> {
    let forms = [
        (false, Align::Unaligned),
        (false, Align::RowStart),
        (true, Align::Unaligned),
        (true, Align::EndOfLine),
    ];
    let mut all = Vec::new();
    for coding in [Coding::Group3, Coding::Group3Mixed { k }] {
        let mixed = coding != Coding::Group3;
        for (codes, align) in forms {
            if mixed && !codes {
                continue;
            }
            for end_of_block in [false, true] {
                let params = (Params::new(coding, columns, Polarity::BlackIs1))
                    .with_end_of_line(codes)
                    .with_align(align)
                    .with_end_of_block(end_of_block);
                all.push((all.len() as u8 + 1, params));
            }
        }
    }
    all
}

/// On a page of each kind, coded by the encoder in each Group 3 framing it
/// writes, the mixed coding's by cadences of 2 and of 4: hayro-ccitt reads
/// the page's rows and every byte, strict and as pdf-images reads fax
/// images with it, given the parameters the encoder gives back; and this
/// crate's decoder reads the page's pixels, every row and every byte with
/// no fault, under those parameters and under the block's `/DecodeParms`'.
#[test]
fn a_page_of_each_kind_coded_in_each_group_3_framing_reads_back_by_each_decoder() {
    let mut coded = Vec::new();
    for page in pages_of_each_kind() {
        let want = changes(&page);
        let mut framings = group3_written(page.width, 2);
        framings.extend((group3_written(page.width, 4).into_iter()).skip(8));
        assert_eq!(framings.len(), 16);
        for (n, params) in framings {
            let what = format!(
                "{} {}x{}, framing {n}, {:?}",
                page.name, page.width, page.height, params.coding
            );
            coded.clear();
            let written = encode(&page.data, &params, &mut coded).unwrap();
            assert_eq!(written, params.with_rows(page.height), "{what}");
            for strict in [true, false] {
                let (rows, used) = decoded_as(&coded, &written, strict)
                    .unwrap_or_else(|e| panic!("{what}, strict {strict}: {e}"));
                assert!(rows == want, "{what}, strict {strict}: hayro-ccitt's rows");
                assert_eq!(used, coded.len(), "{what}, strict {strict}: the bytes read");
            }
            read_back(&page, &coded, &written);
            read_back(&page, &coded, &Params::from(written.decode_parms()));
        }
    }
}

/// The one block the encoder writes that hayro-ccitt can't be given: one
/// of no rows, in each framing, which is nothing or the return to control
/// alone. A count of 0 is no count to it, so it reads a row first whatever
/// the data, as it does a block that opens with the pattern: strict, it
/// fails on each; not strict, it fails or gives a row. This crate's
/// decoder reads each as no row, every byte, with no fault, under the
/// parameters given back and under the block's `/DecodeParms`'.
#[test]
fn a_block_of_no_rows_is_the_one_an_outside_decoder_cant_be_told_the_count_of() {
    let none = Page::new("none", 1728, 0);
    for k in [2, 4] {
        for (n, params) in group3_written(none.width, k) {
            let what = format!("framing {n}, k {k}");
            let mut coded = Vec::new();
            let written = encode(&[], &params, &mut coded).unwrap();
            assert_eq!(written.rows, Some(0), "{what}");
            read_back(&none, &coded, &written);
            read_back(&none, &coded, &Params::from(written.decode_parms()));
            let strict = decoded(&coded, &written);
            assert!(strict.is_err(), "{what}: {strict:?}");
            if let Ok((rows, _)) = decoded_as(&coded, &written, false) {
                assert_eq!(rows.len(), 1, "{what}: not strict");
            }
        }
    }
}

/// The pages the benchmarks time, and text 100,000 pixels wide, code in
/// Group 3 to the lengths recorded beside them, as T.4 lays out a page
/// (each row after an end-of-line code, the return to control after the
/// last), each row coded alone and in the mixed coding by a cadence of 4;
/// and each decodes back to its pixels, every byte read, every row given,
/// no fault, the halftone, which has no length recorded, among them.
#[test]
fn the_standard_pages_and_the_wide_one_code_to_their_recorded_lengths_in_group_3() {
    let mut coded = 0;
    let mut out = Vec::new();
    for page in pages::standard().into_iter().chain([pages::wide()]) {
        for (coding, recorded) in [
            (Coding::Group3, page.coded_g3),
            (Coding::Group3Mixed { k: 4 }, page.coded_g3_mixed),
        ] {
            let params = Params::new(coding, page.width, Polarity::BlackIs1).with_end_of_line(true);
            let what = format!("{} {coding:?}", page.name);
            out.clear();
            let written = encode(&page.data, &params, &mut out).unwrap();
            if let Some(want) = recorded {
                assert_eq!(out.len(), want, "{what}");
                coded += 1;
            }
            let mut pixels = Vec::new();
            let mut faults: Vec<Fault> = Vec::new();
            let options = Options::DEFAULT;
            let got = decode_into_with(&out, &written, &options, &mut pixels, &mut faults);
            let got = got.unwrap();
            assert!(pixels == page.data, "{what}: decoded");
            assert_eq!(faults, [], "{what}");
            assert_eq!((got.rows, got.read), (page.height, out.len()), "{what}");
            assert!(got.is_complete(), "{what}: {got:?}");
        }
    }
    assert_eq!(coded, 14);
}

/// What T.4's coding examples print below a row: a mode, and a
/// horizontal mode's two runs.
#[derive(Clone, Copy, Debug)]
enum Coded {
    P,
    H(u32, u32),
    V(i8),
}

/// One of T.4's worked examples of the coding (its 4.2.5, Figures 10 to
/// 12), a row and the row above it as the figure draws them, each as its
/// black runs `[from, to)`, 0 the first pixel (T.4 numbers them from 1),
/// 1,728 pixels wide. The figures draw a part of a line, and its cells are
/// read where they're drawn; the rest of each line is ours, made as plain
/// as the cells drawn let it be: its codes are `before` and `after`, and
/// `caption` is what the figure prints, in its order.
struct Example {
    name: &'static str,
    above: &'static [(u32, u32)],
    below: &'static [(u32, u32)],
    before: &'static [Coded],
    caption: &'static [Coded],
    after: &'static [Coded],
    /// The code words the figure prints, where it prints them.
    printed: Option<&'static str>,
}

/// T.4, 4.2.5's examples. Figure 10 draws a line's first pixels, so its
/// rows go on as their last cells drawn to the line's end; Figure 11 its
/// last, so its rows are white before them but where the cells drawn and
/// the a0 marked need more; Figure 12 a stretch from inside a line, here
/// placed at its start, white after it, black after it in example 1, whose
/// last cells drawn are.
const EXAMPLES: [Example; 16] = {
    use Coded::{H, P, V};
    [
        Example {
            name: "Figure 10, example 1",
            above: &[(0, 1728)],
            below: &[(0, 1728)],
            before: &[],
            caption: &[V(0)],
            after: &[V(0)],
            printed: None,
        },
        Example {
            name: "Figure 10, example 2",
            above: &[(1, 1728)],
            below: &[(0, 1728)],
            before: &[],
            caption: &[V(-1)],
            after: &[V(0)],
            printed: None,
        },
        Example {
            name: "Figure 10, example 3",
            above: &[(0, 3)],
            below: &[],
            before: &[],
            caption: &[P],
            after: &[V(0)],
            printed: None,
        },
        Example {
            name: "Figure 10, example 4",
            above: &[(0, 1728)],
            below: &[(2, 1728)],
            before: &[],
            caption: &[V(2)],
            after: &[V(0)],
            printed: None,
        },
        Example {
            name: "Figure 10, example 5",
            above: &[(9, 1728)],
            below: &[(0, 3), (10, 1728)],
            before: &[],
            caption: &[H(0, 3), V(1)],
            after: &[V(0)],
            printed: None,
        },
        Example {
            name: "Figure 11, example 1",
            above: &[(1724, 1728)],
            below: &[(1724, 1728)],
            before: &[],
            caption: &[V(0), V(0)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 11, example 2",
            above: &[(1724, 1726)],
            below: &[(1724, 1728)],
            before: &[],
            caption: &[V(0), V(2)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 11, example 3",
            above: &[(1700, 1723)],
            below: &[(1700, 1723), (1726, 1728)],
            before: &[V(0)],
            caption: &[V(0), V(-2), V(0)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 11, example 4",
            above: &[(1724, 1728)],
            below: &[(1724, 1726)],
            before: &[],
            caption: &[V(0), V(-2), V(0)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 11, example 5",
            above: &[(1700, 1723), (1725, 1728)],
            below: &[(1700, 1723)],
            before: &[V(0)],
            caption: &[V(0), V(3)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 11, example 6",
            above: &[(1725, 1727)],
            below: &[],
            before: &[],
            caption: &[P, V(0)],
            after: &[],
            printed: None,
        },
        Example {
            // a0 is marked at 1720, where a horizontal code's second run
            // ends: the line before it is ours.
            name: "Figure 11, example 7",
            above: &[(1710, 1728)],
            below: &[(1700, 1720), (1722, 1728)],
            before: &[H(1700, 20)],
            caption: &[H(2, 6)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 11, example 8",
            above: &[(1700, 1721), (1723, 1728)],
            below: &[(1700, 1721)],
            before: &[V(0)],
            caption: &[V(0), H(7, 0)],
            after: &[],
            printed: None,
        },
        Example {
            name: "Figure 12, example 1",
            above: &[(2, 5), (7, 10), (11, 1728)],
            below: &[(5, 8), (11, 1728)],
            before: &[],
            caption: &[V(3), V(-2), V(0)],
            after: &[V(0)],
            printed: None,
        },
        Example {
            // a0 is marked at 2, where the row's first horizontal code
            // ends.
            name: "Figure 12, example 2",
            above: &[(4, 11)],
            below: &[(0, 2), (9, 11)],
            before: &[H(0, 2)],
            caption: &[H(7, 2)],
            after: &[V(0)],
            printed: None,
        },
        Example {
            // a0 is marked at 2, where the row's second vertical code puts
            // it.
            name: "Figure 12, example 3",
            above: &[(1, 3), (5, 7), (10, 12), (20, 24)],
            below: &[(1, 2), (9, 12), (15, 19)],
            before: &[V(0), V(-1)],
            caption: &[P, V(-1), V(0), H(3, 4), P],
            after: &[V(0)],
            printed: Some("0001 010 1 001 1000 011 0001"),
        },
    ]
};

/// The examples' rows are this wide, as T.4's lines are on a page of A4.
const EXAMPLE_WIDTH: u32 = 1728;

/// The code words of a run of `len` pixels, under 2624, from the second
/// typing above: the longest make-up code not longer, of the color's own and
/// the shared ones, then a terminating code.
fn typed_run(white: bool, len: u32, bits: &mut Vec<bool>) {
    assert!(len < 2624, "a run of {len}");
    let (terminating, own) = if white {
        (&WHITE_TERMINATING, &WHITE_MAKE_UP)
    } else {
        (&BLACK_TERMINATING, &BLACK_MAKE_UP)
    };
    let mut left = len;
    if left >= 64 {
        let &(run, code, digits) = (own.iter().chain(&SHARED_MAKE_UP))
            .filter(|&&(run, _, _)| u32::from(run) <= left)
            .max_by_key(|&&(run, _, _)| run)
            .unwrap();
        put_typed(code, digits, bits);
        left -= u32::from(run);
    }
    let (_, code, digits) = terminating[left as usize];
    put_typed(code, digits, bits);
}

/// `digits` binary digits of `code`, the highest first.
fn put_typed(code: u16, digits: u8, bits: &mut Vec<bool>) {
    bits.extend((0..digits).rev().map(|i| code >> i & 1 == 1));
}

/// The code words of `words`, from the second typing, a0 white or not
/// before them; a0's color after them.
fn typed(words: &[Coded], mut white: bool, bits: &mut Vec<bool>) -> bool {
    for &word in words {
        let mode = match word {
            Coded::P => Mode::Pass,
            Coded::H(..) => Mode::Horizontal,
            Coded::V(d) => Mode::Vertical(d),
        };
        let &(_, code, digits) = MODES.iter().find(|&&(m, _, _)| m == mode).unwrap();
        put_typed(code, digits, bits);
        match word {
            Coded::P => {}
            Coded::H(first, second) => {
                typed_run(white, first, bits);
                typed_run(!white, second, bits);
            }
            Coded::V(_) => white = !white,
        }
    }
    white
}

/// A row's black runs as its changes, and as its pixels.
fn row_of(runs: &[(u32, u32)]) -> (Vec<u32>, Vec<bool>) {
    let mut changes = Vec::new();
    let mut pixels = vec![false; EXAMPLE_WIDTH as usize];
    for &(from, to) in runs {
        changes.push(from);
        if to < EXAMPLE_WIDTH {
            changes.push(to);
        }
        pixels[from as usize..to as usize].fill(true);
    }
    (changes, pixels)
}

/// Bits as bytes, the last filled with zeros.
fn padded(bits: &[bool]) -> Vec<u8> {
    (bits.chunks(8))
        .map(|byte| (0..8).fold(0, |b, i| b << 1 | u8::from(byte.get(i) == Some(&true))))
        .collect()
}

/// T.4's worked examples (its Figures 10 to 12): each row coded against the
/// row above as the figure draws them, by the encoder's row coder and by
/// the reference coder, is the code words of the modes its caption prints,
/// with those of the line's parts the figure leaves out before and after
/// them, each written from the second typing of T.6's tables. Figure 12's
/// third example prints its code words, and they're those.
#[test]
fn t4s_worked_examples_code_as_the_figures_print() {
    for example in &EXAMPLES {
        let name = example.name;
        let (above, above_pixels) = row_of(example.above);
        let (below, below_pixels) = row_of(example.below);

        let mut want = Vec::new();
        let white = typed(example.before, true, &mut want);
        let at = want.len();
        let white = typed(example.caption, white, &mut want);
        let caption = want[at..].to_vec();
        typed(example.after, white, &mut want);

        let mut writer = Writer::new();
        let mut ours = Vec::new();
        let (reference_line, coding) = (
            Line::of(EXAMPLE_WIDTH, &above),
            Line::of(EXAMPLE_WIDTH, &below),
        );
        two_dimensional(
            &reference_line,
            &coding,
            EXAMPLE_WIDTH,
            &mut writer,
            &mut ours,
        );
        writer.pad(&mut ours);
        assert_eq!(ours, padded(&want), "{name}");

        let mut theirs = Vec::new();
        reference::row(&above_pixels, &below_pixels, &mut theirs);
        assert_eq!(theirs, want, "{name}: the reference coder");

        if let Some(printed) = example.printed {
            let digits: String = caption.iter().map(|&b| if b { '1' } else { '0' }).collect();
            assert_eq!(digits, printed.replace(' ', ""), "{name}: the code printed");
        }
    }
}

/// The framings a page is coded in, for Group 3: each a name, the writer's
/// frame for `rows` rows in `coding` (the mixed coding by a cadence of 4),
/// and the parameters a PDF would give it: rows one after another, with
/// the rows stated; a code before each row (T.4, 4.1.2), with the codes
/// promised and the rows stated, and with the return to control (4.1.4)
/// and no count; a code after each row, fill of 9 before each and the
/// return to control; rows on a byte with no codes (TIFF's compression 2);
/// each code ending on a byte (TIFF's fill), the return to control after
/// them, under each alignment; and codes and rows on a byte, the pad after
/// each row.
fn group3_framings(coding: Coding, columns: u32, rows: u32) -> Vec<(&'static str, Frame, Params)> {
    let row_coding = match coding {
        Coding::Group3 => RowCoding::Alone,
        _ => RowCoding::Tagged((0..rows).map(|i| i % 4 == 0).collect()),
    };
    let frame = |before, after, fill, pattern: usize, layout| Frame {
        coding: row_coding.clone(),
        before,
        after,
        fill,
        pattern: vec![true; pattern],
        last_tag: true,
        pattern_filled: true,
        layout,
    };
    let plain = Params::new(coding, columns, Polarity::BlackIs1);
    let stated = plain.with_rows(rows);
    let codes = stated.with_end_of_line(true);
    let on_a_byte = codes.with_align(Align::RowStart);
    vec![
        (
            "one after another",
            frame(false, false, 0, 0, OnByte::Nowhere),
            stated.with_end_of_block(false),
        ),
        (
            "a code before each",
            frame(true, false, 0, 0, OnByte::Nowhere),
            codes.with_end_of_block(false),
        ),
        (
            "a code before each, the return to control, no count",
            frame(true, false, 0, 6, OnByte::Nowhere),
            plain.with_end_of_line(true),
        ),
        (
            "a code after each, fill, the return to control",
            frame(false, true, 9, 5, OnByte::Nowhere),
            codes,
        ),
        (
            "on a byte, no codes",
            frame(false, false, 0, 0, OnByte::PadFirst),
            stated.with_align(Align::RowStart).with_end_of_block(false),
        ),
        (
            "each code ending on a byte, the return to control",
            frame(true, false, 0, 6, OnByte::CodeToByte),
            codes,
        ),
        (
            "each code ending on a byte, the rows on a byte",
            frame(true, false, 0, 6, OnByte::CodeToByte),
            on_a_byte,
        ),
        (
            "codes and rows on a byte",
            frame(true, false, 0, 0, OnByte::PadFirst),
            on_a_byte.with_end_of_block(false),
        ),
    ]
}

/// On a page of each kind, in each Group 3 coding and each framing of
/// [`group3_framings`], written by the fuzz bodies' Group 3 writer over the
/// encoder's coders: hayro-ccitt, strict, reads the rows of the page, and
/// this crate's decoder the page's pixels, every byte, with no fault.
#[test]
fn a_page_of_each_kind_in_each_group_3_coding_and_framing_reads_as_an_outside_decoder_reads_it() {
    for page in pages_of_each_kind() {
        let want = changes(&page);
        for coding in [Coding::Group3, Coding::Group3Mixed { k: 4 }] {
            for (name, frame, params) in group3_framings(coding, page.width, page.height) {
                let what = format!(
                    "{} {}x{}, {coding:?}, {name}",
                    page.name, page.width, page.height
                );
                let data = group3_framed(&page.data, page.width, Polarity::BlackIs1, &frame);
                let (rows, _) = decoded(&data, &params).unwrap_or_else(|e| panic!("{what}: {e}"));
                assert!(rows == want, "{what}: hayro-ccitt's rows");
                read_back(&page, &data, &params);
            }
        }
    }
}

/// `rows`, 16 wide, coded alone, or in the mixed coding by a cadence of 2,
/// as bits: framed as `framing` has it, the coding's tags put in.
fn group3_bits(rows: &[&[bool]], mixed: bool, framing: Framing) -> Vec<bool> {
    let tags = if mixed { Tags::Cadence(2) } else { Tags::None };
    reference::group3(16, rows, &Framing { tags, ..framing })
}

/// Four rows 16 wide: black at each end, white, a run across the middle,
/// and the first again.
const FOUR: [&str; 4] = [
    "##............##",
    "................",
    "....########....",
    "##............##",
];

/// [`FOUR`]'s rows as pixels, and as their changes.
fn four() -> (Vec<Vec<bool>>, Vec<Vec<u32>>) {
    let pixels: Vec<Vec<bool>> = (FOUR.iter())
        .map(|row| row.bytes().map(|pixel| pixel == b'#').collect())
        .collect();
    let changes = (pixels.iter())
        .map(|row| {
            (0..row.len())
                .filter(|&x| row[x] != (x > 0 && row[x - 1]))
                .map(|x| x as u32)
                .collect()
        })
        .collect();
    (pixels, changes)
}

/// This crate's decoder's rows of `data`, as their changes, how it ended,
/// and its faults.
fn ours(data: &[u8], params: &Params) -> (Vec<Vec<u32>>, crate::Decoded, Vec<Fault>) {
    let mut faults = Vec::new();
    let options = Options::DEFAULT;
    let mut decoder = crate::Decoder::with_sink(data, params, &options, &mut faults).unwrap();
    let mut rows = Vec::new();
    while let Some(row) = decoder.next_row() {
        let line = row.line();
        rows.push(line.with_sentinels()[..line.len()].to_vec());
    }
    let decoded = decoder.finish();
    (rows, decoded, faults)
}

/// Where no end-of-block pattern is promised, six end-of-line codes end the
/// data for this crate's decoder all the same, said
/// ([`FaultKind::StrayEndOfBlock`], and the rows stated missing): the rows
/// before them are given, and none after. hayro-ccitt, strict, reads on
/// past them to the rows stated, in each coding: rows, a code before
/// each, the six; then rows, a code after each.
#[test]
fn rows_after_a_pattern_not_promised_are_an_outside_decoders_and_not_this_ones() {
    let (pixels, changes) = four();
    let rows: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    for (mixed, coding) in [
        (false, Coding::Group3),
        (true, Coding::Group3Mixed { k: 2 }),
    ] {
        let mut bits = group3_bits(
            &rows[..2],
            mixed,
            Framing {
                before: true,
                pattern: vec![true; 6],
                ..Framing::bare()
            },
        );
        bits.extend(group3_bits(
            &rows[2..],
            mixed,
            Framing {
                after: true,
                ..Framing::bare()
            },
        ));
        let data = reference::bytes(&bits);
        let params = Params::new(coding, 16, Polarity::BlackIs1)
            .with_rows(4)
            .with_end_of_line(true)
            .with_end_of_block(false);
        let (rows, decoded, faults) = ours(&data, &params);
        assert_eq!(rows, changes[..2], "{coding:?}");
        assert_eq!(decoded.end, End::EndOfBlock, "{coding:?}");
        let kinds: Vec<FaultKind> = faults.iter().map(|f| f.kind).collect();
        let stray = [FaultKind::StrayEndOfBlock, FaultKind::MissingRows];
        assert_eq!(kinds, stray, "{coding:?}");
        let (theirs, _) = decoded_by_hayro(&data, &params).unwrap();
        assert_eq!(theirs, changes, "{coding:?}");
    }
}

/// [`decoded`], under another name where the crate's own is beside it.
fn decoded_by_hayro(data: &[u8], params: &Params) -> Outside {
    decoded(data, params)
}

/// Data that opens with an end-of-line code where none is promised, and
/// then has a row with none before it: this crate's decoder reads every row
/// clean, no code being promised; hayro-ccitt, strict, takes the opening
/// code for the data's having codes, and refuses the row with none.
#[test]
fn data_that_opens_with_a_code_none_promised_reads_clean_where_an_outside_decoder_refuses_it() {
    let (pixels, changes) = four();
    let rows: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    for (mixed, coding) in [
        (false, Coding::Group3),
        (true, Coding::Group3Mixed { k: 2 }),
    ] {
        let mut bits = group3_bits(
            &rows[..1],
            mixed,
            Framing {
                before: true,
                ..Framing::bare()
            },
        );
        // In the mixed coding the cadence starts again: the second row
        // is coded alone, the third against it.
        bits.extend(group3_bits(&rows[1..], mixed, Framing::bare()));
        let data = reference::bytes(&bits);
        let params = Params::new(coding, 16, Polarity::BlackIs1)
            .with_rows(4)
            .with_end_of_block(false);
        let (rows, decoded, faults) = ours(&data, &params);
        assert_eq!(rows, changes, "{coding:?}");
        assert_eq!(faults, [], "{coding:?}");
        assert!(decoded.is_complete(), "{coding:?}: {decoded:?}");
        let theirs = decoded_by_hayro(&data, &params);
        assert!(theirs.is_err(), "{coding:?}: {theirs:?}");
        // Promised, the same rows, and the row with no code before it said.
        let (again, _, faults) = ours(&data, &params.with_end_of_line(true));
        assert_eq!(again, rows, "{coding:?}");
        assert!(
            faults.iter().any(|f| f.kind == FaultKind::NoEndOfLine),
            "{coding:?}"
        );
    }
}

/// A block whose first codes are the return to control gives this crate's
/// decoder no row, ended at the pattern; hayro-ccitt reads a row first
/// whatever the data, so it takes the six for codes before a first row:
/// in the one-dimensional coding it reads the rows that follow them, and
/// with none, or in the mixed coding, where it reads one code and then a
/// tag of 1 and a code where a row is to begin, it fails.
#[test]
fn a_block_that_opens_with_the_pattern_gives_no_row_where_an_outside_decoder_reads_one() {
    let (pixels, changes) = four();
    let rows: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    for (mixed, coding) in [
        (false, Coding::Group3),
        (true, Coding::Group3Mixed { k: 2 }),
    ] {
        let pattern = Framing {
            pattern: vec![true; 6],
            ..Framing::bare()
        };
        let params = Params::new(coding, 16, Polarity::BlackIs1).with_end_of_line(true);
        let alone = reference::bytes(&group3_bits(&[], mixed, pattern.clone()));
        let mut bits = group3_bits(&[], mixed, pattern);
        bits.extend(group3_bits(
            &rows,
            mixed,
            Framing {
                before: true,
                ..Framing::bare()
            },
        ));
        let then_rows = reference::bytes(&bits);
        for data in [&alone, &then_rows] {
            let (rows, decoded, faults) = ours(data, &params);
            assert_eq!(
                (rows.len(), decoded.end),
                (0, End::EndOfBlock),
                "{coding:?}"
            );
            assert_eq!(faults, [], "{coding:?}");
        }
        assert!(decoded_by_hayro(&alone, &params).is_err(), "{coding:?}");
        let theirs = decoded_by_hayro(&then_rows, &params);
        if mixed {
            assert!(theirs.is_err(), "{coding:?}: {theirs:?}");
        } else {
            assert_eq!(theirs.unwrap().0, changes, "{coding:?}");
        }
    }
}

/// With end-of-line codes, no count stated and no end-of-block pattern,
/// zeros to the last byte's end after the last row are the data's end
/// (ISO 32000-2, 7.4.6, and Table 11's `/Rows`): this crate's decoder ends
/// there ([`End::Data`]), every row given, clean. hayro-ccitt, strict,
/// whose end is by the byte, takes them for more and fails, after every
/// row; with none after the last row it reads to the end. Fill of 0 to 7
/// zeros before the first code moves where the rows end.
#[test]
fn zeros_to_the_last_bytes_end_are_the_datas_end_where_an_outside_decoder_reads_on() {
    let (pixels, changes) = four();
    let rows: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    let mut lefts = Vec::new();
    for fill in 0..8 {
        let mut bits = vec![false; fill];
        bits.extend(group3_bits(
            &rows,
            false,
            Framing {
                before: true,
                ..Framing::bare()
            },
        ));
        let data = reference::bytes(&bits);
        let left = data.len() * 8 - bits.len();
        lefts.push(left);
        let params = Params::new(Coding::Group3, 16, Polarity::BlackIs1)
            .with_end_of_line(true)
            .with_end_of_block(false);
        let (rows, decoded, faults) = ours(&data, &params);
        assert_eq!(rows, changes, "{left} bits left");
        assert_eq!(decoded.end, End::Data, "{left} bits left");
        assert!(decoded.is_complete(), "{left} bits left");
        assert_eq!(faults, [], "{left} bits left");
        let theirs = decoded_by_hayro(&data, &params);
        if left == 0 {
            assert_eq!(theirs.unwrap().0, changes, "{left} bits left");
        } else {
            assert!(theirs.is_err(), "{left} bits left: {theirs:?}");
        }
    }
    lefts.sort_unstable();
    assert_eq!(lefts, [0, 1, 2, 3, 4, 5, 6, 7]);
}
