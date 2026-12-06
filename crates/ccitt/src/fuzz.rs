//! What the fuzz targets check, which the unit tests check too: the
//! encoder's promises on any rows, Group 4 and Group 3 apart, read back by
//! an outside decoder and by this crate's; the decoder's on any bytes under
//! any parameters and caps, Group 4 and Group 3 apart, and its rows beside
//! an outside decoder's; the decoder's under PDFium's reading, its rows and
//! how far it reads beside a slow reader's of that reading, written apart;
//! and those the bit writer and the bit reader make with the code tables,
//! on any input. It's compiled only for tests and under cargo-fuzz's
//! `--cfg fuzzing`.

use alloc::format;
use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::bits::{Reader, Writer};
use crate::codes::{MODES, Mode};
use crate::decoder::damage;
use crate::encoder;
use crate::encoder::group3::one_dimensional;
use crate::line::{self, Line};
use crate::params::{Align, BitOrder, Coding, Params, Polarity};
use crate::pdf::{DecodeParms, PDFIUM_MAX_DIMENSION};
use crate::reference;
use crate::slow;
use crate::tables::{
    self, BLACK_ENCODE, END_OF_LINE, HORIZONTAL, MODE_BITS, ModeCode, PASS, RUN_BITS, RunCode,
    VERTICAL, WHITE_ENCODE,
};
use crate::{
    DamagedRowPolicy, DamagedRowScope, Decoded, Decoder, Encoder, End, Error, Fault, FaultKind,
    Limits, Options, Reading, Refused, Replacement, Scratch, Sink, Unencodable, decode,
    decode_into, decode_into_with, encode, scan, scan_with,
};

/// Each row an outside decoder reads, as its changing elements (where a
/// pixel's color isn't the one before it, white before the first; strictly
/// ascending, each below the width), and how many bytes it read; or why it
/// can't read them.
pub type Outside = Result<(Vec<Vec<u32>>, usize), String>;

/// The widths about a word's and a four-word block's ends, which the
/// encoder's finder reads differently on each side of, and about a second
/// block's, where a block follows one that can end black.
const EDGES: [u32; 15] = [
    63, 64, 65, 127, 128, 129, 255, 256, 257, 319, 320, 321, 511, 512, 513,
];

/// What the first four bytes of an input to [`encoder`] choose.
struct Layout {
    columns: u32,
    polarity: Polarity,
    end_of_block: bool,
    /// Whether the row count is stated.
    stated: bool,
    /// A row's bytes.
    least: usize,
    /// The bytes from a row's start to the next's: a row's and 0 to 3 more.
    stride: usize,
    /// Which refusal is tried.
    refusal: u8,
    /// Where the rows' split into pushes starts.
    bands: u8,
}

impl Layout {
    fn of(head: [u8; 4]) -> Layout {
        let columns = match head[0] % 8 {
            0 => EDGES[usize::from(head[1]) % EDGES.len()],
            _ => 1 + u32::from(u16::from_be_bytes([head[0], head[1]]) % 200),
        };
        let flags = head[2];
        let least = (columns as usize).div_ceil(8);
        Layout {
            columns,
            polarity: Polarity::from_black_is_1(flags & 1 == 0),
            end_of_block: flags & 2 == 0,
            stated: flags & 4 != 0,
            least,
            stride: least + usize::from(flags >> 3 & 3),
            refusal: flags >> 5,
            bands: head[3],
        }
    }
}

/// Encodes rows `data` chooses, and holds the encoder to its promises. The
/// first four bytes choose: the width (1 to 200, or one about a word's or a
/// block's end), the polarity, whether the end-of-block pattern is written,
/// whether the row count is stated, how many bytes of padding follow each
/// row (0 to 3), a refusal to try in the middle, and how the rows fall into
/// pushes; the rest are the rows, `stride` bytes apart, padding and the bits
/// past the width all as they come.
///
/// The bytes are the reference coder's; `decode`, an outside decoder given
/// the parameters the encoder gives back, reads every byte and gives each
/// row back; so does this crate's decoder, complete and with no fault, its
/// rows the page's with the bits past the width 0, which coded again are
/// the same bytes; the rows pushed in bands, padded and with a refused push
/// among them that writes nothing and changes nothing, are the same bytes
/// as the page at once, and where a count is stated they're all written by
/// the last push; the bits past the width flipped, the page coded twice,
/// and every bit complemented under the other polarity, the same bytes.
/// Panics on a broken promise.
pub fn encoder(data: &[u8], decode: impl Fn(&[u8], &Params) -> Outside) {
    let mut head = [0; 4];
    let take = data.len().min(4);
    head[..take].copy_from_slice(&data[..take]);
    let input = &data[take..];
    let Layout {
        columns,
        polarity,
        end_of_block,
        stated,
        least,
        stride,
        refusal,
        bands,
    } = Layout::of(head);

    // The rows, `stride` apart, the last one ending at its own bytes where
    // what's left past the whole strides is a row's bytes or more.
    let (whole, part) = (input.len() / stride, input.len() % stride);
    let (rows, buffer) = if part >= least {
        (whole + 1, input)
    } else {
        (whole, &input[..whole * stride])
    };
    let packed: Vec<u8> = (buffer.chunks(stride))
        .flat_map(|row| &row[..least])
        .copied()
        .collect();
    let count = u32::try_from(rows).expect("rows a u32 counts");
    let mut params = Params::group4(columns, polarity).with_end_of_block(end_of_block);
    if stated {
        params = params.with_rows(count);
    }
    let what = format!("{columns} {polarity:?} {rows} rows {stride} apart, {head:02x?}");

    // At once.
    let mut want = Vec::new();
    let written = encode(&packed, &params, &mut want).expect("whole rows, as many as stated");
    assert_eq!(
        written,
        params.with_rows(count),
        "{what}: the params given back"
    );

    // The reference coder's bytes.
    let pixels: Vec<Vec<bool>> = (packed.chunks(least))
        .map(|row| black(row, columns, polarity))
        .collect();
    let pixels: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    let theirs = reference::page(columns as usize, &pixels, end_of_block);
    assert_eq!(want, theirs, "{what}: the reference's bytes");
    assert!(
        want.len() <= crate::max_encoded_len(&params, count).unwrap(),
        "{what}: max_encoded_len"
    );

    // Read back by an outside decoder, every byte of it.
    let (read, used) = decode(&want, &written).unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(used, want.len(), "{what}: the bytes read");
    let changes: Vec<Vec<u32>> = pixels.iter().map(|row| changes_of(row)).collect();
    assert_eq!(read, changes, "{what}: the rows read back");

    // Read back by this crate's decoder, every byte, every row, with no
    // fault: the page, the bits past the width 0; and coded again, the
    // same bytes.
    let pad = (least * 8) as u32 - columns;
    let inside = !(((1u16 << pad) - 1) as u8);
    let mut cleared = packed.clone();
    for row in cleared.chunks_mut(least) {
        row[least - 1] &= inside;
    }
    let mut ours = Vec::new();
    let mut faults: Vec<Fault> = Vec::new();
    let options = Options::DEFAULT;
    let decoded = decode_into_with(&want, &written, &options, &mut ours, &mut faults)
        .unwrap_or_else(|e| panic!("{what}: {e}"));
    assert_eq!(faults, [], "{what}: faults decoding it");
    assert!(decoded.is_complete(), "{what}: {decoded:?}");
    assert_eq!(decoded.rows, count, "{what}: the rows decoded");
    assert_eq!(decoded.read, want.len(), "{what}: the bytes decoded");
    assert_eq!(ours, cleared, "{what}: the rows decoded");
    let mut again = Vec::new();
    encode(&ours, &written, &mut again).expect("the rows it decoded");
    assert_eq!(again, want, "{what}: the rows decoded, coded again");

    // Twice, into a buffer that holds bytes already.
    let mut again = vec![0xa5];
    encode(&packed, &params, &mut again).expect("the same page");
    assert_eq!(again[1..], want[..], "{what}: the page coded again");

    // In bands, the padding between rows as it came, a refused push among
    // them.
    let mut encoder = Encoder::new(&params).expect("parameters it writes");
    let mut out = vec![0x5a];
    let mut lcg = u32::from(bands);
    let refuse_at = rows / 2;
    let mut row = 0;
    let mut refused = false;
    while row < rows || !refused {
        if row >= refuse_at && !refused {
            refused = true;
            let (before, held) = (out.clone(), format!("{encoder:?}"));
            let rest = &buffer[(row * stride).min(buffer.len())..];
            let kind = Refusal::chosen(refusal, least, stated);
            let error = kind.pushed(&mut encoder, rest, stride, least, &mut out);
            let error = error.unwrap_or_else(|| panic!("{what}: {kind:?} at row {row} was taken"));
            assert_eq!(out, before, "{what}: {error} wrote");
            assert_eq!(
                format!("{encoder:?}"),
                held,
                "{what}: {error} moved the encoder"
            );
            continue;
        }
        lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let band = ((lcg >> 16) % 5) as usize;
        let end = (row + band).min(rows);
        let bytes = &buffer[row * stride..(end * stride).min(buffer.len())];
        encoder
            .push_strided(bytes, stride, &mut out)
            .expect("whole rows, within the count");
        row = end;
    }
    if stated && rows > 0 {
        assert_eq!(
            out[1..],
            want[..],
            "{what}: the block ended by its last row"
        );
    }
    let finished = encoder.finish(&mut out).expect("every row given");
    assert_eq!(finished, written, "{what}: the params given back in bands");
    assert_eq!(out[1..], want[..], "{what}: the rows in bands");

    // The bits past the width flipped.
    if pad > 0 {
        let mask = ((1u16 << pad) - 1) as u8;
        let mut flipped = packed.clone();
        for row in flipped.chunks_mut(least) {
            row[least - 1] ^= mask;
        }
        let mut out = Vec::new();
        encode(&flipped, &params, &mut out).expect("the same rows");
        assert_eq!(out, want, "{what}: the bits past the width flipped");
    }

    // Every bit complemented, read under the other polarity.
    let other = match polarity {
        Polarity::BlackIs1 => Polarity::WhiteIs1,
        Polarity::WhiteIs1 => Polarity::BlackIs1,
    };
    let complement: Vec<u8> = packed.iter().map(|b| !b).collect();
    let mut out = Vec::new();
    encode(&complement, &params.with_polarity(other), &mut out).expect("the same rows");
    assert_eq!(out, want, "{what}: the complement under {other:?}");

    // LSB-first (`FillOrder = 2`): exact bytewise bit-reversal of MSB-first,
    // and decodes back cleanly.
    let mut lsb_coded = Vec::new();
    let lsb_written = encode(
        &packed,
        &params.with_bit_order(BitOrder::LsbFirst),
        &mut lsb_coded,
    )
    .expect("LSB-first");
    assert_eq!(lsb_written, written.with_bit_order(BitOrder::LsbFirst));
    let expected_lsb: Vec<u8> = want.iter().map(|b| b.reverse_bits()).collect();
    assert_eq!(lsb_coded, expected_lsb, "{what}: LSB-first bytes");
    let mut lsb_rows = Vec::new();
    let lsb_dec = decode_into(&lsb_coded, &lsb_written, &Options::DEFAULT, &mut lsb_rows).unwrap();
    assert!(lsb_dec.is_complete(), "{what}: LSB-first decode");
    assert_eq!(lsb_rows, cleared, "{what}: LSB-first decoded rows");

    // Scratch one-shot encode + streaming `Encoder::push_row` round-trip.
    let mut enc_ws = Scratch::new();
    let mut ws_coded = Vec::new();
    let ws_written = enc_ws.encode(&packed, &params, &mut ws_coded).unwrap();
    assert_eq!(ws_written, written, "{what}: Scratch::encode params");
    assert_eq!(ws_coded, want, "{what}: Scratch::encode bytes");

    let mut dec_ws = Scratch::new();
    let mut dec = dec_ws.decoder(&want, &written, &Options::DEFAULT).unwrap();
    let mut enc = enc_ws.encoder(&params).unwrap();
    let mut via_row = Vec::new();
    while let Some(row) = dec.next_row() {
        assert_eq!(row.columns(), columns, "{what}: Row::columns");
        enc.push_row(&row, &mut via_row).unwrap();
    }
    assert!(dec.finish().is_complete(), "{what}: push_row src decode");
    assert_eq!(
        enc.finish(&mut via_row).unwrap(),
        written,
        "{what}: push_row finish"
    );
    assert_eq!(via_row, want, "{what}: push_row bytes");
}

/// A push the encoder must refuse.
#[derive(Clone, Copy, Debug)]
enum Refusal {
    /// A stride of none, short of any row.
    Stride,
    /// A row short by a byte, where a row has two or more.
    PartialRow,
    /// The rows left and one more, where a count is stated.
    Rows,
}

impl Refusal {
    /// The refusal `kind` chooses, where it can be made: else a stride of
    /// none.
    fn chosen(kind: u8, least: usize, stated: bool) -> Refusal {
        match kind % 4 {
            1 if least >= 2 => Refusal::PartialRow,
            2 if stated => Refusal::Rows,
            _ => Refusal::Stride,
        }
    }

    /// Pushes it, after the rows before `rest` are in: the error, or `None`
    /// where the push was taken.
    fn pushed(
        self,
        encoder: &mut Encoder,
        rest: &[u8],
        stride: usize,
        least: usize,
        out: &mut Vec<u8>,
    ) -> Option<Unencodable> {
        let result = match self {
            Refusal::Stride => encoder.push_strided(rest, 0, out),
            Refusal::PartialRow => encoder.push_strided(&vec![0; least - 1], stride, out),
            Refusal::Rows => {
                // The rows left, each with its padding, then a row more.
                let mut more = vec![0; rest.len().next_multiple_of(stride) + least];
                more[..rest.len()].copy_from_slice(rest);
                encoder.push_strided(&more, stride, out)
            }
        };
        result.err()
    }
}

/// A packed row as its pixels, black `true`.
fn black(row: &[u8], columns: u32, polarity: Polarity) -> Vec<bool> {
    let one_is_black = polarity == Polarity::BlackIs1;
    (0..columns as usize)
        .map(|x| (row[x / 8] >> (7 - x % 8) & 1 == 1) == one_is_black)
        .collect()
}

/// A row's changing elements, a pixel at a time.
fn changes_of(row: &[bool]) -> Vec<u32> {
    let mut before = false;
    let mut changes = Vec::new();
    for (x, &pixel) in row.iter().enumerate() {
        if pixel != before {
            changes.push(x as u32);
            before = pixel;
        }
    }
    changes
}

/// What the first six bytes of an input to [`encoder_group3`] choose.
struct Head3 {
    /// The parameters, no count stated.
    params: Params,
    /// The framing written, 1 to 12, as [`EncodedGroup3::framing`] numbers
    /// them; `None` where the parameters are a set the encoder refuses.
    framing: Option<u8>,
    /// The refused set, 0 to 7, as [`EncodedGroup3::refused`] numbers them.
    refused: Option<u8>,
    /// Whether the row count is stated.
    stated: bool,
    /// A row's bytes.
    least: usize,
    /// The bytes from a row's start to the next's: a row's and 0 to 3 more.
    stride: usize,
    /// Which refusal is tried among the pushes.
    refusal: u8,
    /// Where the rows' split into pushes starts.
    bands: u8,
}

impl Head3 {
    fn of(head: [u8; 6]) -> Head3 {
        let [high, low, flags, form, cadence, bands] = head;
        let columns = match high % 8 {
            0 => EDGES[usize::from(low) % EDGES.len()],
            _ => 1 + u32::from(u16::from_be_bytes([high, low]) % 200),
        };
        let polarity = Polarity::from_black_is_1(flags & 1 == 0);
        let least = (columns as usize).div_ceil(8);
        let k = match cadence % 4 {
            3 => [10, 64, 1000, u32::MAX][usize::from(cadence >> 6)],
            _ => 1 + u32::from(cadence >> 2) % 9,
        };
        let mixed = Coding::Group3Mixed { k };
        let of = |coding| Params::new(coding, columns, polarity);
        let (params, framing, refused) = match form % 32 {
            n @ 0..24 => {
                // Rows one after another, each on a byte, each after a
                // code, each after a code that ends on a byte; then with
                // the return to control after the last row.
                let n = 1 + n % 12;
                let (coding, form, end_of_block) = if n <= 8 {
                    (Coding::Group3, (n - 1) / 2, n % 2 == 0)
                } else {
                    (mixed, 2 + (n - 9) / 2, n % 2 == 0)
                };
                let (codes, align) = [
                    (false, Align::Unaligned),
                    (false, Align::RowStart),
                    (true, Align::Unaligned),
                    (true, Align::EndOfLine),
                ][usize::from(form)];
                let params = (of(coding).with_end_of_line(codes))
                    .with_align(align)
                    .with_end_of_block(end_of_block);
                (params, Some(n), None)
            }
            n => {
                let set = n - 24;
                let either = flags & 0x80 != 0;
                let params = match set {
                    0 => of(Coding::Group4).with_end_of_line(true),
                    1 => (of(Coding::Group4).with_end_of_line(either)).with_align(Align::RowStart),
                    2 => (of(Coding::Group4).with_end_of_line(either)).with_align(Align::EndOfLine),
                    3 if either => of(mixed).with_align(Align::RowStart),
                    3 => of(mixed),
                    4 => (of(Coding::Group3).with_end_of_line(true)).with_align(Align::RowStart),
                    5 => of(mixed).with_end_of_line(true).with_align(Align::RowStart),
                    6 if either => of(mixed).with_align(Align::EndOfLine),
                    6 => of(Coding::Group3).with_align(Align::EndOfLine),
                    _ => {
                        let none = of(Coding::Group3Mixed { k: 0 }).with_end_of_line(true);
                        if either {
                            none.with_align(Align::EndOfLine)
                        } else {
                            none
                        }
                    }
                };
                (params.with_end_of_block(flags & 0x40 != 0), None, Some(set))
            }
        };
        Head3 {
            params,
            framing,
            refused,
            stated: flags & 2 != 0,
            least,
            stride: least + usize::from(flags >> 2 & 3),
            refusal: flags >> 4 & 3,
            bands,
        }
    }
}

/// What [`encoder_group3`] wrote, for a stable test to count.
#[derive(Clone, Copy, Debug)]
pub struct EncodedGroup3 {
    /// The framing written: in the one-dimensional coding 1 to 8, rows one
    /// after another, each on a byte, each after an end-of-line code, and
    /// each after a code that ends on a byte, each without the return to
    /// control and then with it; in the mixed coding 9 to 12, the last two
    /// of those. `None` where the parameters were refused.
    pub framing: Option<u8>,
    /// The parameters refused, where they were: 0, Group 4 with end-of-line
    /// codes; 1, Group 4 with rows on a byte; 2, Group 4 with fill that ends
    /// each code on a byte; 3, the mixed coding with no codes; 4 and 5,
    /// codes with rows on a byte, in each coding; 6, fill with no codes; 7,
    /// a cadence of 0.
    pub refused: Option<u8>,
    /// The mixed coding's cadence, where the coding was.
    pub k: Option<u32>,
    /// The rows.
    pub rows: u32,
    /// The polarity of the packed rows.
    pub polarity: Polarity,
    /// Whether the row count was stated.
    pub stated: bool,
    /// The push that brought the last row stated ended the block.
    pub ended_by_push: bool,
}

