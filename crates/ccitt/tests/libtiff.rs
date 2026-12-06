//! libtiff as a witness to the encoder and the decoder: its `tiffcp` codes
//! each generated page to the encoder's bytes, in Group 4, in Group 3's two
//! codings with and without fill (TIFF's compression 3) and in TIFF's
//! compression 2, Group 3's rows each on a byte with no end-of-line code,
//! in one strip and in Group 3 in strips of 32 rows too, and decodes the
//! encoder's bytes back to the page in each; and what it codes, in one
//! strip or in strips of 32 rows, the decoder reads back to the page, in
//! each of those. Ignored, as `tiffcp` is an outside tool: `just
//! test-libtiff` runs them, the `tiffcp` named in `CCITT_TIFFCP`.
//!
//! Each page goes to `tiffcp` as a TIFF of one strip, uncompressed or coded
//! by the encoder, ten tags, a 1 bit black (PhotometricInterpretation 0),
//! the leftmost pixel in a byte's high bit (FillOrder 1); in compression 3
//! with T4Options too, which say the coding and the fill (TIFF 6.0,
//! section 11), and where a test asks for libtiff's cadence of 4, a
//! vertical resolution above 150. `tiffcp` is told the rows of a strip
//! (`-r`), the page's height where it's to write one strip, without which
//! it may cut the page into strips.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use ccitt::tiff::{Compression, FillOrder, Photometric, T4Options, TiffParams};
use ccitt::{Align, Coding, Fault, Options, Params, Polarity, decode_into_with, encode};

// The unit tests use all of it; these, the standard pages and the wide one.
#[allow(dead_code)]
#[path = "../src/pages.rs"]
mod pages;

use pages::Page;

/// The `tiffcp` named in `CCITT_TIFFCP`.
fn tiffcp() -> PathBuf {
    env::var_os("CCITT_TIFFCP")
        .expect("CCITT_TIFFCP names libtiff's tiffcp (`just test-libtiff`)")
        .into()
}

/// A folder of this test's own under the target's.
fn folder() -> PathBuf {
    let folder = Path::new(env!("CARGO_TARGET_TMPDIR")).join("libtiff");
    fs::create_dir_all(&folder).unwrap();
    folder
}

/// TIFF's Compression: none, and CCITT T.6 (Group 4).
const UNCOMPRESSED: u16 = 1;
const GROUP_4: u16 = 4;
/// TIFF's Compression 2: Group 3's one-dimensional rows, each on a byte,
/// with no end-of-line code.
const ROWS_ON_A_BYTE: u16 = 2;
/// TIFF's Compression 3: Group 3 as T4Options say, an end-of-line code
/// before each row.
const GROUP_3: u16 = 3;

/// T4Options' bits (TIFF 6.0, section 11): bit 0, the two-dimensional
/// coding, the mixed; bit 2, fill before each end-of-line code so that it
/// ends on a byte.
const TWO_DIMENSIONAL: u32 = 1;
const FILL: u32 = 4;

/// The types of a TIFF tag's values that the tests write.
const SHORT: u16 = 3;
const LONG: u16 = 4;
/// Two LONGs, a fraction's numerator and denominator.
const RATIONAL: u16 = 5;

/// A little-endian TIFF of `page`'s size whose one strip is `strip`, coded
/// as `compression` says: ten tags, the strip after them.
fn tiff(page: &Page, compression: u16, strip: &[u8]) -> Vec<u8> {
    tagged(page, compression, &[], strip)
}

/// [`tiff`] with the tags of `more` among its ten, each its number, its
/// type and its value, one SHORT, LONG or RATIONAL, the last the value
/// over 1, its two LONGs after the tags and before the strip.
fn tagged(page: &Page, compression: u16, more: &[(u16, u16, u32)], strip: &[u8]) -> Vec<u8> {
    tagged_with(
        page,
        compression,
        Photometric::WhiteIsZero,
        FillOrder::MsbToLsb,
        more,
        strip,
    )
}

/// Like [`tagged`], with explicit `photometric` (tag 262) and `fill_order`
/// (tag 266).
fn tagged_with(
    page: &Page,
    compression: u16,
    photometric: Photometric,
    fill_order: FillOrder,
    more: &[(u16, u16, u32)],
    strip: &[u8],
) -> Vec<u8> {
    // The header, the count of tags, the tags and the offset of no next
    // directory; then each RATIONAL's two LONGs.
    let count = 10 + more.len();
    let after = 8 + 2 + 12 * count + 4;
    let rationals = more
        .iter()
        .filter(|&&(_, kind, _)| kind == RATIONAL)
        .count();
    let at = u32::try_from(after + 8 * rationals).unwrap();
    let mut tags: Vec<(u16, u16, u32)> = vec![
        (256, LONG, page.width),
        (257, LONG, page.height),
        // BitsPerSample.
        (258, SHORT, 1),
        (259, SHORT, compression.into()),
        // PhotometricInterpretation.
        (262, SHORT, photometric.tag().into()),
        // FillOrder.
        (266, SHORT, fill_order.tag().into()),
        // StripOffsets.
        (273, LONG, at),
        // SamplesPerPixel.
        (277, SHORT, 1),
        // RowsPerStrip: the page in one strip.
        (278, LONG, page.height),
        // StripByteCounts.
        (279, LONG, strip.len().try_into().unwrap()),
    ];
    // A directory's tags in ascending order.
    tags.extend_from_slice(more);
    tags.sort_by_key(|&(tag, ..)| tag);
    let mut tiff = b"II*\0".to_vec();
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&u16::try_from(count).unwrap().to_le_bytes());
    let mut fractions = Vec::new();
    for (tag, kind, value) in tags {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&kind.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        match kind {
            SHORT => {
                tiff.extend_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
                tiff.extend_from_slice(&[0, 0]);
            }
            RATIONAL => {
                let at = u32::try_from(after + fractions.len()).unwrap();
                tiff.extend_from_slice(&at.to_le_bytes());
                fractions.extend_from_slice(&value.to_le_bytes());
                fractions.extend_from_slice(&1u32.to_le_bytes());
            }
            _ => tiff.extend_from_slice(&value.to_le_bytes()),
        }
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
    assert_eq!(tiff.len(), after);
    tiff.extend_from_slice(&fractions);
    assert_eq!(tiff.len(), at as usize);
    tiff.extend_from_slice(strip);
    tiff
}

