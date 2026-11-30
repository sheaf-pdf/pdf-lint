# pdf-ccitt

The CCITT fax codings, ITU-T T.4 (Group 3) and T.6 (Group 4), as a PDF's `/CCITTFaxDecode` filter has them (ISO 32000-2 §7.4.6): a codec between packed rows of 1-bit pixels and coded bytes, `#![no_std]` with `alloc`, with no dependency on any PDF object model.

**It encodes Group 4** (T.6's coding of each row against the row above it): `encode` a page at once, `Encoder` rows as they come. A decoder, and Group 3 in both directions, are to follow; for decoding a PDF's fax images today, see [pdf-images](https://crates.io/crates/pdf-images) or [pdfs](https://crates.io/crates/pdfs), and to put a Group 4 image in a PDF, pdf-images' `encode_ccitt_g4`, which writes the image's dictionary around these bytes.

## Key Capabilities

- **Group 4 encoding (`encode`, `Encoder`):** T.6's coding procedure (§2.2.4) leaves an encoder no choice, so the bytes are the same on every target and the same as any encoder's that follows it. A page at once, or rows as they come: any number at a push, rows padded past a row's bytes taken in place (`push_strided`), every whole byte appended as it's coded, so fewer than 8 bits are held between pushes. The end-of-facsimile block by default, left out on request, then zero bits to a byte. Each gives back the `Params` that read the block back, its rows counted, for the image's `/DecodeParms`.
- **A block that ends itself where its height is known:** an `Encoder` told its rows ends the block in the push that brings the last of them, so there is nothing left to forget; one not told is ended by `finish`, which consumes it and gives the rows it counted. A push after `finish` doesn't compile, and one past the last stated row is refused.
- **A row's changes found a word at a time:** a packed row is read eight bytes at a time, its changes found by bit operations on the word, four words tested at once for no change before any is scanned, so a row costs what its changes do, not its pixels. Either polarity by a mask, so no caller inverts a page first; the bits past the width in a row's last byte never read.
- **Refusals before a bit is written (`Unencodable`):** no columns; parameters it doesn't write; pixels that aren't whole rows; a stride short of a row; a row count stated that isn't the rows given, or one past `u32::MAX`. After a refused push the buffer and the encoder are as they were; a refused `finish` leaves the buffer as it was and has used the encoder up, so a row count is stated only where it's sure. For Group 4 with whole rows, as many as are stated and no more than a `u32` counts, there's none: every bit pattern is an image. Any `u32` width, with no arithmetic that overflows and no panic on any input, memory aside (Scope).
- **One value travels with the coded bytes (`Params`):** Fax-coded data doesn't hold its width, its coding, whether an end-of-block pattern ends it or which bit value is black. `Params` holds all of it: the `Coding`, the columns, the rows where they're known, the `Polarity`, end-of-line codes, `Align`, and the end-of-block pattern.
- **A PDF's `/DecodeParms` both ways (`DecodeParms`):** ISO 32000-2 Table 11's eight keys by their names, `Default` giving the table's defaults. Each integer goes in as it was read, with no cast. `Params::from` reads them (`/K` by its sign alone, `/Rows 0` as not known, a width or a row count outside a `u32` settled one way for every caller) and `Params::decode_parms` writes them back.
- **Polarity said, never assumed (`Polarity`):** `WhiteIs1` and `BlackIs1`, each named for the pixel a 1 bit is, as `/BlackIs1` is, with no default. `/BlackIs1` is the filter's key alone: a PDF image shows a 1 sample white unless its own dictionary says otherwise, so an image whose 1 bits are black takes `/Decode [1 0]` beside `/BlackIs1 true` to show them black (ISO 32000-2 §8.9.5.2; §8.9.6.2 for a stencil mask).
- **Packed rows:** One bit a pixel, the leftmost in the high bit, each row a whole number of bytes (`Params::stride`), a PDF image's sample layout.
- **Code tables checked as they're built:** The code words are typed once, as ITU-T T.4's tables print them, and every table is built from them by `const fn`. A word that breaks the set's prefix-freeness, its Kraft sum or its run length stops the build; the tests hold the run codes and the mode codes to a second typing from T.6's tables and to an outside decoder, and the encoder's bytes to a slow encoder written apart from T.6 on every pair of rows to 10 pixels wide, to the `fax` crate's and libtiff's on generated pages, and to T.4's worked examples, each page read back whole by an outside decoder, one 70,000 pixels wide among them; a fuzz target holds every promise on any rows.
- **`no_std` with `alloc`, no `unsafe`:** `#![no_std]`, built for `thumbv6m-none-eabi` in CI, with `unsafe` forbidden. It uses `alloc`, so a target without `std` brings a global allocator.

## Quickstart

```rust
use pdf_ccitt::{Params, Polarity, encode};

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

// What the image's `/DecodeParms` is to say, the rows counted.
let parms = written.decode_parms();
assert_eq!((parms.k, parms.columns, parms.rows, parms.black_is_1), (-1, 16, 3, true));
```

## Rows as They Come

```rust
use pdf_ccitt::{Encoder, Params, Polarity, encode};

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

## A PDF's `/DecodeParms`

```rust
use pdf_ccitt::{Align, Coding, DecodeParms, Params, Polarity};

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
assert_eq!(params.decode_parms(), parms);

// Group 3, one-dimensional, with end-of-line codes, each row starting on a byte.
let fax = Params::new(Coding::from_k(0), 1728, Polarity::WhiteIs1)
    .with_end_of_line(true)
    .with_align(Align::RowStart);
let written = fax.decode_parms();
assert_eq!((written.k, written.end_of_line, written.encoded_byte_align), (0, true, true));
```

## Scope

- **What it doesn't write:** Group 3 in either form, yet (`Unencodable::Format`); and in Group 4 end-of-line codes or rows padded to a byte, which readers of Group 4 don't agree on.
- **Widths and heights past 65,535:** The encoder takes any `u32` width and up to `u32::MAX` rows. PDFium's fax decoder takes at most 65,535 columns and rows (`PDFIUM_MAX_DIMENSION`, as of chromium/8152), which an image's `/Columns` and `/Rows` give it, so PDFium, and so Chrome, draws nothing of a fax image wider or taller than 65,535 pixels whose `/Columns` and `/Rows` are its size.
- **Memory:** The encoder holds two rows' changes, 4 bytes a change, each row's with room for 4,092 at first (16 KiB). A row with more grows its room, by doubling and to no more than a change for each of its pixels: on rows that change at every pixel the encoder comes to hold 64 bytes for each of a row's bytes, and half as much again for the moment a row's room grows. Where that can't be had, the allocator ends the process (or, on a 32-bit target, a `Vec` past `isize::MAX` bytes panics), as for any `Vec` that grows. The coded bytes are appended to the caller's `Vec` and can be several times the pixels on data Group 4 doesn't suit: three times on a checkerboard of single pixels, four on rows of alternate pixels between white rows.
- **Plain values in:** Reading a `/DecodeParms` dictionary (absent keys, references, values of another type) is the caller's; `DecodeParms` is plain integers and booleans, each integer as it was read.
- **Integers out of range:** `Params::from` reads a `/Columns` or `/Rows` below 0 as 0 and keeps one past `u32::MAX` as `u32::MAX`. `/Columns 0` stays a row of no pixels: a caller that reads it as the image's own width sets that width first.
- **Two round-trip exceptions:** `Params::from(p.decode_parms())` is `p` but for rows stated as `Some(0)`, which come back not known (`/Rows 0` says that), and a `Coding::Group3Mixed` `k` of 0, which comes back as 1.
- **`/DamagedRowsBeforeError`** is what a reader tolerates, not of the data, so `Params` doesn't keep it.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