/// Encodes rows `data` chooses in Group 3, and holds the encoder to its
/// promises there, as [`encoder`] does in Group 4. The first six bytes
/// choose: the width, as [`encoder`]'s do; the polarity; whether the row
/// count is stated; how many bytes of padding follow each row (0 to 3); a
/// refusal to try in the middle; the coding, one-dimensional or mixed by a
/// cadence of 1 to 9 or a larger one; one of the twelve framings the
/// encoder writes, or for one input in four parameters it refuses; and how
/// the rows fall into pushes. The rest are the rows, laid out as
/// [`encoder`] lays them.
///
/// Parameters it refuses are refused by `Encoder::new` and by `encode`,
/// nothing written. Else the bytes are the reference writer's, written
/// apart, and the fuzz bodies' writer's, which frames the encoder's row
/// codes by its own rules; `decode`, an outside decoder given the
/// parameters the encoder gives back, reads every byte and gives each row
/// back, but for a block of no rows, whose count it can't be told;
/// this crate's decoder reads the block under those parameters and under
/// its `/DecodeParms`', complete and with no fault, its rows the page's
/// with the bits past the width 0, which coded again are the same bytes;
/// and the rows pushed in bands with a refused push among them that writes
/// nothing and changes nothing, the bits past the width flipped, the page
/// coded twice and every bit complemented under the other polarity are the
/// same bytes, and where a count is stated they're all written by the last
/// push. Panics on a broken promise; what it wrote, for a stable test.
pub fn encoder_group3(data: &[u8], decode: impl Fn(&[u8], &Params) -> Outside) -> EncodedGroup3 {
    let mut head = [0; 6];
    let take = data.len().min(head.len());
    head[..take].copy_from_slice(&data[..take]);
    let input = &data[take..];
    let Head3 {
        mut params,
        framing,
        refused,
        stated,
        least,
        stride,
        refusal,
        bands,
    } = Head3::of(head);
    let Params {
        columns, polarity, ..
    } = params;

    // The rows, as `encoder` lays them out.
    let (whole, part) = (input.len() / stride, input.len() % stride);
    let (rows, buffer) = if part >= least {
        (whole + 1, input)
    } else {
        (whole, &input[..whole * stride])
    };
    let packed: Vec<u8> = (buffer.chunks(stride))
        .flat_map(|row| &row[..least])
        .copied()
        .collect();
    let count = u32::try_from(rows).expect("rows a u32 counts");
    if stated {
        params = params.with_rows(count);
    }
    let what = format!("{params:?}, {rows} rows {stride} apart, {head:02x?}");
    let k = match params.coding {
        Coding::Group3Mixed { k } => Some(k),
        _ => None,
    };
    let mut held = EncodedGroup3 {
        framing,
        refused,
        k,
        rows: count,
        polarity,
        stated,
        ended_by_push: false,
    };

    // Parameters it doesn't write: refused before a row, nothing written.
    if framing.is_none() {
        assert_eq!(
            crate::max_encoded_len(&params, count),
            None,
            "{what}: bound"
        );
        let made = Encoder::new(&params).err();
        assert_eq!(made, Some(Unencodable::Format), "{what}: made");
        let mut out = vec![0xa5];
        let refused = encode(&packed, &params, &mut out);
        assert_eq!(refused, Err(Unencodable::Format), "{what}: encoded");
        assert_eq!(out, [0xa5], "{what}: refused, but wrote");
        return held;
    }

    // At once.
    let mut want = Vec::new();
    let written = encode(&packed, &params, &mut want).expect("whole rows, as many as stated");
    assert!(
        want.len() <= crate::max_encoded_len(&params, count).unwrap(),
        "{what}: max_encoded_len"
    );
    assert_eq!(
        written,
        params.with_rows(count),
        "{what}: the params given back"
    );

    // The reference writer's bytes, and the fuzz bodies' writer's: the
    // return to control's codes after the first unfilled, and every row's
    // tag by the cadence.
    let pixels: Vec<Vec<bool>> = (packed.chunks(least))
        .map(|row| black(row, columns, polarity))
        .collect();
    let pattern = if params.end_of_block {
        vec![true; 6]
    } else {
        Vec::new()
    };
    let (layout, on_byte) = match params.align {
        Align::Unaligned => (reference::Layout::Unaligned, OnByte::Nowhere),
        Align::RowStart => (reference::Layout::PadFirst, OnByte::PadFirst),
        Align::EndOfLine => (reference::Layout::CodeToByte, OnByte::CodeToByte),
    };
    let framing = reference::Framing {
        before: params.end_of_line,
        tags: k.map_or(reference::Tags::None, reference::Tags::Cadence),
        pattern: pattern.clone(),
        pattern_filled: false,
        layout,
        ..reference::Framing::bare()
    };
    let refs: Vec<&[bool]> = pixels.iter().map(Vec::as_slice).collect();
    let theirs = reference::bytes(&reference::group3(columns as usize, &refs, &framing));
    assert_eq!(want, theirs, "{what}: the reference writer's bytes");
    let frame = Frame {
        coding: match k {
            Some(k) => RowCoding::Tagged(
                (0..rows)
                    .map(|i| (i as u64).is_multiple_of(u64::from(k)))
                    .collect(),
            ),
            None => RowCoding::Alone,
        },
        before: params.end_of_line,
        after: false,
        fill: 0,
        pattern,
        last_tag: true,
        pattern_filled: false,
        layout: on_byte,
    };
    let mut put = Put::new();
    frame_rows(&packed, columns, polarity, &frame, Edit::None, &mut put);
    assert_eq!(want, put.bytes(), "{what}: the fuzz bodies' writer's bytes");

    // Read back by an outside decoder, every byte of it, where it can be
    // told the count.
    let changes: Vec<Vec<u32>> = pixels.iter().map(|row| changes_of(row)).collect();
    if rows > 0 {
        let (read, used) = decode(&want, &written).unwrap_or_else(|e| panic!("{what}: {e}"));
        assert_eq!(used, want.len(), "{what}: the bytes read");
        assert_eq!(read, changes, "{what}: the rows read back");
    }

    // Read back by this crate's decoder, under the parameters given back
    // and under its `/DecodeParms`', every byte, every row, with no fault:
    // the page, the bits past the width 0; and coded again, the same bytes.
    let pad = (least * 8) as u32 - columns;
    let inside = !(((1u16 << pad) - 1) as u8);
    let mut cleared = packed.clone();
    for row in cleared.chunks_mut(least) {
        row[least - 1] &= inside;
    }
    let dictionary = Params::from(DecodeParms::from_params(&written));
    for (under, read_as) in [("given back", &written), ("its dictionary's", &dictionary)] {
        let mut ours = Vec::new();
        let mut faults: Vec<Fault> = Vec::new();
        let options = Options::DEFAULT;
        let decoded = decode_into_with(&want, read_as, &options, &mut ours, &mut faults)
            .unwrap_or_else(|e| panic!("{what}, {under}: {e}"));
        assert_eq!(faults, [], "{what}, {under}: faults decoding it");
        assert!(decoded.is_complete(), "{what}, {under}: {decoded:?}");
        assert_eq!(decoded.rows, count, "{what}, {under}: the rows decoded");
        assert_eq!(decoded.read, want.len(), "{what}, {under}: the bytes");
        assert_eq!(ours, cleared, "{what}, {under}: the rows decoded");
    }
    let mut again = Vec::new();
    encode(&cleared, &written, &mut again).expect("the rows it decoded");
    assert_eq!(again, want, "{what}: the rows decoded, coded again");

    // Twice, into a buffer that holds bytes already.
    let mut again = vec![0xa5];
    encode(&packed, &params, &mut again).expect("the same page");
    assert_eq!(again[1..], want[..], "{what}: the page coded again");

    // In bands, the padding between rows as it came, a refused push among
    // them.
    let mut encoder = Encoder::new(&params).expect("parameters it writes");
    let mut out = vec![0x5a];
    let mut lcg = u32::from(bands);
    let refuse_at = rows / 2;
    let mut row = 0;
    let mut refused = false;
    while row < rows || !refused {
        if row >= refuse_at && !refused {
            refused = true;
            let (before, held) = (out.clone(), format!("{encoder:?}"));
            let rest = &buffer[(row * stride).min(buffer.len())..];
            let kind = Refusal::chosen(refusal, least, stated);
            let error = kind.pushed(&mut encoder, rest, stride, least, &mut out);
            let error = error.unwrap_or_else(|| panic!("{what}: {kind:?} at row {row} was taken"));
            assert_eq!(out, before, "{what}: {error} wrote");
            assert_eq!(
                format!("{encoder:?}"),
                held,
                "{what}: {error} moved the encoder"
            );
            continue;
        }
        lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let band = ((lcg >> 16) % 5) as usize;
        let end = (row + band).min(rows);
        let bytes = &buffer[row * stride..(end * stride).min(buffer.len())];
        encoder
            .push_strided(bytes, stride, &mut out)
            .expect("whole rows, within the count");
        row = end;
    }
    if stated && rows > 0 {
        assert_eq!(
            out[1..],
            want[..],
            "{what}: the block ended by its last row"
        );
        held.ended_by_push = true;
    }
    let finished = encoder.finish(&mut out).expect("every row given");
    assert_eq!(finished, written, "{what}: the params given back in bands");
    assert_eq!(out[1..], want[..], "{what}: the rows in bands");

    // The bits past the width flipped.
    if pad > 0 {
        let mask = ((1u16 << pad) - 1) as u8;
        let mut flipped = packed.clone();
        for row in flipped.chunks_mut(least) {
            row[least - 1] ^= mask;
        }
        let mut out = Vec::new();
        encode(&flipped, &params, &mut out).expect("the same rows");
        assert_eq!(out, want, "{what}: the bits past the width flipped");
    }

    // Every bit complemented, read under the other polarity.
    let other = match polarity {
        Polarity::BlackIs1 => Polarity::WhiteIs1,
        Polarity::WhiteIs1 => Polarity::BlackIs1,
    };
    let complement: Vec<u8> = packed.iter().map(|b| !b).collect();
    let mut out = Vec::new();
    encode(&complement, &params.with_polarity(other), &mut out).expect("the same rows");
    assert_eq!(out, want, "{what}: the complement under {other:?}");

    // LSB-first (`FillOrder = 2`): exact bytewise bit-reversal of MSB-first,
    // and decodes back cleanly.
    let mut lsb_coded = Vec::new();
    let lsb_written = encode(
        &packed,
        &params.with_bit_order(BitOrder::LsbFirst),
        &mut lsb_coded,
    )
    .expect("LSB-first");
    assert_eq!(lsb_written, written.with_bit_order(BitOrder::LsbFirst));
    let expected_lsb: Vec<u8> = want.iter().map(|b| b.reverse_bits()).collect();
    assert_eq!(lsb_coded, expected_lsb, "{what}: LSB-first bytes");
    let mut lsb_rows = Vec::new();
    let lsb_dec = decode_into(&lsb_coded, &lsb_written, &Options::DEFAULT, &mut lsb_rows).unwrap();
    assert!(lsb_dec.is_complete(), "{what}: LSB-first decode");
    assert_eq!(lsb_rows, cleared, "{what}: LSB-first decoded rows");

    // Scratch one-shot encode + streaming `Encoder::push_row` round-trip.
    let mut enc_ws = Scratch::new();
    let mut ws_coded = Vec::new();
    let ws_written = enc_ws.encode(&packed, &params, &mut ws_coded).unwrap();
    assert_eq!(ws_written, written, "{what}: Scratch::encode params");
    assert_eq!(ws_coded, want, "{what}: Scratch::encode bytes");

    let mut dec_ws = Scratch::new();
    let mut dec = dec_ws.decoder(&want, &written, &Options::DEFAULT).unwrap();
    let mut enc = enc_ws.encoder(&params).unwrap();
    let mut via_row = Vec::new();
    while let Some(row) = dec.next_row() {
        assert_eq!(row.columns(), columns, "{what}: Row::columns");
        enc.push_row(&row, &mut via_row).unwrap();
    }
    assert!(dec.finish().is_complete(), "{what}: push_row src decode");
    assert_eq!(
        enc.finish(&mut via_row).unwrap(),
        written,
        "{what}: push_row finish"
    );
    assert_eq!(via_row, want, "{what}: push_row bytes");
    held
}

/// What [`code_words`] writes and reads back, and what [`decoder`] makes
/// coded data of: a code word, fill, or where the writer pads or flushes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Word {
    /// A color's code for a run: its terminating code below 64, its
    /// make-up code from 64.
    Run { white: bool, run: u16 },
    /// A mode code.
    Mode(Mode),
    /// The end-of-line code.
    EndOfLine,
    /// An extension code: the prefix that begins one where a mode code is
    /// read (T.6, 2.4.1.3), or where a run's code is (T.4, Table 4), then
    /// the three bits that say which, 111 the entrance to uncompressed mode.
    Extension { one_dimensional: bool, which: u8 },
    /// Fill: 1 to 32 zero bits.
    Zeros(u32),
    /// Zero bits to the end of the byte, by [`Writer::pad`].
    Pad,
    /// No bits: the writer appends the whole bytes it holds.
    Flush,
}

/// The words `data` chooses, each by two bytes: which kind of word, then
/// which of its kind. A third of them are mode codes, so that rows of them
/// decode.
fn words(data: &[u8]) -> Vec<Word> {
    (data.chunks(2))
        .map(|pair| {
            let which = pair.get(1).copied().unwrap_or(0);
            match pair[0] % 12 {
                0 => Word::Run {
                    white: true,
                    run: u16::from(which % 64),
                },
                1 => Word::Run {
                    white: false,
                    run: u16::from(which % 64),
                },
                2 => Word::Run {
                    white: true,
                    run: 64 * u16::from(which % 40 + 1),
                },
                3 => Word::Run {
                    white: false,
                    run: 64 * u16::from(which % 40 + 1),
                },
                4..=7 => Word::Mode(MODES[usize::from(which) % MODES.len()].0),
                8 => Word::EndOfLine,
                9 => Word::Zeros(u32::from(which % 32) + 1),
                10 if which % 2 == 0 => Word::Flush,
                10 => Word::Pad,
                _ => Word::Extension {
                    one_dimensional: which & 1 == 1,
                    which: which >> 1 & 7,
                },
            }
        })
        .collect()
}

/// A word's bits and their count, or none for a pad or a flush.
fn bits_of(word: Word) -> Option<(u32, u32)> {
    let code = match word {
        Word::Run { white, run } => {
            let codes = if white { &WHITE_ENCODE } else { &BLACK_ENCODE };
            match run {
                0..64 => codes.terminating[usize::from(run)],
                _ => codes.make_up[usize::from(run / 64)],
            }
        }
        Word::Mode(Mode::Pass) => PASS,
        Word::Mode(Mode::Horizontal) => HORIZONTAL,
        Word::Mode(Mode::Vertical(a1b1)) => VERTICAL[(a1b1 + 3) as usize],
        Word::EndOfLine => END_OF_LINE,
        // Six zeros and a one where a mode is read; eight zeros and a one
        // where a run is.
        Word::Extension {
            one_dimensional: false,
            which,
        } => return Some((0b1_000 | u32::from(which), 10)),
        Word::Extension {
            one_dimensional: true,
            which,
        } => return Some((0b1_000 | u32::from(which), 12)),
        Word::Zeros(len) => return Some((0, len)),
        Word::Pad | Word::Flush => return None,
    };
    Some((u32::from(code.bits), u32::from(code.len)))
}

/// Bits put one at a time, the reference the writer is held to.
#[derive(Default)]
struct Bits(Vec<bool>);

impl Bits {
    fn put(&mut self, bits: u32, len: u32) {
        self.0.extend((0..len).rev().map(|i| bits >> i & 1 == 1));
    }

    fn pad(&mut self) {
        self.0.resize(self.0.len().next_multiple_of(8), false);
    }

    fn bytes(&self) -> Vec<u8> {
        (self.0.chunks(8))
            .map(|byte| byte.iter().fold(0, |b, &bit| b << 1 | u8::from(bit)) << (8 - byte.len()))
            .collect()
    }
}

/// The `len` bits of `data` from bit `at`, taken one at a time, zeros past
/// its end: the reference the reader is held to.
pub(crate) fn bits_at(data: &[u8], at: u64, len: u32) -> u32 {
    (0..u64::from(len)).fold(0, |bits, i| {
        let p = at + i;
        let byte = usize::try_from(p / 8).ok().and_then(|i| data.get(i));
        bits << 1 | byte.map_or(0, |b| u32::from(b >> (7 - p % 8) & 1))
    })
}

/// Writes the code words `data` chooses (each color's terminating and
/// make-up codes, the mode codes, the end-of-line code, the extension
/// prefixes and fill, with pads and flushes among them) and reads them
/// back. Written, the bytes are those of the bits put one at a time, a
/// flush appends the whole bytes held, and fewer than 32 bits are ever
/// held. Read back through the decode tables, each word is the one
/// written, an extension's prefix one where a mode's code and a run's
/// begin none, the position after each is the bits written up to its end,
/// and no bit past the end is taken. Panics on a broken promise.
pub fn code_words(data: &[u8]) {
    let words = words(data);
    let mut writer = Writer::new();
    let mut lsb_writer = Writer::with_order(BitOrder::LsbFirst);
    let mut out = Vec::new();
    let mut lsb_out = Vec::new();
    let mut reference = Bits::default();
    for &word in &words {
        match word {
            Word::Flush => {
                writer.flush(&mut out);
                lsb_writer.flush(&mut lsb_out);
                assert_eq!(out.len(), reference.0.len() / 8, "a flush's whole bytes");
                assert_eq!(lsb_out.len(), out.len(), "LSB flush length");
            }
            Word::Pad => {
                writer.pad(&mut out);
                lsb_writer.pad(&mut lsb_out);
                reference.pad();
                assert_eq!(out.len() * 8, reference.0.len(), "a pad leaves none held");
                assert_eq!(lsb_out.len(), out.len(), "LSB pad length");
            }
            word => {
                let (bits, len) = bits_of(word).expect("a word of bits");
                writer.put(bits, len, &mut out);
                lsb_writer.put(bits, len, &mut lsb_out);
                reference.put(bits, len);
            }
        }
        assert!(out.len() * 8 <= reference.0.len(), "more written than put");
        let held = reference.0.len() - out.len() * 8;
        assert!(held < 32, "{held} bits held");
    }
    let written = reference.0.len() as u64;
    writer.pad(&mut out);
    lsb_writer.pad(&mut lsb_out);
    reference.pad();
    assert_eq!(out, reference.bytes(), "the bytes written");
    let expected_lsb: Vec<u8> = out.iter().map(|b| b.reverse_bits()).collect();
    assert_eq!(lsb_out, expected_lsb, "the LSB bytes written");

    for (order, bytes) in [
        (BitOrder::MsbFirst, out.as_slice()),
        (BitOrder::LsbFirst, lsb_out.as_slice()),
    ] {
        let mut reader = Reader::with_order(bytes, order);
        let mut at = 0u64;
        for &word in &words {
            let len = bits_of(word).map_or(0, |(_, len)| len);
            let code_len = len as u8;
            match word {
                Word::Run { white, run } => {
                    let lookup = if white {
                        tables::white_run
                    } else {
                        tables::black_run
                    };
                    let code = match run {
                        0..64 => RunCode::Terminating { run, len: code_len },
                        _ => RunCode::MakeUp { run, len: code_len },
                    };
                    assert_eq!(lookup(reader.peek(RUN_BITS)), code, "{order:?} at bit {at}");
                }
                Word::Mode(mode) => {
                    let code = ModeCode::Mode {
                        mode,
                        len: code_len,
                    };
                    assert_eq!(
                        tables::mode(reader.peek(MODE_BITS)),
                        code,
                        "{order:?} at bit {at}"
                    );
                }
                Word::EndOfLine => {
                    assert_eq!(reader.peek(len), 1, "{order:?} end of line at bit {at}")
                }
                Word::Extension {
                    one_dimensional,
                    which,
                } => {
                    let window = reader.peek(MODE_BITS);
                    let mode = if one_dimensional {
                        ModeCode::Zeros
                    } else {
                        ModeCode::Extension
                    };
                    assert_eq!(
                        tables::mode(window),
                        mode,
                        "{order:?} an extension at bit {at}"
                    );
                    if one_dimensional {
                        let window = reader.peek(RUN_BITS);
                        for run in [tables::white_run, tables::black_run] {
                            assert_eq!(
                                run(window),
                                RunCode::Zeros,
                                "{order:?} an extension at bit {at}"
                            );
                        }
                    }
                    assert_eq!(
                        reader.peek(len) & 7,
                        u32::from(which),
                        "{order:?} at bit {at}"
                    );
                }
                Word::Zeros(_) => assert_eq!(reader.peek(len), 0, "{order:?} fill at bit {at}"),
                Word::Pad => {
                    assert!(reader.skip_to_byte(), "{order:?} a pad's zeros at bit {at}");
                    at = at.next_multiple_of(8);
                }
                Word::Flush => {}
            }
            reader.consume(len);
            at += u64::from(len);
            assert_eq!(reader.bits_read(), at, "{order:?} the position");
        }
        assert_eq!(at, written, "{order:?} the bits written");
        assert!(!reader.past_end(), "{order:?} a bit past the end taken");
    }
}

/// Reads any bytes by widths the bytes choose and holds each read to the
/// data's bits taken one at a time. The first byte splits the rest into
/// the reads and the data; each read peeks, takes, or peeks and takes 0 to
/// 32 bits, or skips to a byte. Then the data is read on, past its end. A
/// peek gives the bits there are and zeros past the end and takes none;
/// `skip_to_byte` takes the bits to the byte's end and says whether they
/// were zeros; after each read the position is the bits taken, and past
/// the end is said once a bit past it is taken. Panics on a broken promise.
pub fn reader(data: &[u8]) {
    let (reads, input) = match data {
        [first, rest @ ..] => rest.split_at(usize::from(*first) % (rest.len() + 1)),
        [] => (data, data),
    };
    let end = input.len() as u64 * 8;
    let lsb_input: Vec<u8> = input.iter().map(|b| b.reverse_bits()).collect();
    for (order, bytes) in [
        (BitOrder::MsbFirst, input),
        (BitOrder::LsbFirst, lsb_input.as_slice()),
    ] {
        let mut reader = Reader::with_order(bytes, order);
        let mut at = 0;
        for &read in reads {
            let len = u32::from(read >> 2) % 33;
            match read % 4 {
                0 => peeked(&mut reader, input, at, len),
                1 => {
                    reader.consume(len);
                    at += u64::from(len);
                }
                2 => {
                    peeked(&mut reader, input, at, len);
                    reader.consume(len);
                    at += u64::from(len);
                }
                _ => {
                    let skip = (8 - at % 8) % 8;
                    let zeros = bits_at(input, at, skip as u32) == 0;
                    assert_eq!(reader.skip_to_byte(), zeros, "{order:?} a skip at {at}");
                    at += skip;
                }
            }
            assert_eq!(reader.bits_read(), at, "{order:?} the position");
            assert_eq!(
                reader.past_end(),
                at > end,
                "{order:?} past the end at {at}"
            );
        }
        // On past the end, by the reads' widths, 1 to 32.
        let widths: Vec<u32> = reads
            .iter()
            .map(|read| u32::from(read >> 2) % 32 + 1)
            .collect();
        for &len in widths.iter().chain(&[13]).cycle() {
            if at > end + 64 {
                break;
            }
            peeked(&mut reader, input, at, len);
            reader.consume(len);
            at += u64::from(len);
            assert_eq!(reader.bits_read(), at, "{order:?} the position");
            assert_eq!(
                reader.past_end(),
                at > end,
                "{order:?} past the end at {at}"
            );
        }
    }
}

/// Holds a peek of `len` bits at `at` to `input`'s bits there.
fn peeked(reader: &mut Reader<'_>, input: &[u8], at: u64, len: u32) {
    assert_eq!(
        reader.peek(len),
        bits_at(input, at, len),
        "{len} bits at {at}"
    );
    assert_eq!(reader.bits_read(), at, "a peek takes nothing");
}

/// A sink that wants no faults and keeps any it's given all the same, so
/// that a decoder that gives one is seen.
#[derive(Default)]
pub(crate) struct Unwanted(pub(crate) Vec<Fault>);

impl Sink for Unwanted {
    fn fault(&mut self, fault: Fault) {
        self.0.push(fault);
    }

    fn wants(&self) -> bool {
        false
    }
}

/// What every call made of a block.
#[derive(Debug)]
pub(crate) struct Read {
    pub(crate) pixels: Vec<u8>,
    pub(crate) decoded: Decoded,
    pub(crate) faults: Vec<Fault>,
}

/// The most turns the decoder's loops take ([`Decoder::steps`]) for each
/// bit it takes, and the few beside them. A turn of the row loop takes a
/// bit or more, a run's code two or more, an end-of-line code twelve, and
/// a skip of zeros 32 but at its last; a step of the cursor on the row
/// above passes two of its changes, each put there by a bit of the row
/// before, and passes one again after a vertical code. So a bit is at most
/// one turn, half a step for the change it put and half for the code that
/// steps back, and each row and each look at zeros a turn more: under 3
/// turns a bit. On the tests' inputs it's under 1.
const STEPS_A_BIT: u64 = 3;
const STEPS_BESIDE: u64 = 8;

/// The same where damaged rows are tolerated
/// ([`Options::damaged_rows`]): there, before any row has ended at a code,
/// a row's bits are read by the row loop twice at the most, a row whole at
/// the width with no code after it again once a row after it is found
/// whole, and what follows it once ahead and once more, as it's given or
/// ahead again from the last whole row before what is no row; and by a
/// look for an end-of-line code twice at the most, a turn for each run of
/// ones or of zeros, once from a row with no code after it and once from
/// that last whole row or from a damaged row. So twice the turns of a bit,
/// and two more.
const STEPS_A_BIT_TOLERATED: u64 = 2 * STEPS_A_BIT + 2;

/// Whether a line holds a row: its changes strictly ascending and below
/// the width, then the four sentinels.
pub(crate) fn holds_a_row(line: &Line, columns: u32) {
    let all = line.with_sentinels();
    let changes = &all[..line.len()];
    assert!(changes.windows(2).all(|w| w[0] < w[1]), "{changes:?}");
    assert!(changes.iter().all(|&c| c < columns), "{changes:?}");
    assert_eq!(all[line.len()..], [columns; 4]);
}

/// Whether a decoder's work was within [`STEPS_A_BIT`] turns of its loops
/// for each bit it took, or, where it read under the damaged-row rule,
/// `params` and `options` having it apply, within
/// [`STEPS_A_BIT_TOLERATED`].
fn steps_held<S: Sink>(decoder: &Decoder<'_, S>, params: &Params, options: &Options, what: &str) {
    let (steps, taken) = (decoder.steps(), decoder.bits_taken());
    let tolerated =
        options.damaged_rows > 0 && params.end_of_line && params.coding != Coding::Group4;
    let a_bit = if tolerated {
        STEPS_A_BIT_TOLERATED
    } else {
        STEPS_A_BIT
    };
    assert!(
        steps <= a_bit * taken + STEPS_BESIDE,
        "{what}: {steps} turns for {taken} bits"
    );
}