/// The one strip of the TIFF `tiffcp` wrote, which mustn't have more.
fn strip(tiff: &[u8], what: &str) -> Vec<u8> {
    let mut strips = strips(tiff, what);
    assert_eq!(strips.len(), 1, "{what}: {} strips", strips.len());
    strips.pop().unwrap()
}

/// The strips of the TIFF `tiffcp` wrote, in order: its first directory's
/// StripOffsets and StripByteCounts, each read from the tag or from where
/// the tag points, in either byte order.
fn strips(tiff: &[u8], what: &str) -> Vec<Vec<u8>> {
    let (offsets, counts) = (values(tiff, 273, what), values(tiff, 279, what));
    assert_eq!(offsets.len(), counts.len(), "{what}: strips and lengths");
    (offsets.iter().zip(&counts))
        .map(|(&start, &len)| tiff[start as usize..(start + len) as usize].to_vec())
        .collect()
}

/// A tag's values in the first directory of the TIFF `tiffcp` wrote: SHORT
/// or LONG, in the tag where they fit in 4 bytes, else where it points, in
/// either byte order.
fn values(tiff: &[u8], tag: u16, what: &str) -> Vec<u32> {
    let big = match &tiff[..4] {
        b"II*\0" => false,
        b"MM\0*" => true,
        _ => panic!("{what}: not a TIFF tiffcp writes"),
    };
    let u16_at = |at: usize| {
        let bytes = [tiff[at], tiff[at + 1]];
        if big {
            u16::from_be_bytes(bytes)
        } else {
            u16::from_le_bytes(bytes)
        }
    };
    let u32_at = |at: usize| {
        let bytes = tiff[at..at + 4].try_into().unwrap();
        if big {
            u32::from_be_bytes(bytes)
        } else {
            u32::from_le_bytes(bytes)
        }
    };
    let directory = u32_at(4) as usize;
    let tags = usize::from(u16_at(directory));
    let entry = (0..tags)
        .map(|i| directory + 2 + 12 * i)
        .find(|&entry| u16_at(entry) == tag)
        .unwrap_or_else(|| panic!("{what}: no tag {tag}"));
    let (kind, count) = (u16_at(entry + 2), u32_at(entry + 4) as usize);
    let size = match kind {
        3 => 2,
        4 => 4,
        _ => panic!("{what}: tag {tag} of type {kind}"),
    };
    let start = if count * size <= 4 {
        entry + 8
    } else {
        u32_at(entry + 8) as usize
    };
    (0..count)
        .map(|i| match size {
            2 => u32::from(u16_at(start + 2 * i)),
            _ => u32_at(start + 4 * i),
        })
        .collect()
}

/// `tiffcp` run on `input` with `options`, the page's height as a strip's
/// rows: what it wrote.
fn copied(input: &[u8], options: &[&str], page: &Page, name: &str) -> Vec<u8> {
    copied_in_strips(input, options, page.height, name)
}

/// `tiffcp` run on `input` with `options`, `rows` the rows of a strip: what
/// it wrote.
fn copied_in_strips(input: &[u8], options: &[&str], rows: u32, name: &str) -> Vec<u8> {
    let folder = folder();
    let (from, to) = (
        folder.join(format!("{name}.in.tif")),
        folder.join(format!("{name}.out.tif")),
    );
    fs::write(&from, input).unwrap();
    let _ = fs::remove_file(&to);
    let rows = rows.to_string();
    let status = Command::new(tiffcp())
        .args(options)
        .args(["-r", &rows])
        .arg(&from)
        .arg(&to)
        .status()
        .expect("tiffcp runs");
    assert!(status.success(), "{name}: tiffcp {options:?}: {status}");
    fs::read(&to).unwrap()
}

/// The pages the benchmarks time, and text 100,000 pixels wide.
fn pages() -> Vec<Page> {
    let mut pages = pages::standard();
    pages.push(pages::wide());
    pages
}

/// The page coded by the encoder, the end-of-facsimile block after it.
fn ours(page: &Page) -> Vec<u8> {
    let mut out = Vec::new();
    let params = Params::group4(page.width, Polarity::BlackIs1);
    encode(&page.data, &params, &mut out).unwrap();
    out
}

