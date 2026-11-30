//! libtiff as a witness to the encoder and the decoder: its `tiffcp` codes
//! each generated page in Group 4 to the encoder's bytes, and decodes the
//! encoder's bytes back to the page; and what it codes, in one strip or in
//! strips of 32 rows, the decoder reads back to the page: in Group 4, in
//! Group 3's two codings with and without fill, and in TIFF's compression
//! 2, Group 3's rows each on a byte with no end-of-line code. Ignored, as
//! `tiffcp` is an outside tool: `just test-libtiff` runs them, the `tiffcp`
//! named in `PDF_CCITT_TIFFCP`.
//!
//! Each page goes to `tiffcp` as a TIFF of one strip, uncompressed, in
//! Group 4 or in compression 2, ten tags, a 1 bit black
//! (PhotometricInterpretation 0), the leftmost pixel in a byte's high bit
//! (FillOrder 1). `tiffcp` is told the rows of a strip (`-r`), the page's
//! height where it's to write one strip, without which it may cut the page
//! into strips.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use pdf_ccitt::{Align, Coding, Fault, Options, Params, Polarity, decode_into_with, encode};

// The unit tests use all of it; these, the standard pages and the wide one.
#[allow(dead_code)]
#[path = "../src/pages.rs"]
mod pages;

use pages::Page;

/// The `tiffcp` named in `PDF_CCITT_TIFFCP`.
fn tiffcp() -> PathBuf {
    env::var_os("PDF_CCITT_TIFFCP")
        .expect("PDF_CCITT_TIFFCP names libtiff's tiffcp (`just test-libtiff`)")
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

/// A little-endian TIFF of `page`'s size whose one strip is `strip`, coded
/// as `compression` says: ten tags, the strip after them.
fn tiff(page: &Page, compression: u16, strip: &[u8]) -> Vec<u8> {
    const SHORT: u16 = 3;
    const LONG: u16 = 4;
    // The header, the count of tags, ten tags and the offset of no next
    // directory.
    let at = 8 + 2 + 10 * 12 + 4;
    let tags: [(u16, u16, u32); 10] = [
        (256, LONG, page.width),
        (257, LONG, page.height),
        // BitsPerSample.
        (258, SHORT, 1),
        (259, SHORT, compression.into()),
        // PhotometricInterpretation: WhiteIsZero, so a 1 bit is black.
        (262, SHORT, 0),
        // FillOrder: the leftmost pixel in a byte's high bit.
        (266, SHORT, 1),
        // StripOffsets.
        (273, LONG, at),
        // SamplesPerPixel.
        (277, SHORT, 1),
        // RowsPerStrip: the page in one strip.
        (278, LONG, page.height),
        // StripByteCounts.
        (279, LONG, strip.len().try_into().unwrap()),
    ];
    let mut tiff = b"II*\0".to_vec();
    tiff.extend_from_slice(&8u32.to_le_bytes());
    tiff.extend_from_slice(&10u16.to_le_bytes());
    for (tag, kind, value) in tags {
        tiff.extend_from_slice(&tag.to_le_bytes());
        tiff.extend_from_slice(&kind.to_le_bytes());
        tiff.extend_from_slice(&1u32.to_le_bytes());
        match kind {
            SHORT => {
                tiff.extend_from_slice(&u16::try_from(value).unwrap().to_le_bytes());
                tiff.extend_from_slice(&[0, 0]);
            }
            _ => tiff.extend_from_slice(&value.to_le_bytes()),
        }
    }
    tiff.extend_from_slice(&0u32.to_le_bytes());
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

/// libtiff's `-c g3` strip of a page cut at its end-of-line codes, each row's
/// data padded to a byte with zeros: TIFF's compression 2, Group 3's rows
/// each on a byte with no code. A row's data runs from the bit after the
/// code before it to the first of the next code's eleven zeros and one, as
/// a row's last code can end in zeros; the last row's, to the strip's end,
/// its pad among it.
fn rows_on_a_byte(strip: &[u8], rows: u32, what: &str) -> Vec<u8> {
    let bits = bits(strip);
    let ends = codes(&bits);
    assert_eq!(ends.len(), rows as usize, "{what}: a code a row");
    let mut out: Vec<bool> = Vec::new();
    for (i, &end) in ends.iter().enumerate() {
        let to = ends.get(i + 1).map_or(bits.len(), |next| next - 11);
        out.extend_from_slice(&bits[end + 1..to]);
        out.resize(out.len().next_multiple_of(8), false);
    }
    (out.chunks(8))
        .map(|byte| byte.iter().fold(0, |b, &bit| b << 1 | u8::from(bit)))
        .collect()
}

/// TIFF's compression 2, written by libtiff: each page's `-c g3` strip from
/// `tiffcp` cut at its codes and each row padded to a byte here, wrapped as
/// a TIFF of compression 2, which `tiffcp -r 32` reads and writes again in
/// strips of 32 rows, keeping the compression it was given. Its strips are
/// compression 2 still and libtiff's own, and one after another they're
/// the bytes it was given, the zeros after its last row aside, as T.4
/// leaves a row coded alone no choice; the decoder reads each, its rows on
/// a byte and no code promised, to the page's rows.
#[test]
#[ignore = "runs libtiff's tiffcp: `just test-libtiff`"]
fn the_decoder_reads_libtiffs_rows_on_a_byte() {
    const ROWS: u32 = 32;
    for page in pages() {
        let name = format!("{}-g3-rows-on-a-byte", page.name);
        let uncompressed = tiff(&page, UNCOMPRESSED, &page.data);
        let g3 = strip(&copied(&uncompressed, &["-c", "g3"], &page, &name), &name);
        let given = rows_on_a_byte(&g3, page.height, &name);
        let input = tiff(&page, ROWS_ON_A_BYTE, &given);
        let copied = copied_in_strips(&input, &[], ROWS, &format!("{name}-32"));
        assert_eq!(
            values(&copied, 259, &name),
            [u32::from(ROWS_ON_A_BYTE)],
            "{name}"
        );
        let strips = strips(&copied, &name);
        assert_eq!(strips.len() as u32, page.height.div_ceil(ROWS), "{name}");
        let written = strips.concat();
        let kept = given.len() - given.iter().rev().take_while(|&&b| b == 0).count();
        assert!(
            written[..kept] == given[..kept] && written[kept..].iter().all(|&b| b == 0),
            "{name}: libtiff's rows on a byte aren't the rows it was given"
        );
        for (i, strip) in strips.iter().enumerate() {
            let what = format!("{name}, strip {i}");
            let first = i as u32 * ROWS;
            let rows = ROWS.min(page.height - first);
            let params = Params::new(Coding::Group3, page.width, Polarity::BlackIs1)
                .with_rows(rows)
                .with_end_of_block(false)
                .with_align(Align::RowStart);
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
        println!(
            "{}: compression 2 from one strip of {} bytes, written again by libtiff in {} \
             strips of {ROWS} rows, {} bytes in all, the bytes it was given; each decoded to \
             its rows",
            page.name,
            given.len(),
            strips.len(),
            written.len()
        );
    }
}
