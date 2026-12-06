//! Standalone `#![no_std]` (+ `alloc`) CCITT fax codec for **ITU-T T.4
//! (Group 3)** and **ITU-T T.6 (Group 4)** in safe Rust
//! (`#![forbid(unsafe_code)]`).
//!
//! Encodes and decodes between packed 1-bit pixel rows and CCITT-coded bytes
//! in either [`BitOrder::MsbFirst`] or [`BitOrder::LsbFirst`] byte bit order,
//! with container-free parameter helpers for TIFF 6.0 / Class F in [`tiff`]
//! and PDF `/CCITTFaxDecode` (ISO 32000-2 §7.4.6) and PDFium (as of
//! chromium/8152) in [`pdf`].
//!
//! # Quickstart
//!
//! ```
//! use ccitt::{Options, Params, Polarity, decode, encode, max_encoded_len};
//!
//! // Three rows of 16 pixels (2 bytes/row), 1 bit = black.
//! let pixels = [
//!     0b0000_0000, 0b0000_0000,
//!     0b0011_1100, 0b0000_1111,
//!     0b0011_1100, 0b0000_1111,
//! ];
//! let params = Params::group4(16, Polarity::BlackIs1);
//!
//! let mut coded = Vec::with_capacity(max_encoded_len(&params, 3).unwrap());
//! let written = encode(&pixels, &params, &mut coded).unwrap();
//! assert_eq!(written.rows, Some(3));
//!
//! // Decode back using the exact Params returned by the encoder.
//! let decoded = decode(&coded, &written, &Options::DEFAULT).unwrap();
//! assert_eq!(decoded, pixels);
//! ```
//!
//! # Choosing an Entry Point
//!
//! | Goal | Entry Point |
//! |---|---|
//! | Encode a whole page or strip | [`encode`] (with [`max_encoded_len`] to size or bound buffers) |
//! | Encode rows as they arrive (or strided buffers) | [`Encoder`] ([`Encoder::push`], [`Encoder::push_strided`], [`Encoder::finish`]) |
//! | Decode a clean block into a new `Vec<u8>` | [`decode`] |
//! | Decode into a caller buffer, tolerating or inspecting faults | [`decode_into`], [`decode_into_with`] |
//! | Count rows / find stream end without painting pixels | [`scan`], [`scan_with`] |
//! | Stream one decoded [`Row`] at a time | [`Decoder`] ([`Decoder::next_row`], [`Row::paint`]) |
//! | Reuse row buffers across TIFF strips or tiles (0 allocs after strip 0) | [`Scratch`] (`encode`, `encoder`, `decode_into`, `decoder`, `scan`) |
//! | Transcode decoded rows straight into an encoder without painting | [`Encoder::push_row`] |
//! | Map TIFF tags (`Compression`, `FillOrder`, `T4Options`, `T6Options`) | [`tiff::TiffParams`] |
//! | Map PDF `/CCITTFaxDecode` `/DecodeParms` (strict or PDFium) | [`pdf::DecodeParms`] |
//!
//! # Pixel Layout and Polarity
//!
//! Pixels are packed 1 bit per pixel, leftmost pixel in the most significant
//! bit (`0x80`) of each row's first byte, padded to whole bytes
//! ([`Params::stride`]). Unused trailing bits past [`Params::columns`] are
//! ignored by the encoder and written as `0` by the decoder.
//!
//! [`Polarity`] is always explicit (`Polarity::BlackIs1` or
//! `Polarity::WhiteIs1`) because CCITT streams themselves carry white and
//! black run colors, not bit polarity.
//!
//! # Untrusted Input and Readings
//!
//! - **Resource caps ([`Limits`] in [`Options`]):** [`Limits::output`] (256 MiB
//!   default) bounds decoded pixel bytes (stopping white-row amplification),
//!   and [`Limits::working`] (16 MiB default) bounds internal row change
//!   buffers regardless of stated width. Reaching a cap ends decoding cleanly
//!   with [`End::Cap`].
//! - **Damage vs. refusal:** invalid parameters fail up front with
//!   [`Refused`] (decode) or [`Unencodable`] (encode) before writing or
//!   reading a bit. Corrupt stream data is reported via [`Decoded::end`] and
//!   [`Sink`] (`()` skips fault-only work; `Option<Fault>` keeps the first in
//!   O(1) space; avoid unbounded `Vec<Fault>` on untrusted data).
//! - **Readings ([`Reading`]):** [`Reading::Strict`] (default, ISO 32000-2),
//!   [`Reading::Tiff`] (strict TIFF 6.0 §10 Compression 2 framing), and
//!   [`Reading::Pdfium`] (PDFium's permissive decoder as of chromium/8152).
//!   For damaged Group 3 lines with EOLs, configure [`Options::damaged_rows`]
//!   and [`Options::damaged_row_policy`].
//! - **Uncompressed mode:** recognized and reported ([`FaultKind::Uncompressed`],
//!   [`Refused::Format`] from [`tiff::TiffParams`]), not decoded or written.
//!
//! # `no_std`
//!
//! This crate is `#![no_std]` with `alloc` and forbids `unsafe` code. Targets
//! without `std` only need a global allocator.