/// libtiff codes each page in Group 4 to the encoder's bytes, in one strip.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn libtiff_codes_each_page_as_the_encoder_does() {
    for page in pages() {
        let name = format!("{}-g4", page.name);
        let uncompressed = tiff(&page, UNCOMPRESSED, &page.data);
        let theirs = strip(&copied(&uncompressed, &["-c", "g4"], &page, &name), &name);
        let ours = ours(&page);
        assert!(
            theirs == ours,
            "{name}: libtiff's {} bytes, ours {}",
            theirs.len(),
            ours.len()
        );
        println!(
            "{}: {} bytes, one strip, libtiff's bytes and ours the same",
            page.name,
            ours.len()
        );
    }
}

/// libtiff decodes the encoder's bytes of each page, as a Group 4 strip,
/// back to the page, in one strip.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn libtiff_decodes_what_the_encoder_codes() {
    for page in pages() {
        let name = format!("{}-none", page.name);
        let coded = tiff(&page, GROUP_4, &ours(&page));
        let pixels = strip(&copied(&coded, &["-c", "none"], &page, &name), &name);
        assert!(
            pixels == page.data,
            "{name}: libtiff's pixels aren't the page"
        );
        println!("{}: one strip, decoded by libtiff to the page", page.name);
    }
}

/// A strip `tiffcp -c g4` wrote, `rows` rows of `page` from row `first`,
/// read back by the decoder as a block of its own, its rows stated, the
/// end-of-facsimile block after them: those rows of the page, every byte
/// of the strip read, no fault.
fn decodes_to_its_rows(strip: &[u8], page: &Page, first: u32, rows: u32, what: &str) {
    let params = Params::group4(page.width, Polarity::BlackIs1).with_rows(rows);
    let mut pixels = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let options = Options::DEFAULT;
    let decoded = decode_into_with(strip, &params, &options, &mut pixels, &mut faults).unwrap();
    assert_eq!(faults, [], "{what}");
    assert!(decoded.is_complete(), "{what}: {decoded:?}");
    assert_eq!(decoded.rows, rows, "{what}");
    assert_eq!(decoded.read, strip.len(), "{what}: the bytes read");
    let (from, to) = (
        first as usize * page.stride,
        (first + rows) as usize * page.stride,
    );
    assert!(
        pixels == page.data[from..to],
        "{what}: the decoder's rows aren't the page's"
    );
}

/// What libtiff codes of each page in Group 4, in one strip, the decoder
/// reads back to the page.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn the_decoder_reads_what_libtiff_codes() {
    for page in pages() {
        let name = format!("{}-g4-read", page.name);
        let uncompressed = tiff(&page, UNCOMPRESSED, &page.data);
        let theirs = strip(&copied(&uncompressed, &["-c", "g4"], &page, &name), &name);
        decodes_to_its_rows(&theirs, &page, 0, page.height, &name);
        println!(
            "{}: one strip of {} bytes, libtiff's, decoded to the page",
            page.name,
            theirs.len()
        );
    }
}

/// What libtiff codes of each page in Group 4 cut into strips of 32 rows,
/// each strip a block of its own (the row above its first is white, and the
/// end-of-facsimile block ends it), the decoder reads back strip by strip
/// to the page.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn the_decoder_reads_what_libtiff_codes_in_strips() {
    const ROWS: u32 = 32;
    for page in pages() {
        let name = format!("{}-g4-strips", page.name);
        let uncompressed = tiff(&page, UNCOMPRESSED, &page.data);
        let copied = copied_in_strips(&uncompressed, &["-c", "g4"], ROWS, &name);
        let strips = strips(&copied, &name);
        assert_eq!(strips.len() as u32, page.height.div_ceil(ROWS), "{name}");
        for (i, strip) in strips.iter().enumerate() {
            let first = i as u32 * ROWS;
            let rows = ROWS.min(page.height - first);
            decodes_to_its_rows(strip, &page, first, rows, &format!("{name}, strip {i}"));
        }
        println!(
            "{}: {} strips of {ROWS} rows, libtiff's, each decoded to its rows",
            page.name,
            strips.len()
        );
    }
}

/// `strip`'s bits, the high bit of the first byte first.
fn bits(strip: &[u8]) -> Vec<bool> {
    (strip.iter())
        .flat_map(|byte| (0..8).rev().map(move |i| byte >> i & 1 == 1))
        .collect()
}

/// Where each end-of-line code in `bits` ends: the bit of the one after
/// eleven zeros or more (T.4, 4.1.2), which no row's data holds.
fn codes(bits: &[bool]) -> Vec<usize> {
    let mut zeros = 0;
    let mut ends = Vec::new();
    for (at, &bit) in bits.iter().enumerate() {
        if !bit {
            zeros += 1;
            continue;
        }
        if zeros >= 11 {
            ends.push(at);
        }
        zeros = 0;
    }
    ends
}

/// What a Group 3 strip of `rows` rows holds, read from its bits apart
/// from the decoder: an end-of-line code before each row, the first at its
/// start and none after the last, and so no return to control; with fill,
/// each code ending on a byte; in the mixed coding the tag bit after each
/// code, the first row's 1 (coded alone), and how many rows are coded
/// against the row above. Said, and held.
fn group3_strip(strip: &[u8], rows: u32, mixed: bool, fill: bool, what: &str) -> String {
    let bits = bits(strip);
    let ends = codes(&bits);
    assert_eq!(ends.len(), rows as usize, "{what}: a code a row");
    let first = ends[0];
    if fill {
        assert!(
            ends.iter().all(|end| end % 8 == 7),
            "{what}: a code not on a byte"
        );
    } else {
        assert_eq!(first, 11, "{what}: the first code at the strip's start");
    }
    assert!(bits[..first - 11].iter().all(|&bit| !bit), "{what}");
    let mut said = format!("{} codes, the first ending at bit {first}", ends.len());
    if fill {
        said += ", each ending on a byte";
    }
    if mixed {
        let tags: Vec<bool> = ends.iter().map(|&end| bits[end + 1]).collect();
        assert!(tags[0], "{what}: the first row coded against a row above");
        let against = tags.iter().filter(|&&tag| !tag).count();
        said += &format!(", a tag after each, {against} rows coded against the row above");
    }
    said + ", none after the last row"
}