/// What `data` decodes to under `params` and `options`, every call held
/// to the one answer: the rows `decode_into_with` appends after a byte
/// already there, its `Decoded`, and the faults a collecting sink is
/// given. `decode_into`, and `decode_into_with` a sink that wants none
/// (given none), give the same rows and `Decoded`; `scan` and
/// `scan_with` the same `Decoded` and faults, and a sink of the first
/// fault that one; a `Decoder` by hand the same rows, each painted over
/// ones and appended, each line a row, those it marks as replacements the
/// rows [`FaultKind::Replaced`] names, the same bits read and `Decoded`,
/// nothing after its end, its work within a few turns for each bit it
/// took, and a sink of its own given back with the same faults; and
/// `decode` the rows, or an error that holds them, the `Decoded` and the
/// first fault. And what a caller
/// can rely on of any decode: whole rows within the cap and the count
/// stated, the bits past the width 0, no more read than the data, the
/// faults in order, rows no more than those given and bits no more than
/// the data's, and one that ended decoding the last, the end's.
pub(crate) fn every_call(data: &[u8], params: &Params, options: &Options) -> Read {
    let what = format!("{params:?} {options:?} {} bytes", data.len());
    let mut out = vec![0xa5];
    let mut faults = Vec::new();
    let decoded = decode_into_with(data, params, options, &mut out, &mut faults).unwrap();
    assert_eq!(out[0], 0xa5, "{what}: a byte already there");
    let pixels = out.split_off(1);

    let mut quiet = Vec::new();
    let got = decode_into(data, params, options, &mut quiet);
    assert_eq!(got, Ok(decoded), "{what}: decode_into");
    assert_eq!(quiet, pixels, "{what}: decode_into's rows");
    let mut unwanted = Unwanted::default();
    let mut again = Vec::new();
    let got = decode_into_with(data, params, options, &mut again, &mut unwanted);
    assert_eq!(got, Ok(decoded), "{what}: a sink that wants none");
    assert_eq!(again, pixels, "{what}: a sink that wants none");
    assert_eq!(
        unwanted.0,
        [],
        "{what}: faults given to a sink that wants none"
    );
    assert_eq!(scan(data, params, options), Ok(decoded), "{what}: scan");
    let mut scanned = Vec::new();
    let got = scan_with(data, params, options, &mut scanned);
    assert_eq!(got, Ok(decoded), "{what}: scan_with");
    assert_eq!(scanned, faults, "{what}: scan_with's faults");
    let mut first = None;
    let got = scan_with(data, params, options, &mut first);
    assert_eq!(got, Ok(decoded), "{what}: a sink of the first fault");
    assert_eq!(first, faults.first().copied(), "{what}: the first fault");

    let mut painted = Vec::new();
    let mut appended = Vec::new();
    let mut given = Vec::new();
    let mut decoder = Decoder::with_sink(data, params, options, &mut given).unwrap();
    let mut index = 0;
    let mut buffer = vec![0; (params.stride() as u64).min(options.limits.output) as usize];
    let mut replacements = Vec::new();
    let (mut run, mut max_run) = (0u32, 0u32);
    while let Some(row) = decoder.next_row() {
        assert_eq!(row.index(), index, "{what}");
        assert_eq!(row.stride(), params.stride(), "{what}");
        holds_a_row(row.line(), params.columns);
        buffer.fill(0xff);
        row.paint(&mut buffer).unwrap();
        painted.extend_from_slice(&buffer);
        row.append_to(&mut appended);
        if row.is_replacement() {
            replacements.push(index);
            run += 1;
            max_run = max_run.max(run);
        } else {
            run = 0;
        }
        index += 1;
    }
    assert_eq!(
        max_run, decoded.max_consecutive_replaced,
        "{what}: max consecutive replaced"
    );
    assert!(decoder.next_row().is_none(), "{what}: a row after the end");
    assert_eq!(decoder.rows(), decoded.rows, "{what}");
    assert_eq!(
        decoder.bits_read().div_ceil(8),
        decoded.read as u64,
        "{what}"
    );
    steps_held(&decoder, params, options, &what);
    assert_eq!(decoder.finish(), decoded, "{what}: by hand");
    assert_eq!(given, faults, "{what}: by hand");
    // The rows marked as replacements are those `Replaced` names.
    let named: Vec<u32> = (faults.iter())
        .filter(|f| f.kind == FaultKind::Replaced)
        .map(|f| f.row)
        .collect();
    assert_eq!(replacements, named, "{what}: the rows replaced");
    assert_eq!(painted, pixels, "{what}: painted by hand");
    assert_eq!(appended, pixels, "{what}: appended by hand");
    let mut quiet = Decoder::new(data, params, options).unwrap();
    while quiet.next_row().is_some() {}
    assert_eq!(quiet.finish(), decoded, "{what}: Decoder::new");
    let mut owning = Decoder::with_sink(data, params, options, Vec::new()).unwrap();
    while owning.next_row().is_some() {}
    assert_eq!(owning.sink(), &faults, "{what}: a sink of its own");
    let back = owning.finish_with_sink();
    assert_eq!(back, (decoded, faults.clone()), "{what}: its sink back");

    // Scratch reuse: cold decode_into_with then warm scan_with on the same Scratch.
    let mut ws = Scratch::new();
    let mut ws_pixels = Vec::new();
    let mut ws_faults = Vec::new();
    let ws_dec = ws
        .decode_into_with(data, params, options, &mut ws_pixels, &mut ws_faults)
        .unwrap();
    assert_eq!(ws_dec, decoded, "{what}: Scratch::decode_into_with");
    assert_eq!(
        ws_faults, faults,
        "{what}: Scratch::decode_into_with faults"
    );
    assert_eq!(
        ws_pixels, pixels,
        "{what}: Scratch::decode_into_with pixels"
    );
    let mut ws_scan_faults = Vec::new();
    let ws_scan = ws
        .scan_with(data, params, options, &mut ws_scan_faults)
        .unwrap();
    assert_eq!(ws_scan, decoded, "{what}: Scratch::scan_with");
    assert_eq!(ws_scan_faults, faults, "{what}: Scratch::scan_with faults");

    match decode(data, params, options) {
        Ok(clean) => {
            assert!(decoded.is_complete() && faults.is_empty(), "{what}");
            assert_eq!(clean, pixels, "{what}: decode");
        }
        Err(Error::Unclean {
            pixels: some,
            decoded: unclean,
            fault,
        }) => {
            assert!(!decoded.is_complete() || !faults.is_empty(), "{what}");
            assert_eq!(some, pixels, "{what}: decode's rows");
            assert_eq!(unclean, decoded, "{what}: decode");
            assert_eq!(fault, faults.first().copied(), "{what}: decode's fault");
        }
        Err(Error::Refused(refused)) => panic!("{what}: {refused}"),
    }

    // What any decode holds to.
    let stride = params.stride();
    assert_eq!(pixels.len(), decoded.rows as usize * stride, "{what}");
    assert!(
        (pixels.len() as u64) <= options.limits.output,
        "{what}: past the cap"
    );
    held(data, params, &decoded, &faults, &what);
    // The bits past the width in a row's last byte.
    let pad = (8 - params.columns % 8) % 8;
    for row in pixels.chunks(stride) {
        assert_eq!(
            row[stride - 1] & ((1u16 << pad) - 1) as u8,
            0,
            "{what}: pad"
        );
    }
    Read {
        pixels,
        decoded,
        faults,
    }
}

/// What a decode with no pixel made holds to: no more read than the data,
/// no more rows than stated, the faults in order, each within the rows
/// given and the data's bits, damage that ended decoding the last, the
/// end's, and any other damage followed at once by its row's replacement,
/// as many as the rows replaced.
///
/// The order is by row, and within a row by bit, but for
/// [`FaultKind::Replaced`], which is at the code its row's end was found
/// at: that can be up to three bits before the code its row's fault names,
/// where that code began inside the end-of-line code (T.4, Table 4, note
/// 4). A replaced row's fault is never [`FaultKind::Truncated`], its end
/// having been found before the data's.
fn held(data: &[u8], params: &Params, decoded: &Decoded, faults: &[Fault], what: &str) {
    assert!(decoded.read <= data.len(), "{what}: read past the data");
    if let Some(stated) = params.rows {
        assert!(decoded.rows <= stated, "{what}: more rows than stated");
    }
    let data_bits = data.len() as u64 * 8;
    for pair in faults.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        if b.kind == FaultKind::Replaced {
            assert!(damage(a.kind) && a.row == b.row, "{what}: {a} before {b}");
            let within = a.bit <= b.bit + 3 && a.kind != FaultKind::Truncated;
            assert!(within, "{what}: {a} before {b}");
        } else {
            assert!((a.row, a.bit) <= (b.row, b.bit), "{what}: {a} before {b}");
        }
    }
    for fault in faults {
        assert!(fault.row <= decoded.rows, "{what}: {fault}");
        assert!(fault.bit <= data_bits, "{what}: {fault}");
    }
    let replaced_rows: Vec<u32> = faults
        .iter()
        .filter(|f| f.kind == FaultKind::Replaced)
        .map(|f| f.row)
        .collect();
    assert_eq!(replaced_rows.len(), decoded.replaced as usize, "{what}");
    let (mut cur_run, mut max_run, mut prev_row) = (0u32, 0u32, None::<u32>);
    for &row in &replaced_rows {
        cur_run = if prev_row.is_some_and(|p| p + 1 == row) {
            cur_run + 1
        } else {
            1
        };
        max_run = max_run.max(cur_run);
        prev_row = Some(row);
    }
    assert_eq!(
        decoded.max_consecutive_replaced, max_run,
        "{what}: max_consecutive_replaced"
    );
    assert!(
        decoded.max_consecutive_replaced <= decoded.replaced,
        "{what}: max_consecutive_replaced > replaced"
    );
    // Damage not followed by its row's replacement: the end's, and none
    // else.
    let ending: Vec<&Fault> = (faults.iter().enumerate())
        .filter(|&(i, f)| {
            damage(f.kind)
                && faults
                    .get(i + 1)
                    .is_none_or(|n| n.kind != FaultKind::Replaced)
        })
        .map(|(_, f)| f)
        .collect();
    match decoded.end {
        End::Fault(fault) => {
            assert_eq!(ending, [&fault], "{what}");
            assert_eq!(faults.last(), Some(&fault), "{what}");
            assert_eq!(fault.row, decoded.rows, "{what}");
            assert_eq!(decoded.read as u64, fault.bit.div_ceil(8), "{what}");
        }
        _ => assert!(ending.is_empty(), "{what}: {ending:?}"),
    }
    assert_eq!(
        decoded.ended(),
        matches!(decoded.end, End::EndOfBlock | End::Rows),
        "{what}"
    );
    assert!(
        !matches!(decoded.end, End::Unfinished),
        "{what}: a decode driven to its end unfinished"
    );
}

/// `data` decoded once, by `decode_into_with` a collecting sink.
fn once(data: &[u8], params: &Params, options: &Options) -> Read {
    let mut pixels = Vec::new();
    let mut faults = Vec::new();
    let decoded = decode_into_with(data, params, options, &mut pixels, &mut faults).unwrap();
    Read {
        pixels,
        decoded,
        faults,
    }
}

/// [`every_call`], and the promises that compare one decode with another:
/// the other polarity gives the complement within the width and the same
/// pad, faults and end; the rows before a fault that ended decoding are
/// what the data gives with that many rows stated; and where a decode ended
/// at the data's own end, `after` appended to the data, or put in place of
/// what follows what was read, changes no row, and nothing at all where it
/// ended at the pattern or at the rows stated with no pattern promised
/// (where it ended at the rows stated with the pattern promised and not
/// there, bytes after can be the pattern); in Group 3, nothing there but
/// how far it read, as bytes after can be the last row's own end-of-line
/// code, or, in the mixed coding, the pattern's sixth code's tag.
pub(crate) fn promises(data: &[u8], params: &Params, options: &Options, after: &[u8]) -> Read {
    let what = match data.len() {
        0..=64 => format!("{params:?} {options:?} {data:02x?}"),
        len => format!("{params:?} {options:?} {len} bytes"),
    };
    let got = every_call(data, params, options);

    // The other polarity.
    let other = params.with_polarity(match params.polarity {
        Polarity::BlackIs1 => Polarity::WhiteIs1,
        Polarity::WhiteIs1 => Polarity::BlackIs1,
    });
    let flipped = once(data, &other, options);
    assert_eq!(flipped.decoded, got.decoded, "{what}");
    assert_eq!(flipped.faults, got.faults, "{what}");
    let stride = params.stride();
    // The bits past the width in a row's last byte.
    let pad = (8 - params.columns % 8) % 8;
    let inside = !(((1u16 << pad) - 1) as u8);
    for (a, b) in got.pixels.chunks(stride).zip(flipped.pixels.chunks(stride)) {
        for (j, (x, y)) in a.iter().zip(b).enumerate() {
            let mask = if j == stride - 1 { inside } else { 0xff };
            assert_eq!(x ^ y, mask, "{what}: the other polarity");
        }
    }

    // The other bit order (`BitOrder::LsbFirst` vs `BitOrder::MsbFirst`) on
    // bytewise bit-reversed data gives the exact same decode, faults, and pixels.
    let reversed: Vec<u8> = data.iter().map(|b| b.reverse_bits()).collect();
    let other_order = match params.bit_order {
        BitOrder::MsbFirst => BitOrder::LsbFirst,
        BitOrder::LsbFirst => BitOrder::MsbFirst,
    };
    let swapped = once(&reversed, &params.with_bit_order(other_order), options);
    assert_eq!(swapped.decoded, got.decoded, "{what}: other bit order");
    assert_eq!(swapped.faults, got.faults, "{what}: other bit order");
    assert_eq!(swapped.pixels, got.pixels, "{what}: other bit order");

    // The rows before a fault that ended decoding. Under the damaged-row
    // rule a row replaced as a line longer than a row stands as decoded
    // where it's the last row stated, after which nothing is looked at;
    // and so do it and the whole rows after it in its line where the last
    // row stated is among those, no row having ended at a code. So the
    // rows from the first such replacement on aren't compared.
    if let End::Fault(fault) = got.decoded.end {
        let before = Params {
            rows: Some(fault.row),
            ..*params
        };
        let mut out = Vec::new();
        let _ = decode_into(data, &before, options, &mut out).unwrap();
        assert_eq!(
            out.len(),
            got.pixels.len(),
            "{what}: the rows before {fault}"
        );
        let long = (got.faults.windows(2)).find_map(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let line = (a.kind, b.kind) == (FaultKind::Overrun, FaultKind::Replaced);
            line.then_some(b.row as usize * stride)
        });
        let same = long.unwrap_or(out.len());
        assert_eq!(
            out[..same],
            got.pixels[..same],
            "{what}: the rows before {fault}"
        );
    }

    // Bytes after the data's own end, and in place of what follows it;
    // but under the damaged-row rule, where a look for an end-of-line code
    // ahead read to the data's end and found none, bytes after can hold
    // one, which makes a row read before them damaged.
    let looked = || {
        let tolerant = options.damaged_rows > 0 && params.end_of_line;
        tolerant && params.coding != Coding::Group4 && {
            let mut decoder = Decoder::new(data, params, options).unwrap();
            while decoder.next_row().is_some() {}
            decoder.found_no_code_ahead()
        }
    };
    if got.decoded.ended() && !after.is_empty() && !looked() {
        let unmoved = match got.decoded.end {
            End::Rows => !params.end_of_block,
            _ => true,
        };
        // In Group 3, bytes after can be what's read after the rows: the
        // last row's own end-of-line code, where no pattern is promised,
        // with its tag in the mixed coding; and in the mixed coding the
        // pattern's sixth code's tag, where that code ended the data. So
        // `read` moves, by 5 bytes at the most and by one where it's a tag
        // alone, and nothing else does.
        let read_moves = match (params.coding, got.decoded.end) {
            (Coding::Group4, _) => None,
            (_, End::Rows) if !params.end_of_block => Some(5),
            (Coding::Group3Mixed { .. }, End::EndOfBlock) => Some(1),
            _ => None,
        };
        for kept in [data.len(), got.decoded.read] {
            let more = [&data[..kept], after].concat();
            let on = once(&more, params, options);
            assert_eq!(on.pixels, got.pixels, "{what}: bytes after its end");
            if let (true, Some(most)) = (unmoved, read_moves) {
                let (was, now) = (got.decoded, on.decoded);
                let moved = now.read.checked_sub(was.read);
                assert!(moved.is_some_and(|moved| moved <= most), "{what}: {now:?}");
                let rest = |d: Decoded| {
                    (
                        d.rows,
                        d.end,
                        d.is_complete(),
                        d.replaced,
                        d.max_consecutive_replaced,
                    )
                };
                assert_eq!(rest(now), rest(was), "{what}: bytes after its end");
                assert_eq!(on.faults, got.faults, "{what}: bytes after its end");
            } else if unmoved {
                assert_eq!(on.decoded, got.decoded, "{what}: bytes after its end");
                assert_eq!(on.faults, got.faults, "{what}: bytes after its end");
            }
        }
    }
    got
}

/// `data` read under `params` and `options` with no pixel made: `scan`,
/// `scan_with`, and a `Decoder` by hand whose rows aren't painted, each
/// line a row, the same faults and `Decoded`, the same with a sink that
/// wants none, the work within a few turns for each bit taken, and what a
/// decode holds to. For rows too wide to paint, under no cap on the rows
/// given.
fn scanned(data: &[u8], params: &Params, options: &Options) {
    let what = format!("{params:?} {options:?} {} bytes, unpainted", data.len());
    let mut faults = Vec::new();
    let decoded = scan_with(data, params, options, &mut faults).unwrap();
    assert_eq!(scan(data, params, options), Ok(decoded), "{what}: scan");
    let mut unwanted = Unwanted::default();
    let got = scan_with(data, params, options, &mut unwanted);
    assert_eq!(got, Ok(decoded), "{what}: a sink that wants none");
    assert_eq!(unwanted.0, [], "{what}: a sink that wants none");
    let mut given = Vec::new();
    let mut decoder = Decoder::with_sink(data, params, options, &mut given).unwrap();
    let mut index = 0;
    while let Some(row) = decoder.next_row() {
        assert_eq!(row.index(), index, "{what}");
        holds_a_row(row.line(), params.columns);
        index += 1;
    }
    steps_held(&decoder, params, options, &what);
    assert_eq!(decoder.finish(), decoded, "{what}: by hand");
    assert_eq!(given, faults, "{what}: by hand");
    held(data, params, &decoded, &faults, &what);
}

/// The bits of `data` to `bit`, the rest of that byte zeros: the data
/// cut there.
pub(crate) fn cut_at(data: &[u8], bit: u64) -> Vec<u8> {
    let bytes = bit.div_ceil(8) as usize;
    let mut cut = data[..bytes].to_vec();
    if !bit.is_multiple_of(8) {
        cut[bytes - 1] &= 0xff << (8 - bit % 8);
    }
    cut
}

/// Packed rows coded as a writer that frames them would: each row on a
/// byte where `align`, an end-of-line code before each row but the first
/// where `eols`, the end-of-block pattern after the last where `eob`
/// (after a pad, where `align`), then zeros to a byte.
pub(crate) fn framed(
    packed: &[u8],
    columns: u32,
    polarity: Polarity,
    align: bool,
    eols: bool,
    eob: bool,
) -> Vec<u8> {
    let stride = (columns as usize).div_ceil(8);
    let mut writer = Writer::new();
    let mut out = Vec::new();
    let mut reference = Line::white(columns);
    let mut coding = Line::white(columns);
    let put = |writer: &mut Writer, out: &mut Vec<u8>| {
        writer.put(END_OF_LINE.bits.into(), END_OF_LINE.len.into(), out);
    };
    for (i, row) in packed.chunks(stride).enumerate() {
        if align {
            writer.pad(&mut out);
        }
        if eols && i > 0 {
            put(&mut writer, &mut out);
        }
        line::find(row, columns, polarity, &mut coding);
        encoder::two_dimensional(&reference, &coding, columns, &mut writer, &mut out);
        core::mem::swap(&mut reference, &mut coding);
    }
    if eob {
        if align {
            writer.pad(&mut out);
        }
        put(&mut writer, &mut out);
        put(&mut writer, &mut out);
    }
    writer.pad(&mut out);
    out
}

/// `words` written one after another, as an encoder would put them: the
/// bytes, and the bits put before the last pad.
fn coded(words: &[Word]) -> (Vec<u8>, u64) {
    let mut writer = Writer::new();
    let mut out = Vec::new();
    let mut bits = 0;
    for &word in words {
        match word {
            Word::Flush => writer.flush(&mut out),
            Word::Pad => {
                writer.pad(&mut out);
                bits = out.len() as u64 * 8;
            }
            word => {
                let (code, len) = bits_of(word).expect("a word of bits");
                writer.put(code, len, &mut out);
                bits += u64::from(len);
            }
        }
    }
    writer.pad(&mut out);
    (out, bits)
}

/// The widths about a word's and a four-word block's ends, and past what
/// a row's bytes can be painted in a few: PDFium's limit and one past it,
/// 2²⁰, 2³¹ and the widest a `u32` holds.
const HUGE: [u32; 8] = [
    4_093,
    65_535,
    65_536,
    70_000,
    1 << 20,
    1 << 31,
    u32::MAX - 1,
    u32::MAX,
];

/// A row's bytes past which a decode's rows are painted under a small
/// cap, [`SMALL_OUTPUT`], and read unpainted under none: so that no input
/// makes a body allocate past a few MiB.
const WIDE: usize = 4096;
const SMALL_OUTPUT: u64 = 1 << 16;

/// What the head of an input to [`decoder`] and [`differential`] draws:
/// the parameters, the caps, the coded data, and bytes to put after it.
struct Drawn {
    params: Params,
    limits: Limits,
    data: Vec<u8>,
    after: Vec<u8>,
}

impl Drawn {
    /// The first six bytes of `input` choose: the width (mostly 1 to 40,
    /// some to 300, some about a word's end, a few to `u32::MAX`), the
    /// polarity, whether the end-of-block pattern and end-of-line codes are
    /// promised, whether rows start on a byte, the row count stated or
    /// not, the caps, and what the rest is: the coded data as it comes;
    /// code words it chooses ([`words`]), written whole or cut at a bit;
    /// or rows, packed, coded by the encoder's row coder and framed as the
    /// parameters say, then whole, cut or a bit of them flipped, or with the
    /// end-of-block pattern where it isn't promised or without it where it
    /// is.
    fn of(input: &[u8]) -> Drawn {
        let mut head = [0; 6];
        let take = input.len().min(head.len());
        head[..take].copy_from_slice(&input[..take]);
        let rest = &input[take..];
        let [high, low, flags, count, caps, at] = head;
        let wide = u32::from(u16::from_be_bytes([high, low]));
        let columns = match high % 16 {
            0..=8 => 1 + wide % 40,
            9..=11 => 1 + wide % 300,
            12 | 13 => EDGES[usize::from(low) % EDGES.len()],
            14 => HUGE[usize::from(low) % HUGE.len()],
            _ => u32::MAX - u32::from(low),
        };
        let polarity = Polarity::from_black_is_1(flags & 1 == 0);
        let mut params = Params::group4(columns, polarity)
            .with_end_of_block(flags & 2 == 0)
            .with_end_of_line(flags & 4 != 0);
        if flags & 8 != 0 {
            params = params.with_align(Align::RowStart);
        }
        let stride = params.stride();
        let mut limits = match caps % 8 {
            0 => Limits::DEFAULT.with_rows(&params, u32::from(caps >> 3 & 7)),
            1 => Limits::DEFAULT.with_output(u64::from(caps >> 3)),
            2 => Limits::DEFAULT.with_working(8 * usize::from(caps >> 3 & 7)),
            3 => Limits::DEFAULT.with_working(1024),
            _ => Limits::DEFAULT,
        };
        if stride > WIDE {
            limits.output = limits.output.min(SMALL_OUTPUT);
        }
        let after = [at, low, count, caps][..1 + usize::from(at % 4)].to_vec();
        let (data, rows) = match flags >> 6 {
            0 => (rest.to_vec(), None),
            1 => (coded(&words(rest)).0, None),
            2 => {
                let (bytes, bits) = coded(&words(rest));
                (cut_at(&bytes, bits * u64::from(at) / 256), None)
            }
            _ => {
                let whole = rest.len() / stride * stride;
                let rows = u32::try_from(whole / stride).expect("rows a u32 counts");
                let align = params.align == Align::RowStart;
                // The pattern written as promised, or, for one in four, the
                // other way.
                let eob = params.end_of_block != (at % 4 == 3);
                let mut block = framed(
                    &rest[..whole],
                    columns,
                    polarity,
                    align,
                    params.end_of_line,
                    eob,
                );
                let bit = u64::from(at >> 2) * block.len() as u64 * 8 / 64;
                match at % 4 {
                    1 => block = cut_at(&block, bit),
                    2 if !block.is_empty() => block[(bit / 8) as usize] ^= 0x80 >> (bit % 8),
                    _ => {}
                }
                (block, Some(rows))
            }
        };
        params.rows = match flags >> 4 & 3 {
            0 => None,
            1 => Some(u32::from(count % 16)),
            2 => Some(u32::from(count)),
            _ => rows,
        };
        Drawn {
            params,
            limits,
            data,
            after,
        }
    }
}

