# ccitt

The CCITT fax codings, ITU-T T.4 (Group 3) and T.6 (Group 4): a standalone `#![no_std]` codec (with `alloc`) between packed rows of 1-bit pixels and coded bytes, with PDF `/CCITTFaxDecode` (ISO 32000-2 §7.4.6) and PDFium support in `ccitt::pdf`, TIFF 6.0 / Class F (RFC 2306) tag support in `ccitt::tiff`, and no dependency on any PDF or TIFF container model.

**It encodes and decodes Group 4 and Group 3**: T.6's coding of each row against the row above it, and T.4's two, each row coded alone or, in the mixed coding, alone or against the row above as a tag bit says, in either `BitOrder::MsbFirst` or `BitOrder::LsbFirst` byte bit order (TIFF `FillOrder = 1` or `2`). `encode` a page at once and `Encoder` rows as they come; `decode` a block at once, `decode_into` into a buffer of the caller's, `scan` its rows counted and none made, and `Decoder` a row at a time; each in any of the three codings, and read strictly (`Reading::Strict`), as TIFF 6.0 specifies (`Reading::Tiff`), or as PDFium reads it (`Reading::Pdfium`). To read a PDF's fax images from their dictionaries, see [pdf-images](https://crates.io/crates/pdf-images) or [pdfs](https://crates.io/crates/pdfs), which decode them with this crate, by the strict reading under ISO 32000-2's rules and by PDFium's under PDFium's; to find where an inline image's fax data ends as PDFium ends it, [pdf-content-streams](https://crates.io/crates/pdf-content-streams)' `image-ends` feature; and to put a Group 4 image in a PDF, pdf-images' `encode_ccitt_g4`, which writes the image's dictionary around these bytes.

## Key Capabilities

- **Encoding, Group 4 and Group 3 (`encode`, `Encoder`):** T.6's coding procedure (§2.2.4) leaves an encoder no choice, so the bytes are the same on every target and the same as any encoder's that follows it; in Group 3 a row coded alone is its runs (T.4 §4.1.1), and the mixed coding codes the first row and every `k`th after it alone and no other (§4.2.1.1), so the bytes are a function of the pixels and the parameters there too. A page at once, or rows as they come: any number at a push, rows padded past a row's bytes taken in place (`push_strided`), every whole byte appended as it's coded, so fewer than 8 bits are held between pushes. The end-of-block pattern by default (Group 4's end-of-facsimile block, Group 3's return to control), left out on request, then zero bits to a byte. Each gives back the `Params` that read the block back, its rows counted, for the image's `/DecodeParms`.
- **Group 3's framings, twelve:** in the one-dimensional coding, rows one after another; each padded to a byte (`Align::RowStart`, TIFF's compression 2); each after an end-of-line code (T.4 §4.1.2); or each after a code ended on a byte by the zeros before it (`Align::EndOfLine`, TIFF 6.0's fill, T4Options bit 2), the first code among them. In the mixed coding the last two, each code followed by its row's tag bit (§4.2.2). Each with T.4's return to control after the last row or without it: six codes, the first the last row's own, each tagged 1 in the mixed coding (§4.1.4, §4.2.4), the five after the first unfilled. No code after the last row where no pattern follows, and no rows is the pattern alone, or nothing.
- **A block that ends itself where its height is known:** an `Encoder` told its rows ends the block in the push that brings the last of them, so there is nothing left to forget; one not told is ended by `finish`, which consumes it and gives the rows it counted. A push after `finish` doesn't compile, and one past the last stated row is refused.
- **A row's changes found a word at a time:** a packed row is read eight bytes at a time, its changes found by bit operations on the word, four words tested at once for no change before any is scanned, so a row costs what its changes do, not its pixels. Either polarity by a mask, so no caller inverts a page first; the bits past the width in a row's last byte never read.
- **Refusals before a bit is written (`Unencodable`):** no columns; parameters it doesn't write; pixels that aren't whole rows; a stride short of a row; a decoded `Row` of another width (`Unencodable::Width`); a row count stated that isn't the rows given, or one past `u32::MAX`. After a refused push the buffer and the encoder are as they were; a refused `finish` leaves the buffer as it was and has used the encoder up, so a row count is stated only where it's sure. For the parameters it writes, with whole rows, as many as are stated and no more than a `u32` counts, there's none: every bit pattern is an image. Any `u32` width, with no arithmetic that overflows and no panic on any input, memory aside (Scope).
- **Reusable scratch buffers and direct transcoding (`Scratch`, `Encoder::push_row`):** `Scratch` holds reusable internal row buffers (0 bytes allocated until first used, no strip state carried between calls) with symmetric methods (`encode`, `encoder`, `decode`, `decode_into`, `decode_into_with`, `scan`, `scan_with`, `decoder`, `decoder_with_sink`, plus `Encoder::with_scratch` and `Decoder::with_scratch`) so multi-strip and tiled TIFFs allocate nothing after the first strip while strictly enforcing `Limits::working` on reuse. `Encoder::push_row(&Row)` codes a decoded row straight from a `Decoder` without painting to packed bits or scanning for changes (for lossless G3/MH → G4 transcoding), interleaving freely with `push` and `push_strided`.
- **Decoding, Group 4 and Group 3 (`decode`, `decode_into`, `scan`, `Decoder`):** T.6's coding read back, whichever of its modes a writer took, and T.4's two: rows coded alone, each its runs, and the mixed coding, each row alone or against the row above as its tag bit says, whatever `/K` the data was written with. Three levels over one loop, each under any reading (`Reading`, in `Options`): a block at once, its rows clean or an `Error` that holds what decoded; the rows appended to the caller's `Vec`, or counted with no pixel made, each giving a `Decoded` (the rows, the bytes of the data read, and why it ended: the end-of-block pattern, the rows stated, the data's end, a cap, or a fault); or a row at a time, each painted into the caller's own layout (`Row::paint`), each byte written once. Either `Polarity` by a mask, and the bits past the width 0.
- **The framing a PDF's filter allows (ISO 32000-2 Table 11):** end-of-line codes between rows taken whatever `/EndOfLine` says, with their fill, and a missing one said where they're promised; in the mixed coding a tag bit after each code and before every row; rows that start on a byte, the bits before them skipped whatever they hold, and in Group 3 the two layouts T.4's fill allows (the pad before a code, or fill that ends the code on the byte) read; the end-of-block pattern, Group 4's end-of-facsimile block and Group 3's return to control, six codes, two to five said as codes that repeat and ending nothing; and a stated `/Rows` never passed, nothing after its last row read but the codes that are the block's own where they're next (the pattern where it's promised, and in Group 3 the last row's own end-of-line code), each looked for in 32 bits and no further, so data may run on into bytes that aren't its own (`Decoded::read`, `Decoded::ended`) and a call costs what it reads, whatever follows, but where damaged rows are tolerated (Scope).
- **Faults to a sink, each with its place (`Sink`, `Fault`, `FaultKind`):** damage in the data is no error. Each fault, its kind, its row and the bit its code begins at, is given as it's met to a sink of the caller's (`decode_into_with`, `scan_with`, `Decoder::with_sink`): `()` wants none, and the decoder skips the work that only finds a fault, the rows and the `Decoded` the same; an `Option<Fault>` keeps the first and wants none after it; a `Vec<Fault>` keeps every one. Under the strict reading, seven kinds are damage a row can't be read past and end a decode (`End::Fault`), the rows ending with the last whole row before the fault, as ISO 32000-2 has the filter correct nothing (§7.4.6), unless damaged rows are tolerated (next); the rest leave the pixels determined. Under PDFium's none ends a decode (next but one). A `Decoder` given a sink of its own shows it between rows (`Decoder::sink`) and gives it back (`Decoder::finish_with_sink`). What's refused (`Refused`) is about the parameters alone, before anything is read.
- **Damaged rows tolerated, PDF and TIFF Class F (`Options::damaged_rows`, `Options::damaged_row_policy`):** under `Reading::Strict` and `Reading::Tiff`, in Group 3 with end-of-line codes promised: a damaged row's end is found at the next end-of-line code, on the bits, and `DamagedRowPolicy` chooses both the replacement strategy (`Replacement`: `PreviousIfSoundElseWhite` by default per ISO 32000-2 Table 11, or `RepeatPrevious`, `White`, `KeepPartial`) and whether `damaged_rows` bounds total damaged rows (`DamagedRowScope::Total`, default) or consecutive damaged rows (`DamagedRowScope::Consecutive`, RFC 2306 Class F). Each replaced row emits `FaultKind::Replaced`, is marked (`Row::is_replacement`), and updates both `Decoded::replaced` (TIFF tag 326 `BadFaxLines`) and `Decoded::max_consecutive_replaced` (TIFF tag 328 `ConsecutiveBadFaxLines`). 0, tolerating none, by default (Scope).
- **TIFF 6.0 and Class F strips (`ccitt::tiff`, `BitOrder`, `Reading::Tiff`):** `TiffParams` maps TIFF tags (`Compression` 2/3/4, `FillOrder` 1/2 via `BitOrder::{MsbFirst, LsbFirst}`, `T4Options` tag 292, `T6Options` tag 293, `Photometric` tag 262) into validated `Params` and `Options` (`to_params`, `to_options`, `to_decode`) and back (`from_params`), refusing unsupported uncompressed mode (bit 1) with `Refused::Format`. `BitOrder::LsbFirst` reverses bit order per byte without lookup tables or MSB-first overhead. `Reading::Tiff` tightens Compression 2 (Modified Huffman) strips to TIFF 6.0 §10 (no EOL/RTC recognition; non-zero row-end pad bits ignored). `Photometric` enforces TIFF 6.0's rule that CCITT white/black runs always code raw samples 0/1 (`Polarity::BlackIs1`) unless the caller explicitly opts into visual inversion via `TiffParams::with_invert_black_is_zero(true)`.
- **PDFium's reading (`Reading::Pdfium`, `pdf::DecodeParms::pdfium_params`, `pdf::DecodeParms::pdfium_inline_params`):** the rows PDFium's fax decoder gives of any data, as of chromium/8152, and where it stops, so that a caller draws what a viewer built on PDFium draws, and finds where PDFium ends an inline image. A row is read as far as its codes go and given as painted so far, whatever ends it, and what follows is read as the next row; no fault ends a decode, though each is still said, by the strict reading's names for the same bits; no end-of-block pattern is read, promised or not; eleven zeros or more and a one are taken before each row, and after it where codes are promised; rows on a byte are put on one until the bits to it aren't zeros; and `Decoded::read` is where PDFium's decoder stops. `pdf::DecodeParms::pdfium_params` makes the parameters PDFium draws an image under from its `/DecodeParms`: `/K`, `/Columns` and `/Rows` held in 32 bits, the image's width where `/Columns` is 0, the image's own height of rows, as PDFium asks its decoder for them whatever `/Rows` says, and what PDFium makes no decoder of refused (`Refused::Pdfium`); `pdf::DecodeParms::pdfium_inline_params` makes the same with the rows PDFium's decoder is made with (`/Rows`, or the height where that's 0 or past 65,535), which `scan` reads to find where an inline image's data ends. Held case by case to what the pinned PDFium answers (Scope), and on any bytes to a second reader of the same rules, written apart and slow on purpose, a bit at a time: on every pair of rows to 10 pixels wide the encoder codes in Group 4 and every row to 16 wide and pair to 8 in each of its twelve Group 3 framings, the narrowest cut at every bit and with each bit turned, and in a fuzz target of its own; and every block the encoder writes, its rows stated, is read as its pixels with no fault.
- **Caps, each the caller's, with defaults (`Limits`, `Options`):** 256 MiB of rows and 16 MiB of working memory unless set otherwise; a cap reached is said (`End::Cap`) and never guessed past. Nothing is allocated from a stated width or height, nor for rows not yet decoded, and no room is given past a cap (for the moment a row's room or the caller's buffer grows, an allocator that can't grow a block where it is holds the old room beside the new: the decoder up to half as much again as the working cap, the buffer its old room beside its new, each within the output cap); work follows the bits read and the bytes painted; and no bytes at any `u32` width panic or overflow, `u32::MAX` columns among them.
- **One value travels with the coded bytes (`Params`):** Fax-coded data doesn't hold its width, its coding, whether an end-of-block pattern ends it, its bit order, or which bit value is black. `Params` holds all of it: the `Coding`, the columns, the rows where they're known, the `Polarity`, end-of-line codes, `Align`, the end-of-block pattern, and `BitOrder`.
- **A PDF's `/DecodeParms` both ways (`ccitt::pdf::DecodeParms`):** ISO 32000-2 Table 11's eight keys by their names, `Default` giving the table's defaults. Each integer goes in as it was read, with no cast. `Params::from` and `DecodeParms::to_params` read them (`/K` by its sign alone, `/Rows 0` as not known, a width or a row count outside a `u32` settled one way for every caller), `DecodeParms::damaged_rows` gives `/DamagedRowsBeforeError` as the decoder's options take it, settled the same way, and `DecodeParms::from_params` / `DecodeParms::from` write them back. `DecodeParms::pdfium_params` and `DecodeParms::pdfium_inline_params` read them as PDFium does for an image of a given size.
- **Polarity said, never assumed (`Polarity`):** `WhiteIs1` and `BlackIs1`, each named for the pixel a 1 bit is, as `/BlackIs1` is, with no default. `/BlackIs1` is the filter's key alone: a PDF image shows a 1 sample white unless its own dictionary says otherwise, so an image whose 1 bits are black takes `/Decode [1 0]` beside `/BlackIs1 true` to show them black (ISO 32000-2 §8.9.5.2; §8.9.6.2 for a stencil mask).
- **Packed rows:** One bit a pixel, the leftmost in the high bit, each row a whole number of bytes (`Params::stride`), a PDF image's sample layout.
- **Code tables checked as they're built:** The code words are typed once, as ITU-T T.4's tables print them, and every table is built from them by `const fn`. A word that breaks the set's prefix-freeness, its Kraft sum or its run length stops the build; the tests hold the run codes and the mode codes to a second typing from T.6's tables and to an outside decoder, and the encoder's bytes to a slow encoder written apart from T.6 on every pair of rows to 10 pixels wide, to the `fax` crate's and libtiff's on generated pages, and to T.4's worked examples, each page read back whole by an outside decoder, one 70,000 pixels wide among them; a fuzz target holds every promise on any rows. In Group 3 the encoder's bytes are held to a slow writer of T.4's framings, written apart, on every row coded alone to 16 pixels wide under the eight one-dimensional framings and every pair of rows to 8 wide under the four mixed ones, by cadences of 1 and 2, each block read back by the decoder and by an outside decoder; its cadence, each framing of two rows, the fill from each place in a byte and every promise of the calls, in every framing, are tests of their own; on generated pages an outside decoder reads each framing back, the pages code to lengths recorded beside Group 4's, and libtiff's strips are the encoder's bytes in each form libtiff writes, compression 2 among them; and a fuzz target holds every promise on any rows in every framing. The decoder is held to the encoder on every pair of rows to 10 pixels wide, both ways and under each polarity, on runs of every length to 10,500 pixels, and on runs about 2¹⁶ and 2³¹ and up to 2³² − 1; in Group 3, to a slow writer of T.4's framings on every row coded alone to 16 pixels wide under five framings and every pair of rows to 8 wide in the mixed coding, the second alone or against the first, each block read by an outside decoder to the same rows; to each way a block can end, in each coding; to the fault, row and bit of each kind of damage; to an outside decoder's rows and to libtiff's strips on generated pages, in Group 4 and in Group 3 (each coding in eight framings beside the outside decoder; libtiff's four Group 3 forms and TIFF's compression 2), every page the encoder codes read back; and a fuzz target holds it to what every call promises on any bytes, under any parameters and caps, in Group 4 and in Group 3, rows framed as T.4 has them decoding to their pixels, and to the outside decoder's rows. The damaged-row rule is held to each of the clause's cases, a test each (the previous row, then white, the count, the stop), and to what it leaves unsaid as read here; and the fuzz target reads every Group 3 input again with damaged rows tolerated, the rows before the first replacement those with none, and holds rows framed with a code after each, their lines then holding bits that are no code, to a row each.
- **`no_std` with `alloc`, no `unsafe`:** `#![no_std]`, built for `thumbv6m-none-eabi` in CI, with `unsafe` forbidden. It uses `alloc`, so a target without `std` brings a global allocator.