/// A Group 3 strip, `rows` rows of `page` from row `first`, read by the
/// decoder as a block of its own under the parameters a TIFF reader gives
/// it: the coding, end-of-line codes promised (TIFF has one before each
/// row), no end-of-block pattern, its rows stated, and the alignment
/// given: those rows of the page, every byte of the strip read, no fault.
fn group3_decodes_to_its_rows(
    strip: &[u8],
    page: &Page,
    (first, rows): (u32, u32),
    (coding, align): (Coding, Align),
    what: &str,
) {
    let params = Params::new(coding, page.width, Polarity::BlackIs1)
        .with_rows(rows)
        .with_end_of_line(true)
        .with_end_of_block(false)
        .with_align(align);
    let mut pixels = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let options = Options::DEFAULT;
    let decoded = decode_into_with(strip, &params, &options, &mut pixels, &mut faults).unwrap();
    assert_eq!(faults, [], "{what}: {align:?}");
    assert!(decoded.is_complete(), "{what}: {align:?}: {decoded:?}");
    assert_eq!(decoded.rows, rows, "{what}: {align:?}");
    assert_eq!(
        decoded.read,
        strip.len(),
        "{what}: {align:?}: the bytes read"
    );
    let (from, to) = (
        first as usize * page.stride,
        (first + rows) as usize * page.stride,
    );
    assert!(
        pixels == page.data[from..to],
        "{what}: {align:?}: the decoder's rows aren't the page's"
    );
}

/// What libtiff codes of each page in Group 3, in each of `tiffcp`'s four
/// forms (`g3`, `g3:2d`, `g3:fill`, `g3:2d:fill`), in one strip and in strips
/// of 32 rows, each strip a block of its own, the decoder reads back strip
/// by strip to the page: each strip as libtiff writes it (a code before
/// each row, none after the last, no return to control; in the mixed
/// coding a tag after each code; with fill, each code ending on a byte),
/// read with the codes promised and no pattern, its rows stated, and the
/// fill forms both where rows aren't said to start on a byte and where
/// they are, as a TIFF with its fill bit set may be read.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn the_decoder_reads_what_libtiff_codes_in_group_3() {
    const ROWS: u32 = 32;
    for page in pages() {
        for form in ["g3", "g3:2d", "g3:fill", "g3:2d:fill"] {
            let mixed = form.contains("2d");
            let fill = form.contains("fill");
            let coding = if mixed {
                Coding::Group3Mixed { k: 0 }
            } else {
                Coding::Group3
            };
            let aligns: &[Align] = if fill {
                &[Align::Unaligned, Align::RowStart]
            } else {
                &[Align::Unaligned]
            };
            let uncompressed = tiff(&page, UNCOMPRESSED, &page.data);
            for rows in [page.height, ROWS] {
                let name = format!("{}-{}-{rows}", page.name, form.replace(':', "-"));
                let copied = copied_in_strips(&uncompressed, &["-c", form], rows, &name);
                let strips = strips(&copied, &name);
                assert_eq!(strips.len() as u32, page.height.div_ceil(rows), "{name}");
                let mut said = None;
                for (i, strip) in strips.iter().enumerate() {
                    let first = i as u32 * rows;
                    let rows = rows.min(page.height - first);
                    let what = format!("{name}, strip {i}");
                    let holds = group3_strip(strip, rows, mixed, fill, &what);
                    said.get_or_insert(holds);
                    for &align in aligns {
                        group3_decodes_to_its_rows(
                            strip,
                            &page,
                            (first, rows),
                            (coding, align),
                            &what,
                        );
                    }
                }
                println!(
                    "{}, -c {form}: {} strips of {rows} rows, libtiff's, each decoded to its rows \
                     under {aligns:?}; the first strip: {}",
                    page.name,
                    strips.len(),
                    said.unwrap()
                );
            }
        }
    }
}

/// `rows` rows of `page` from row `first`, coded by the encoder as a strip
/// of TIFF's compression 3 holds them, in `form`, one of `tiffcp`'s: each
/// row after an end-of-line code, none after the last and no return to
/// control, the rows stated; in the mixed coding (`2d`) by a cadence of
/// `k`, and with fill (`fill`) each code ending on a byte.
fn ours_in_group_3(page: &Page, (first, rows): (u32, u32), form: &str, k: u32) -> Vec<u8> {
    let coding = if form.contains("2d") {
        Coding::Group3Mixed { k }
    } else {
        Coding::Group3
    };
    let align = if form.contains("fill") {
        Align::EndOfLine
    } else {
        Align::Unaligned
    };
    let params = Params::new(coding, page.width, Polarity::BlackIs1)
        .with_end_of_line(true)
        .with_align(align);
    ours_of_rows(page, (first, rows), params)
}

