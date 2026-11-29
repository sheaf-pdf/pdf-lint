//! The CCITT fax codings, ITU-T T.4 (Group 3) and T.6 (Group 4), as a
//! PDF's `/CCITTFaxDecode` filter has them (ISO 32000-2, 7.4.6): a codec
//! between packed rows of 1-bit pixels and coded bytes, which takes bytes
//! and plain values and knows no object model.
//!
//! **It encodes Group 4**, T.6's coding of each row against the row above
//! it: [`encode`] a page at once, [`Encoder`] rows as they come. A decoder
//! is to follow; for decoding a PDF's fax images today, see pdf-images or
//! pdfs, and to put a Group 4 image in a PDF, pdf-images'
//! `encode_ccitt_g4`, which writes the image's dictionary around these
//! bytes. Each gives back the [`Params`] that read the block back, its
//! rows counted, so nothing is typed twice:
//!
//! ```
//! use pdf_ccitt::{Params, Polarity, encode};
//!
//! // Three rows of 16 pixels, packed: one bit a pixel, the leftmost in a
//! // byte's high bit, two bytes a row. Here a 1 bit is black.
//! let pixels = [
//!     0b0000_0000, 0b0000_0000,
//!     0b0011_1100, 0b0000_1111,
//!     0b0011_1100, 0b0000_1111,
//! ];
//! let params = Params::group4(16, Polarity::BlackIs1);
//!
//! let mut coded = Vec::new();
//! let written = encode(&pixels, &params, &mut coded).unwrap();
//! // The first row V(0); the second H, white 2, black 4, then H, white 6,
//! // black 4; the third V(0) at each change; then the end-of-facsimile block.
//! assert_eq!(coded, [0x97, 0x67, 0x9f, 0x80, 0x08, 0x00, 0x80]);
//!
//! // What the image's `/DecodeParms` is to say, the rows counted.
//! let parms = written.decode_parms();
//! assert_eq!((parms.k, parms.columns, parms.rows, parms.black_is_1), (-1, 16, 3, true));
//! ```
//!
//! # Pixels
//!
//! Pixels are packed rows: one bit a pixel, the leftmost in the high bit of
//! a row's first byte, each row a whole number of bytes
//! ([`Params::stride`]), as a PDF image's samples are (ISO 32000-2, 7.4.6
//! and 8.9.3). Which bit value is black is a [`Polarity`], which has no
//! default. The bits past the width in a row's last byte aren't pixels:
//! the encoder never reads them.
//!
//! # Encoding
//!
//! The bytes are those T.6's coding procedure fixes (2.2.4), as it leaves
//! an encoder no choice: the same on every target, and the same as any
//! encoder's that follows it. The block ends in the end-of-facsimile block
//! (T.6, 2.4.1.1) unless [`Params::end_of_block`] is false, then zero bits
//! to a whole byte (2.4.1.2).
//!
//! An [`Encoder`] takes rows in any number at a push, and rows padded past
//! a row's bytes ([`Encoder::push_strided`]), and appends every whole byte
//! coded so far. Told its rows, it ends the block itself at the last of
//! them; not told, it's ended by [`Encoder::finish`], which gives the rows
//! it counted:
//!
//! ```
//! use pdf_ccitt::{Encoder, Params, Polarity, encode};
//!
//! // Bands of 8 rows from a scanner, 1,728 pixels wide, each row padded to
//! // 224 bytes, the page's height not known until the end. A 0 bit is black.
//! let params = Params::group4(1728, Polarity::WhiteIs1);
//! let mut band = vec![0xff; 8 * 224];
//! band[224 * 3 + 100] = 0b1110_0111;
//! // The padding past each row's 216 bytes isn't read, whatever it holds.
//! band[224 * 5 + 220] = 0;
//!
//! let mut encoder = Encoder::new(&params).unwrap();
//! let mut coded = Vec::new();
//! for _ in 0..4 {
//!     encoder.push_strided(&band, 224, &mut coded).unwrap();
//! }
//! let written = encoder.finish(&mut coded).unwrap();
//! assert_eq!(written.rows, Some(32));
//!
//! // The same bytes as the page encoded at once, each row its 216 bytes.
//! let rows: Vec<u8> = band.chunks(224).flat_map(|row| &row[..216]).copied().collect();
//! let mut page = Vec::new();
//! encode(&rows.repeat(4), &params, &mut page).unwrap();
//! assert_eq!(page, coded);
//! ```
//!
//! What it refuses is an [`Unencodable`], each found before a bit is
//! written: no columns, parameters it doesn't write (Group 3, for now, and
//! end-of-line codes or rows padded to a byte in Group 4), pixels that
//! aren't whole rows, a stride short of a row, a row count stated that
//! isn't the rows given, and more rows than a `u32` counts. Any `u32`
//! width is taken, with no arithmetic that overflows; but PDFium, and so
//! Chrome, draws nothing of an image wider or taller than
//! [`PDFIUM_MAX_DIMENSION`], 65,535, whose `/Columns` and `/Rows` are its
//! size.
//!
//! The encoder holds two rows' changes, 4 bytes a change, each row's with
//! room for 4,092 at first. A row with more grows its room, by doubling
//! and to no more than a change for each of its pixels: on rows that
//! change at every pixel the encoder comes to hold 64 bytes for each of a
//! row's bytes, and half as much again for the moment a row's room grows.
//! Where that can't be had, the allocator ends the process (or, on a
//! 32-bit target, a `Vec` past `isize::MAX` bytes panics), as for any
//! `Vec` that grows. The coded bytes can be several times the pixels on
//! data Group 4 doesn't suit: three times on a checkerboard of single
//! pixels, four on rows of alternate pixels between white rows.
//!
//! # Parameters
//!
//! Coded data doesn't say how it's to be read: not its width, its coding,
//! whether an end-of-block pattern ends it, nor which bit value is black.
//! One plain value, [`Params`], holds what must travel with it, and
//! [`DecodeParms`] is the same as a PDF's `/DecodeParms` spells it, the
//! eight keys of Table 11, each made from the other:
//!
//! ```
//! use pdf_ccitt::{Align, Coding, DecodeParms, Params, Polarity};
//!
//! // A Group 4 stream's `/DecodeParms`, read from its dictionary by the caller.
//! let parms = DecodeParms {
//!     k: -1,
//!     columns: 2550,
//!     rows: 3300,
//!     black_is_1: true,
//!     ..DecodeParms::default()
//! };
//!
//! // What must travel with the coded bytes, in this crate's terms.
//! let params = Params::from(parms);
//! assert_eq!(params.coding, Coding::Group4);
//! assert_eq!(params.polarity, Polarity::BlackIs1);
//! assert_eq!((params.columns, params.rows), (2550, Some(3300)));
//! assert!(params.end_of_block);
//!
//! // Each row of pixels is a whole number of bytes: 2,550 pixels in 319.
//! assert_eq!(params.stride(), 319);
//!
//! // And back, as a PDF writes them.
//! assert_eq!(params.decode_parms(), parms);
//!
//! // Group 3, one-dimensional, with end-of-line codes, each row starting on a byte.
//! let fax = Params::new(Coding::from_k(0), 1728, Polarity::WhiteIs1)
//!     .with_end_of_line(true)
//!     .with_align(Align::RowStart);
//! let written = fax.decode_parms();
//! assert_eq!((written.k, written.end_of_line, written.encoded_byte_align), (0, true, true));
//! ```
//!
//! # `no_std`
//!
//! The crate is `#![no_std]` and uses `alloc`, so a target without `std`
//! brings a global allocator.