/// What [`decoder`] held: how the decode ended and the faults it met, for
/// a stable test to see that its inputs reached each end and each kind.
pub struct Held {
    /// What the decode came to.
    pub decoded: Decoded,
    /// The faults it met, in order.
    pub faults: Vec<Fault>,
}

/// Decodes any bytes under any parameters and caps and holds the decoder
/// to its promises. The head chooses the parameters, the caps and what the
/// rest is ([`Drawn::of`]): coded bytes, code words, or framed rows.
///
/// Every call gives the same rows, faults and end; a decode never passes
/// its cap or a row count stated, gives whole rows with the bits past the
/// width 0, and reads no more than the data; its faults are in order and
/// within the rows given and the data, one that ended decoding the last;
/// a sink that wants no faults changes nothing and is given none; each
/// line the row decoder makes is strictly ascending and below the width,
/// its sentinels after; the work is within a few turns of its loops for
/// each bit taken; the other polarity is the complement within the width;
/// the rows before a fault that ended decoding are those the data gives
/// with that count stated; and bytes after a decode that met its data's
/// end change no row. Rows too wide to paint many of are painted under a
/// small cap, and read with none, unpainted. Panics on a broken promise.
pub fn decoder(data: &[u8]) -> Held {
    let Drawn {
        params,
        limits,
        data,
        after,
    } = Drawn::of(data);
    let got = promises(&data, &params, &Options::new(limits), &after);
    if params.stride() > WIDE {
        let unpainted = Options::new(limits.with_output(u64::MAX));
        scanned(&data, &params, &unpainted);
    }
    Held {
        decoded: got.decoded,
        faults: got.faults,
    }
}

/// What [`differential`] compared, for its stable test to count.
#[derive(Clone, Copy, Debug, Default)]
pub struct Compared {
    /// Both read the data and the rows were compared, row for row.
    pub rows: bool,
    /// Rows were compared, and the parameters had them start on a byte.
    pub aligned: bool,
    /// Rows were compared, two or more, each after an end-of-line code, the
    /// codes promised.
    pub end_of_line: bool,
    /// Rows were compared, and the end-of-block pattern ended them.
    pub pattern: bool,
    /// Rows were compared, a count stated.
    pub count: bool,
    /// Rows were compared, nothing promised and no count stated.
    pub plain: bool,
    /// Rows were compared, a run of no pixels among them.
    pub zero_run: bool,
    /// Rows were compared, a pass with nothing to pass among them.
    pub pass: bool,
    /// This crate's decode ended at an end-of-block pattern not promised,
    /// and its rows were the first of the outside decoder's.
    pub stray: bool,
    /// This crate's decode was clean and complete, its end the rows stated
    /// or the pattern, so the outside decoder had to read the data too.
    pub one_way: bool,
}

/// Decodes the data an input to [`decoder`] makes, as it makes it but
/// for two things the outside decoder can't be asked (a row of `u32::MAX`
/// columns, a count of no rows, which it takes for none stated), by this
/// crate's decoder under no cap on the rows given, a row at a time and
/// unpainted, and by `outside`, and compares their rows as their changes.
/// Where both read the data, this crate's ending at neither a fault that
/// ends decoding nor a cap, the rows are the same, row for row, faults
/// that don't end decoding among them; but where this crate's ended at an
/// end-of-block pattern not promised, after which `outside` reads on, its
/// rows are the first of `outside`'s. And where this crate's decode was
/// clean and complete, ending at the rows stated or at the pattern,
/// `outside` reads it too. The bytes each read aren't compared: `outside`
/// may read end-of-line codes after the rows that this crate leaves.
/// Panics on a difference.
pub fn differential(data: &[u8], outside: impl Fn(&[u8], &Params) -> Outside) -> Compared {
    let Drawn {
        mut params, data, ..
    } = Drawn::of(data);
    params.columns = params.columns.min(u32::MAX - 1);
    if params.rows == Some(0) {
        params.rows = None;
    }
    let what = format!("{params:?} {} bytes", data.len());
    let options = Options::new(Limits::DEFAULT.with_output(u64::MAX));
    let mut faults = Vec::new();
    let mut decoder = Decoder::with_sink(&data, &params, &options, &mut faults).unwrap();
    let mut ours = Vec::new();
    while let Some(row) = decoder.next_row() {
        let line = row.line();
        ours.push(line.with_sentinels()[..line.len()].to_vec());
    }
    let decoded = decoder.finish();
    let theirs = outside(&data, &params);

    let mut compared = Compared::default();
    let accepted = !matches!(decoded.end, End::Fault(_) | End::Cap(_));
    if let (true, Ok((rows, _))) = (accepted, &theirs) {
        let differ = (ours.iter().zip(rows)).position(|(a, b)| a != b);
        if let Some(row) = differ {
            panic!(
                "{what}: row {row}: ours {:?}, theirs {:?}",
                ours[row], rows[row]
            );
        }
        if decoded.end == End::EndOfBlock && !params.end_of_block {
            assert!(
                rows.len() >= ours.len(),
                "{what}: ours {} rows, theirs {}",
                ours.len(),
                rows.len()
            );
            compared.stray = true;
        } else {
            assert_eq!(rows.len(), ours.len(), "{what}: the rows");
            let has = |kind| faults.iter().any(|f: &Fault| f.kind == kind);
            compared = Compared {
                rows: true,
                aligned: params.align == Align::RowStart,
                end_of_line: params.end_of_line && ours.len() >= 2 && !has(FaultKind::NoEndOfLine),
                pattern: decoded.end == End::EndOfBlock,
                count: params.rows.is_some(),
                plain: params.align == Align::Unaligned
                    && !params.end_of_line
                    && !params.end_of_block
                    && params.rows.is_none(),
                zero_run: has(FaultKind::ZeroRun),
                pass: has(FaultKind::Pass),
                ..compared
            };
        }
    }
    let clean = faults.is_empty() && decoded.is_complete();
    if clean && (params.rows.is_some() || decoded.end == End::EndOfBlock) {
        assert!(
            theirs.is_ok(),
            "{what}: ours {decoded:?}, theirs {theirs:?}"
        );
        compared.one_way = true;
    }
    compared
}

/// How [`frame_rows`] codes each row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum RowCoding {
    /// Group 3's one-dimensional coding: every row coded alone, as its
    /// runs, and no tag bits (T.4, 4.1.1).
    Alone,
    /// Group 3's mixed coding (T.4, 4.2): each row's tag bit, `true` for a
    /// row coded alone and `false` for one coded against the row above, the
    /// first against a white row.
    Tagged(Vec<bool>),
    /// Group 4's: every row coded against the row above, the first against
    /// a white row, and no tag bits (T.6, 2.2).
    Above,
}

/// Where a [`Frame`]'s zero bits put coded rows on a byte.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum OnByte {
    /// Nowhere.
    Nowhere,
    /// Zeros to the byte after each row's data where anything follows it,
    /// so that what comes next, a code, a tag or a row, begins on a byte:
    /// a row, the pad, a code, a row.
    PadFirst,
    /// Zeros before each end-of-line code, after its fill, so that the
    /// code ends on a byte: a row, fill, a code, a row.
    CodeToByte,
    /// Zeros to the byte just before each row's data, after its code and
    /// tag: a row, a code, the pad, a row, which T.4 doesn't have.
    PadAfter,
}

/// How [`frame_rows`] frames a block, each part a plain value: the forms
/// T.4 has (4.1.2 to 4.1.4, 4.2.2 to 4.2.4) and forms it doesn't, as the
/// reference writer's framing has them, whose bytes a unit test holds the
/// two writers to.
#[derive(Clone, Debug)]
pub(crate) struct Frame {
    /// How each row is coded.
    pub(crate) coding: RowCoding,
    /// An end-of-line code before each row, the first among them.
    pub(crate) before: bool,
    /// An end-of-line code after each row, the last among them.
    pub(crate) after: bool,
    /// The zeros before each end-of-line code.
    pub(crate) fill: u32,
    /// The end-of-line codes after the last row and its own, and in the
    /// mixed coding each one's tag.
    pub(crate) pattern: Vec<bool>,
    /// In the mixed coding, whether the last end-of-line code after the
    /// last row has its tag.
    pub(crate) last_tag: bool,
    /// Whether the end-of-line codes after the last row but the first of
    /// them take the zeros before them that every other code takes, the
    /// fill and the layout's: where not, they follow one another with
    /// none.
    pub(crate) pattern_filled: bool,
    /// Where zero bits put rows on a byte.
    pub(crate) layout: OnByte,
}

/// Where [`frame_rows`] departs from its frame: nowhere; at an end-of-line
/// code, counted from 0 in the order written, left out or written twice;
/// at a row, whose data is words in place of its codes; or at rows, as
/// [`Lines`] says.
#[derive(Clone, Copy)]
enum Edit<'w> {
    None,
    Drop(usize),
    Double(usize),
    Swap(usize, &'w [Word]),
    Lines(Lines<'w>),
}

/// How [`frame_rows`] departs from its frame at each row, so that the
/// rows' lines, each what lies between the end-of-line codes either side
/// of it, hold bits, or a row more, but no code: row `i` by `each[i]`, as
/// [`Lines::of`] says, of no row where `each` is empty; and its bits,
/// where it's given some, those of `bits` from its `i`th byte on, one to
/// three of them, each with its low bit set, so that no eleven zeros come
/// together.
#[derive(Clone, Copy)]
struct Lines<'w> {
    each: &'w [u8],
    bits: &'w [u8],
}

/// What [`Lines`] does to a row's line.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Line3 {
    /// Nothing: the row's codes, as framed.
    Kept,
    /// Bits in place of the row's codes.
    Swapped,
    /// The row's codes, then bits: a line longer than its row.
    Longer,
    /// The row's codes, then the row again, coded alone, in the mixed
    /// coding after a tag bit of 1: two rows with no code between them.
    Twice,
}

impl Lines<'_> {
    /// What row `i`'s line is: by its byte of `each`, kept for four in
    /// eight, its codes swapped for bits for two, and followed by bits or
    /// by the row again for one each.
    fn of(&self, i: usize) -> Line3 {
        match self.each.get(i % self.each.len().max(1)).map(|&b| b % 8) {
            Some(2 | 6) => Line3::Swapped,
            Some(3) => Line3::Longer,
            Some(7) => Line3::Twice,
            _ => Line3::Kept,
        }
    }

    /// Row `i`'s bits, put.
    fn put(&self, i: usize, put: &mut Put) {
        let bits = if self.bits.is_empty() {
            &[0x55][..]
        } else {
            self.bits
        };
        for j in 0..1 + i % 3 {
            put.put(u32::from(bits[(i + j) % bits.len()] | 1), 8);
        }
    }
}

/// What [`frame_rows`] writes into: the crate's bit writer and its bytes.
struct Put {
    writer: Writer,
    out: Vec<u8>,
}

impl Put {
    fn new() -> Put {
        Put {
            writer: Writer::new(),
            out: Vec::new(),
        }
    }

    /// The bits put.
    fn at(&self) -> u64 {
        self.writer.bits_put(&self.out)
    }

    fn put(&mut self, bits: u32, len: u32) {
        self.writer.put(bits, len, &mut self.out);
    }

    fn zeros(&mut self, mut len: u64) {
        while len > 0 {
            let some = len.min(32) as u32;
            self.put(0, some);
            len -= u64::from(some);
        }
    }

    fn bit(&mut self, one: bool) {
        self.put(u32::from(one), 1);
    }

    /// Zeros to the end of the byte, if one is begun.
    fn pad(&mut self) {
        self.writer.pad(&mut self.out);
    }

    /// The bytes, the last filled with zeros.
    fn bytes(mut self) -> Vec<u8> {
        self.writer.pad(&mut self.out);
        self.out
    }
}

/// Packed rows, `columns` wide, coded and framed as `frame` says, with
/// `edit`'s departure, into `put`; the last byte not yet filled. The rows'
/// codes are the encoder's: a row coded alone is its runs from white by
/// the encoder's one-dimensional row coder, white 0 first where it starts
/// black (T.4, 4.1.1), and one coded against the row above is the
/// encoder's two-dimensional row coder. The framing is the reference
/// writer's, by its rules: before each row's data come, in this order, the
/// code after the row before it, the code before it and its tag; in the
/// mixed coding every code has a tag bit after it, the tag of the row that
/// follows it where one does at once, 1 where another code does, the
/// pattern's own for its codes, and the last after the last row one only
/// where `last_tag` says; a row with no code just before it has its tag
/// alone; and the codes after the last row but the first are filled only
/// where `pattern_filled` says. The fuzz bodies' writer, fast where the
/// reference writer is slow, and for any width.
fn frame_rows(
    packed: &[u8],
    columns: u32,
    polarity: Polarity,
    frame: &Frame,
    edit: Edit<'_>,
    put: &mut Put,
) {
    let stride = (columns as usize).div_ceil(8);
    let rows = packed.len() / stride;
    let tagged = matches!(frame.coding, RowCoding::Tagged(_));
    let alone = |i: usize| match &frame.coding {
        RowCoding::Alone => true,
        RowCoding::Tagged(tags) => tags[i],
        RowCoding::Above => false,
    };
    let mut written = 0;
    let mut code = |put: &mut Put, filled: bool| {
        let times = match edit {
            Edit::Drop(at) if at == written => 0,
            Edit::Double(at) if at == written => 2,
            _ => 1,
        };
        written += 1;
        for _ in 0..times {
            if filled {
                put.zeros(frame.fill.into());
                if frame.layout == OnByte::CodeToByte {
                    let len = u64::from(END_OF_LINE.len);
                    put.zeros((put.at() + len).next_multiple_of(8) - len - put.at());
                }
            }
            put.put(END_OF_LINE.bits.into(), END_OF_LINE.len.into());
        }
    };
    let mut above = Line::white(columns);
    let mut coding = Line::white(columns);
    for (i, row) in packed.chunks_exact(stride).enumerate() {
        let after = frame.after && i > 0;
        if after {
            code(put, true);
            if tagged {
                put.bit(frame.before || alone(i));
            }
        }
        if frame.before {
            code(put, true);
        }
        if tagged && (frame.before || !after) {
            put.bit(alone(i));
        }
        if frame.layout == OnByte::PadAfter {
            put.pad();
        }
        line::find(row, columns, polarity, &mut coding);
        let line = match edit {
            Edit::Lines(lines) => lines.of(i),
            _ => Line3::Kept,
        };
        match edit {
            Edit::Swap(at, words) if at == i => {
                for &word in words {
                    match bits_of(word) {
                        Some((bits, len)) => put.put(bits, len),
                        None if word == Word::Pad => put.pad(),
                        None => {}
                    }
                }
            }
            Edit::Lines(lines) if line == Line3::Swapped => lines.put(i, put),
            _ if alone(i) => one_dimensional(&coding, columns, &mut put.writer, &mut put.out),
            _ => encoder::two_dimensional(&above, &coding, columns, &mut put.writer, &mut put.out),
        }
        match (edit, line) {
            (Edit::Lines(lines), Line3::Longer) => lines.put(i, put),
            (Edit::Lines(_), Line3::Twice) => {
                if tagged {
                    put.bit(true);
                }
                one_dimensional(&coding, columns, &mut put.writer, &mut put.out);
            }
            _ => {}
        }
        core::mem::swap(&mut above, &mut coding);
        let more = i + 1 < rows || frame.after || !frame.pattern.is_empty();
        if frame.layout == OnByte::PadFirst && more {
            put.pad();
        }
    }
    // The codes after the last row, each with its tag.
    let own = usize::from(frame.after && rows > 0);
    let tail = own + frame.pattern.len();
    for j in 0..tail {
        let tag = j < own || frame.pattern[j - own];
        code(put, j == 0 || frame.pattern_filled);
        if tagged && (j + 1 < tail || frame.last_tag) {
            put.bit(tag);
        }
    }
}

/// [`frame_rows`] with no departure, the last byte filled with zeros.
#[cfg(test)]
pub(crate) fn group3_framed(
    packed: &[u8],
    columns: u32,
    polarity: Polarity,
    frame: &Frame,
) -> Vec<u8> {
    let mut put = Put::new();
    frame_rows(packed, columns, polarity, frame, Edit::None, &mut put);
    put.bytes()
}

/// The bit 1: `V(0)`'s code word.
const ONE: Word = Word::Mode(Mode::Vertical(0));

/// The words `data` chooses for Group 3 data, each by two bytes: half of
/// them as [`words`] chooses, and half Group 3's own, each in the mixed
/// coding with its tag: a tag bit; an end-of-line code; fill, then a code;
/// two to seven codes one after another; and a row's runs, white first,
/// that come to the width where it's 20,000 or less.
fn group3_words(data: &[u8], columns: u32, mixed: bool) -> Vec<Word> {
    let mut out = Vec::new();
    let tag = |out: &mut Vec<Word>, alone: bool| {
        if mixed {
            out.push(if alone { ONE } else { Word::Zeros(1) });
        }
    };
    for pair in data.chunks(2) {
        let (kind, which) = (pair[0], pair.get(1).copied().unwrap_or(0));
        if kind % 2 == 0 {
            out.extend(words(&[kind >> 1, which]));
            continue;
        }
        match kind >> 1 & 7 {
            0 => out.push(if which & 1 == 1 { ONE } else { Word::Zeros(1) }),
            1 => {
                out.push(Word::EndOfLine);
                tag(&mut out, which % 4 != 0);
            }
            2 => {
                let fill = u32::from(which % 64) + 1;
                out.push(Word::Zeros(fill.min(32)));
                if fill > 32 {
                    out.push(Word::Zeros(fill - 32));
                }
                out.push(Word::EndOfLine);
                tag(&mut out, true);
            }
            3 => {
                for _ in 0..2 + which % 6 {
                    out.push(Word::EndOfLine);
                    tag(&mut out, true);
                }
            }
            _ => {
                tag(&mut out, which & 0x80 == 0);
                run_words(&mut out, columns, which);
            }
        }
    }
    out
}

/// A row's runs, white first, their lengths drawn from `seed`: up to 16
/// runs, the last of them what's left of the width, where it's 20,000 or
/// less, and of 20,000 where it's more.
fn run_words(out: &mut Vec<Word>, columns: u32, seed: u8) {
    let mut lcg = u32::from(seed) << 8 | 0x5a;
    let mut left = columns.min(20_000);
    let mut white = true;
    for i in 0..16 {
        lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
        let r = lcg >> 16;
        let len = match (i, r % 4) {
            (15, _) | (_, 3) => left,
            (_, 0) => r >> 2 & 7,
            (_, 1) => r >> 2 & 63,
            _ => (r >> 2) % 300,
        }
        .min(left);
        let mut rest = len;
        while rest >= 2560 {
            out.push(Word::Run { white, run: 2560 });
            rest -= 2560;
        }
        if rest >= 64 {
            let run = (rest / 64 * 64) as u16;
            out.push(Word::Run { white, run });
        }
        out.push(Word::Run {
            white,
            run: (rest % 64) as u16,
        });
        left -= len;
        white = !white;
        if left == 0 {
            break;
        }
    }
}

/// The zeros before the ones of what [`tail`] puts after the last row:
/// none, one, and about an end-of-line code's eleven and the 32 bits a
/// code after the rows is looked for in.
const TAIL_ZEROS: [u64; 8] = [0, 1, 10, 11, 20, 31, 32, 33];

/// What follows the last row stated, put as `how` says: the bits to the
/// byte as `pad`'s low bits, or none; then zeros and a one, twice, each
/// count of zeros from [`TAIL_ZEROS`], the first one there or not. What's
/// left of the last byte is zeros, as [`Put::bytes`] fills it.
fn tail(put: &mut Put, how: u8, pad: u8) {
    let to_byte = (8 - put.at() % 8) % 8;
    if how & 1 == 1 && to_byte > 0 {
        put.put(u32::from(pad) & ((1 << to_byte) - 1), to_byte as u32);
    }
    put.zeros(TAIL_ZEROS[usize::from(how >> 1 & 7)]);
    if how & 0x10 != 0 {
        put.bit(true);
    }
    put.zeros(TAIL_ZEROS[usize::from(how >> 5)]);
    put.bit(true);
}

/// What a [`Drawn3`]'s data is, beside its parameters.
#[derive(Clone, Debug, Default)]
struct Shape {
    /// Rows framed by the writer, and how: whether it wrote end-of-line
    /// codes, and where it put rows on a byte.
    framed: Option<(bool, OnByte)>,
    /// The rows' pixels, the bits past the width 0, where the rows were
    /// framed in one of T.4's forms, whole, and the parameters and caps are
    /// those they'd be read under: the data must decode to them clean.
    page: Option<Vec<u8>>,
    /// Something follows the last row stated.
    tail: bool,
    /// Every other row starts black, so the rows below open on a row above
    /// that does.
    black: bool,
}

/// What the head of an input to [`group3`] and [`group3_differential`]
/// draws: the parameters, the caps, the coded data, bytes to put after it,
/// and what the data is; and, for the damaged-row rule, how many damaged
/// rows a decode tolerates, and rows framed for its promise of one row a
/// line.
struct Drawn3 {
    params: Params,
    limits: Limits,
    data: Vec<u8>,
    after: Vec<u8>,
    shape: Shape,
    damaged_rows: u32,
    lined: Option<Lined>,
}

/// Rows framed with an end-of-line code after each, the last too, and none
/// before the first, codes promised and no pattern, their lines departing
/// as [`Lines`] says: under the damaged-row rule, all tolerated, a row
/// each, a code between rows showing that the data's rows are lines.
struct Lined {
    params: Params,
    data: Vec<u8>,
    /// What each row's line is.
    lines: Vec<Line3>,
    /// Whether each row is coded alone.
    alone: Vec<bool>,
    /// The rows' pixels, the bits past the width 0.
    page: Vec<u8>,
}