/// `rows` rows of `page` from row `first`, coded by the encoder under
/// `params`, the rows stated and no end-of-block pattern after them.
fn ours_of_rows(page: &Page, (first, rows): (u32, u32), params: Params) -> Vec<u8> {
    let params = params.with_rows(rows).with_end_of_block(false);
    let (from, to) = (
        first as usize * page.stride,
        (first + rows) as usize * page.stride,
    );
    let mut out = Vec::new();
    encode(&page.data[from..to], &params, &mut out).unwrap();
    out
}

/// The forms of Group 3 `tiffcp` writes, each with the cadence it writes
/// the mixed coding by, given a vertical resolution or none: 2 where it's
/// 150 or less or none is stated, and 4 above it (`tif_fax3.c`).
const FORMS: [(&str, Option<u32>, u32); 6] = [
    ("g3", None, 0),
    ("g3:fill", None, 0),
    ("g3:2d", None, 2),
    ("g3:2d:fill", None, 2),
    ("g3:2d", Some(200), 4),
    ("g3:2d:fill", Some(200), 4),
];

/// libtiff codes each page in Group 3, in each of `tiffcp`'s four forms
/// (`g3`, `g3:fill`, `g3:2d`, `g3:2d:fill`), in one strip and in strips of
/// 32 rows, each strip to the encoder's bytes for its rows as a strip of
/// compression 3 holds them: an end-of-line code before each row, none
/// after the last, no return to control; with fill, each code ending on a
/// byte; and in the mixed coding the strip's first row and every second
/// after it coded alone where no vertical resolution is stated, and every
/// fourth where one above 150 is, as libtiff and the encoder each count
/// from a strip's first row.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn libtiff_codes_each_page_in_group_3_as_the_encoder_does() {
    const ROWS: u32 = 32;
    for page in pages() {
        for (form, dpi, k) in FORMS {
            let more: Vec<(u16, u16, u32)> =
                dpi.map(|dpi| (283, RATIONAL, dpi)).into_iter().collect();
            let uncompressed = tagged(&page, UNCOMPRESSED, &more, &page.data);
            for rows in [page.height, ROWS] {
                let at = dpi.map_or(String::new(), |dpi| format!("-{dpi}dpi"));
                let name = format!("{}-{}{at}-{rows}-ours", page.name, form.replace(':', "-"));
                let copied = copied_in_strips(&uncompressed, &["-c", form], rows, &name);
                let strips = strips(&copied, &name);
                assert_eq!(strips.len() as u32, page.height.div_ceil(rows), "{name}");
                let mut bytes = 0;
                for (i, theirs) in strips.iter().enumerate() {
                    let first = i as u32 * rows;
                    let rows = rows.min(page.height - first);
                    let ours = ours_in_group_3(&page, (first, rows), form, k);
                    assert!(
                        *theirs == ours,
                        "{name}, strip {i}: libtiff's {} bytes, ours {}",
                        theirs.len(),
                        ours.len()
                    );
                    bytes += ours.len();
                }
                let coded = match k {
                    0 => "each row coded alone".to_string(),
                    k => format!("a cadence of {k}"),
                };
                println!(
                    "{}, -c {form}{at}: {} strips of {rows} rows, {bytes} bytes, libtiff's bytes \
                     and ours the same, {coded}",
                    page.name,
                    strips.len()
                );
            }
        }
    }
}

/// libtiff decodes the encoder's bytes of each page in Group 3, in each of
/// the four forms a TIFF of compression 3 names by its T4Options (the
/// mixed coding by bit 0, fill by bit 2), the mixed coding by cadences of
/// 2 and of 4, in one strip, back to the page.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn libtiff_decodes_what_the_encoder_codes_in_group_3() {
    for page in pages() {
        for (form, _, k) in FORMS {
            let options = u32::from(form.contains("2d")) * TWO_DIMENSIONAL
                + u32::from(form.contains("fill")) * FILL;
            let ours = ours_in_group_3(&page, (0, page.height), form, k);
            let coded = tagged(&page, GROUP_3, &[(292, LONG, options)], &ours);
            let name = format!("{}-{}-k{k}-none", page.name, form.replace(':', "-"));
            let pixels = strip(&copied(&coded, &["-c", "none"], &page, &name), &name);
            assert!(
                pixels == page.data,
                "{name}: libtiff's pixels aren't the page"
            );
            let coded = match k {
                0 => "each row coded alone".to_string(),
                k => format!("a cadence of {k}"),
            };
            println!(
                "{}, {form} (T4Options {options}), {coded}: one strip of {} bytes, decoded by \
                 libtiff to the page",
                page.name,
                ours.len()
            );
        }
    }
}