## Quickstart

```rust
use ccitt::{Options, Params, Polarity, decode, encode};

// Three rows of 16 pixels, packed: one bit a pixel, the leftmost in a
// byte's high bit, two bytes a row. Here a 1 bit is black.
let pixels = [
    0b0000_0000, 0b0000_0000,
    0b0011_1100, 0b0000_1111,
    0b0011_1100, 0b0000_1111,
];
let params = Params::group4(16, Polarity::BlackIs1);

let mut coded = Vec::new();
let written = encode(&pixels, &params, &mut coded).unwrap();
// The first row V(0); the second H, white 2, black 4, then H, white 6,
// black 4; the third V(0) at each change; then the end-of-facsimile block.
assert_eq!(coded, [0x97, 0x67, 0x9f, 0x80, 0x08, 0x00, 0x80]);
assert_eq!(written.rows, Some(3));

// And back: the block decoded under the parameters the encoder gave.
let decoded = decode(&coded, &written, &Options::DEFAULT).unwrap();
assert_eq!(decoded, pixels);
```

## Rows as They Come

```rust
use ccitt::{Encoder, Params, Polarity, encode};

// Bands of 8 rows from a scanner, 1,728 pixels wide, each row padded to
// 224 bytes, the page's height not known until the end. A 0 bit is black.
let params = Params::group4(1728, Polarity::WhiteIs1);
let mut band = vec![0xff; 8 * 224];
band[224 * 3 + 100] = 0b1110_0111;
// The padding past each row's 216 bytes isn't read, whatever it holds.
band[224 * 5 + 220] = 0;

let mut encoder = Encoder::new(&params).unwrap();
let mut coded = Vec::new();
for _ in 0..4 {
    encoder.push_strided(&band, 224, &mut coded).unwrap();
}
let written = encoder.finish(&mut coded).unwrap();
assert_eq!(written.rows, Some(32));

// The same bytes as the page encoded at once, each row its 216 bytes.
let rows: Vec<u8> = band.chunks(224).flat_map(|row| &row[..216]).copied().collect();
let mut page = Vec::new();
encode(&rows.repeat(4), &params, &mut page).unwrap();
assert_eq!(page, coded);
```