impl Drawn3 {
    /// The first ten bytes of `input` choose: the width, as [`Drawn::of`]
    /// draws it; the coding, Group 3's one-dimensional or mixed, or for one
    /// input in eight Group 4; the polarity, whether the end-of-block
    /// pattern and end-of-line codes are promised, whether rows start on a
    /// byte, the row count stated or not, the caps; and what the rest is:
    /// the coded data as it comes; Group 3's code words and the others
    /// ([`group3_words`]), written whole or cut at a bit; or rows, packed,
    /// every other one starting black or as they come, framed by
    /// [`frame_rows`] for the parameters (three in four) or as the head
    /// chooses, then whole, cut at a bit, a bit flipped, a code left out or
    /// written twice, a row's codes swapped for words, or followed, past
    /// the last row stated, by [`tail`]'s bits. Group 4's are always the
    /// last of those.
    fn of(input: &[u8]) -> Drawn3 {
        let mut head = [0; 10];
        let take = input.len().min(head.len());
        head[..take].copy_from_slice(&input[..take]);
        let rest = &input[take..];
        let [high, low, flags, count, caps, at, form, framing, tags, fill] = head;
        let wide = u32::from(u16::from_be_bytes([high, low]));
        let columns = match high % 16 {
            0..=8 => 1 + wide % 40,
            9..=11 => 1 + wide % 300,
            12 | 13 => EDGES[usize::from(low) % EDGES.len()],
            14 => HUGE[usize::from(low) % HUGE.len()],
            _ => u32::MAX - u32::from(low),
        };
        let coding = match form % 8 {
            0 => Coding::Group4,
            1 | 3 | 5 => Coding::Group3,
            _ => Coding::Group3Mixed {
                k: u32::from(form >> 6) + 1,
            },
        };
        let polarity = Polarity::from_black_is_1(flags & 1 == 0);
        let mut params = Params::new(coding, columns, polarity)
            .with_end_of_block(flags & 2 == 0)
            .with_end_of_line(flags & 4 != 0);
        let aligned = flags & 8 != 0;
        if aligned {
            params = params.with_align(Align::RowStart);
        }
        let stride = params.stride();
        let mut limits = match caps % 8 {
            0 => Limits::DEFAULT.with_rows(&params, u32::from(caps >> 3 & 7)),
            1 => Limits::DEFAULT.with_output(u64::from(caps >> 3)),
            2 => Limits::DEFAULT.with_working(8 * usize::from(caps >> 3 & 7)),
            3 => Limits::DEFAULT.with_working(1024),
            _ => Limits::DEFAULT,
        };
        if stride > WIDE {
            limits.output = limits.output.min(SMALL_OUTPUT);
        }
        let after = [at, low, count, caps][..1 + usize::from(at % 4)].to_vec();
        let mixed = matches!(coding, Coding::Group3Mixed { .. });
        let mut drawn = Shape::default();
        let mut lined = None;
        let arm = match coding {
            Coding::Group4 => 3,
            _ => flags >> 6,
        };
        let (data, rows) = match arm {
            0 => (rest.to_vec(), None),
            1 => (coded(&group3_words(rest, columns, mixed)).0, None),
            2 => {
                let (bytes, bits) = coded(&group3_words(rest, columns, mixed));
                (cut_at(&bytes, bits * u64::from(at) / 256), None)
            }
            _ => {
                let whole = rest.len() / stride * stride;
                let rows = whole / stride;
                let mut packed = rest[..whole].to_vec();
                drawn.black = form & 8 != 0;
                if drawn.black {
                    for row in packed.chunks_exact_mut(stride).step_by(2) {
                        match polarity {
                            Polarity::BlackIs1 => row[0] |= 0x80,
                            Polarity::WhiteIs1 => row[0] &= 0x7f,
                        }
                    }
                }
                // Each row's tag: by a cadence, or row by row, the first
                // coded alone or as it comes.
                let mut lcg = u32::from(tags) | 0x100;
                let mut draw = |i: usize| {
                    lcg = lcg.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                    match tags % 4 {
                        0 => i.is_multiple_of(1 + usize::from(tags >> 2 & 3)),
                        1 => i == 0 || lcg >> 16 & 1 == 1,
                        2 => lcg >> 16 & 3 != 0,
                        _ => i.is_multiple_of(2),
                    }
                };
                let row_coding = match coding {
                    Coding::Group4 => RowCoding::Above,
                    Coding::Group3 => RowCoding::Alone,
                    Coding::Group3Mixed { .. } => {
                        RowCoding::Tagged((0..rows).map(&mut draw).collect())
                    }
                };
                let fill = match fill % 8 {
                    0..=3 => 0,
                    4 | 5 => u32::from(fill >> 3) % 14,
                    6 => 20,
                    _ => 21 + u32::from(fill >> 3),
                };
                if coding != Coding::Group4 && rows > 0 && stride <= WIDE {
                    lined = Some(Lined::of(
                        &packed,
                        &params,
                        &row_coding,
                        fill,
                        Lines {
                            each: &rest[..rest.len().min(24)],
                            bits: rest,
                        },
                        at & 0x40 != 0,
                    ));
                }
                let six = if coding == Coding::Group4 { 2 } else { 6 };
                let edit = if coding == Coding::Group4 { 7 } else { at % 8 };
                let codes = params.end_of_line;
                let mut frame = if framing % 4 != 0 {
                    // Framed as the parameters say. With a code after each
                    // row, the last row's own is the pattern's first.
                    let after = codes && framing & 4 != 0;
                    Frame {
                        coding: row_coding,
                        before: codes && !after,
                        after,
                        fill,
                        pattern: if params.end_of_block {
                            vec![true; six - usize::from(after && six == 6)]
                        } else {
                            Vec::new()
                        },
                        last_tag: framing & 8 != 0,
                        pattern_filled: true,
                        layout: match (aligned, codes && framing & 16 != 0) {
                            (_, true) => OnByte::CodeToByte,
                            (false, false) => OnByte::Nowhere,
                            (true, false) => OnByte::PadFirst,
                        },
                    }
                } else {
                    // Framed as the head chooses.
                    let mut pattern = match framing >> 6 {
                        0 => Vec::new(),
                        1 => vec![true; six],
                        _ => vec![true; 1 + usize::from(count % 7)],
                    };
                    if framing >> 6 == 3 {
                        let at = usize::from(count >> 3) % pattern.len();
                        pattern[at] = false;
                    }
                    Frame {
                        coding: row_coding,
                        before: framing & 4 != 0,
                        after: framing & 8 != 0,
                        fill,
                        pattern,
                        last_tag: count & 1 != 0,
                        pattern_filled: true,
                        layout: [
                            OnByte::Nowhere,
                            OnByte::PadFirst,
                            OnByte::CodeToByte,
                            OnByte::PadAfter,
                        ][usize::from(framing >> 4 & 3)],
                    }
                };
                if edit == 7 {
                    // Nothing after the last row but the tail: a code
                    // before each row in place of one after.
                    frame.before |= frame.after;
                    frame.after = false;
                    frame.pattern.clear();
                }
                let swapped = group3_words(&rest[..rest.len().min(8)], columns, mixed);
                let which = usize::from(at >> 3);
                let mut put = Put::new();
                let edited = match edit {
                    4 => Edit::Drop(which % 8),
                    5 => Edit::Double(which % 8),
                    6 => Edit::Swap(which % rows.max(1), &swapped),
                    _ => Edit::None,
                };
                frame_rows(&packed, columns, polarity, &frame, edited, &mut put);
                if edit == 7 {
                    tail(&mut put, count, caps);
                    drawn.tail = true;
                }
                let mut block = put.bytes();
                let bit = which as u64 * block.len() as u64 * 8 / 32;
                match edit {
                    2 => block = cut_at(&block, bit),
                    3 if !block.is_empty() => block[(bit / 8) as usize] ^= 0x80 >> (bit % 8),
                    _ => {}
                }
                let has = frame.before || frame.after;
                drawn.framed = Some((has, frame.layout));
                // Whether the block is one of T.4's forms whole, read as it
                // was framed for: so that it decodes to the rows clean.
                let opens = frame.before && rows > 0;
                let read_as_coded = params.end_of_line || opens;
                let layout_read = match frame.layout {
                    OnByte::Nowhere => !aligned || read_as_coded,
                    OnByte::PadFirst => aligned || has,
                    OnByte::CodeToByte => has && (!aligned || read_as_coded),
                    OnByte::PadAfter => false,
                };
                let rows_read = match flags >> 4 & 3 {
                    0 => true,
                    3 => frame.fill <= 13,
                    _ => false,
                };
                let own = usize::from(frame.after && rows > 0);
                let return_to_control = frame.pattern.len() + own == 6;
                let t4 = matches!(edit, 0 | 1)
                    && coding != Coding::Group4
                    && !(frame.before && frame.after)
                    && (!frame.after || frame.before || params.end_of_line)
                    && (!params.end_of_line || has)
                    && (frame.pattern.is_empty()
                        || return_to_control && frame.pattern.iter().all(|&tag| tag))
                    && frame.pattern.is_empty() != params.end_of_block
                    && layout_read
                    && rows_read
                    && caps % 8 >= 4
                    && match &frame.coding {
                        RowCoding::Tagged(tags) => tags.first() != Some(&false),
                        _ => true,
                    };
                if t4 {
                    let pad = (8 - columns % 8) % 8;
                    let inside = !(((1u16 << pad) - 1) as u8);
                    let mut cleared = packed.clone();
                    for row in cleared.chunks_exact_mut(stride) {
                        row[stride - 1] &= inside;
                    }
                    drawn.page = Some(cleared);
                }
                let rows = u32::try_from(rows).expect("rows a u32 counts");
                (block, Some(rows))
            }
        };
        params.rows = match (drawn.tail, flags >> 4 & 3) {
            (true, _) | (_, 3) => rows,
            (_, 0) => None,
            (_, 1) => Some(u32::from(count % 16)),
            _ => Some(u32::from(count)),
        };
        // The rows a decode tolerates beside none, which every Group 3
        // input is read with too: drawn from the whole input, so that
        // nothing above is drawn otherwise.
        let sum = input.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
        let damaged_rows = match sum % 4 {
            0 => 1,
            1 => 2 + u32::from(sum >> 2) % 4,
            _ => u32::MAX,
        };
        Drawn3 {
            params,
            limits,
            data,
            after,
            shape: drawn,
            damaged_rows,
            lined,
        }
    }
}

impl Lined {
    /// `packed` rows framed for one row a line under `params`' width,
    /// coding and polarity, each coded as `coding` says, `fill` zeros before
    /// each code, their lines departing as `lines` says, the rows stated
    /// where `stated`.
    fn of(
        packed: &[u8],
        params: &Params,
        coding: &RowCoding,
        fill: u32,
        lines: Lines<'_>,
        stated: bool,
    ) -> Lined {
        let stride = params.stride();
        let rows = packed.len() / stride;
        let frame = Frame {
            coding: coding.clone(),
            before: false,
            after: true,
            fill,
            pattern: Vec::new(),
            last_tag: true,
            pattern_filled: true,
            layout: OnByte::Nowhere,
        };
        let mut put = Put::new();
        frame_rows(
            packed,
            params.columns,
            params.polarity,
            &frame,
            Edit::Lines(lines),
            &mut put,
        );
        let mut framed_for = Params::new(params.coding, params.columns, params.polarity)
            .with_end_of_line(true)
            .with_end_of_block(false);
        if stated {
            framed_for = framed_for.with_rows(u32::try_from(rows).expect("rows a u32 counts"));
        }
        let pad = (8 - params.columns % 8) % 8;
        let inside = !(((1u16 << pad) - 1) as u8);
        let mut page = packed.to_vec();
        for row in page.chunks_exact_mut(stride) {
            row[stride - 1] &= inside;
        }
        Lined {
            params: framed_for,
            data: put.bytes(),
            lines: (0..rows).map(|i| lines.of(i)).collect(),
            alone: (0..rows)
                .map(|i| match coding {
                    RowCoding::Tagged(tags) => tags[i],
                    _ => true,
                })
                .collect(),
            page,
        }
    }
}

/// Whether `data` opens with an end-of-line code: eleven zeros or more,
/// then a one.
fn opens_with_a_code(data: &[u8]) -> bool {
    let first = data.iter().position(|&byte| byte != 0);
    first.is_some_and(|at| at * 8 + data[at].leading_zeros() as usize >= 11)
}

/// What [`group3`] held: the coding its input drew, how the decode ended
/// and the faults it met, for a stable test to see that its inputs reached
/// each end and each kind in each coding; and what the damaged-row rule
/// did, where it applied.
pub struct HeldGroup3 {
    /// The coding the input drew.
    pub coding: Coding,
    /// What the decode came to.
    pub decoded: Decoded,
    /// The faults it met, in order.
    pub faults: Vec<Fault>,
    /// The input was rows framed in one of T.4's forms, whole, and read as
    /// they were framed for, and they decoded to the rows clean.
    pub page: bool,
    /// The input was rows framed, then bits after the last row stated.
    pub tail: bool,
    /// What the decode with damaged rows tolerated came to, where the rule
    /// applied: Group 3, codes promised.
    pub tolerated: Option<Tolerated>,
    /// Rows framed for one row a line, read with every damaged row
    /// tolerated: a row for each line, but one that ends the data.
    pub lines: Option<LinesHeld>,
}

/// What the damaged-row rule did to a decode, for [`group3`]'s stable test.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tolerated {
    /// Rows replaced by the row before them.
    pub by_row_before: u32,
    /// Rows replaced by a white row.
    pub by_white: u32,
    /// The decode ended at damage past the count.
    pub stopped: bool,
    /// The decode ended at damage with the count not used up: no
    /// end-of-line code followed it.
    pub unfound: bool,
}

/// What one row a line held, for [`group3`]'s stable test.
#[derive(Clone, Copy, Debug, Default)]
pub struct LinesHeld {
    /// The lines.
    pub lines: u32,
    /// Lines kept and coded alone, each its page row.
    pub kept: u32,
    /// Lines that held bits in place of their rows' codes, replaced.
    pub swapped: u32,
    /// Lines longer than their rows, replaced.
    pub longer: u32,
    /// First lines whose row stood with a row more after it.
    pub first: u32,
}

/// Decodes Group 3 data of any kind under any parameters and caps, and
/// holds the decoder to its promises, as [`decoder`] does for Group 4. The
/// head chooses the parameters, the caps and what the rest is
/// ([`Drawn3::of`]): coded bytes, Group 3's code words, or rows the fuzz
/// bodies' writer frames in T.4's forms and others, whole or damaged, or
/// with bits of any kind after the last row stated; and one input in eight
/// is Group 4's rows with those bits after them.
///
/// Every promise [`decoder`] holds, bytes after the data's end moving no
/// more than how far a Group 3 decode read; and rows framed in one of
/// T.4's forms, whole and read as they were framed for, decode to their
/// pixels with no fault, complete, every byte read.
///
/// And the damaged-row rule's, the data read again with some damaged rows
/// tolerated, as many as the whole input draws: where the rule applies,
/// every promise of any decode, no more rows replaced than tolerated, and
/// the rows before the first replacement, and their faults, those the data
/// gives with none tolerated, the whole decode the same where none is
/// replaced; where it doesn't, the decode with none. And on rows framed
/// with an end-of-line code after each, their lines then holding bits that
/// are no code in place of their rows' codes or after them, or the row
/// again, every damaged row tolerated: a row a line, a code between rows
/// showing that the data's rows are lines; every line kept that's coded
/// alone its row of the page; every line after the first longer than such
/// a row replaced; and the first line, where it's longer, replaced, or
/// its row and a row more. Panics on a broken promise.
pub fn group3(data: &[u8]) -> HeldGroup3 {
    let Drawn3 {
        params,
        limits,
        data,
        after,
        shape,
        damaged_rows,
        lined,
    } = Drawn3::of(data);
    let got = promises(&data, &params, &Options::new(limits), &after);
    if params.stride() > WIDE {
        let unpainted = Options::new(limits.with_output(u64::MAX));
        scanned(&data, &params, &unpainted);
    }
    if let Some(page) = &shape.page {
        let what = format!("{params:?} {data:02x?}, framed {:?}", shape.framed);
        assert_eq!(got.faults, [], "{what}: a page framed as T.4 has it");
        assert!(got.decoded.is_complete(), "{what}: {:?}", got.decoded);
        assert_eq!(got.decoded.read, data.len(), "{what}: the bytes read");
        assert!(got.pixels == *page, "{what}: the rows");
    }

    // Strict TIFF Compression 2 framing (`Reading::Tiff` on `Coding::Group3`,
    // `!end_of_line`, `Align::RowStart`): never emits `Fill` and never
    // consumes an RTC (`End::EndOfBlock`).
    if params.coding == Coding::Group3 && !params.end_of_line && params.align == Align::RowStart {
        let tiff_opts = Options::new(limits).with_reading(Reading::Tiff);
        let tiff = promises(&data, &params, &tiff_opts, &after);
        assert!(
            !tiff.faults.iter().any(|f| f.kind == FaultKind::Fill),
            "{params:?}: Reading::Tiff emitted Fill in Compression 2"
        );
        assert_ne!(
            tiff.decoded.end,
            End::EndOfBlock,
            "{params:?}: Reading::Tiff recognized RTC in Compression 2"
        );
    }

    // The damaged-row rule.
    let what = format!("{params:?} {data:02x?}, {damaged_rows} tolerated");
    let options = Options::new(limits).with_damaged_rows(damaged_rows);
    let applies = params.coding != Coding::Group4 && params.end_of_line;
    let tolerated = if applies {
        let tolerant = promises(&data, &params, &options, &after);
        if params.stride() > WIDE {
            let unpainted =
                Options::new(limits.with_output(u64::MAX)).with_damaged_rows(damaged_rows);
            scanned(&data, &params, &unpainted);
        }
        // Also exercise `DamagedRowPolicy` (all 4 `Replacement` variants and
        // both `DamagedRowScope` modes, under `Reading::Strict` and
        // `Reading::Tiff`).
        let pick = data.iter().fold(0u8, |acc, &b| acc.wrapping_add(b));
        let replacement = [
            Replacement::PreviousIfSoundElseWhite,
            Replacement::RepeatPrevious,
            Replacement::White,
            Replacement::KeepPartial,
        ][usize::from(pick % 4)];
        let scope = if pick & 4 != 0 {
            DamagedRowScope::Consecutive
        } else {
            DamagedRowScope::Total
        };
        let reading = if pick & 8 != 0 {
            Reading::Tiff
        } else {
            Reading::Strict
        };
        let policy = DamagedRowPolicy::new(replacement, scope);
        let alt_opts = Options::new(limits)
            .with_reading(reading)
            .with_damaged_rows(damaged_rows)
            .with_damaged_row_policy(policy);
        let alt = promises(&data, &params, &alt_opts, &after);
        check_policy(&params, &got, &alt, damaged_rows, policy, &what);
        Some(tolerated(&params, &got, &tolerant, damaged_rows, &what))
    } else {
        let once = once(&data, &params, &options);
        assert_eq!(
            once.decoded, got.decoded,
            "{what}: where the rule doesn't apply"
        );
        assert_eq!(
            once.faults, got.faults,
            "{what}: where the rule doesn't apply"
        );
        assert!(
            once.pixels == got.pixels,
            "{what}: where the rule doesn't apply"
        );
        None
    };
    HeldGroup3 {
        coding: params.coding,
        decoded: got.decoded,
        faults: got.faults,
        page: shape.page.is_some(),
        tail: shape.tail,
        tolerated,
        lines: lined.as_ref().map(one_row_a_line),
    }
}

/// What the damaged-row rule promises of `tolerant`, a decode with `count`
/// damaged rows tolerated, beside `none`, the same with none: no more rows
/// replaced than that; the rows before the first replacement, and their
/// faults, the same as with none, that decode ending at the first damaged
/// row or reading a line longer than a row as a row; and, where no row was
/// replaced, the same decode. What it did.
fn tolerated(params: &Params, none: &Read, tolerant: &Read, count: u32, what: &str) -> Tolerated {
    let decoded = tolerant.decoded;
    assert!(decoded.replaced <= count, "{what}: {decoded:?}");
    let replaced: Vec<u32> = (tolerant.faults.iter())
        .filter(|f| f.kind == FaultKind::Replaced)
        .map(|f| f.row)
        .collect();
    match replaced.first() {
        None => {
            assert_eq!(decoded, none.decoded, "{what}: none replaced");
            assert_eq!(tolerant.faults, none.faults, "{what}: none replaced");
            assert!(tolerant.pixels == none.pixels, "{what}: none replaced");
        }
        Some(&first) => {
            let before = first as usize * params.stride();
            assert!(none.pixels.len() >= before, "{what}: {:?}", none.decoded);
            assert!(
                tolerant.pixels[..before] == none.pixels[..before],
                "{what}: the rows before the first replacement"
            );
            let faults = |read: &Read| -> Vec<Fault> {
                (read.faults.iter())
                    .filter(|f| f.row < first)
                    .copied()
                    .collect()
            };
            assert_eq!(faults(tolerant), faults(none), "{what}: the faults before");
        }
    }
    let ended_at_damage = matches!(decoded.end, End::Fault(_));
    Tolerated {
        by_row_before: (replaced.iter())
            .filter(|&&row| row > 0 && !replaced.contains(&(row - 1)))
            .count() as u32,
        by_white: (replaced.iter())
            .filter(|&&row| row == 0 || replaced.contains(&(row - 1)))
            .count() as u32,
        stopped: ended_at_damage && decoded.replaced == count,
        unfound: ended_at_damage && decoded.replaced < count,
    }
}

/// Checks `DamagedRowPolicy` invariants on `alt` against `none` (0 tolerated).
fn check_policy(
    params: &Params,
    none: &Read,
    alt: &Read,
    count: u32,
    policy: DamagedRowPolicy,
    what: &str,
) {
    let decoded = alt.decoded;
    match policy.scope {
        DamagedRowScope::Total => assert!(decoded.replaced <= count, "{what} {policy:?}"),
        DamagedRowScope::Consecutive => {
            assert!(
                decoded.max_consecutive_replaced <= count,
                "{what} {policy:?}"
            );
        }
    }
    let replaced: Vec<u32> = alt
        .faults
        .iter()
        .filter(|f| f.kind == FaultKind::Replaced)
        .map(|f| f.row)
        .collect();
    match replaced.first() {
        None => {
            assert_eq!(decoded, none.decoded, "{what} {policy:?}: none replaced");
            assert_eq!(alt.faults, none.faults, "{what} {policy:?}: none replaced");
            assert!(
                alt.pixels == none.pixels,
                "{what} {policy:?}: none replaced"
            );
        }
        Some(&first) => {
            let stride = params.stride();
            let before = first as usize * stride;
            assert!(none.pixels.len() >= before, "{what} {policy:?}");
            assert!(
                alt.pixels[..before] == none.pixels[..before],
                "{what} {policy:?}: rows before first replacement"
            );
            // Verify pixel invariants for `White` and `RepeatPrevious`.
            let pad = (8 - params.columns % 8) % 8;
            let inside = !(((1u16 << pad) - 1) as u8);
            let mut white = vec![
                match params.polarity {
                    Polarity::BlackIs1 => 0x00,
                    Polarity::WhiteIs1 => 0xff,
                };
                stride
            ];
            white[stride - 1] &= inside;
            let mut last_sound = white.as_slice();
            for row in 0..decoded.rows {
                let slice = &alt.pixels[row as usize * stride..(row as usize + 1) * stride];
                if replaced.contains(&row) {
                    match policy.replacement {
                        Replacement::White => {
                            assert_eq!(slice, white.as_slice(), "{what} {policy:?} row {row}");
                        }
                        Replacement::RepeatPrevious => {
                            assert_eq!(slice, last_sound, "{what} {policy:?} row {row}");
                        }
                        Replacement::PreviousIfSoundElseWhite => {
                            let expected = if row > 0 && !replaced.contains(&(row - 1)) {
                                last_sound
                            } else {
                                white.as_slice()
                            };
                            assert_eq!(slice, expected, "{what} {policy:?} row {row}");
                        }
                        Replacement::KeepPartial => {}
                    }
                } else {
                    last_sound = slice;
                }
            }
        }
    }
}