/// TIFF's compression 2: each page's rows coded by the encoder alone, each
/// padded to a byte, with no end-of-line code, wrapped as a TIFF of
/// compression 2. libtiff decodes it to the page; `tiffcp`, which reads it
/// and writes it again in one strip and in strips of 32 rows, keeping the
/// compression it was given, writes for each strip the encoder's bytes of
/// its rows, so that in one strip it gives back the bytes it was given, as
/// T.4 leaves a row coded alone no choice; and the decoder reads each of
/// libtiff's strips, its rows on a byte and no code promised, to the page's
/// rows.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn the_decoder_reads_libtiffs_rows_on_a_byte() {
    const ROWS: u32 = 32;
    for page in pages() {
        let name = format!("{}-g3-rows-on-a-byte", page.name);
        let on_a_byte =
            Params::new(Coding::Group3, page.width, Polarity::BlackIs1).with_align(Align::RowStart);
        let given = ours_of_rows(&page, (0, page.height), on_a_byte);
        let input = tiff(&page, ROWS_ON_A_BYTE, &given);
        let none = format!("{name}-none");
        let pixels = strip(&copied(&input, &["-c", "none"], &page, &none), &none);
        assert!(
            pixels == page.data,
            "{name}: libtiff's pixels aren't the page"
        );
        for rows in [page.height, ROWS] {
            let name = format!("{name}-{rows}");
            let copied = copied_in_strips(&input, &[], rows, &name);
            assert_eq!(
                values(&copied, 259, &name),
                [u32::from(ROWS_ON_A_BYTE)],
                "{name}"
            );
            let strips = strips(&copied, &name);
            assert_eq!(strips.len() as u32, page.height.div_ceil(rows), "{name}");
            for (i, strip) in strips.iter().enumerate() {
                let what = format!("{name}, strip {i}");
                let first = i as u32 * rows;
                let rows = rows.min(page.height - first);
                let ours = ours_of_rows(&page, (first, rows), on_a_byte);
                assert!(
                    *strip == ours,
                    "{what}: libtiff's {} bytes, ours {}",
                    strip.len(),
                    ours.len()
                );
                let params = on_a_byte.with_rows(rows).with_end_of_block(false);
                let mut pixels = Vec::new();
                let mut faults: Vec<Fault> = Vec::new();
                let options = Options::DEFAULT;
                let decoded =
                    decode_into_with(strip, &params, &options, &mut pixels, &mut faults).unwrap();
                assert_eq!(faults, [], "{what}");
                assert!(decoded.is_complete(), "{what}: {decoded:?}");
                assert_eq!(decoded.read, strip.len(), "{what}: the bytes read");
                let (from, to) = (
                    first as usize * page.stride,
                    (first + rows) as usize * page.stride,
                );
                assert!(pixels == page.data[from..to], "{what}: the rows");
            }
            if rows == page.height {
                assert!(strips[0] == given, "{name}: the bytes it was given");
            }
            println!(
                "{}: compression 2, {} bytes of the encoder's, decoded by libtiff to the page \
                 and written again by libtiff in {} strips of {rows} rows, each the encoder's \
                 bytes of its rows and decoded to them",
                page.name,
                given.len(),
                strips.len()
            );
        }
    }
}

/// Decodes `strip` via `tiff_params.to_decode()` (`Reading::Tiff`) and holds
/// it to `page`'s rows `first..first + rows`, every byte read, 0 faults.
fn tiff_decodes_to_its_rows(
    strip: &[u8],
    page: &Page,
    first: u32,
    rows: u32,
    tiff_params: TiffParams,
    what: &str,
) {
    let (params, options) = tiff_params.with_rows(rows).to_decode().unwrap();
    let mut pixels = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let decoded = decode_into_with(strip, &params, &options, &mut pixels, &mut faults).unwrap();
    assert_eq!(faults, [], "{what}");
    assert!(decoded.is_complete(), "{what}: {decoded:?}");
    assert_eq!(decoded.rows, rows, "{what}");
    assert_eq!(decoded.read, strip.len(), "{what}: the bytes read");
    let (from, to) = (
        first as usize * page.stride,
        (first + rows) as usize * page.stride,
    );
    assert!(
        pixels == page.data[from..to],
        "{what}: the decoder's rows aren't the page's"
    );
}