## Writing Group 3

```rust
use ccitt::pdf::DecodeParms;
use ccitt::{Align, Coding, Options, Params, Polarity, decode, encode};

// Two rows of 8 pixels: a white row, then black from the third pixel to
// the sixth. A 1 bit is black.
let pixels = [0b0000_0000, 0b0011_1100];

// T.4's page: each row coded alone after an end-of-line code, and the
// return to control after the last. The block "Reading Group 3" reads.
let page = Params::new(Coding::Group3, 8, Polarity::BlackIs1).with_end_of_line(true);
let mut coded = Vec::new();
encode(&pixels, &page, &mut coded).unwrap();
assert_eq!(coded, [
    0x00, 0x19, 0x80, 0x0b, 0xb7,
    0x00, 0x10, 0x01, 0x00, 0x10, 0x01, 0x00, 0x10, 0x01,
]);

// The mixed coding, a row coded alone every second row, each code ended
// on a byte, its rows stated and no pattern: a TIFF strip's layout in
// compression 3 with T4Options bits 0 and 2.
let strip = Params::new(Coding::Group3Mixed { k: 2 }, 8, Polarity::BlackIs1)
    .with_end_of_line(true)
    .with_align(Align::EndOfLine)
    .with_end_of_block(false)
    .with_rows(2);
let mut coded = Vec::new();
let written = encode(&pixels, &strip, &mut coded).unwrap();
// Four zeros and a code, the tag 1, white 8; six zeros and a code, the
// tag 0, then H, white 2, black 4, and V(0).
assert_eq!(coded, [0x00, 0x01, 0xcc, 0x00, 0x01, 0x17, 0x70]);

// Fill needs no flag: a PDF dictionary says `/EncodedByteAlign false`, and
// its parameters read the block back.
let parms = DecodeParms::from_params(&written);
assert_eq!((parms.k, parms.end_of_line, parms.encoded_byte_align), (2, true, false));
let decoded = decode(&coded, &Params::from(parms), &Options::DEFAULT).unwrap();
assert_eq!(decoded, pixels);
```