/// [`Lined`]'s rows read with every damaged row tolerated, held to every
/// promise of any decode and to one row a line: a code that row data
/// follows shows that the data's rows are lines, so every line but one
/// that ends the data is a row. So: a row for each line and one more for
/// each row said to have no code before it ([`FaultKind::NoEndOfLine`]),
/// which only the first line has; or, with the rows stated, as many rows
/// as lines. Every line kept that's coded alone is its row of the page,
/// alone in its line and not replaced. Every line after the first that's
/// longer than its row coded alone, by bits or by the row again, is
/// replaced, but the last row stated, which is never looked past; and the
/// first line, where it's longer than such a row, is replaced, or is that
/// row and a row more: the row again only where the rows stated or the
/// data end after it. (A line of bits in place of its row's codes can
/// read as a row whole at the width, and a row coded against a
/// replacement as anything.) What it held.
fn one_row_a_line(lined: &Lined) -> LinesHeld {
    let what = format!("{:?} {:02x?}, one row a line", lined.params, lined.data);
    let options = Options::DEFAULT.with_damaged_rows(u32::MAX);
    let got = promises(&lined.data, &lined.params, &options, &[0x00, 0x01]);
    let lines = lined.lines.len();
    let rows = got.decoded.rows as usize;
    let of_kind = |kind: FaultKind| -> Vec<usize> {
        (got.faults.iter())
            .filter(|f| f.kind == kind)
            .map(|f| f.row as usize)
            .collect()
    };
    // The rows given with no code before them: none is a line's first.
    let stood = of_kind(FaultKind::NoEndOfLine);
    let replaced = of_kind(FaultKind::Replaced);
    let stated = lined.params.rows.is_some();
    let want = if stated { lines } else { lines + stood.len() };
    assert_eq!(rows, want, "{what}: {:?}", got.decoded);
    let firsts: Vec<usize> = (0..rows).filter(|row| !stood.contains(row)).collect();
    let stride = lined.params.stride();
    let mut held = LinesHeld {
        lines: lines as u32,
        ..LinesHeld::default()
    };
    // With the rows stated, the lines past them aren't read.
    for (i, (&line, &at)) in lined.lines.iter().zip(&firsts).enumerate() {
        let page = &lined.page[i * stride..(i + 1) * stride];
        let given = |row: usize| &got.pixels[row * stride..(row + 1) * stride];
        let is_replaced = replaced.contains(&at);
        // Whether the line gave a row after its first.
        let more = stood.contains(&(at + 1));
        assert!(
            i == 0 || !more,
            "{what}: line {i}, a row with no code before it"
        );
        let last = lined.params.rows == Some(at as u32 + 1);
        match line {
            Line3::Kept if lined.alone[i] => {
                assert!(!is_replaced && !more, "{what}: line {i} kept");
                assert!(given(at) == page, "{what}: line {i} kept");
                held.kept += 1;
            }
            Line3::Swapped => held.swapped += u32::from(is_replaced),
            Line3::Longer | Line3::Twice if lined.alone[i] && i == 0 => {
                assert!(
                    is_replaced || more || last,
                    "{what}: the first line, one row"
                );
                if !is_replaced {
                    assert!(given(at) == page, "{what}: the first line's row");
                }
                if more && line == Line3::Twice {
                    // No line's end follows: the rows stated end, or the
                    // data does.
                    assert!(stated || lines == 1, "{what}: the row twice, both rows");
                    assert!(!replaced.contains(&(at + 1)), "{what}: the row again");
                    assert!(given(at + 1) == page, "{what}: the row again");
                }
                held.longer += u32::from(is_replaced);
                held.first += u32::from(more);
            }
            Line3::Longer | Line3::Twice if lined.alone[i] => {
                assert!(is_replaced || last, "{what}: line {i} longer, not replaced");
                held.longer += u32::from(is_replaced);
            }
            Line3::Kept | Line3::Longer | Line3::Twice => {}
        }
    }
    held
}

/// What [`group3_differential`] compared, for its stable test to count.
#[derive(Clone, Copy, Debug, Default)]
pub struct ComparedGroup3 {
    /// Both read the data and the rows were compared, row for row.
    pub rows: bool,
    /// Rows were compared, of the one-dimensional coding.
    pub one_dimensional: bool,
    /// Rows were compared, of the mixed coding.
    pub mixed: bool,
    /// Rows were compared, of Group 4, with bits after the last row stated.
    pub group4: bool,
    /// Rows were compared, framed one after another with nothing between.
    pub bare: bool,
    /// Rows were compared, framed with end-of-line codes, rows nowhere on a
    /// byte.
    pub codes: bool,
    /// Rows were compared, framed with each end-of-line code ending on a
    /// byte.
    pub code_to_byte: bool,
    /// Rows were compared, framed with end-of-line codes, each row padded
    /// to a byte after its data.
    pub pad_first: bool,
    /// Rows were compared, framed on a byte each with no end-of-line code:
    /// TIFF's compression 2.
    pub on_a_byte: bool,
    /// Rows were compared, and the end-of-block pattern ended them.
    pub pattern: bool,
    /// Rows were compared, and bits followed the last row stated.
    pub tail: bool,
    /// Rows were compared, some opening on a row above that starts black.
    pub black: bool,
    /// This crate's decode ended at an end-of-block pattern not promised,
    /// and its rows were the first of the outside decoder's.
    pub stray: bool,
    /// This crate's decode gave no row, where the outside decoder reads a
    /// row at the data's start before it looks for an end: not compared.
    pub no_row: bool,
    /// The data opens with an end-of-line code where none is promised and
    /// a later row has none before it, which the outside decoder, strict,
    /// refuses and this crate reads: not held one way.
    pub unpromised: bool,
    /// This crate's decode was complete with no fault, or with runs of no
    /// pixels and passes with nothing to pass alone, ending at the rows
    /// stated or at the pattern, so the outside decoder had to read the
    /// data too.
    pub one_way: bool,
    /// That, with a run of no pixels or a pass with nothing to pass among
    /// this crate's faults.
    pub one_way_faults: bool,
}

/// Decodes the data an input to [`group3`] makes, as it makes it but for
/// what the outside decoder can't be asked (a row of `u32::MAX` columns, a
/// count of no rows, which it takes for none stated), by this crate's
/// decoder under no cap on the rows given, a row at a time and unpainted,
/// and by `outside`, and compares their rows as their changes, as
/// [`differential`] does for Group 4. Where both read the data, this
/// crate's ending at neither a fault that ends decoding nor a cap, the
/// rows are the same, row for row; but where this crate's ended at an
/// end-of-block pattern not promised, after which `outside` reads on, its
/// rows are the first of `outside`'s; and where it gave no row, `outside`
/// reading a row first whatever the data, nothing is compared. And where
/// this crate's decode was complete, with no fault but runs of no pixels
/// and passes with nothing to pass, ending at the rows stated or at the
/// pattern, `outside` reads it too, but where the data opens with an
/// end-of-line code none is promised and a later row has none before it,
/// which this crate reads and `outside`, strict, doesn't: that is found by
/// reading the data again with the codes promised, which says
/// [`FaultKind::NoEndOfLine`] of such a row. The bytes each read aren't
/// compared: `outside` reads every end-of-line code after the rows. Panics
/// on a difference.
pub fn group3_differential(
    data: &[u8],
    outside: impl Fn(&[u8], &Params) -> Outside,
) -> ComparedGroup3 {
    let Drawn3 {
        mut params,
        data,
        shape,
        ..
    } = Drawn3::of(data);
    params.columns = params.columns.min(u32::MAX - 1);
    if params.rows == Some(0) {
        params.rows = None;
    }
    let what = format!("{params:?} {} bytes, framed {:?}", data.len(), shape.framed);
    let options = Options::new(Limits::DEFAULT.with_output(u64::MAX));
    let mut faults = Vec::new();
    let mut decoder = Decoder::with_sink(&data, &params, &options, &mut faults).unwrap();
    let mut ours = Vec::new();
    while let Some(row) = decoder.next_row() {
        let line = row.line();
        ours.push(line.with_sentinels()[..line.len()].to_vec());
    }
    let decoded = decoder.finish();
    let theirs = outside(&data, &params);

    let mut compared = ComparedGroup3::default();
    let group3 = params.coding != Coding::Group4;
    let accepted = !matches!(decoded.end, End::Fault(_) | End::Cap(_));
    let no_row = group3 && ours.is_empty();
    compared.no_row = no_row && accepted;
    if let (true, false, Ok((rows, _))) = (accepted, no_row, &theirs) {
        let differ = (ours.iter().zip(rows)).position(|(a, b)| a != b);
        if let Some(row) = differ {
            panic!(
                "{what}: row {row}: ours {:?}, theirs {:?}",
                ours[row], rows[row]
            );
        }
        if decoded.end == End::EndOfBlock && !params.end_of_block {
            assert!(
                rows.len() >= ours.len(),
                "{what}: ours {} rows, theirs {}",
                ours.len(),
                rows.len()
            );
            compared.stray = true;
        } else {
            assert_eq!(rows.len(), ours.len(), "{what}: the rows");
            let (codes, layout) = shape.framed.unwrap_or((false, OnByte::Nowhere));
            let framed = group3 && shape.framed.is_some();
            compared = ComparedGroup3 {
                rows: true,
                one_dimensional: params.coding == Coding::Group3,
                mixed: matches!(params.coding, Coding::Group3Mixed { .. }),
                group4: !group3,
                bare: framed && !codes && layout == OnByte::Nowhere,
                codes: framed && codes && layout == OnByte::Nowhere,
                code_to_byte: framed && codes && layout == OnByte::CodeToByte,
                pad_first: framed && codes && layout == OnByte::PadFirst,
                on_a_byte: framed && !codes && layout == OnByte::PadFirst,
                pattern: decoded.end == End::EndOfBlock,
                tail: shape.tail,
                black: shape.black,
                ..compared
            };
        }
    }
    let lawful = |f: &Fault| matches!(f.kind, FaultKind::Pass | FaultKind::ZeroRun);
    let clean = faults.iter().all(lawful) && decoded.is_complete();
    if clean && !no_row && (params.rows.is_some() || decoded.end == End::EndOfBlock) {
        // Data that opens with a code, unpromised, read again with codes
        // promised: a row with no code before it is said.
        let unpromised = group3 && !params.end_of_line && opens_with_a_code(&data) && {
            let mut again = Vec::new();
            let promised = params.with_end_of_line(true);
            let _ = scan_with(&data, &promised, &options, &mut again).unwrap();
            again.iter().any(|f| f.kind == FaultKind::NoEndOfLine)
        };
        if unpromised {
            compared.unpromised = true;
        } else {
            assert!(
                theirs.is_ok(),
                "{what}: ours {decoded:?} {faults:?}, theirs {theirs:?}"
            );
            compared.one_way = true;
            compared.one_way_faults = !faults.is_empty();
        }
    }
    compared
}

/// The most turns of the decoder's loops under PDFium's reading for each
/// row it reads, beside [`STEPS_A_BIT`] for each bit it takes: the row's
/// own; one of the row decoder that takes no bit, where the data ended at
/// the code before or bits an extension's prefix took blind passed it; one
/// of a run's lookup that takes none there; one of the cursor, in the row
/// after it, over the change a row's early end put with no bit of its own,
/// closing a black run at a0; and one more for each of the three looks at
/// zeros a row can make (before it, after it, and through the next one bit
/// in a row coded alone), whose last turn can take fewer than 32 bits.
const STEPS_A_ROW_PDFIUM: u64 = 7;

/// The most pixels, rows asked times columns, a fuzz body asks the slow
/// reader for, which holds a row a `bool` a pixel: 64 rows at 65,535
/// columns.
const SLOW_PIXELS: u64 = 1 << 22;

/// What `data` decodes to under `params` and `options`, which take PDFium's
/// reading, every call held to one answer, as [`every_call`] holds the
/// strict reading's, and what any decode under it promises. Every call
/// gives the same rows, faults and end: `decode_into_with` after a byte
/// already there, `decode_into`, a sink that wants none (given none),
/// `scan`, `scan_with` and a sink of the first fault, and a `Decoder` by
/// hand, each row painted over ones and appended, each line a row, no row a
/// replacement, its bits read after each row never less than before nor
/// past the data's, its work within [`STEPS_A_BIT`] turns a bit and
/// [`STEPS_A_ROW_PDFIUM`] a row, its sink given back, and one finished at
/// its last row, with no call after it, the whole decode where the rows
/// stated ended it and else unfinished; and `decode` the rows,
/// or an error that holds every row given. A decode gives whole rows within
/// the output cap and the count, which is stated, the bits past the width
/// 0, reads no more than the data, replaces nothing and ends at the rows
/// stated, the data's end or a cap, complete at the rows stated alone; its
/// faults are in order, each in a row below the count and no further than
/// the row given next, at a bit within the data, and fewer rows than stated
/// are said, last, where the data ran out, and only there. The decode, and
/// the bits the decoder read.
fn pdfium_calls(data: &[u8], params: &Params, options: &Options) -> (Read, u64) {
    let what = format!("{params:?} {options:?} {} bytes", data.len());
    let mut out = vec![0xa5];
    let mut faults = Vec::new();
    let decoded = decode_into_with(data, params, options, &mut out, &mut faults).unwrap();
    assert_eq!(out[0], 0xa5, "{what}: a byte already there");
    let pixels = out.split_off(1);

    let mut quiet = Vec::new();
    let got = decode_into(data, params, options, &mut quiet);
    assert_eq!(got, Ok(decoded), "{what}: decode_into");
    assert!(quiet == pixels, "{what}: decode_into's rows");
    let mut unwanted = Unwanted::default();
    let mut again = Vec::new();
    let got = decode_into_with(data, params, options, &mut again, &mut unwanted);
    assert_eq!(got, Ok(decoded), "{what}: a sink that wants none");
    assert!(again == pixels, "{what}: a sink that wants none");
    assert_eq!(
        unwanted.0,
        [],
        "{what}: faults given to a sink that wants none"
    );
    assert_eq!(scan(data, params, options), Ok(decoded), "{what}: scan");
    let mut scanned = Vec::new();
    let got = scan_with(data, params, options, &mut scanned);
    assert_eq!(got, Ok(decoded), "{what}: scan_with");
    assert_eq!(scanned, faults, "{what}: scan_with's faults");
    let mut first = None;
    let got = scan_with(data, params, options, &mut first);
    assert_eq!(got, Ok(decoded), "{what}: a sink of the first fault");
    assert_eq!(first, faults.first().copied(), "{what}: the first fault");

    let data_bits = data.len() as u64 * 8;
    let mut painted = Vec::new();
    let mut appended = Vec::new();
    let mut given = Vec::new();
    let mut decoder = Decoder::with_sink(data, params, options, &mut given).unwrap();
    let mut buffer = vec![0; (params.stride() as u64).min(options.limits.output) as usize];
    let (mut index, mut bits) = (0, 0);
    while let Some(row) = decoder.next_row() {
        assert_eq!(row.index(), index, "{what}");
        assert_eq!(row.stride(), params.stride(), "{what}");
        assert!(!row.is_replacement(), "{what}: row {index} a replacement");
        holds_a_row(row.line(), params.columns);
        buffer.fill(0xff);
        row.paint(&mut buffer).unwrap();
        painted.extend_from_slice(&buffer);
        row.append_to(&mut appended);
        index += 1;
        let now = decoder.bits_read();
        assert!(
            bits <= now && now <= data_bits,
            "{what}: {now} bits read after row {index}"
        );
        bits = now;
    }
    assert!(decoder.next_row().is_none(), "{what}: a row after the end");
    assert_eq!(decoder.rows(), decoded.rows, "{what}");
    let bits = decoder.bits_read();
    assert_eq!(bits.div_ceil(8), decoded.read as u64, "{what}");
    // A decoder finished at its last row, with no call after it: the whole
    // decode where the rows stated ended it, and else unfinished.
    let mut counted = Decoder::new(data, params, options).unwrap();
    for _ in 0..decoded.rows {
        assert!(counted.next_row().is_some(), "{what}: a row short");
    }
    let at_last = counted.finish();
    if decoded.end == End::Rows {
        assert_eq!(at_last, decoded, "{what}: finished at the last row");
    } else {
        assert_eq!(at_last.end, End::Unfinished, "{what}: finished early");
    }
    let (steps, taken) = (decoder.steps(), decoder.bits_taken());
    let rows = u64::from(decoded.rows) + 1;
    assert!(
        steps <= STEPS_A_BIT * taken + STEPS_A_ROW_PDFIUM * rows + STEPS_BESIDE,
        "{what}: {steps} turns for {taken} bits and {rows} rows"
    );
    assert_eq!(decoder.finish(), decoded, "{what}: by hand");
    assert_eq!(given, faults, "{what}: by hand");
    assert!(painted == pixels, "{what}: painted by hand");
    assert!(appended == pixels, "{what}: appended by hand");
    let mut quiet = Decoder::new(data, params, options).unwrap();
    while quiet.next_row().is_some() {}
    assert_eq!(quiet.finish(), decoded, "{what}: Decoder::new");
    let mut owning = Decoder::with_sink(data, params, options, Vec::new()).unwrap();
    while owning.next_row().is_some() {}
    assert_eq!(owning.sink(), &faults, "{what}: a sink of its own");
    let back = owning.finish_with_sink();
    assert_eq!(back, (decoded, faults.clone()), "{what}: its sink back");

    // Scratch reuse: cold decode_into_with then warm scan_with on the same Scratch.
    let mut ws = Scratch::new();
    let mut ws_pixels = Vec::new();
    let mut ws_faults = Vec::new();
    let ws_dec = ws
        .decode_into_with(data, params, options, &mut ws_pixels, &mut ws_faults)
        .unwrap();
    assert_eq!(ws_dec, decoded, "{what}: Scratch::decode_into_with");
    assert_eq!(
        ws_faults, faults,
        "{what}: Scratch::decode_into_with faults"
    );
    assert_eq!(
        ws_pixels, pixels,
        "{what}: Scratch::decode_into_with pixels"
    );
    let mut ws_scan_faults = Vec::new();
    let ws_scan = ws
        .scan_with(data, params, options, &mut ws_scan_faults)
        .unwrap();
    assert_eq!(ws_scan, decoded, "{what}: Scratch::scan_with");
    assert_eq!(ws_scan_faults, faults, "{what}: Scratch::scan_with faults");

    match decode(data, params, options) {
        Ok(clean) => {
            assert!(decoded.is_complete() && faults.is_empty(), "{what}");
            assert!(clean == pixels, "{what}: decode");
        }
        Err(Error::Unclean {
            pixels: some,
            decoded: unclean,
            fault,
        }) => {
            assert!(!decoded.is_complete() || !faults.is_empty(), "{what}");
            assert!(some == pixels, "{what}: decode's rows, every row given");
            assert_eq!(unclean, decoded, "{what}: decode");
            assert_eq!(fault, faults.first().copied(), "{what}: decode's fault");
        }
        Err(Error::Refused(refused)) => panic!("{what}: {refused}"),
    }

    // What any decode under the reading holds to.
    let stride = params.stride();
    let stated = params.rows.expect("a count stated, as the reading takes");
    assert_eq!(pixels.len(), decoded.rows as usize * stride, "{what}");
    assert!(
        (pixels.len() as u64) <= options.limits.output,
        "{what}: past the cap"
    );
    assert!(decoded.read <= data.len(), "{what}: read past the data");
    assert!(decoded.rows <= stated, "{what}: more rows than stated");
    assert!(
        matches!(decoded.end, End::Rows | End::Data | End::Cap(_)),
        "{what}: {decoded:?}"
    );
    assert_eq!(decoded.replaced, 0, "{what}");
    assert_eq!(decoded.max_consecutive_replaced, 0, "{what}");
    assert_eq!(decoded.ended(), decoded.end == End::Rows, "{what}");
    assert_eq!(decoded.is_complete(), decoded.end == End::Rows, "{what}");
    let pad = (8 - params.columns % 8) % 8;
    for row in pixels.chunks(stride) {
        assert_eq!(
            row[stride - 1] & ((1u16 << pad) - 1) as u8,
            0,
            "{what}: pad"
        );
    }
    for pair in faults.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        assert!((a.row, a.bit) <= (b.row, b.bit), "{what}: {a} before {b}");
    }
    for fault in &faults {
        assert!(fault.row < stated, "{what}: {fault}");
        assert!(fault.row <= decoded.rows, "{what}: {fault}");
        assert!(fault.bit <= data_bits, "{what}: {fault}");
    }
    let missing = faults.iter().filter(|f| f.kind == FaultKind::MissingRows);
    let last_missing = faults
        .last()
        .is_some_and(|f| f.kind == FaultKind::MissingRows);
    let at_data = decoded.end == End::Data;
    assert_eq!(missing.count(), usize::from(at_data), "{what}: {faults:?}");
    assert_eq!(last_missing, at_data, "{what}: {faults:?}");
    (
        Read {
            pixels,
            decoded,
            faults,
        },
        bits,
    )
}

/// The slow reader, written apart, beside `got`, what the decoder under
/// PDFium's reading made of `data`, `bits` the bits it read: the same rows
/// and the same bits read. It's asked the rows stated, or, where a cap
/// ended the decode, the rows the decode gave, as the decoder tests a cap
/// before it reads anything of a row; and only where those rows hold no
/// more than [`SLOW_PIXELS`]. Whether it was asked.
fn slow_alike(data: &[u8], params: &Params, got: &Read, bits: u64) -> bool {
    let rows = match got.decoded.end {
        End::Cap(_) => got.decoded.rows,
        _ => params.rows.expect("a count stated, as the reading takes"),
    };
    if u64::from(params.columns) * u64::from(rows) > SLOW_PIXELS {
        return false;
    }
    let what = format!("{params:?} {} bytes, the slow reader", data.len());
    let slow = slow::read(data, params, rows);
    assert_eq!(slow.rows, got.decoded.rows, "{what}: the rows given");
    assert!(slow.pixels == got.pixels, "{what}: the rows");
    assert_eq!(slow.bits, bits, "{what}: the bits read");
    assert_eq!(slow.read, got.decoded.read, "{what}: the bytes read");
    true
}

/// What [`pdfium`] held, for its stable test to see that its inputs reached
/// each end, each kind of fault the reading notes, each coding and each of
/// its promises.
pub struct HeldPdfium {
    /// The coding the input drew.
    pub coding: Coding,
    /// What the decode came to.
    pub decoded: Decoded,
    /// The faults it met, in order.
    pub faults: Vec<Fault>,
    /// The parameters drawn were refused, no count stated or more columns
    /// than PDFium's decoder takes, before they were made ones it takes.
    pub refused: bool,
    /// The slow reader read the data too.
    pub slow: bool,
    /// Bytes were appended to data the decode read short of, and changed
    /// nothing.
    pub appended: bool,
    /// The framing the encoder wrote rows the input lays out in, which the
    /// reading read back: 0, Group 4; else as [`EncodedGroup3::framing`]
    /// numbers them.
    pub encoded: u8,
}