#![no_std]

extern crate alloc;

pub(crate) mod bits;
pub(crate) mod codes;
mod decoder;
mod encoder;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg(kani)]
mod kani_proofs;
mod line;
#[cfg(test)]
mod pages;
mod params;
pub mod pdf;
#[cfg(any(test, fuzzing))]
mod reference;
mod scratch;
#[cfg(any(test, fuzzing))]
mod slow;
pub(crate) mod tables;
pub mod tiff;
#[cfg(test)]
mod witnesses;

pub use decoder::{
    Cap, DamagedRowPolicy, DamagedRowScope, Decoded, Decoder, End, Error, Fault, FaultKind, Limits,
    Options, Reading, Refused, Replacement, Row, Sink, WrongLength, decode, decode_into,
    decode_into_with, scan, scan_with,
};
pub use encoder::{Encoder, Unencodable, encode, max_encoded_len};
pub use params::{Align, BitOrder, Coding, Params, Polarity};
pub use scratch::Scratch;

// A row's columns are a `u32` and its bytes a `usize` (`Params::stride`):
// a target whose `usize` is narrower doesn't build, rather than cut them.
const _: () = assert!(usize::BITS >= 32);

/// The README's example, run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::vec::Vec;

    /// The README is shown on crates.io and docs.rs, where a path beside
    /// the crate reaches nothing: its licence links are the repository's
    /// URLs, the manifest's `repository` and the file, and no link of it
    /// climbs out of the crate.
    #[test]
    fn the_readmes_licence_links_reach_the_files() {
        let readme = include_str!("../README.md");
        let repository = env!("CARGO_PKG_REPOSITORY");
        for file in ["LICENSE-APACHE", "LICENSE-MIT"] {
            let link = format!("[{file}]({repository}/blob/main/{file})");
            assert!(
                readme.contains(&link),
                "{file}'s link isn't the repository's URL"
            );
        }
        assert!(!readme.contains("](../"), "a link climbs out of the crate");
    }

    /// The crate doc's example is the README's first, line for line, so that
    /// what docs.rs shows and what crates.io shows are one example, and each
    /// runs as a doctest, on Rust 1.92 too.
    #[test]
    fn the_crate_docs_example_is_the_readmes_first() {
        let readme: Vec<&str> = (include_str!("../README.md").lines())
            .skip_while(|line| *line != "```rust")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect();
        let doc: Vec<&str> = (include_str!("lib.rs").lines())
            .map_while(|line| line.strip_prefix("//!"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .skip_while(|line| *line != "```")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect();
        assert!(readme.len() > 10, "the README's first example: {readme:?}");
        assert_eq!(doc, readme);
    }
}