## Damaged Data

```rust
use ccitt::{End, Fault, FaultKind, Options, Params, Polarity, decode_into_with};

// The first example's block with one bit of its third row cleared: two
// V(0) codes, then a V(-1), then ten zeros and a one, which are no code.
let coded = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
let params = Params::group4(16, Polarity::BlackIs1).with_rows(3);

let mut pixels = Vec::new();
let mut faults: Vec<Fault> = Vec::new();
let options = Options::DEFAULT;
let decoded = decode_into_with(&coded, &params, &options, &mut pixels, &mut faults).unwrap();

// The two rows before the fault stand; the row it's in isn't given.
assert_eq!(decoded.rows, 2);
assert_eq!(pixels, [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0000_1111]);
let damage = Fault { kind: FaultKind::Code, row: 2, bit: 26 };
assert_eq!(decoded.end, End::Fault(damage));
assert_eq!(faults, [damage]);
assert!(!decoded.is_complete());
```

## Reading Group 3

```rust
use ccitt::{Coding, End, Options, Params, Polarity, decode_into};

// Two rows of 8 pixels in Group 3's one-dimensional coding, as T.4 frames
// them: an end-of-line code, eleven zeros and a one, before each row; the
// first row white 8 (10011), the second white 2 (0111), black 4 (011) and
// white 2 (0111); then the return to control, six end-of-line codes, the
// first of them the last row's own.
let coded = [
    0x00, 0x19, 0x80, 0x0b, 0xb7,
    0x00, 0x10, 0x01, 0x00, 0x10, 0x01, 0x00, 0x10, 0x01,
];
let params = Params::new(Coding::Group3, 8, Polarity::BlackIs1).with_end_of_line(true);

let mut pixels = Vec::new();
let decoded = decode_into(&coded, &params, &Options::DEFAULT, &mut pixels).unwrap();
assert_eq!(pixels, [0b0000_0000, 0b0011_1100]);
// The rows end at the return to control, which was read, every byte of it.
assert_eq!((decoded.rows, decoded.read, decoded.end), (2, 14, End::EndOfBlock));
```

## Reading as PDFium Does

```rust
use ccitt::pdf::DecodeParms;
use ccitt::{End, Options, Reading, decode_into};

// The damaged block above: its third row's codes, two V(0) and a V(-1),
// are followed by ten zeros and a one.
let coded = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
// An image 16 by 3, its /DecodeParms with no /Rows.
let parms = DecodeParms { k: -1, columns: 16, black_is_1: true, ..DecodeParms::default() };
let params = parms.pdfium_params(16, 3).unwrap();
assert_eq!(params.rows, Some(3));

let options = Options::for_params(&params).with_reading(Reading::Pdfium);
let mut pixels = Vec::new();
let decoded = decode_into(&coded, &params, &options, &mut pixels).unwrap();
// The third row is given as painted: black from 2 to 6, and the black run
// the V(-1) opened at 11 never painted, as twelve bits that are no code
// end the row.
assert_eq!(pixels, [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0000_1111, 0b0011_1100, 0]);
assert_eq!((decoded.rows, decoded.read, decoded.end), (3, 5, End::Rows));
```

