//! The CCITT fax codings, ITU-T T.4 (Group 3) and T.6 (Group 4), as a
//! PDF's `/CCITTFaxDecode` filter has them (ISO 32000-2, 7.4.6): a codec
//! between packed rows of 1-bit pixels and coded bytes, which takes bytes
//! and plain values and knows no object model.
//!
//! **This first cut gives the parameters alone.** Inside it is what the
//! coders will stand on: the code words, the tables built from them and
//! checked as the crate is compiled, and a bit writer and reader. The
//! coders, an encoder and then a decoder, are to follow; nothing here
//! codes a pixel yet.
//!
//! # Pixels
//!
//! Pixels are packed rows: one bit a pixel, the leftmost in the high bit of
//! a row's first byte, each row a whole number of bytes
//! ([`Params::stride`]), as a PDF image's samples are (ISO 32000-2, 7.4.6
//! and 8.9.3). Which bit value is black is a [`Polarity`], which has no
//! default.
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

// The code words, the tables built from them, the bit writer and reader,
// a row as its changes, and the row coder. Nothing public calls them yet,
// so outside the unit tests and the fuzz module nothing uses them.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod bits;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod codes;
#[cfg_attr(not(test), allow(dead_code))]
mod encoder;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
#[cfg_attr(not(test), allow(dead_code))]
mod line;
mod params;
#[cfg(test)]
mod reference;
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) mod tables;
#[cfg(test)]
mod witnesses;

pub use params::{Align, Coding, DecodeParms, Params, Polarity};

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
