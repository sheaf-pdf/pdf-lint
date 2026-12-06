# ccitt

Standalone `#![no_std]` (+ `alloc`) CCITT fax codec for **ITU-T T.4 (Group 3)** and **ITU-T T.6 (Group 4)** in safe Rust (`#![forbid(unsafe_code)]`), with zero container dependencies.

- **Encode & decode Group 4 and Group 3** (1D Modified Huffman and 2D mixed), in `BitOrder::MsbFirst` or `BitOrder::LsbFirst` (`FillOrder = 1` / `2`).
- **TIFF 6.0 & Class F helpers (`ccitt::tiff`):** maps `Compression` (2/3/4), `FillOrder`, `T4Options`, `T6Options`, and `PhotometricInterpretation` to validated codec parameters, plus `Reading::Tiff` and Class F `DamagedRowPolicy` recovery.
- **PDF `/CCITTFaxDecode` & PDFium helpers (`ccitt::pdf`):** ISO 32000-2 Table 11 `DecodeParms` conversion and `Reading::Pdfium` (matching PDFium as of chromium/8152).
- **Zero-allocation multi-strip reuse & direct transcoding:** reuse internal row buffers across strips or tiles with `Scratch`, and transcode decoded rows straight into an `Encoder` via `Encoder::push_row` without repainting pixels.
- **Hardened for untrusted input:** explicit output and working-memory caps (`Limits`), worst-case encoded-size calculation (`max_encoded_len`), non-fatal fault reporting via `Sink`, and only one dependency (`thiserror`, `default-features = false`).

## Quickstart

Add `ccitt` to `Cargo.toml`, then encode and decode packed 1-bit rows (leftmost pixel in the high bit of each byte):

```rust
use ccitt::{Options, Params, Polarity, decode, encode, max_encoded_len};

// Three rows of 16 pixels (2 bytes/row), 1 bit = black.
let pixels = [
    0b0000_0000, 0b0000_0000,
    0b0011_1100, 0b0000_1111,
    0b0011_1100, 0b0000_1111,
];
let params = Params::group4(16, Polarity::BlackIs1);

let mut coded = Vec::with_capacity(max_encoded_len(&params, 3).unwrap());
let written = encode(&pixels, &params, &mut coded).unwrap();
assert_eq!(written.rows, Some(3));

// Decode back using the exact Params returned by the encoder.
let decoded = decode(&coded, &written, &Options::DEFAULT).unwrap();
assert_eq!(decoded, pixels);
```

## Common Recipes

### TIFF Strips and `FillOrder` (`ccitt::tiff`)

Use `TiffParams` to build `Params` and `Options` (including `Reading::Tiff`) directly from TIFF tags:

```rust
use ccitt::tiff::{Compression, FillOrder, T4Options, TiffParams};
use ccitt::{decode, encode};

let pixels = [0b0000_0000, 0b0011_1100]; // two 8-pixel rows
let strip = TiffParams::new(Compression::Group3, 8)
    .with_rows(2)
    .with_t4_options(T4Options::TWO_DIMENSIONAL | T4Options::FILL_BITS)
    .with_fill_order(FillOrder::LsbToMsb); // FillOrder = 2

let (params, options) = strip.to_decode().unwrap();
let mut coded = Vec::new();
encode(&pixels, &params, &mut coded).unwrap();

let decoded = decode(&coded, &params, &options).unwrap();
assert_eq!(decoded, pixels);
```

### Multi-Strip Reuse and Direct Transcoding (`Scratch`, `Encoder::push_row`)

Hold one `Scratch` across strips or tiles to avoid reallocating row buffers after the first strip, and feed decoded `Row`s directly into an `Encoder` to transcode (for example, TIFF Modified Huffman → Group 4) without painting pixels:

```rust
use ccitt::tiff::{Compression, TiffParams};
use ccitt::{Encoder, Options, Params, Polarity, Scratch, decode};

let strip_0 = [0b0011_1100, 0b0000_1111, 0b0011_1100, 0b0000_1111];
let strip_1 = [0b1111_0000, 0b0000_0000, 0b0000_0000, 0b1111_0000];
let mh = TiffParams::new(Compression::ModifiedHuffman, 16).with_rows(2);
let (mh_params, mh_opts) = mh.to_decode().unwrap();

let mut scratch = Scratch::new();
let (mut s0, mut s1) = (Vec::new(), Vec::new());
scratch.encode(&strip_0, &mh_params, &mut s0).unwrap();
scratch.encode(&strip_1, &mh_params, &mut s1).unwrap();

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
assert_eq!(decoded, [strip_0, strip_1].concat());
```

### PDF `/CCITTFaxDecode` Streams (`ccitt::pdf`)