## Rows That Never Came

```rust
use ccitt::{Decoder, End, Options, Params, Polarity};

// The first example's block cut after its third byte: the last code of
// its third row is gone, and the end-of-facsimile block.
let coded = [0x97, 0x67, 0x9f];
let params = Params::group4(16, Polarity::BlackIs1).with_rows(3);

// The whole image, its three rows of zeros, each row that comes painted
// in its place.
let mut image = vec![0; 3 * params.stride()];
let mut decoder = Decoder::new(&coded, &params, &Options::DEFAULT).unwrap();
while let Some(row) = decoder.next_row() {
    let at = row.index() as usize * row.stride();
    row.paint(&mut image[at..at + row.stride()]).unwrap();
}
let decoded = decoder.finish();
assert_eq!(decoded.rows, 2);
assert!(matches!(decoded.end, End::Fault(_)));

// The third row never came, and is the zeros it was made of.
assert_eq!(image, [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0000_1111, 0, 0]);
```

## TIFF Strips and `FillOrder`

```rust
use ccitt::tiff::{Compression, FillOrder, T4Options, TiffParams};
use ccitt::{decode, encode};

// Two 8-pixel rows in TIFF Compression 3, 2D mixed with fill bits and
// FillOrder = 2 (LSB-first), white row then four black pixels in the middle.
let pixels = [0b0000_0000, 0b0011_1100];
let strip = TiffParams::new(Compression::Group3, 8)
    .with_rows(2)
    .with_t4_options(T4Options::TWO_DIMENSIONAL | T4Options::FILL_BITS)
    .with_fill_order(FillOrder::LsbToMsb);

let (params, options) = strip.to_decode().unwrap();
let mut coded = Vec::new();
encode(&pixels, &params, &mut coded).unwrap();
assert_eq!(coded, [0x00, 0x80, 0x33, 0x00, 0x80, 0xe8, 0x0e]);

let decoded = decode(&coded, &params, &options).unwrap();
assert_eq!(decoded, pixels);
```

## Multi-Strip Reuse and Direct Transcoding (`Scratch`, `Encoder::push_row`)

```rust
use ccitt::tiff::{Compression, TiffParams};
use ccitt::{Encoder, Options, Params, Polarity, Scratch, decode};

// Two 16-pixel strips in TIFF Compression 2 (Modified Huffman), transcoded
// directly into one Group 4 block without painting or reallocating between strips.
let strip_0_px = [0b0011_1100, 0b0000_1111, 0b0011_1100, 0b0000_1111];
let strip_1_px = [0b1111_0000, 0b0000_0000, 0b0000_0000, 0b1111_0000];
let mh = TiffParams::new(Compression::ModifiedHuffman, 16).with_rows(2);
let (mh_params, mh_opts) = mh.to_decode().unwrap();

let mut scratch = Scratch::new();
let (mut s0, mut s1) = (Vec::new(), Vec::new());
scratch.encode(&strip_0_px, &mh_params, &mut s0).unwrap();
scratch.encode(&strip_1_px, &mh_params, &mut s1).unwrap();

let g4_params = Params::group4(16, Polarity::BlackIs1).with_rows(4);
let mut g4_coded = Vec::new();
let mut encoder = Encoder::new(&g4_params).unwrap();
for strip in [&s0, &s1] {
    let mut decoder = scratch.decoder(strip, &mh_params, &mh_opts).unwrap();
    while let Some(row) = decoder.next_row() {
        encoder.push_row(&row, &mut g4_coded).unwrap();
    }
    assert!(decoder.finish().is_complete());
}
let written = encoder.finish(&mut g4_coded).unwrap();

let decoded = decode(&g4_coded, &written, &Options::DEFAULT).unwrap();
assert_eq!(decoded, [strip_0_px, strip_1_px].concat());
```

## A PDF's `/DecodeParms`

```rust
use ccitt::pdf::{DecodeParms, coding_from_k};
use ccitt::{Align, Coding, Params, Polarity};

// A Group 4 stream's `/DecodeParms`, read from its dictionary by the caller.
let parms = DecodeParms {
    k: -1,
    columns: 2550,
    rows: 3300,
    black_is_1: true,
    ..DecodeParms::default()
};

// What must travel with the coded bytes, in this crate's terms.
let params = Params::from(parms);
assert_eq!(params.coding, Coding::Group4);
assert_eq!(params.polarity, Polarity::BlackIs1);
assert_eq!((params.columns, params.rows), (2550, Some(3300)));
assert!(params.end_of_block);

// Each row of pixels is a whole number of bytes: 2,550 pixels in 319.
assert_eq!(params.stride(), 319);

// And back, as a PDF writes them.
assert_eq!(DecodeParms::from_params(&params), parms);

// As PDFium reads them for an image 2,550 by 3,300: here the same.
assert_eq!(parms.pdfium_params(2550, 3300), Ok(params));

// Group 3, one-dimensional, no end-of-line codes, each row starting on a byte.
let fax = Params::new(coding_from_k(0), 1728, Polarity::WhiteIs1).with_align(Align::RowStart);
let written = DecodeParms::from_params(&fax);
assert_eq!((written.k, written.end_of_line, written.encoded_byte_align), (0, false, true));
```

## Scope

