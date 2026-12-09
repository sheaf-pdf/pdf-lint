//! Adobe's Compact Font Format (CFF, Technical Note #5176) and its Type 2
//! charstrings (Technical Note #5177), for untrusted input, in safe `no_std`
//! Rust.
//!
//! This version reads a font set and its fonts' DICTs, charstrings,
//! subroutines, charsets and encodings, a CIDFont's Font DICTs and FDSelect
//! among them. [`FontSet::read`] reads the [`Header`] and the
//! Name, Top DICT, String and Global Subr INDEXes (§§6-10), each an
//! [`Index`], a view of the data whose offsets are checked once, at the read.
//! [`FontSet::font`] reads one [`Font`] of the set whole: its Top DICT, a
//! [`dict::Dict`] whose entries are held to what their operators take and
//! decoded once (§§4, 9); its CharStrings INDEX (§14); its [`Charset`], which
//! names each glyph by a SID or a CIDFont's by a CID (§13); a name-keyed
//! font's [`Encoding`], which gives each code its glyph (§12), and its
//! [`Private`] DICT and Local Subrs, a [`Subrs`] with the bias its
//! charstrings call them by (§§15, 16); and a CIDFont's [`Ros`], its Font
//! DICTs, each with its Private DICT and Local Subrs, and its FDSelect, which
//! gives each glyph its Font DICT (§§18, 19). So a font's name
//! ([`FontSet::name`]), a SID's string ([`FontSet::string`]), a DICT's
//! operands, a glyph's charstring, its name ([`Font::glyph_name`]), the glyph
//! of a SID or a CID ([`Charset::sid_to_gid`], [`Charset::cid_to_gid`]), a
//! code's ([`Encoding::gid`]), its Private DICT ([`Font::private_for`]) and a
//! subroutine are lookups that can't fail. What it reads past is a
//! [`Fault`], given to a [`Sink`] at its [`Place`] in the data's
//! [`Structure`]; what it can't read is an [`Error`]. The crate holds what a
//! call is bounded by, [`Limits`] spent through a [`Budget`]; and what every
//! font shares and none stores, as Technical Note #5176 gives it: the strings
//! a font names things by, a [`Sid`], with the format's 391 standard strings
//! (Appendix A); the charsets and encodings the format predefines,
//! [`PredefinedCharset`] (Appendix C) and [`PredefinedEncoding`] (Appendix
//! B); and the operators a DICT names its entries by, with their operands and
//! defaults, [`dict::Operator`] (Tables 9, 10 and 23). What a charstring
//! says is for the versions that follow.
//!
//! ```
//! use cff_font::dict::{Decimal, Number, Operator, Table};
//! use cff_font::{Budget, Error, Exhausted, Limits, Place, Sink, Structure};
//! use cff_font::{PredefinedCharset, PredefinedEncoding, Sid};
//!
//! // A call's budget, here of 100 units of work, spent through its parts.
//! let mut budget = Budget::new(Limits::DEFAULT.with_work(100));
//! budget.charge_work(60).unwrap();
//! budget.charge_work(40).unwrap();
//! assert_eq!(budget.work_remaining(), 0);
//!
//! // A charge past the limit is refused, and what's spent stays as it was.
//! let refused = budget.charge_work(1).unwrap_err();
//! assert_eq!(refused, Exhausted::Work { used: 100, requested: 1, limit: 100 });
//! assert_eq!(budget.work_used(), 100);
//! let error = Error::from(refused);
//! assert_eq!(error.to_string(), "work budget exceeded (100 + 1 > 100 units)");
//!
//! // A reader's faults go to a sink of the caller's choosing, each at its place.
//! #[derive(Debug, PartialEq)]
//! enum Odd {
//!     Unsorted,
//! }
//! let mut faults: Vec<(Place, Odd)> = Vec::new();
//! faults.fault(Place::new(Structure::Charset, 120), Odd::Unsorted);
//! assert_eq!(faults, [(Place::new(Structure::Charset, 120), Odd::Unsorted)]);
//!
//! // The standard strings, which every font shares, by SID: 34 is `A`. A SID
//! // past the 391 of them names a string of the font's own, in its String INDEX.
//! assert_eq!(Sid::new(34).standard(), Some(b"A".as_slice()));
//! assert_eq!(Sid::new(400).string_index(), Some(9));
//!
//! // A predefined encoding gives a code its glyph's SID, and a charset gives
//! // the SID its glyph: the Standard Encoding's code 65 is `A`, which is
//! // glyph 34 of the ISOAdobe charset.
//! let a = PredefinedEncoding::Standard.sid(65);
//! assert_eq!(a, Sid::new(34));
//! assert_eq!(PredefinedCharset::IsoAdobe.gid(a), Some(34));
//! assert_eq!(PredefinedCharset::IsoAdobe.sid(34), Some(a));
//!
//! // A DICT names its entries by operator, a code of one byte or two: 12 9 is
//! // the Private DICT's BlueScale, a number, 0.039625 where a DICT lacks it, a
//! // real kept as the decimal it's written as, 39625 × 10^-6.
//! let blue_scale = Operator::from_code(0x0C09).unwrap();
//! assert_eq!(blue_scale.name(), "BlueScale");
//! assert_eq!(blue_scale.table(), Table::PrivateDict);
//! let default = blue_scale.default_operands().unwrap();
//! assert_eq!(default, [Number::Real(Decimal::new(false, 39625, -6))]);
//! assert_eq!(default[0].to_string(), "0.039625");
//! assert_eq!(default[0].to_f64(), 0.039625);
//! ```
//!
//! # Bounds
//!
//! Every limit the crate keeps is one of four kinds, and only the first is the
//! caller's to set:
//!
//! 1. **What hostile input may cost**, [`Limits`]: the bytes one output may come
//!    to ([`Limits::output`]), the working memory a call may hold at once
//!    ([`Limits::working`]), and the units of work a call may do
//!    ([`Limits::work`]). A call spends them through one [`Budget`], handed
//!    down as `&mut Budget` through its parts, which a caller may share
//!    between calls too. A charge past a limit is refused ([`Exhausted`],
//!    [`Error::Exhausted`]) and leaves what's spent as it was.
//! 2. **A rule of the API**, a constant: how many glyphs an output may name,
//!    say.
//! 3. **Where the Technical Notes stop**, a constant. Technical Note #5176 lets
//!    a DICT operator take 48 operands at most (§4), [`DICT_OPERANDS`]: an
//!    entry of more is set aside with a fault ([`Fault::TooManyOperands`]);
//!    and a CIDFont's glyphs take 256 Font DICTs at most, an FDSelect's
//!    Card8 (§19), [`FONT_DICTS`]: a Font DICT INDEX of more has its first
//!    256 read, with a fault ([`Fault::FontDicts`]). Technical Note #5177 gives a Type 2 charstring's interpreter its limits
//!    (Appendix B): an argument stack of 48, 96 stem hints, subroutines nested
//!    10 deep, a charstring of 65,535 bytes and a transient array of 32
//!    elements, for the version that reads charstrings.
//! 4. **What the code can't do**, a constant: [`DECIMAL_DIGITS`], the 19
//!    significant digits of a real number a `u64` always holds; a real of
//!    more keeps 19, with a fault where one dropped isn't 0
//!    ([`Fault::DecimalDigits`]).
//!
//! A constant comes with the reader that stops at it, whose docs say what
//! happens past it. A unit of work is a step a reader takes over the data,
//! each reader saying what it charges: [`FontSet::read`] charges one for the
//! header and one for each of an INDEX's offsets, before it reads them;
//! [`FontSet::font`] one for each byte of a DICT, before it reads it, one
//! for each operand a DICT keeps; for a charset of the font's own one for its
//! format, one for each entry or range, one for each glyph's rows of its
//! tables, and ⌈log2 n⌉ for each of the n rows its inverse sorts; for an
//! encoding of its own one for its format, one for each entry or range, one
//! for each code it gives a glyph and three for each supplement, and for a
//! predefined one, one for each of its 256 codes; and for a CIDFont's
//! FDSelect one for its format, one for each entry or range, and one for
//! each glyph's row of its table. A font set holds no working memory,
//! as its INDEXes are views of the data, and an encoding none, as its table
//! of 256 codes is inline. A font holds its DICTs' kept
//! operands, a charset of its own's tables, eight bytes a glyph, and a
//! CIDFont its Font DICTs and its FDSelect's table, a byte a glyph, each
//! charged before it's allocated, as long as it's held ([`Font::held`]), and
//! [`Font::release`] gives them back; a call that fails gives back what it
//! charged.
//!
//! # Faults and errors
//!
//! A departure from the format that a reader can read past is a fault, given
//! to the call's [`Sink`] with its [`Place`]: `()` wants none, and a reader
//! skips the work done only for one; an `Option<(Place, F)>` keeps the first;
//! a `Vec<(Place, F)>` keeps every one, in memory of the caller's that
//! [`Limits::working`] doesn't count. Each fault follows work the reader
//! charged, so a call's faults are no more than its units of work.
//!
//! What stops a call is an [`Error`]: a budget run out, a version this reader
//! doesn't read, data that ends inside a structure, a structure the format
//! can't read ([`Malformed`]), a set with no font, a font asked for past the
//! set's, a font with no glyph or without the `CharStrings` it's read by, a
//! CIDFont without its Font DICTs or, of more than one, its FDSelect, or a
//! synthetic font, which this reader doesn't read. Damage is an error where
//! it leaves a structure the font is read by unreadable, and a fault where the
//! reader can read past it without a guess. A fault comes with its place, and
//! an error about a structure names its place too: the structure, and the
//! offset of the field that's wrong.
//!
//! # `no_std`
//!
//! This crate is `#![no_std]` with `alloc` and forbids `unsafe` code. Targets
//! without `std` only need a global allocator.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod charsets;
pub mod dict;
mod encodings;
mod error;
mod fault;
#[cfg(any(test, fuzzing))]
mod fixture;
mod font;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
mod index;
mod limits;
mod set;
mod strings;
#[cfg(test)]
mod witnesses;

pub use charsets::PredefinedCharset;
pub use encodings::PredefinedEncoding;
pub use error::{Error, Malformed};
pub use fault::{Fault, Place, Sink, Structure};
pub use font::{Charset, CharsetFormat, Encoding, EncodingFormat, Font, Private, Ros, Subrs};
pub use index::Index;
pub use limits::{Budget, DECIMAL_DIGITS, DICT_OPERANDS, Exhausted, FONT_DICTS, Limits};
pub use set::{FontSet, Header};
pub use strings::Sid;

// The format's offsets are 32-bit (Technical Note #5176, Table 2) and the
// crate holds them as a `usize`: a target whose `usize` is narrower doesn't
// build, rather than cut them.
const _: () = assert!(usize::BITS >= 32);

/// The README's examples, run as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests {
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
