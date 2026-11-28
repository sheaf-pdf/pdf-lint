# pdf-ccitt

The CCITT fax codings, ITU-T T.4 (Group 3) and T.6 (Group 4), as a PDF's `/CCITTFaxDecode` filter has them (ISO 32000-2 §7.4.6): a codec between packed rows of 1-bit pixels and coded bytes, `#![no_std]` with `alloc`, with no dependency on any PDF object model.

**This first cut gives the parameters alone.** Inside it is what the coders will stand on: the code words, the tables built from them and checked as the crate is compiled, and a bit writer and reader. The coders, an encoder and then a decoder, are to follow; nothing here codes a pixel yet. For decoding a PDF's fax images today, see [pdf-images](https://crates.io/crates/pdf-images) or [pdfs](https://crates.io/crates/pdfs).

## Key Capabilities

- **One value travels with the coded bytes (`Params`):** Fax-coded data doesn't hold its width, its coding, whether an end-of-block pattern ends it or which bit value is black. `Params` holds all of it: the `Coding`, the columns, the rows where they're known, the `Polarity`, end-of-line codes, `Align`, and the end-of-block pattern.
- **A PDF's `/DecodeParms` both ways (`DecodeParms`):** ISO 32000-2 Table 11's eight keys by their names, `Default` giving the table's defaults. Each integer goes in as it was read, with no cast. `Params::from` reads them (`/K` by its sign alone, `/Rows 0` as not known, a width or a row count outside a `u32` settled one way for every caller) and `Params::decode_parms` writes them back.
- **Polarity said, never assumed (`Polarity`):** `WhiteIs1` and `BlackIs1`, each named for the pixel a 1 bit is, as `/BlackIs1` is, with no default.
- **Packed rows:** One bit a pixel, the leftmost in the high bit, each row a whole number of bytes (`Params::stride`), a PDF image's sample layout.
- **Code tables checked as they're built:** The code words are typed once, as ITU-T T.4's tables print them, and every table is built from them by `const fn`. A word that breaks the set's prefix-freeness, its Kraft sum or its run length stops the build; the tests hold the run codes and the mode codes to a second typing from T.6's tables and to an outside decoder.
- **`no_std` with `alloc`, no `unsafe`:** `#![no_std]`, built for `thumbv6m-none-eabi` in CI, with `unsafe` forbidden. It uses `alloc`, so a target without `std` brings a global allocator.

## Quickstart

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

- **Plain values in:** Reading a `/DecodeParms` dictionary (absent keys, references, values of another type) is the caller's; `DecodeParms` is plain integers and booleans, each integer as it was read.
- **Integers out of range:** `Params::from` reads a `/Columns` or `/Rows` below 0 as 0 and keeps one past `u32::MAX` as `u32::MAX`. `/Columns 0` stays a row of no pixels: a caller that reads it as the image's own width sets that width first.
- **Two round-trip exceptions:** `Params::from(p.decode_parms())` is `p` but for rows stated as `Some(0)`, which come back not known (`/Rows 0` says that), and a `Coding::Group3Mixed` `k` of 0, which comes back as 1.
- **`/DamagedRowsBeforeError`** is what a reader tolerates, not of the data, so `Params` doesn't keep it.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