Convert ISO 32000-2 Table 11 `/DecodeParms` keys into `Params`, using `Reading::Strict` for standard decoding or `Reading::Pdfium` to match PDFium (as of chromium/8152):

```rust
use ccitt::pdf::DecodeParms;
use ccitt::{Options, Params, Reading, decode_into, encode};

let pixels = [0b0000_0000, 0b0011_1100, 0b1111_0000];
let parms = DecodeParms {
    k: -1,
    columns: 8,
    rows: 3,
    black_is_1: true,
    ..DecodeParms::default()
};

// Strict ISO 32000-2 encode & decode:
let params = Params::from(parms);
let mut coded = Vec::new();
encode(&pixels, &params, &mut coded).unwrap();
let mut out = Vec::new();
let strict = decode_into(&coded, &params, &Options::DEFAULT, &mut out).unwrap();
assert!(strict.is_complete() && out == pixels);

// PDFium's reading (resolves /Columns 0, /Rows, and 32-bit /K as PDFium does):
let pdfium_params = parms.pdfium_params(8, 3).unwrap();
let pdfium_opts = Options::for_params(&pdfium_params).with_reading(Reading::Pdfium);
out.clear();
let done = decode_into(&coded, &pdfium_params, &pdfium_opts, &mut out).unwrap();
assert_eq!(done.rows, 3);
assert_eq!(out, pixels);
```

### Streaming Rows and Handling Damaged Data

Stream strided rows into `Encoder` (padding past `Params::stride()` is ignored) or stream decoded rows out of `Decoder` while inspecting faults via a `Sink` without turning damage into an error:

```rust
use ccitt::{Decoder, End, Fault, FaultKind, Options, Params, Polarity, decode_into_with};

// Group 4 block with a corrupted third row:
let coded = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
let params = Params::group4(16, Polarity::BlackIs1).with_rows(3);

// Collect the first fault (`Option<Fault>` stays O(1) memory on untrusted input):
let mut pixels = Vec::new();
let mut first_fault: Option<Fault> = None;
let done = decode_into_with(&coded, &params, &Options::DEFAULT, &mut pixels, &mut first_fault)
    .unwrap();
assert_eq!(done.rows, 2);
assert_eq!(first_fault, Some(Fault { kind: FaultKind::Code, row: 2, bit: 26 }));
assert!(matches!(done.end, End::Fault(_)));

// Or paint decoded rows into a pre-zeroed image buffer a row at a time:
let mut image = vec![0u8; 3 * params.stride()];
let mut decoder = Decoder::new(&coded, &params, &Options::DEFAULT).unwrap();
while let Some(row) = decoder.next_row() {
    let at = row.index() as usize * row.stride();
    row.paint(&mut image[at..at + row.stride()]).unwrap();
}
assert_eq!(decoder.finish().rows, 2);
```

For Group 3 streams with end-of-line codes, enable damaged-row recovery with `Options::with_damaged_rows` and `Options::with_damaged_row_policy` (supporting both ISO 32000-2 Table 11's total cap and TIFF Class F's consecutive-bad-line cap).

## Reference Tables

### TIFF 6.0 / Class F Tag Mapping

`TiffParams` handles the tag-to-parameter mappings below (`to_params`, `to_options`, `to_decode`, and `from_params`), while bad-line counts live on `Decoded` and `Options`:

| Tag | TIFF Name | Value | `ccitt` Mapping (Read & Write) |
|---:|---|---|---|
| 259 | `Compression` | `2` (Modified Huffman) | `Coding::Group3`, `end_of_line: false`, `Align::RowStart`, `end_of_block: false`, `Reading::Tiff` |
| 259 | `Compression` | `3` (Group 3 / T.4) | `Coding::Group3` (or `Group3Mixed` if `T4Options` bit 0), `end_of_line: true`, `end_of_block: false` |
| 259 | `Compression` | `4` (Group 4 / T.6) | `Coding::Group4`, `end_of_line: false`, `Align::Unaligned`, `end_of_block: true` |
| 266 | `FillOrder` | `1` / `2` | `BitOrder::MsbFirst` (default) / `BitOrder::LsbFirst` |
| 292 | `T4Options` | bit 0 / bit 2 / bit 1 | 2D mixed (`Group3Mixed`) / `Align::EndOfLine` (fill) / uncompressed (`Refused::Format`) |
| 293 | `T6Options` | bit 1 | uncompressed mode (`Refused::Format`) |
| 262 | `PhotometricInterpretation` | `0` (`WhiteIsZero`) / `1` (`BlackIsZero`) | Both map to `Polarity::BlackIs1` by default per TIFF 6.0 (CCITT codes raw samples 0/1); opt into visual inversion with `TiffParams::with_invert_black_is_zero(true)` |
| 326 / 328 | `BadFaxLines` / `ConsecutiveBadFaxLines` | count | Reported in `Decoded::replaced` and `Decoded::max_consecutive_replaced`; bounded by `Options::damaged_rows` + `DamagedRowScope::{Total, Consecutive}` |