#![no_std]

extern crate alloc;

pub(crate) mod bits;
pub(crate) mod codes;
// Only the tests call the row decoder yet: the public decoder, which is
// built over it, takes this allowance off.
#[cfg_attr(not(test), allow(dead_code))]
mod decoder;
mod encoder;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
mod line;
#[cfg(test)]
mod pages;
mod params;
#[cfg(any(test, fuzzing))]
mod reference;
pub(crate) mod tables;
#[cfg(test)]
mod witnesses;

pub use encoder::{Encoder, Unencodable, encode};
pub use params::{Align, Coding, DecodeParms, Params, Polarity};

/// The most columns and the most rows PDFium's fax decoder takes, as of
/// chromium/8152. Its columns are an image's `/Columns`, or the image's
/// width where that is 0, and its rows the image's `/Rows`, or the image's
/// height where that is 0, absent or past this; where either is past
/// this, PDFium draws nothing of the image, nor does Chrome, which is
/// built on it. So an image wider or taller than this whose `/Columns`
/// and `/Rows` are its own size, as [`Params::decode_parms`] gives them
/// for what was encoded, draws nothing there. The encoder takes any `u32`
/// width and height and doesn't refuse past it; whoever writes such an
/// image for a PDF has this to test against.
pub const PDFIUM_MAX_DIMENSION: u32 = 65_535;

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