- **What it doesn't write (`Unencodable::Format`):** in Group 4, end-of-line codes or rows padded to a byte, which readers of Group 4 don't agree on. In Group 3: end-of-line codes with rows that start on a byte, as files lay the pad and the code out more than one way and readers don't agree on them all (`Align::EndOfLine`, each code ended on a byte, is read by each); `Align::EndOfLine` with no codes to fill before; the mixed coding with no end-of-line codes, as T.4 has the tag bit follow a code (§4.2.2); a `k` of 0, which is no cadence; and uncompressed mode, in any coding. A row is never coded alone sooner than the cadence says, though T.4 allows it (§4.2.1.1).
- **What it doesn't read:** uncompressed mode (T.6 §2.3.1, T.4 Table 4, TIFF `T4Options`/`T6Options` bit 1) and the other extension codes, in any coding, which end decoding strictly (`FaultKind::Uncompressed`, `FaultKind::Extension`) and are refused by `tiff::TiffParams::to_params` (`Refused::Format`); as PDFium reads, a row's two-dimensional prefix and its three bits are taken and the row goes on. Which of T.6's modes a writer took where it allows more than one isn't checked, nor whether the mixed coding's rows keep to its `k`. After the last row stated, an end-of-block pattern with more than 20 fill zeros before any of its codes isn't looked for further: it's left unread, and said as data after the rows (`FaultKind::DataAfterRows`); Group 3's last row's own code with more is left unread, and no fault. `Decoder::new` itself reads every `Coding`, `Align`, and `BitOrder`.
- **Group 3, read strictly:** an end-of-line code is eleven zeros or more then a one, the zeros before the eleventh its fill (T.4 §4.1.2, §4.1.3), wherever it's met between rows; the data has codes where `/EndOfLine` promises them or the data opens with one. In the mixed coding a tag bit follows each code, 1 for a row coded alone (§4.2.2), and a row with no code before it has its tag alone; no tag is taken from the pad to the data's last byte's end, so a block's last code may go without one; a first row tagged 0 is read against a white row, and said (`FaultKind::FirstRow`). The end-of-block pattern is the return to control, six codes one after another (§4.1.4, §4.2.4), the sixth's tag taken where it's a 1: **two to five are no pattern** but codes that repeat, said once with their count (`FaultKind::RepeatedEndOfLine`), the rows after them decoding, and a promised pattern said to be missing too where the data or the rows stated end there; of seven or more the first six are the pattern and the rest isn't read. Rows on a byte are read in the two layouts T.4's fill allows, where the data has codes: the pad after a row's data so that its code begins on a byte, and fill that ends each code on a byte (TIFF's fill bit), the zeros before a code being its fill, the pad skipped only where no code is next; and rows on a byte with no codes, the pad skipped before each. Codes that end on a byte are read so only where the data has codes: with none promised and none opening the data, the pad is skipped first, which cuts such a code's fill, and where fewer than eleven zeros are left before its one they're met as the next row's first code, and that row is misread. **A pad between a code and its row isn't read**: zeros after a code can't be told from a row that opens with zero bits, as some white run codes do, and T.4 puts fill before a code, never after one (§4.1.3), so the row's first code is met in them and the row misread. Of the three layouts, PDFium, as of chromium/8152, reads each soundly one way and can misread it the other, as after a row it takes a code where codes are promised and then the bits to the byte only where they're zeros, putting no row on a byte again once they aren't: the pad before each code is read where no codes are promised, and where they are, a row that opens with zeros to the byte's end after its code loses them; fill that ends each code on the byte is read where codes are promised, and where they aren't, a code is lost where the skip leaves fewer than eleven zeros before its one; and zeros between a code and its row are skipped with the code after each row where codes are promised, so that only the first row is read from them, and where none are promised every row is. A row read from the wrong bit may be misread, and the rows after it with it. Where the data has codes and a row's own is missing, the row's pad and the zeros its first code opens with (in the mixed coding the tag's 0 among them) are read as a code wherever they come to eleven or more, and the row is misread: a row opening with a white run of 13, 23, 47 or 48 pixels after a pad of 7 bits, of 22, 45 or 46 after 6 or 7, of 29 or 30 after 5 to 7, or of 1792 or more after 4 to 7 (T.4 Tables 2 and 3), and in the mixed coding a row tagged 0 opening with the pass code after 7, a vertical code of two pixels either way after 6 or 7, or of three after 5 to 7 (Table 4). After the last row stated, the last row's own code (§4.1.2, Figures 2 and 9) is read where the data has codes and it's next, in the mixed coding with its tag, and it's no fault where it isn't. **A damaged row ends the decode**, the rows before it standing, as in Group 4, unless damaged rows are tolerated (next).
- **Damaged rows, tolerated (`Options::damaged_rows`, `Options::damaged_row_policy`):** under `Reading::Strict` and `Reading::Tiff`, in Group 3 with end-of-line codes promised (ISO 32000-2 Table 11's `/DamagedRowsBeforeError`, and TIFF Class F's `BadFaxLines` / `ConsecutiveBadFaxLines`): a row is damaged where its decode meets a fault a row can't be read past (`FaultKind`'s first seven), which is said; its end is the first end-of-line code from the row's first bit, found on the bits, not the code words, so it can begin up to three bits before the code the fault names (a code that ends in zeros, then more of them, T.4 Table 4 note 4); `DamagedRowPolicy` (`Options::damaged_row_policy`) chooses both what replaces the row (`Replacement`: by default `PreviousIfSoundElseWhite` per Table 11 — the row before it where decoded sound else white; or `RepeatPrevious`, `White`, `KeepPartial`) and how the budget is counted (`DamagedRowScope`: by default `Total` over the whole decode per Table 11, or `Consecutive` for a run of consecutive damaged rows per RFC 2306 Class F). `FaultKind::Replaced` is said, at that code, the row is marked (`Row::is_replacement`) and counted (`Decoded::replaced` and `Decoded::max_consecutive_replaced`), so a caller who'd sooner have something else there puts it there, and reading goes on at the code, the next row's start, so that six from it are the return to control. Past the budget (total or consecutive), the next damaged row ends the decode at its fault. A damaged row with no end-of-line code after it before the data's end ends the decode as with none tolerated: its end isn't found. A row the data ends inside ends it so, but where its bits make an end-of-line code before the data's end, as a code that ends in zeros and then the one-dimensional extension's prefix do: that code is its end. A replaced row's fault is named by its own bits, to that code's end: where the code is a code word's three zeros and that prefix, the three bits that would say which extension it opens are the next row's or past the block, so it's `FaultKind::Extension` whatever they are, the data's end among them too: no bit after a replaced row's code names its fault. A row coded against the row above after a replacement is read against the replacement, the row above it in the image, where T.4 has the damage run to the next row coded alone (§4.2.1.1); the clause doesn't say. `decode` gives an image with rows replaced as unclean, a fault having been said. **Under the rule a row is a line**, what lies between two end-of-line codes, as the clause has a damaged row end at one, **where the data has lines**: a code with a row before it and row data after it shows that it has. There a row whose codes come to the width and are followed by more before the next code, a line longer than a row, is damaged too, `FaultKind::Overrun` at the bit after its last code, and replaced with what follows it, where with none tolerated it stands and what follows is read as the next row. So a code missing between two sound rows makes them one replacement, a row short of what none tolerated gives; and a long line is one replacement, not a row and a replacement for its tail with every row after it one too low. **Data flagged as having codes that has none between its rows has no lines**, whatever codes end it, the end-of-block pattern among them: its rows stand one after another, each after the first said to have no code before it (`FaultKind::NoEndOfLine`), as with none tolerated. So until a code between rows is met, what follows a row with no code after it is read ahead as rows, as far as a code, the rows stated or a cap: where those are whole and the code after them ends the data, or the rows stated or a cap end them, they stand; where row data follows that code, it's a line's end, and the row and what follows it to that code are one line, damaged; and a row followed at once by what is no row is damaged with it either way. The last row stated is never looked past, and a long row with no end-of-line code after it before the data's end stands. A line with no data, two codes one after another, is no row under the rule either, but codes that repeat (`FaultKind::RepeatedEndOfLine`), so the rows after it come a row up on where a row for each line would have them; in the mixed coding that's after a code tagged 1, and after one tagged 0 it's an empty row coded against the row above, damaged and replaced. **What the search costs:** the look for a row's end, or for a code after a row whole at the width, reads on to the next end-of-line code, and where none comes to the data's end, once in a decode at the most, as no code is looked for after a row again once none was found; and the rows read ahead are read once more as they're given. **Bytes after the block:** the look doesn't know where a block ends. Where a row's end is looked for, a damaged row's or, in data that has lines, a row's with no code after it, and the block's own bytes hold no end-of-line code after it, a code in the bytes that follow is taken for it: the row is replaced, where the block alone ends at its fault or lets it stand, and the decode goes on into those bytes, its rows, faults, `Decoded::replaced` and `Decoded::read` then not the block's alone (in data that has shown no line, with the rows stated, rows whole as far as the last of them stand whatever follows). So a caller that tolerates damaged rows gives the decoder the block's own bytes, and one that looks for where a block ends in data that runs on looks with none tolerated. A replaced row is a row like any other under the output cap, and `u32::MAX` tolerates every damaged row.
- **PDFium's reading, and what stays the caller's (`Reading::Pdfium`):** the rows PDFium's fax decoder gives, as of chromium/8152, and where it stops. Before each row, eleven zeros or more and the one after them are taken, wherever they are, and nothing where a one comes within eleven bits; where none comes before the data's end, every bit to it, and no row comes at the data's end. After each row, the same where codes are promised, then, where rows start on a byte, the bits to it where they're zeros, and where they aren't, none, and no row is put on a byte again. Every row stated is read, and after the last nothing more than after any; no end-of-block pattern is ever read, so its codes are read as rows, or what comes of them. In the mixed coding a tag bit opens each row, its cadence not read. A run is a chain of codes, a prefix matched against T.4's tables: one whose sum passes the width ends the row there; a lookup that finds no code takes twelve bits for white and thirteen for black and ends the row, and in a row coded alone every bit through the next one too, which is what codes repeated where a row should be cost, by their count and by `/EndOfLine`. A row coded against the row above ends at a vertical code at or past the width, on a0 or left of it, at a pass with nothing to pass, at seven zeros (twelve bits taken), or at a horizontal pair at or past the width, its second run read even where the first passed it; the two-dimensional extension's prefix and its three bits are taken and the row goes on. The data's end inside a code ends the row there, no zeros past it completing the code. Each row is given as painted, and is the row above for the next: a black run open where the row ended is painted to the width at a vertical code past it or a pass with nothing to pass, and else to a0 and no further. `Decoded::read` is where PDFium's decoder stops, never past the data's end, where the decode ends at the rows stated or the data's end: a cap ends it sooner, and PDFium has none, so `scan` for an inline image's end fits the output cap to the rows stated (`Options::for_params`, under 512 MiB at the most, where the default is 256 MiB), or a decode a cap ended is taken as an end not found. Data that runs on is read into for as many rows as are stated, as PDFium reads an inline image short of its rows into the content after it, so a caller that draws gives the image's own bytes. A `Decoder` has ended once it has given the last row stated, nothing being read after a row that wasn't read with it. Its faults are noted by the strict reading's names, where a row ends early, where bits are taken that are no code, where rows stop being put on a byte and where the data runs out; `decode` is clean where every row came and none was. **What stays the caller's**, as it's PDFium's dictionary's, image layer's or page parser's, for any filter: the values of `/DecodeParms` read as PDFium reads them, every key as an integer, so that one written with a plus sign and past 2,147,483,647 is 0, a real is its integer part, toward 0 (`/K -0.5` is 0), and a flag is true where it's `true` or a number that isn't 0 read so (`/BlackIs1 1`); no image of no data, nor where `pdf::DecodeParms::pdfium_params` refuses, nor where the decoder's rows are fewer bytes than the image's; each row cut, or made white, to the image's width (the image's own height of rows are asked for, which `pdf::DecodeParms::pdfium_params` states); rows that never came, sample 0 under either polarity; and where an inline image ends, PDFium's page parser keeping the bytes to the end of the last word before the next `EI` from the decoder's stop, which `scan` finds under `pdf::DecodeParms::pdfium_inline_params` over everything after `ID`.
- **Rows never decoded aren't made up:** under the strict reading a row partly decoded is never given; under PDFium's a row is given as far as its codes went, as PDFium paints it. Either way no byte is written for a row that didn't come. A caller who wants a whole image makes it of zeros and paints the rows that come, and those that never did are sample 0, whatever the polarity.
- **The caps' defaults:** `Limits::DEFAULT` is 256 MiB of rows (`u64`), each counted as its `Params::stride` whether it's painted or not, and 16 MiB of working memory, two rows' changes at 4 bytes a change, so 8 bytes for each change a row may have, which no row of up to 2,097,152 columns reaches. Each is the caller's to set (`Limits::with_output`, `Limits::with_rows`, `Limits::for_params`, `Options::for_params`, `Limits::with_working`).
- **A collecting sink grows with the faults, and no cap bounds it:** every fault met is given, so a `Vec<Fault>` grows with the faults in the data, 16 bytes each, and data can be made to hold one for each bit read, 128 bytes of faults for a byte of data: where end-of-line codes are promised and none is there, every row after the first is a fault, and a white row is one bit in Group 4 (two in Group 3's mixed coding, a tag and a `V(0)`). Where damaged rows are tolerated, each replaced row is two faults, its own and `FaultKind::Replaced`, and 13 bits at the least (in the mixed coding a code and a tag of 0, then the next code where the row should begin), so under 20 bytes of faults a byte. It's for data that's trusted, or short. A caller who wants a bound keeps the first alone (`Option<Fault>`, as `decode` does) or, say, the first of each kind, in a sink of its own; `()` keeps none.
- **A cadence past 2,147,483,647:** The encoder takes any `k` of 1 or more, and `u32::MAX` codes the first row alone and no other. `/K` is said within a signed 32-bit integer (`pdf::coding_k`), a `k` past 2,147,483,647 as that: a PDF processor may hold its integers in 32 bits (ISO 32000-2 §7.3.3, Annex C), and PDFium reads a `/K` of 2,147,483,648 to 4,294,967,295 as below 0, so the data as Group 4 (as of chromium/8152). No reader takes the cadence from `/K`, only its sign.
- **Widths and heights past 65,535:** The encoder takes any `u32` width and up to `u32::MAX` rows. PDFium's fax decoder takes at most 65,535 columns and rows (`pdf::PDFIUM_MAX_DIMENSION`, as of chromium/8152), which an image's `/Columns` and `/Rows` give it, so PDFium, and so Chrome, draws nothing of a fax image wider or taller than 65,535 pixels whose `/Columns` and `/Rows` are its size: `pdf::DecodeParms::pdfium_params` and `pdf::DecodeParms::pdfium_inline_params` refuse those (`Refused::Pdfium`). Under `Reading::Pdfium` a decoder takes no more columns than that and any count of rows, as PDFium asks its decoder for an image's own height of rows, whatever `/Rows` says: an image taller than 65,535 rows whose `/Rows` is within it is drawn to its last row.
- **Memory:** The encoder holds two rows' changes, 4 bytes a change, each row's with room for 4,092 at first (16 KiB). A row with more grows its room, by doubling and to no more than a change for each of its pixels: on rows that change at every pixel the encoder comes to hold 64 bytes for each of a row's bytes (32 in Group 3's one-dimensional coding, which uses one of the two), and half as much again for the moment a row's room grows. Where that can't be had, the allocator ends the process (or, on a 32-bit target, a `Vec` past `isize::MAX` bytes panics), as for any `Vec` that grows. The coded bytes are appended to the caller's `Vec` and can be several times the pixels on data Group 4 doesn't suit: three times on a checkerboard of single pixels, four on rows of alternate pixels between white rows. A wide row coded alone comes to 4.5 bits a pixel at the worst, on alternate pixels, and in Group 3 each row's code, tag and fill or pad to as many as 20 bits more. The decoder holds two rows' changes too, each with room for 4,092 at first, or what `Limits::working` allows where that's fewer, and grows their room for a denser row to no more than that cap; for the moment a row's room grows it holds the old room beside the new, up to half as much again as the cap, and the 32 bytes of the two rows' ends. Where damaged rows are tolerated it can keep a third row's changes, no more of them than the cap allows a row, from the first time it reads rows ahead: half as much again as the cap.
- **Plain values in:** Reading a `/DecodeParms` dictionary (absent keys, references, values of another type) is the caller's; `pdf::DecodeParms` is plain integers and booleans, each integer as it was read.
- **Integers out of range:** `Params::from` (`pdf::DecodeParms::to_params`) reads a `/Columns` or `/Rows` below 0 as 0 and keeps one past `u32::MAX` as `u32::MAX`. `/Columns 0` stays a row of no pixels: a caller that reads it as the image's own width sets that width first. `pdf::DecodeParms::pdfium_params` holds `/K`, `/Columns` and `/Rows` in 32 bits instead, as PDFium does (2,147,483,648 to 4,294,967,295 below 0, past 32 bits 0), and reads 0 as the image's size. That is of an integer written with no sign: one written with a plus sign and past 2,147,483,647 is 0 to PDFium, and the caller, who holds what was written, gives 0 for it.
- **Five round-trip exceptions (`pdf::DecodeParms`):** `Params::from(pdf::DecodeParms::from_params(&p))` is `p` but for rows stated as `Some(0)`, which come back not known (`/Rows 0` says that); a `Coding::Group3Mixed` `k` of 0, which comes back as 1; a `k` past 2,147,483,647, which comes back as that; `Align::EndOfLine`, which is `/EncodedByteAlign false` and comes back as `Align::Unaligned`, as fill needs no flag and a decoder reads the two alike; and `BitOrder::LsbFirst`, which PDF has no key for and comes back as `BitOrder::MsbFirst`.
- **`/DamagedRowsBeforeError`** is what a reader tolerates, not of the data, so `Params` doesn't keep it: `pdf::DecodeParms::damaged_rows` gives it for `Options::with_damaged_rows`, one below 0 as 0 and one past `u32::MAX` as `u32::MAX`. PDFium never reads it, and under `Reading::Pdfium` it applies to nothing.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