/// Bidirectional `FillOrder = 2` (`tiffcp -f lsb2msb`) witness across TIFF
/// Compressions 2 (Modified Huffman), 3 (`g3`, `g3:fill`, `g3:2d`,
/// `g3:2d:fill` at cadences 2 and 4), and 4 (Group 4), in one strip and in
/// strips of 32 rows, driven through `ccitt::tiff::TiffParams` and
/// `Reading::Tiff`.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn libtiff_lsb_first_round_trips_every_compression_and_strip_layout() {
    const ROWS: u32 = 32;
    for page in pages() {
        let uncompressed = tiff(&page, UNCOMPRESSED, &page.data);

        // 1. Compression 4 (Group 4) with FillOrder = 2, single-strip & 32-row strips.
        let g4_tiff =
            TiffParams::new(Compression::Group4, page.width).with_fill_order(FillOrder::LsbToMsb);
        for rows in [page.height, ROWS] {
            let name = format!("{}-g4-lsb-{rows}", page.name);
            let copied =
                copied_in_strips(&uncompressed, &["-c", "g4", "-f", "lsb2msb"], rows, &name);
            assert_eq!(values(&copied, 266, &name), [2], "{name}: FillOrder");
            let strips = strips(&copied, &name);
            assert_eq!(strips.len() as u32, page.height.div_ceil(rows), "{name}");
            for (i, strip) in strips.iter().enumerate() {
                let first = i as u32 * rows;
                let count = rows.min(page.height - first);
                let what = format!("{name}, strip {i}");
                let (from, to) = (
                    first as usize * page.stride,
                    (first + count) as usize * page.stride,
                );
                let mut ours = Vec::new();
                let params = g4_tiff.with_rows(count).to_params().unwrap();
                encode(&page.data[from..to], &params, &mut ours).unwrap();
                assert!(
                    *strip == ours,
                    "{what}: libtiff's {} bytes, ours {}",
                    strip.len(),
                    ours.len()
                );
                tiff_decodes_to_its_rows(strip, &page, first, count, g4_tiff, &what);
            }
            if rows == page.height {
                // Feed our FillOrder = 2 Group 4 strip back into libtiff -> MSB uncompressed.
                let coded = tagged_with(
                    &page,
                    GROUP_4,
                    Photometric::WhiteIsZero,
                    FillOrder::LsbToMsb,
                    &[],
                    &strips[0],
                );
                let dec_name = format!("{name}-none");
                let decoded = strip(
                    &copied_in_strips(
                        &coded,
                        &["-c", "none", "-f", "msb2lsb"],
                        page.height,
                        &dec_name,
                    ),
                    &dec_name,
                );
                assert!(
                    decoded == page.data,
                    "{dec_name}: libtiff decoded pixels differ"
                );
            }
        }

        // 2. Compression 3 (Group 3, all 4 T4Options forms x cadences 2 and 4) with FillOrder = 2.
        for (form, dpi, k) in FORMS {
            let t4 = T4Options::NONE
                .with_two_dimensional(form.contains("2d"))
                .with_fill_bits(form.contains("fill"));
            let g3_tiff = TiffParams::new(Compression::Group3, page.width)
                .with_fill_order(FillOrder::LsbToMsb)
                .with_t4_options(t4)
                .with_group3_2d_k(if k == 0 { 2 } else { k });
            let more: Vec<(u16, u16, u32)> =
                dpi.map(|dpi| (283, RATIONAL, dpi)).into_iter().collect();
            let src = tagged(&page, UNCOMPRESSED, &more, &page.data);
            for rows in [page.height, ROWS] {
                let at = dpi.map_or(String::new(), |dpi| format!("-{dpi}dpi"));
                let name = format!("{}-{}{at}-lsb-{rows}", page.name, form.replace(':', "-"));
                let copied = copied_in_strips(&src, &["-c", form, "-f", "lsb2msb"], rows, &name);
                assert_eq!(values(&copied, 266, &name), [2], "{name}: FillOrder");
                let strips = strips(&copied, &name);
                assert_eq!(strips.len() as u32, page.height.div_ceil(rows), "{name}");
                for (i, strip) in strips.iter().enumerate() {
                    let first = i as u32 * rows;
                    let count = rows.min(page.height - first);
                    let what = format!("{name}, strip {i}");
                    let (from, to) = (
                        first as usize * page.stride,
                        (first + count) as usize * page.stride,
                    );
                    let mut ours = Vec::new();
                    let params = g3_tiff.with_rows(count).to_params().unwrap();
                    encode(&page.data[from..to], &params, &mut ours).unwrap();
                    assert!(
                        *strip == ours,
                        "{what}: libtiff's {} bytes, ours {}",
                        strip.len(),
                        ours.len()
                    );
                    tiff_decodes_to_its_rows(strip, &page, first, count, g3_tiff, &what);
                }
                if rows == page.height {
                    let coded = tagged_with(
                        &page,
                        GROUP_3,
                        Photometric::WhiteIsZero,
                        FillOrder::LsbToMsb,
                        &[(292, LONG, t4.bits())],
                        &strips[0],
                    );
                    let dec_name = format!("{name}-none");
                    let decoded = strip(
                        &copied_in_strips(
                            &coded,
                            &["-c", "none", "-f", "msb2lsb"],
                            page.height,
                            &dec_name,
                        ),
                        &dec_name,
                    );
                    assert!(
                        decoded == page.data,
                        "{dec_name}: libtiff decoded pixels differ"
                    );
                }
            }
        }

        // 3. Compression 2 (Modified Huffman) with FillOrder = 2, single-strip & 32-row strips.
        let mh_tiff = TiffParams::new(Compression::ModifiedHuffman, page.width)
            .with_fill_order(FillOrder::LsbToMsb);
        let mut given_mh = Vec::new();
        encode(
            &page.data,
            &mh_tiff.with_rows(page.height).to_params().unwrap(),
            &mut given_mh,
        )
        .unwrap();
        let input_mh = tagged_with(
            &page,
            ROWS_ON_A_BYTE,
            Photometric::WhiteIsZero,
            FillOrder::LsbToMsb,
            &[],
            &given_mh,
        );
        let dec_mh_name = format!("{}-mh-lsb-none", page.name);
        let dec_mh = strip(
            &copied_in_strips(
                &input_mh,
                &["-c", "none", "-f", "msb2lsb"],
                page.height,
                &dec_mh_name,
            ),
            &dec_mh_name,
        );
        assert!(
            dec_mh == page.data,
            "{dec_mh_name}: libtiff decoded differs"
        );
        for rows in [page.height, ROWS] {
            let name = format!("{}-mh-lsb-{rows}", page.name);
            let copied = copied_in_strips(&input_mh, &["-f", "lsb2msb"], rows, &name);
            assert_eq!(values(&copied, 259, &name), [2], "{name}: Compression");
            assert_eq!(values(&copied, 266, &name), [2], "{name}: FillOrder");
            let strips = strips(&copied, &name);
            assert_eq!(strips.len() as u32, page.height.div_ceil(rows), "{name}");
            for (i, strip) in strips.iter().enumerate() {
                let first = i as u32 * rows;
                let count = rows.min(page.height - first);
                let what = format!("{name}, strip {i}");
                let (from, to) = (
                    first as usize * page.stride,
                    (first + count) as usize * page.stride,
                );
                let mut ours = Vec::new();
                let params = mh_tiff.with_rows(count).to_params().unwrap();
                encode(&page.data[from..to], &params, &mut ours).unwrap();
                assert!(
                    *strip == ours,
                    "{what}: libtiff's {} bytes, ours {}",
                    strip.len(),
                    ours.len()
                );
                tiff_decodes_to_its_rows(strip, &page, first, count, mh_tiff, &what);
            }
        }
        println!(
            "{}: FillOrder=2 (lsb2msb) round-tripped through libtiff across Compressions 2, 3 (all 4 forms), and 4 (1-strip & 32-row strips)",
            page.name
        );
    }
}