### Decoder Readings (`Reading`)

| Behavior | `Reading::Strict` (default) | `Reading::Tiff` | `Reading::Pdfium` (as of chromium/8152) |
|---|---|---|---|
| End-of-block (EOFB / RTC) | Ends decode cleanly (`End::EndOfBlock`) | Same (except not recognized in Compression 2) | Never recognized; decoded as row bits |
| Compression 2 (MH) framing | Opportunistic EOLs; non-zero pad flags `Fill` | Strict TIFF 6.0 §10: no EOL/RTC, pad bits ignored | PDF framing (EOLs skipped; alignment disables on non-zero pad) |
| Damaged row | Ends decode (`End::Fault`), unless `damaged_rows > 0` in Group 3 with EOLs | Same as `Strict` (supports `DamagedRowPolicy`) | Never ends decode; emits partial row as painted and continues |
| Row count (`Params::rows`) | Optional; caps rows | Optional; caps rows | Required (`Refused::Pdfium` if `None` or `columns > 65,535`) |
| `/K` > `i32::MAX` (`pdf` module) | Coding from sign (`Coding::Group3Mixed`) | N/A | `DecodeParms::pdfium_params` wraps 32-bit unsigned values (`2³¹..2³²` → Group 4) |
| Inline stream boundary (`scan`) | Stops at EOB / stated rows / fault | Same as `Strict` | Matches PDFium's byte stop (`Decoded::read`) when `Limits::output` fits stated rows |

## Hazards

CCITT streams can expand dramatically in memory and CPU on crafted inputs. Keep these bounds in mind when processing untrusted data:

- **Output amplification (`Limits::output`, default 256 MiB):** A valid Group 4 block can encode an all-white row in a single `1` bit (`V(0)`), expanding 4 KiB of `0xFF` into 32,768 rows (~8 KiB of pixels per input bit at 65,535 columns). Decoding stops before any row that would exceed `Limits::output` (`End::Cap(Cap::Output)`). Fit caps tightly to known image dimensions with `Options::for_params` or `Limits::with_rows`.
- **Working memory (`Limits::working`, default 16 MiB):** Decoders never pre-allocate from stated `columns` or `rows` — a `u32::MAX`-wide stream over a few bytes allocates at most 32 KiB initially. Dense rows grow up to `Limits::working` (8 bytes per change across two row buffers; up to 1.5× steadily when Group 3 damaged-row lookahead allocates a third row buffer, and transiently up to 1.5×–2× while a buffer doubles). Reusing a `Scratch` under a tighter `Limits::working` frees oversized buffers before allocating smaller ones.
- **Fault sink growth:** Passing `&mut Vec<Fault>` collects every fault without bound — crafted streams can trigger up to 1 fault per input bit (128 bytes of `Fault`s per input byte). On untrusted input, pass `&mut ()` (skips fault-only work), `&mut Option<Fault>` (first fault only), or a bounded custom `Sink`.
- **Encoder expansion & memory:** High-frequency alternating patterns can expand up to ~4.5× in 1D and ~7× in 2D over packed input (at most `7 * columns + 7` bits/row in 2D and `(9 * columns) / 2 + 8` bits/row in 1D). Use `max_encoded_len(&params, rows)` to size or reject buffers up front. Internally, the encoder holds up to 64 bytes per input row-byte in 2D (32 in 1D), transiently up to 1.5× while growing.
- **Group 3 damaged-row lookahead:** When `Options::damaged_rows > 0`, searching for the next EOL scans forward in the input slice. Pass only the strip or stream's own bytes (not a buffer with trailing container data) when damaged rows are tolerated.
- **Uncompressed mode:** ITU-T T.4/T.6 uncompressed extensions (`T4Options` / `T6Options` bit 1) are recognized and reported (`FaultKind::Uncompressed` on decode, `Refused::Format` in `TiffParams`), not decoded or written; PDF viewers and most readers do not decode them and real-world fax streams do not use them.
- **Dimensions past 65,535:** The encoder accepts any `u32` width and row count, but PDFium (and Chrome) refuse dimensions above `pdf::PDFIUM_MAX_DIMENSION` (65,535).

## Requirements & License

- **MSRV:** Rust 1.92 (`edition = "2024"`).
- **`no_std`:** `#![no_std]` with `alloc` (a target without `std` must provide a global allocator); `#![forbid(unsafe_code)]`.

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