/// Decodes any bytes under PDFium's reading, under any parameters it takes
/// and any caps, and holds the decoder to its promises there. Two inputs in
/// three draw as [`group3`] does ([`Drawn3::of`]): coded bytes, Group 3's
/// code words, or rows the fuzz bodies' writer frames in T.4's forms and
/// others, whole or damaged or with bits after them, in either Group 3
/// coding and one in eight in Group 4; the third as [`decoder`] does
/// ([`Drawn::of`]), the same of Group 4. Drawn with no count stated, or
/// wider than PDFium's decoder takes, the parameters are refused by every
/// call ([`Refused::Pdfium`]), and then read with a count, from 1 to 256,
/// and no more than [`PDFIUM_MAX_DIMENSION`] columns.
///
/// Every call gives the same answer, and it keeps what any decode under the
/// reading promises ([`pdfium_calls`]); the other polarity gives the
/// complement within the width, and the same decode and faults; where the
/// decode ended at the rows stated short of the data's end, bytes appended
/// change nothing, its rows, faults and decode; and the slow reader,
/// written apart, gives the same rows and reads as far ([`slow_alike`]).
/// And rows the input lays out, as [`encoder_group3`] does, coded by the
/// encoder in one of the twelve framings it writes in Group 3, or in Group
/// 4 where that draws parameters it refuses, their count stated, are read
/// under the reading as their pixels, with no fault, at the rows stated,
/// every call held as above and the slow reader alike. Panics on a broken
/// promise.
pub fn pdfium(input: &[u8]) -> HeldPdfium {
    let sum = input.iter().fold(0u8, |sum, &byte| sum.wrapping_add(byte));
    let (mut params, limits, data, after) = if sum % 3 == 0 {
        let Drawn {
            params,
            limits,
            data,
            after,
        } = Drawn::of(input);
        (params, limits, data, after)
    } else {
        let Drawn3 {
            params,
            limits,
            data,
            after,
            ..
        } = Drawn3::of(input);
        (params, limits, data, after)
    };
    let options = Options::new(limits).with_reading(Reading::Pdfium);
    let refused = params.rows.is_none() || params.columns > PDFIUM_MAX_DIMENSION;
    if refused {
        let what = format!("{params:?} {} bytes", data.len());
        let refusal = Err(Refused::Pdfium);
        assert_eq!(scan(&data, &params, &options), refusal, "{what}: scan");
        let got = decode_into(&data, &params, &options, &mut Vec::new());
        assert_eq!(got, refusal, "{what}: decode_into");
        let got = Decoder::new(&data, &params, &options).err();
        assert_eq!(got, Some(Refused::Pdfium), "{what}: Decoder::new");
        let got = decode(&data, &params, &options);
        assert!(
            got == Err(Error::Refused(Refused::Pdfium)),
            "{what}: decode"
        );
        let count = 1 + u32::from(input.get(3).copied().unwrap_or(0));
        params.rows = params.rows.or(Some(count));
        params.columns = params.columns.min(PDFIUM_MAX_DIMENSION);
    }
    let (got, bits) = pdfium_calls(&data, &params, &options);
    let what = format!("{params:?} {} bytes", data.len());

    // The other polarity.
    let other = params.with_polarity(match params.polarity {
        Polarity::BlackIs1 => Polarity::WhiteIs1,
        Polarity::WhiteIs1 => Polarity::BlackIs1,
    });
    let flipped = once(&data, &other, &options);
    assert_eq!(flipped.decoded, got.decoded, "{what}: the other polarity");
    assert_eq!(flipped.faults, got.faults, "{what}: the other polarity");
    let stride = params.stride();
    let pad = (8 - params.columns % 8) % 8;
    let inside = !(((1u16 << pad) - 1) as u8);
    for (a, b) in got.pixels.chunks(stride).zip(flipped.pixels.chunks(stride)) {
        for (j, (x, y)) in a.iter().zip(b).enumerate() {
            let mask = if j == stride - 1 { inside } else { 0xff };
            assert_eq!(x ^ y, mask, "{what}: the other polarity");
        }
    }

    // Bytes appended where the decode ended at the rows stated short of
    // the data's end.
    let appended = got.decoded.end == End::Rows && got.decoded.read < data.len();
    if appended {
        let on = once(&[data.as_slice(), &after].concat(), &params, &options);
        assert!(on.pixels == got.pixels, "{what}: bytes appended");
        assert_eq!(on.decoded, got.decoded, "{what}: bytes appended");
        assert_eq!(on.faults, got.faults, "{what}: bytes appended");
    }

    let slow = slow_alike(&data, &params, &got, bits);
    let encoded = pdfium_encoded(input);
    HeldPdfium {
        coding: params.coding,
        decoded: got.decoded,
        faults: got.faults,
        refused,
        slow,
        appended,
        encoded,
    }
}

/// Rows the input lays out, as [`encoder_group3`] lays them out with no
/// padding between them, coded by the encoder in the framing its head
/// draws, or in Group 4 where it draws parameters the encoder refuses,
/// their count stated; read under PDFium's reading as their pixels, the
/// bits past the width 0, with no fault, at the rows stated, by every call
/// ([`pdfium_calls`]) and by the slow reader. The framing: 0, Group 4; else
/// as [`EncodedGroup3::framing`] numbers them.
fn pdfium_encoded(input: &[u8]) -> u8 {
    let mut head = [0; 6];
    let take = input.len().min(head.len());
    head[..take].copy_from_slice(&input[..take]);
    let Head3 {
        params,
        framing,
        least,
        ..
    } = Head3::of(head);
    let (params, framing) = match framing {
        Some(n) => (params, n),
        None => {
            let group4 = Params::group4(params.columns, params.polarity);
            (group4.with_end_of_block(head[2] & 0x40 != 0), 0)
        }
    };
    let rest = &input[take..];
    let rows = rest.len() / least;
    let packed = &rest[..rows * least];
    let count = u32::try_from(rows).expect("rows a u32 counts");
    let mut coded = Vec::new();
    let written =
        encode(packed, &params.with_rows(count), &mut coded).expect("a framing it writes");
    let pad = (least * 8) as u32 - params.columns;
    let inside = !(((1u16 << pad) - 1) as u8);
    let mut cleared = packed.to_vec();
    for row in cleared.chunks_mut(least) {
        row[least - 1] &= inside;
    }
    let what = format!("{written:?} {count} rows, framing {framing}");
    let options = Options::for_params(&written).with_reading(Reading::Pdfium);
    let (got, bits) = pdfium_calls(&coded, &written, &options);
    assert_eq!(got.faults, [], "{what}: faults");
    assert_eq!(got.decoded.end, End::Rows, "{what}: {:?}", got.decoded);
    assert!(got.pixels == cleared, "{what}: the rows");
    slow_alike(&coded, &written, &got, bits);
    framing
}

/// Bytes of no pattern, from `seed`.
#[cfg(test)]
pub(crate) fn noise(seed: &mut u64, len: usize) -> Vec<u8> {
    (0..len)
        .map(|_| {
            *seed ^= *seed << 13;
            *seed ^= *seed >> 7;
            *seed ^= *seed << 17;
            *seed as u8
        })
        .collect()
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::println;
    use std::vec::Vec;

    use super::{
        Compared, EDGES, Layout, code_words, decoder, differential, encoder, noise, reader,
    };
    use crate::decoder::tests::KINDS;
    use crate::{Cap, End, witnesses};

    #[test]
    fn random_code_words_keep_every_promise() {
        let mut seed = 0x2545_f491_4f6c_dd1d;
        for i in 0..20_000 {
            code_words(&noise(&mut seed, i % 300));
        }
    }

    #[test]
    fn random_reads_keep_every_promise() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        for i in 0..20_000 {
            reader(&noise(&mut seed, i % 100));
        }
    }

    /// The encoder's promises, read back by hayro-ccitt: on rows of noise, on
    /// sparse rows, and on rows most of whose bytes are the row above's, as
    /// a page's are, so that vertical and pass codes come as well as
    /// horizontal ones; then on rows a block of the finder's four words wide
    /// and more that are one color, a stretch of the other in some, so that
    /// it passes blocks by without scanning them, after white and after
    /// black, in both polarities.
    #[test]
    fn random_rows_keep_every_promise() {
        let mut seed = 0x6a09_e667_f3bc_c908;
        for i in 0..20_000 {
            let mut data = noise(&mut seed, i % 500);
            let marks = noise(&mut seed, data.len());
            if let Some(&head) = data.first_chunk::<4>() {
                let stride = Layout::of(head).stride;
                for at in 4..data.len() {
                    match i % 4 {
                        0 => {}
                        1 => data[at] &= marks[at] & 0xc3,
                        _ if at >= 4 + stride && !marks[at].is_multiple_of(8) => {
                            data[at] = data[at - stride];
                        }
                        _ => {}
                    }
                }
            }
            encoder(&data, witnesses::decoded);
        }

        let wide: Vec<u8> = (0..EDGES.len() as u8)
            .filter(|&edge| EDGES[usize::from(edge)] >= 256)
            .collect();
        for i in 0..4_000 {
            let marks = noise(&mut seed, 4 + 4 * (1 + i % 8));
            // A first byte that's a multiple of 8 takes the width from the
            // edges; the flags and the bands are as they come.
            let head = [0, wide[i % wide.len()], marks[0], marks[1]];
            let Layout {
                columns, stride, ..
            } = Layout::of(head);
            let mut data = head.to_vec();
            for &[kind, high, low, run] in marks[4..].as_chunks::<4>().0 {
                let at = data.len();
                data.resize(at + stride, if kind & 1 == 0 { 0 } else { 0xff });
                // In three rows of four, the pixels from one place to
                // another are the other color.
                let from = u32::from(u16::from_be_bytes([high, low])) % columns;
                let to = (from + 1 + u32::from(run) * 3).min(columns);
                if kind & 6 != 0 {
                    for x in from..to {
                        data[at + x as usize / 8] ^= 0x80 >> (x % 8);
                    }
                }
            }
            encoder(&data, witnesses::decoded);
        }
    }

    /// The decoder's promises on inputs of every kind the head chooses:
    /// coded bytes as they come, code words written whole or cut, and rows
    /// framed as the parameters say, whole, cut or a bit flipped, under
    /// every width and cap. The run reaches every end but the rows' cap and
    /// an unfinished one, every kind of fault, and blocks of more than 8
    /// rows.
    #[test]
    fn random_blocks_keep_every_promise_of_the_decoder() {
        const ENDS: [&str; 6] = ["pattern", "rows", "data", "output", "working", "fault"];
        let mut seed = 0x243f_6a88_85a3_08d3;
        let mut ends = [0; ENDS.len()];
        let mut kinds = [0; KINDS.len()];
        let mut most_rows = 0;
        for i in 0..20_000 {
            let held = decoder(&noise(&mut seed, i % 300));
            let end = match held.decoded.end {
                End::EndOfBlock => 0,
                End::Rows => 1,
                End::Data => 2,
                End::Cap(Cap::Output) => 3,
                End::Cap(Cap::Working) => 4,
                End::Fault(_) => 5,
                end => panic!("{end:?}"),
            };
            ends[end] += 1;
            for fault in &held.faults {
                let kind = KINDS.iter().position(|&(kind, ..)| kind == fault.kind);
                kinds[kind.expect("a kind listed")] += 1;
            }
            most_rows = most_rows.max(held.decoded.rows);
        }
        let reached = (ENDS.iter().zip(ends))
            .map(|(end, n)| format!("{end} {n}"))
            .chain((KINDS.iter().zip(kinds)).map(|((kind, ..), n)| format!("{kind:?} {n}")));
        println!(
            "{}; {most_rows} rows at most",
            reached.collect::<Vec<_>>().join(", ")
        );
        for (end, n) in ENDS.iter().zip(ends) {
            assert!(n > 0, "{end}: never reached");
        }
        for ((kind, ..), n) in KINDS.iter().zip(kinds) {
            assert!(n > 0, "{kind:?} never met");
        }
        assert!(most_rows > 8, "{most_rows} rows at most");
    }

    /// The decoder's rows beside hayro-ccitt's, strict, on the same inputs:
    /// the rows of both compared on inputs of each framing (rows on a byte,
    /// end-of-line codes between them, the pattern read, a count stated,
    /// none of these) and on some with a run of no pixels and some with a
    /// pass with nothing to pass among them; a pattern not promised met;
    /// and hayro-ccitt made to read what this crate read clean to its end.
    #[test]
    fn random_blocks_decode_to_an_outside_decoders_rows() {
        let mut seed = 0x1319_8a2e_0370_7344;
        let mut counts = [0; 10];
        for i in 0..20_000 {
            let Compared {
                rows,
                aligned,
                end_of_line,
                pattern,
                count,
                plain,
                zero_run,
                pass,
                stray,
                one_way,
            } = differential(&noise(&mut seed, i % 300), witnesses::decoded);
            let reached = [
                rows,
                aligned,
                end_of_line,
                pattern,
                count,
                plain,
                zero_run,
                pass,
                stray,
                one_way,
            ];
            for (n, reached) in counts.iter_mut().zip(reached) {
                *n += usize::from(reached);
            }
        }
        let names = [
            "rows compared",
            "on a byte",
            "end-of-line codes",
            "the pattern",
            "a count",
            "plain",
            "a run of no pixels",
            "a pass with nothing to pass",
            "a pattern not promised",
            "one way",
        ];
        let reached = (names.iter().zip(counts)).map(|(name, n)| format!("{name} {n}"));
        println!("{}", reached.collect::<Vec<_>>().join(", "));
        for (name, n) in names.iter().zip(counts) {
            assert!(n > 0, "{name}: never");
        }
    }
}

#[cfg(test)]
mod group_3_tests {
    extern crate std;

    use std::collections::BTreeMap;
    use std::format;
    use std::println;
    use std::string::String;
    use std::vec;
    use std::vec::Vec;

    use super::{
        ComparedGroup3, Frame, Head3, HeldGroup3, OnByte, RowCoding, check_policy, encoder_group3,
        group3, group3_differential, group3_framed, noise, once, promises,
    };
    use crate::params::{Align, BitOrder, Coding, Params, Polarity};
    use crate::reference::{self, Framing, Layout, Tags};
    use crate::{
        Cap, DamagedRowPolicy, DamagedRowScope, End, FaultKind, Options, Reading, Replacement,
        witnesses,
    };

    /// Rows of pixels packed, a 1 bit black, the bits past the width 0.
    fn packed(rows: &[Vec<bool>]) -> Vec<u8> {
        let mut out = Vec::new();
        for row in rows {
            for byte in row.chunks(8) {
                let bits = (byte.iter().enumerate())
                    .fold(0u8, |b, (i, &black)| b | u8::from(black) << (7 - i));
                out.push(bits);
            }
        }
        out
    }

    /// The fuzz bodies' framing of the reference writer's `framing`, for
    /// `rows` rows.
    fn frame_of(framing: &Framing, rows: usize) -> Frame {
        Frame {
            coding: match &framing.tags {
                Tags::None => RowCoding::Alone,
                Tags::Cadence(k) => {
                    RowCoding::Tagged((0..rows).map(|i| i % *k as usize == 0).collect())
                }
                Tags::Rows(tags) => RowCoding::Tagged(tags.clone()),
            },
            before: framing.before,
            after: framing.after,
            fill: framing.fill,
            pattern: framing.pattern.clone(),
            last_tag: framing.last_tag,
            pattern_filled: framing.pattern_filled,
            layout: match framing.layout {
                Layout::Unaligned => OnByte::Nowhere,
                Layout::PadFirst => OnByte::PadFirst,
                Layout::CodeToByte => OnByte::CodeToByte,
                Layout::PadAfter => OnByte::PadAfter,
            },
        }
    }

    /// A page of `rows` rows `width` wide from `seed`: rows of short runs,
    /// of long ones, some starting black, some the row above with a pixel
    /// or two changed, some white.
    fn page(width: usize, rows: usize, seed: &mut u64) -> Vec<Vec<bool>> {
        let mut page: Vec<Vec<bool>> = Vec::new();
        for y in 0..rows {
            let marks = noise(seed, width + 2);
            let row = match marks[width] % 5 {
                0 => vec![false; width],
                1 => (0..width).map(|x| marks[x] & 1 == 1).collect(),
                2 if y > 0 => {
                    let mut row = page[y - 1].clone();
                    let at = usize::from(marks[width + 1]) % width;
                    row[at] = !row[at];
                    row
                }
                _ => {
                    // Runs of up to 64, or up to the width, the first
                    // black where the mark says.
                    let mut black = marks[0] & 2 == 2;
                    let mut row = Vec::new();
                    let mut x = 0;
                    while row.len() < width {
                        let len = match marks[x % width] % 4 {
                            0 => width,
                            _ => 1 + usize::from(marks[(x + 1) % width] % 64),
                        };
                        row.extend((0..len.min(width - row.len())).map(|_| black));
                        black = !black;
                        x += 2;
                    }
                    row
                }
            };
            page.push(row);
        }
        page
    }

    /// The fuzz bodies' Group 3 writer, over the encoder's run coder and row
    /// coder, writes the reference writer's bytes, written apart from it
    /// and a bit at a time: on pages of every width to 40 and of 2,700 and
    /// 5,200, where runs of 2,560 and more come, of up to five rows, under
    /// every framing the two can say: codes before each row, after it, both
    /// and neither; fill of 0, 3 and 9; the one-dimensional coding, and the
    /// mixed by a cadence of 1 and of 3 and row by row with the first row
    /// tagged against a row above; no codes after the last row, T.4's
    /// return to control, one code and three with a tag of 0 among them,
    /// with and without the last tag; and each layout, and where each code
    /// ends on a byte, the codes after the last row but the first with no
    /// fill too. And Group 4's rows with two codes after them are the
    /// reference coder's page.
    #[test]
    fn the_fuzz_bodies_writer_writes_the_reference_writers_bytes() {
        let mut seed = 0x0f1e_2d3c_4b5a_6978;
        let mut framings = Vec::new();
        for (before, after) in [(false, false), (true, false), (false, true), (true, true)] {
            for fill in [0, 3, 9] {
                for tags in [
                    Tags::None,
                    Tags::Cadence(1),
                    Tags::Cadence(3),
                    Tags::Rows(vec![false, true, false, false, true]),
                ] {
                    for pattern in [vec![], vec![true; 6], vec![true], vec![true, false, true]] {
                        for last_tag in [false, true] {
                            for layout in [
                                Layout::Unaligned,
                                Layout::PadFirst,
                                Layout::CodeToByte,
                                Layout::PadAfter,
                            ] {
                                framings.push(Framing {
                                    before,
                                    after,
                                    fill,
                                    tags: tags.clone(),
                                    pattern: pattern.clone(),
                                    last_tag,
                                    pattern_filled: true,
                                    layout,
                                });
                            }
                        }
                    }
                }
            }
        }
        // The codes after the last row but the first with no fill, where
        // each code is otherwise ended on a byte, in both codings.
        let unfilled: Vec<Framing> = (framings.iter())
            .filter(|f| f.layout == Layout::CodeToByte && !f.pattern.is_empty())
            .map(|f| Framing {
                pattern_filled: false,
                ..f.clone()
            })
            .collect();
        framings.extend(unfilled);
        let mut pages = 0;
        let widths = (1..=40).chain([2700, 5200]);
        for width in widths {
            for rows in [0, 1, 2, 5] {
                let page = page(width, rows, &mut seed);
                let refs: Vec<&[bool]> = page.iter().map(Vec::as_slice).collect();
                let bytes = packed(&page);
                // The wide pages under a sixteenth of the framings: the
                // reference coder scans a row from its start for each
                // element it finds.
                let step = if width > 40 { 61 } else { 1 };
                for framing in framings.iter().step_by(step) {
                    let what = format!("{width} wide, {rows} rows, {framing:?}");
                    let want = reference::bytes(&reference::group3(width, &refs, framing));
                    let frame = frame_of(framing, rows);
                    let ours = group3_framed(&bytes, width as u32, Polarity::BlackIs1, &frame);
                    assert_eq!(ours, want, "{what}");
                    pages += 1;
                }
                let mut frame = frame_of(&Framing::bare(), rows);
                frame.coding = RowCoding::Above;
                frame.pattern = vec![true; 2];
                let ours = group3_framed(&bytes, width as u32, Polarity::BlackIs1, &frame);
                assert_eq!(ours, reference::page(width, &refs, true), "{width} {rows}");
            }
        }
        assert!(pages > 100_000, "{pages}");
    }

    /// Each kind's name, by the code it carries where it does.
    fn name(kind: FaultKind) -> String {
        match kind {
            FaultKind::RepeatedEndOfLine { codes } => format!("RepeatedEndOfLine {codes}"),
            kind => format!("{kind:?}"),
        }
    }

    /// The decoder's promises on Group 3 inputs of every kind the head
    /// chooses: coded bytes as they come, Group 3's code words written
    /// whole or cut, and rows framed in T.4's forms and others, whole,
    /// damaged or with bits after the last row stated, under every width and
    /// cap; and Group 4's rows with bits after them. In each Group 3 coding
    /// the run reaches every end but the rows' cap and an unfinished one,
    /// every kind of fault that coding can meet (two to five codes one after
    /// another each), and pages framed as T.4 has them that decode to their
    /// rows clean; and bits after the last row stated in each coding, Group
    /// 4 among them.
    #[test]
    fn random_group_3_blocks_keep_every_promise_of_the_decoder() {
        const CODINGS: [&str; 3] = ["one-dimensional", "mixed", "Group 4"];
        const ENDS: [&str; 6] = ["pattern", "rows", "data", "output", "working", "fault"];
        const RULE: [&str; 11] = [
            "tolerated",
            "none replaced",
            "by the row before",
            "by white",
            "past the count",
            "no code after",
            "lines framed",
            "kept",
            "swapped, replaced",
            "longer, replaced",
            "the first line, its row and more",
        ];
        let mut seed = 0x4528_21e6_38d0_1377;
        let mut ends = [[0; ENDS.len()]; 3];
        let mut kinds: BTreeMap<String, [usize; 3]> = BTreeMap::new();
        let (mut pages, mut tails) = ([0; 3], [0; 3]);
        let mut rule = [[0; RULE.len()]; 2];
        for i in 0..20_000 {
            let HeldGroup3 {
                coding,
                decoded,
                faults,
                page,
                tail,
                tolerated,
                lines,
            } = group3(&noise(&mut seed, i % 300));
            let c = match coding {
                Coding::Group3 => 0,
                Coding::Group3Mixed { .. } => 1,
                Coding::Group4 => 2,
            };
            if let Some(t) = tolerated {
                let none = t.by_row_before + t.by_white == 0;
                let did = [
                    1,
                    u32::from(none),
                    t.by_row_before,
                    t.by_white,
                    u32::from(t.stopped),
                    u32::from(t.unfound),
                ];
                for (n, did) in rule[c].iter_mut().zip(did) {
                    *n += did as usize;
                }
            }
            if let Some(held) = lines {
                let did = [1, held.kept, held.swapped, held.longer, held.first];
                for (n, did) in rule[c][6..].iter_mut().zip(did) {
                    *n += did as usize;
                }
            }
            let end = match decoded.end {
                End::EndOfBlock => 0,
                End::Rows => 1,
                End::Data => 2,
                End::Cap(Cap::Output) => 3,
                End::Cap(Cap::Working) => 4,
                End::Fault(_) => 5,
                end => panic!("{end:?}"),
            };
            ends[c][end] += 1;
            for fault in &faults {
                kinds.entry(name(fault.kind)).or_default()[c] += 1;
            }
            pages[c] += usize::from(page);
            tails[c] += usize::from(tail);
        }
        for (c, coding) in CODINGS.iter().enumerate() {
            let reached = (ENDS.iter().zip(ends[c]))
                .map(|(end, n)| format!("{end} {n}"))
                .chain((kinds.iter()).map(|(kind, n)| format!("{kind} {}", n[c])));
            println!(
                "{coding}: {}; pages {}, tails {}",
                reached.collect::<Vec<_>>().join(", "),
                pages[c],
                tails[c]
            );
        }
        let mut every = vec![
            "Code",
            "Uncompressed",
            "Extension",
            "Overrun",
            "Truncated",
            "ShortRow",
            "Fill",
            "ZeroRun",
            "NoEndOfLine",
            "MissingRows",
            "NoEndOfBlock",
            "DataAfterRows",
            "StrayEndOfBlock",
            "RepeatedEndOfLine 2",
            "RepeatedEndOfLine 3",
            "RepeatedEndOfLine 4",
            "RepeatedEndOfLine 5",
        ];
        for (c, coding) in CODINGS.iter().enumerate().take(2) {
            if c == 1 {
                every.extend(["Backwards", "Pass", "FirstRow"]);
            }
            for (end, n) in ENDS.iter().zip(ends[c]) {
                assert!(n > 0, "{coding}: {end} never reached");
            }
            for kind in &every {
                let n = kinds.get(*kind).map_or(0, |n| n[c]);
                assert!(n > 0, "{coding}: {kind} never met");
            }
            assert!(pages[c] > 0, "{coding}: no page framed as T.4 has it");
        }
        // Neither kind of a row coded against the row above in a row coded
        // alone.
        for kind in ["Backwards", "Pass", "FirstRow"] {
            assert_eq!(kinds.get(kind).map_or(0, |n| n[0]), 0, "{kind}");
        }
        for (coding, n) in CODINGS.iter().zip(tails) {
            assert!(n > 0, "{coding}: nothing after the last row stated");
        }
        // The damaged-row rule, where it applied: decodes with damaged rows
        // tolerated, rows replaced each way, decodes ended at damage past
        // the count and with no code after it; and one row a line.
        for (c, coding) in CODINGS.iter().enumerate().take(2) {
            let did = (RULE.iter().zip(rule[c])).map(|(what, n)| format!("{what} {n}"));
            println!(
                "{coding}, damaged rows: {}",
                did.collect::<Vec<_>>().join(", ")
            );
            for (what, n) in RULE.iter().zip(rule[c]) {
                assert!(n > 0, "{coding}: {what} never");
            }
        }
    }