/// Empirically verifies TIFF 6.0's `PhotometricInterpretation = 1` (`BlackIsZero`)
/// rule against libtiff: libtiff encodes sample `0` as CCITT white runs and
/// sample `1` as CCITT black runs regardless of PhotometricInterpretation, so
/// raw sample decoding stays `Polarity::BlackIs1` (`invert_black_is_zero: false`),
/// while `with_invert_black_is_zero(true)` decodes directly to visually inverted
/// (`1 = visual black`) rows.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn libtiff_photometric_black_is_zero_codes_raw_samples_as_black_is_1() {
    let page = pages::standard()
        .into_iter()
        .find(|p| p.name == "text300-2550x3300")
        .unwrap();
    let pad = (8 - page.width % 8) % 8;
    let inside = !(((1u16 << pad) - 1) as u8);
    let mut inverted_page: Vec<u8> = page.data.iter().map(|&b| !b).collect();
    for row in inverted_page.chunks_exact_mut(page.stride) {
        row[page.stride - 1] &= inside;
    }

    let src = tagged_with(
        &page,
        UNCOMPRESSED,
        Photometric::BlackIsZero,
        FillOrder::MsbToLsb,
        &[],
        &page.data,
    );
    for (flag, comp) in [("g3", Compression::Group3), ("g4", Compression::Group4)] {
        let name = format!("text300-blackiszero-{flag}");
        let copied = copied(&src, &["-c", flag], &page, &name);
        assert_eq!(values(&copied, 262, &name), [1], "{name}: Photometric");
        let coded = strip(&copied, &name);

        // Default `TiffParams` (raw samples, Polarity::BlackIs1): matches `page.data`!
        let raw_tiff = TiffParams::new(comp, page.width)
            .with_rows(page.height)
            .with_photometric(Photometric::BlackIsZero);
        let (raw_params, options) = raw_tiff.to_decode().unwrap();
        let mut raw_pixels = Vec::new();
        let mut faults = Vec::new();
        let decoded =
            decode_into_with(&coded, &raw_params, &options, &mut raw_pixels, &mut faults).unwrap();
        assert_eq!(faults, [], "{name}: raw");
        assert!(decoded.is_complete(), "{name}: raw");
        assert!(raw_pixels == page.data, "{name}: raw samples differ");

        // Explicit visual inversion opt-in (`with_invert_black_is_zero(true)`): matches `!page.data`!
        let (vis_params, _) = raw_tiff
            .with_invert_black_is_zero(true)
            .to_decode()
            .unwrap();
        let mut vis_pixels = Vec::new();
        let decoded =
            decode_into_with(&coded, &vis_params, &options, &mut vis_pixels, &mut faults).unwrap();
        assert_eq!(faults, [], "{name}: visual");
        assert!(decoded.is_complete(), "{name}: visual");
        assert!(vis_pixels == inverted_page, "{name}: visual pixels differ");
    }

    // Compression 2 (Modified Huffman) with PhotometricInterpretation = 1:
    // encode raw samples as BlackIs1, wrap as Compression 2 + BlackIsZero,
    // verify libtiff decodes back to the same raw samples (`page.data`) and
    // preserves Photometric = 1 when re-stripping Compression 2.
    let mh_tiff = TiffParams::new(Compression::ModifiedHuffman, page.width)
        .with_rows(page.height)
        .with_photometric(Photometric::BlackIsZero);
    let mut mh_coded = Vec::new();
    encode(&page.data, &mh_tiff.to_params().unwrap(), &mut mh_coded).unwrap();
    let mh_in = tagged_with(
        &page,
        ROWS_ON_A_BYTE,
        Photometric::BlackIsZero,
        FillOrder::MsbToLsb,
        &[],
        &mh_coded,
    );
    let mh_none = copied(
        &mh_in,
        &["-c", "none"],
        &page,
        "text300-blackiszero-mh-none",
    );
    assert_eq!(values(&mh_none, 262, "text300-blackiszero-mh-none"), [1]);
    assert!(
        strip(&mh_none, "text300-blackiszero-mh-none") == page.data,
        "text300-blackiszero-mh: libtiff raw samples differ"
    );
    let mh_re = copied(&mh_in, &[], &page, "text300-blackiszero-mh-re");
    assert_eq!(values(&mh_re, 259, "text300-blackiszero-mh-re"), [2]);
    assert_eq!(values(&mh_re, 262, "text300-blackiszero-mh-re"), [1]);
    assert!(
        strip(&mh_re, "text300-blackiszero-mh-re") == mh_coded,
        "text300-blackiszero-mh: libtiff re-encoded strip differs"
    );
    println!(
        "text300: PhotometricInterpretation=1 (BlackIsZero) verified against libtiff (Compressions 2, 3, 4)"
    );
}