    /// The decoder's rows beside hayro-ccitt's, strict, on the same Group 3
    /// inputs: the rows compared in each coding, Group 4's with bits after
    /// the last row stated among them, on rows framed one after another, with
    /// codes, with codes that end on a byte, padded to the byte before their
    /// codes, and on a byte with none; ended by the pattern; with bits after
    /// the last row stated; and opening on a row above that starts black. A
    /// pattern not promised met, a decode that gave no row, and data that
    /// opens with a code none is promised and has a row without one; and
    /// hayro-ccitt made to read what this crate read complete with no fault,
    /// and with no fault but runs of no pixels and passes with nothing to
    /// pass.
    #[test]
    fn random_group_3_blocks_decode_to_an_outside_decoders_rows() {
        let mut seed = 0x7d1c_8b2a_6f3e_4950;
        let mut counts = [0; 17];
        for i in 0..20_000 {
            let ComparedGroup3 {
                rows,
                one_dimensional,
                mixed,
                group4,
                bare,
                codes,
                code_to_byte,
                pad_first,
                on_a_byte,
                pattern,
                tail,
                black,
                stray,
                no_row,
                unpromised,
                one_way,
                one_way_faults,
            } = group3_differential(&noise(&mut seed, i % 300), witnesses::decoded);
            let reached = [
                rows,
                one_dimensional,
                mixed,
                group4,
                bare,
                codes,
                code_to_byte,
                pad_first,
                on_a_byte,
                pattern,
                tail,
                black,
                stray,
                no_row,
                unpromised,
                one_way,
                one_way_faults,
            ];
            for (n, reached) in counts.iter_mut().zip(reached) {
                *n += usize::from(reached);
            }
        }
        let names = [
            "rows compared",
            "one-dimensional",
            "mixed",
            "Group 4",
            "one after another",
            "end-of-line codes",
            "codes to the byte",
            "padded before the codes",
            "on a byte with no codes",
            "the pattern",
            "after the rows stated",
            "a row above starting black",
            "a pattern not promised",
            "no row",
            "a code opening the data unpromised",
            "one way",
            "one way, with runs of no pixels or passes",
        ];
        let reached = (names.iter().zip(counts)).map(|(name, n)| format!("{name} {n}"));
        println!("{}", reached.collect::<Vec<_>>().join(", "));
        for (name, n) in names.iter().zip(counts) {
            assert!(n > 0, "{name}: never");
        }
    }

    /// The encoder's Group 3 promises, read back by hayro-ccitt: on rows of
    /// noise, on sparse rows, and on rows most of whose bytes are the row
    /// above's, as a page's are, so that rows coded against the row above
    /// take vertical and pass codes as well as horizontal ones. The run
    /// reaches each of the twelve framings and each set of parameters
    /// refused, the mixed coding by a cadence of 1 and by one past the
    /// rows, blocks of no rows, both polarities, the count stated and not,
    /// and the block ended by the push that brought its last row.
    #[test]
    fn random_group_3_rows_keep_every_promise_of_the_encoder() {
        let mut seed = 0x5be0_cd19_137e_2179;
        let mut framings = [0; 12];
        let mut refused = [0; 8];
        let mut counts = [0; 9];
        for i in 0..20_000 {
            let mut data = noise(&mut seed, i % 300);
            let marks = noise(&mut seed, data.len());
            if let Some(&head) = data.first_chunk::<6>() {
                let stride = Head3::of(head).stride;
                for at in 6..data.len() {
                    match i % 4 {
                        0 => {}
                        1 => data[at] &= marks[at] & 0xc3,
                        _ if at >= 6 + stride && !marks[at].is_multiple_of(8) => {
                            data[at] = data[at - stride];
                        }
                        _ => {}
                    }
                }
            }
            let held = encoder_group3(&data, witnesses::decoded);
            if let Some(n) = held.framing {
                framings[usize::from(n) - 1] += 1;
            }
            if let Some(set) = held.refused {
                refused[usize::from(set)] += 1;
            }
            let written = held.framing.is_some();
            let k = held.k.filter(|_| written);
            let reached = [
                k == Some(1) && held.rows > 1,
                k.is_some_and(|k| k > held.rows && held.rows > 1),
                k.is_some_and(|k| k > 1) && held.rows > 1,
                written && held.rows == 0,
                written && held.polarity == Polarity::BlackIs1,
                written && held.polarity == Polarity::WhiteIs1,
                written && held.stated,
                written && !held.stated,
                held.ended_by_push,
            ];
            for (n, reached) in counts.iter_mut().zip(reached) {
                *n += usize::from(reached);
            }
        }
        let names = [
            "a cadence of 1",
            "a cadence past the rows",
            "a row coded against the row above",
            "no rows",
            "a 1 bit black",
            "a 1 bit white",
            "a count stated",
            "none stated",
            "ended by the last push",
        ];
        let reached = (framings.iter().enumerate())
            .map(|(n, count)| format!("framing {} {count}", n + 1))
            .chain((refused.iter().enumerate()).map(|(set, n)| format!("refused {set} {n}")))
            .chain((names.iter().zip(counts)).map(|(name, n)| format!("{name} {n}")));
        println!("{}", reached.collect::<Vec<_>>().join(", "));
        for (n, count) in framings.iter().enumerate() {
            assert!(*count > 0, "framing {} never written", n + 1);
        }
        for (set, n) in refused.iter().enumerate() {
            assert!(*n > 0, "refused set {set} never tried");
        }
        for (name, n) in names.iter().zip(counts) {
            assert!(n > 0, "{name}: never");
        }
    }

    /// Exercises `Reading::Tiff` (Compression 2 framing, non-zero row-end pad
    /// bits, and EOL/RTC rejection), `BitOrder::LsbFirst` parity, and every
    /// `(Replacement, DamagedRowScope)` policy across seeded Group 3 1D and 2D
    /// inputs, asserting each branch is reached and keeps every decoder promise.
    #[test]
    fn random_tiff_and_damaged_row_policies_keep_every_promise() {
        let mut seed = 0x9e37_79b9_7f4a_7c15;
        let mut tiff_clean = 0usize;
        let mut tiff_short_row = 0usize;
        let mut policy_hits = [[0usize; 2]; 4];
        let mut consecutive_exceeded_total = 0usize;
        let mut consecutive_stopped = 0usize;

        for i in 0..1_000 {
            let width = 1 + (noise(&mut seed, 1)[0] as u32 % 48);
            let rows = 3 + (noise(&mut seed, 1)[0] as u32 % 8);
            let stride = (width as usize).div_ceil(8);
            let pixels = noise(&mut seed, rows as usize * stride);
            let polarity = Polarity::from_black_is_1(i % 2 == 0);
            let after = noise(&mut seed, 4);

            // 1. Compression 2 under Reading::Tiff (including non-zero pad bits
            //    and raw bytes / EOL injections).
            let mh_params = Params::new(Coding::Group3, width, polarity)
                .with_align(Align::RowStart)
                .with_end_of_block(false)
                .with_rows(rows)
                .with_bit_order(if i % 2 == 0 {
                    BitOrder::MsbFirst
                } else {
                    BitOrder::LsbFirst
                });
            let mut mh_coded = Vec::new();
            crate::encode(&pixels, &mh_params, &mut mh_coded).unwrap();
            let tiff_opts = Options::DEFAULT.with_reading(Reading::Tiff);
            let got = promises(&mh_coded, &mh_params, &tiff_opts, &after);
            assert!(got.faults.is_empty() && got.decoded.is_complete());
            tiff_clean += 1;

            // Raw bytes / EOL-prefixed stream under Reading::Tiff Compression 2.
            let mut raw = vec![0x00, 0x10];
            raw.extend_from_slice(&noise(&mut seed, 16));
            let tiff_raw = promises(&raw, &mh_params, &tiff_opts, &after);
            assert!(!tiff_raw.faults.iter().any(|f| f.kind == FaultKind::Fill));
            assert_ne!(tiff_raw.decoded.end, End::EndOfBlock);
            if tiff_raw
                .faults
                .iter()
                .any(|f| f.kind == FaultKind::ShortRow)
            {
                tiff_short_row += 1;
            }

            // 2. Group 3 1D and 2D damaged streams across every DamagedRowPolicy.
            let coding = if i % 2 == 0 {
                Coding::Group3
            } else {
                Coding::Group3Mixed { k: 2 }
            };
            let g3_params = Params::new(coding, width, polarity)
                .with_end_of_line(true)
                .with_end_of_block(false)
                .with_rows(rows);
            let mut g3_coded = Vec::new();
            crate::encode(&pixels, &g3_params, &mut g3_coded).unwrap();
            // Corrupt several bit positions across the stream so multiple
            // non-adjacent and adjacent rows can be damaged while keeping
            // enough EOLs intact for recovery.
            let flips = noise(&mut seed, 3);
            if g3_coded.len() > 2 {
                for &f in &flips {
                    let pos = 2 + usize::from(f) % (g3_coded.len() - 2);
                    g3_coded[pos] ^= 0x55;
                }
            }
            let none = once(&g3_coded, &g3_params, &Options::DEFAULT);
            let budget = 1 + (i as u32 % 2);
            let replacements = [
                Replacement::PreviousIfSoundElseWhite,
                Replacement::RepeatPrevious,
                Replacement::White,
                Replacement::KeepPartial,
            ];
            let scopes = [DamagedRowScope::Total, DamagedRowScope::Consecutive];
            for (r_idx, &replacement) in replacements.iter().enumerate() {
                for (s_idx, &scope) in scopes.iter().enumerate() {
                    let policy = DamagedRowPolicy::new(replacement, scope);
                    let opts = Options::DEFAULT
                        .with_reading(if i % 2 == 0 {
                            Reading::Tiff
                        } else {
                            Reading::Strict
                        })
                        .with_damaged_rows(budget)
                        .with_damaged_row_policy(policy);
                    let alt = promises(&g3_coded, &g3_params, &opts, &after);
                    check_policy(&g3_params, &none, &alt, budget, policy, "seeded policy");
                    if alt.decoded.replaced > 0 {
                        policy_hits[r_idx][s_idx] += 1;
                    }
                    if scope == DamagedRowScope::Consecutive {
                        if alt.decoded.replaced > budget {
                            consecutive_exceeded_total += 1;
                        }
                        if matches!(alt.decoded.end, End::Fault(_))
                            && alt.decoded.max_consecutive_replaced == budget
                        {
                            consecutive_stopped += 1;
                        }
                    }
                }
            }
        }
        assert!(tiff_clean > 0 && tiff_short_row > 0);
        for (r_idx, row_hits) in policy_hits.iter().enumerate() {
            for (s_idx, &hits) in row_hits.iter().enumerate() {
                assert!(hits > 0, "policy ({r_idx}, {s_idx}) never replaced a row");
            }
        }
        assert!(
            consecutive_exceeded_total > 0,
            "Consecutive scope never exceeded total budget across separated runs"
        );
        assert!(
            consecutive_stopped > 0,
            "Consecutive scope never stopped at budget + 1 consecutive damaged rows"
        );
    }
}

#[cfg(test)]
mod pdfium_tests {
    extern crate std;

    use std::format;
    use std::println;
    use std::vec::Vec;

    use super::{HeldPdfium, noise, pdfium};
    use crate::{Cap, Coding, End, FaultKind};

    /// The kinds of fault PDFium's reading notes.
    const KINDS: [FaultKind; 11] = [
        FaultKind::Code,
        FaultKind::ShortRow,
        FaultKind::Truncated,
        FaultKind::Overrun,
        FaultKind::Backwards,
        FaultKind::ZeroRun,
        FaultKind::Pass,
        FaultKind::Extension,
        FaultKind::Uncompressed,
        FaultKind::Fill,
        FaultKind::MissingRows,
    ];

    /// PDFium's reading's promises on inputs of every kind the head
    /// chooses: coded bytes as they come, code words written whole or cut,
    /// and rows framed whole, damaged or with bits after them, in each
    /// coding, under every width and cap, parameters it refuses among them;
    /// and the encoder's blocks in each framing. The run reaches each end
    /// the reading has, each kind of fault it notes, each coding, the slow
    /// reader, bytes appended, Group 4 and each of the twelve framings
    /// written, and blocks of more than 8 rows.
    #[test]
    fn random_inputs_keep_every_promise_of_pdfiums_reading() {
        const ENDS: [&str; 4] = ["rows", "data", "output", "working"];
        const CODINGS: [&str; 3] = ["Group 4", "one-dimensional", "mixed"];
        let mut seed = 0xa409_3822_299f_31d0;
        let mut ends = [0; ENDS.len()];
        let mut kinds = [0; KINDS.len()];
        let mut codings = [0; CODINGS.len()];
        let mut framings = [0; 13];
        let (mut refused, mut slow, mut appended, mut most_rows) = (0, 0, 0, 0);
        for i in 0..10_000 {
            let HeldPdfium {
                coding,
                decoded,
                faults,
                refused: was_refused,
                slow: was_slow,
                appended: was_appended,
                encoded,
            } = pdfium(&noise(&mut seed, i % 300));
            let end = match decoded.end {
                End::Rows => 0,
                End::Data => 1,
                End::Cap(Cap::Output) => 2,
                End::Cap(Cap::Working) => 3,
                end => panic!("{end:?}"),
            };
            ends[end] += 1;
            for fault in &faults {
                let kind = KINDS.iter().position(|&kind| kind == fault.kind);
                kinds[kind.unwrap_or_else(|| panic!("{fault}: a kind the reading notes"))] += 1;
            }
            codings[match coding {
                Coding::Group4 => 0,
                Coding::Group3 => 1,
                Coding::Group3Mixed { .. } => 2,
            }] += 1;
            framings[usize::from(encoded)] += 1;
            refused += usize::from(was_refused);
            slow += usize::from(was_slow);
            appended += usize::from(was_appended);
            most_rows = most_rows.max(decoded.rows);
        }
        let reached = (ENDS.iter().zip(ends))
            .map(|(end, n)| format!("{end} {n}"))
            .chain((KINDS.iter().zip(kinds)).map(|(kind, n)| format!("{kind:?} {n}")))
            .chain((CODINGS.iter().zip(codings)).map(|(coding, n)| format!("{coding} {n}")))
            .chain((0..13).map(|n| format!("framing {n} {}", framings[n])));
        println!(
            "{}; refused {refused}, slow {slow}, appended {appended}, {most_rows} rows at most",
            reached.collect::<Vec<_>>().join(", ")
        );
        for (end, n) in ENDS.iter().zip(ends) {
            assert!(n > 0, "{end}: never reached");
        }
        for (kind, n) in KINDS.iter().zip(kinds) {
            assert!(n > 0, "{kind:?} never met");
        }
        for (coding, n) in CODINGS.iter().zip(codings) {
            assert!(n > 0, "{coding}: never drawn");
        }
        for (n, &count) in framings.iter().enumerate() {
            assert!(count > 0, "framing {n}: never written");
        }
        assert!(refused > 0 && slow > 0 && appended > 0);
        assert!(most_rows > 8, "{most_rows} rows at most");
    }

    /// Exercises warm multi-strip `Scratch` reuse across varying widths,
    /// codings, bit orders, readings, and shrinking `Limits::working` caps,
    /// plus `Encoder::push_row` transcoding (clean, replaced rows, interleaved
    /// `push`/`push_row`, and `Unencodable::Width` refusals).
    #[test]
    fn random_scratch_and_push_row_keep_every_promise() {
        use crate::{
            Align, BitOrder, DamagedRowPolicy, Limits, Options, Params, Polarity, Reading,
            Replacement, Scratch, Unencodable, encode,
        };

        let mut seed = 0x243f_6a88_85a3_08d3u64;
        let mut dec_ws = Scratch::new();
        let mut enc_ws = Scratch::new();
        let mut width_refusals = 0usize;
        let mut working_caps = 0usize;
        let mut replaced_transcoded = 0usize;

        for i in 0..500 {
            let width = 1 + u32::from(noise(&mut seed, 1)[0]) % 64;
            let rows = 1 + u32::from(noise(&mut seed, 1)[0]) % 8;
            let stride = (width as usize).div_ceil(8);
            let pixels = noise(&mut seed, rows as usize * stride);
            let polarity = Polarity::from_black_is_1(i % 2 == 0);
            let bit_order = if i % 3 == 0 {
                BitOrder::LsbFirst
            } else {
                BitOrder::MsbFirst
            };
            let src_params = match i % 4 {
                0 => Params::group4(width, polarity)
                    .with_bit_order(bit_order)
                    .with_rows(rows),
                1 => Params::new(Coding::Group3, width, polarity)
                    .with_align(Align::RowStart)
                    .with_end_of_block(false)
                    .with_bit_order(bit_order)
                    .with_rows(rows),
                2 => Params::new(Coding::Group3, width, polarity)
                    .with_end_of_line(true)
                    .with_align(Align::EndOfLine)
                    .with_end_of_block(false)
                    .with_bit_order(bit_order)
                    .with_rows(rows),
                _ => Params::new(Coding::Group3Mixed { k: 2 }, width, polarity)
                    .with_end_of_line(true)
                    .with_end_of_block(false)
                    .with_bit_order(bit_order)
                    .with_rows(rows),
            };
            let mut coded = Vec::new();
            enc_ws.encode(&pixels, &src_params, &mut coded).unwrap();

            // Transcode into Group 4 (alternating MSB/LSB) via `push_row`,
            // interleaving `push` on odd rows.
            let dst_params = Params::group4(width, polarity)
                .with_bit_order(if i % 2 == 0 {
                    BitOrder::LsbFirst
                } else {
                    BitOrder::MsbFirst
                })
                .with_rows(rows);
            let mut expected = Vec::new();
            encode(&pixels, &dst_params, &mut expected).unwrap();

            let mut out = Vec::new();
            let reading = if i % 4 == 1 {
                Reading::Tiff
            } else {
                Reading::Strict
            };
            let mut dec = dec_ws
                .decoder(&coded, &src_params, &Options::DEFAULT.with_reading(reading))
                .unwrap();
            let mut enc = enc_ws.encoder(&dst_params).unwrap();
            let mut idx = 0usize;
            while let Some(row) = dec.next_row() {
                assert_eq!(row.columns(), width);
                if idx.is_multiple_of(2) {
                    enc.push_row(&row, &mut out).unwrap();
                } else {
                    enc.push(&pixels[idx * stride..(idx + 1) * stride], &mut out)
                        .unwrap();
                }
                idx += 1;
            }
            assert!(dec.finish().is_complete());
            enc.finish(&mut out).unwrap();
            assert_eq!(out, expected);

            // Width mismatch refusal leaves `enc` and buffer untouched.
            let other_width = if width == 1 { 2 } else { width - 1 };
            let other_params = Params::group4(other_width, polarity).with_rows(1);
            let mut other_coded = Vec::new();
            enc_ws
                .encode(
                    &pixels[..other_params.stride()],
                    &other_params,
                    &mut other_coded,
                )
                .unwrap();
            let mut other_dec = dec_ws
                .decoder(&other_coded, &other_params, &Options::DEFAULT)
                .unwrap();
            let other_row = other_dec.next_row().unwrap();
            let mut probe = enc_ws.encoder(&dst_params).unwrap();
            let mut buf = Vec::new();
            assert_eq!(
                probe.push_row(&other_row, &mut buf),
                Err(Unencodable::Width {
                    expected: width,
                    actual: other_width,
                })
            );
            assert!(buf.is_empty());
            drop(probe);
            let _ = other_dec.finish();
            width_refusals += 1;

            // Shrinking `Limits::working` on warm `dec_ws` enforces `Cap::Working`.
            let tight = Options::new(Limits::DEFAULT.with_working(8));
            let scanned = dec_ws.scan(&coded, &src_params, &tight).unwrap();
            if scanned.end == End::Cap(Cap::Working) {
                working_caps += 1;
            }

            // Damaged Group 3 transcode with `push_row` matches painting + `encode`
            // across all four `Replacement` policies.
            if i % 4 >= 2 && coded.len() > 3 {
                coded[2] ^= 0x55;
                let opts = Options::DEFAULT
                    .with_damaged_rows(u32::MAX)
                    .with_damaged_row_policy(DamagedRowPolicy::DEFAULT.with_replacement(
                        [
                            Replacement::PreviousIfSoundElseWhite,
                            Replacement::RepeatPrevious,
                            Replacement::White,
                            Replacement::KeepPartial,
                        ][(i / 4) % 4],
                    ));
                let mut painted = Vec::new();
                let mut transcoded = Vec::new();
                let mut d = dec_ws.decoder(&coded, &src_params, &opts).unwrap();
                let mut e = enc_ws.encoder(&Params::group4(width, polarity)).unwrap();
                while let Some(row) = d.next_row() {
                    row.append_to(&mut painted);
                    e.push_row(&row, &mut transcoded).unwrap();
                }
                let done = d.finish();
                let written = e.finish(&mut transcoded).unwrap();
                assert_eq!(written.rows, Some(done.rows));
                let mut want_dmg = Vec::new();
                encode(&painted, &written, &mut want_dmg).unwrap();
                assert_eq!(transcoded, want_dmg);
                if done.replaced > 0 {
                    replaced_transcoded += 1;
                }
            }
        }
        assert_eq!(width_refusals, 500);
        assert!(working_caps > 0, "never hit Cap::Working on warm scratch");
        assert!(replaced_transcoded > 0, "never transcoded a replaced row");
    }
}
