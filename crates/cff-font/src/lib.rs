//! A reader, outline drawer and subsetter for Adobe's Compact Font Format
//! (CFF, Technical Note #5176) and its Type 2 charstrings (Technical Note
//! #5177), for untrusted input, in safe `no_std` Rust: every call bounded by
//! [`Limits`] its caller sets.
//!
//! - **Reading.** [`FontSet::read`] reads a font set, its [`Header`] and
//!   INDEXes ([`Index`]), and [`FontSet::font`] one [`Font`] of it whole,
//!   name-keyed or a CIDFont: its Top DICT ([`dict::Dict`]), [`Charset`],
//!   [`Encoding`], [`Private`] DICTs and their [`Subrs`], and a CIDFont's
//!   [`Ros`], Font DICTs and FDSelect. Each structure is checked once, at the
//!   read, so every lookup after it can't fail.
//! - **Analysing a glyph.** [`Font::glyph`] runs a glyph's charstring and
//!   every subroutine it calls on Technical Note #5177's machine, giving a
//!   [`charstring::Glyph`]: its stem hints, its [`charstring::Width`] and a
//!   `seac`'s [`charstring::Components`]. [`Font::closure`] analyses a set
//!   of glyphs so, giving a [`charstring::Closure`]: what a subset of them
//!   keeps of the font's charstrings.
//! - **Drawing.** [`Font::outline`] tells a [`Path`] of the caller's a
//!   glyph's outline, each [`Point`] an exact 16.16 sum in the charstring's
//!   own units, which [`Font::matrix`] takes to text space. [`Font::outlines`]
//!   keeps what a drawing needs apart from the font, an [`Outlines`] that
//!   borrows nothing.
//! - **Subsetting.** [`Font::subset`] writes a font set of one font that keeps
//!   a set of glyphs, their `seac` components and `.notdef`, the subroutines
//!   they call renumbered, keyed as the font is or by the caller's CIDs
//!   ([`Keying`], [`Collection`], [`Cids`]), and gives a [`Subset`].
//! - **Two readings.** [`Reading::Strict`], the Technical Notes', by default;
//!   [`Reading::Pdfium`], through [`FontSet::font_as`], reads and draws a
//!   font as PDFium does where the two part, as of chromium/8152.
//! - **The format's tables:** the standard strings ([`Sid`]),
//!   [`PredefinedCharset`], [`PredefinedEncoding`], and the DICT operators
//!   with their defaults ([`dict::Operator`]); and a charstring's operators
//!   and numbers ([`charstring::Operator`], [`charstring::Fixed`]).
//!
//! ```
//! use cff_font::charstring::Width;
//! use cff_font::dict::Number;
//! use cff_font::{Budget, EncodingFormat, Fault, FontSet, Limits, Place};
//! use cff_font::{PredefinedEncoding, Sid};
//!
//! // A font set of one font, `Tiny`, of three glyphs, `.notdef`, `A` and `B`,
//! // typed byte by byte. An integer from -107 to 107 is one byte, 139 more.
//! let data: &[u8] = &[
//!     1, 0, 4, 1, // the header: version 1.0, of 4 bytes, offsets of 1 byte
//!     0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX: one name
//!     0, 1, 1, 1, 8, // the Top DICT INDEX: one DICT, of 7 bytes:
//!     168, 15, // the charset at 29,
//!     173, 17, // the CharStrings INDEX at 34,
//!     142, 183, 18, // and the Private DICT, of 3 bytes, at 44
//!     0, 0, // the String INDEX, empty: the glyphs are named by standard strings
//!     0, 0, // the Global Subr INDEX, empty
//!     0, 0, 34, 0, 35, // the charset, format 0: glyphs 1 and 2 are SIDs 34 and 35
//!     0, 3, 1, 1, 2, 3, 4, 14, 14, 14, // the CharStrings INDEX: each `endchar`
//!     248, 136, 20, // the Private DICT: defaultWidthX, 500
//! ];
//!
//! // Read under the default limits, the first fault kept, were there one.
//! let mut budget = Budget::new(Limits::DEFAULT);
//! let mut fault: Option<(Place, Fault)> = None;
//! let set = FontSet::read(data, &mut budget, &mut fault).unwrap();
//! assert_eq!(set.name(0), Some(b"Tiny".as_slice()));
//! let font = set.font(0, &mut budget, &mut fault).unwrap();
//! assert_eq!(fault, None);
//! assert_eq!(font.glyph_count(), 3);
//!
//! // A glyph by its name: SID 35 is the standard string `B`, which the charset
//! // gives glyph 2.
//! assert_eq!(Sid::new(35).standard(), Some(b"B".as_slice()));
//! assert_eq!(font.charset().sid_to_gid(Sid::new(35)), Some(2));
//! assert_eq!(font.glyph_name(2), Some(b"B".as_slice()));
//!
//! // A glyph by its code: a font without an Encoding takes the Standard
//! // Encoding, whose code 65 is `A`; its code 97, `a`, shows no glyph here.
//! let encoding = font.encoding().unwrap();
//! let standard = EncodingFormat::Predefined(PredefinedEncoding::Standard);
//! assert_eq!(encoding.format(), standard);
//! assert_eq!(encoding.gid(65), Some(1));
//! assert_eq!(encoding.gid(97), None);
//!
//! // Its charstring, as bytes, and its Private DICT's default width.
//! assert_eq!(font.charstring(1), Some([14].as_slice()));
//! let private = font.private_for(1).unwrap();
//! assert_eq!(private.default_width_x(), Number::Integer(500));
//!
//! // Its charstring analysed: `endchar` alone, so no stem hints, and no
//! // width of its own, so the Private DICT's default.
//! let glyph = font.glyph(1, &mut budget, &mut fault).unwrap();
//! assert_eq!((glyph.gid(), glyph.stems()), (1, 0));
//! assert_eq!(glyph.width(), Width::Default(Number::Integer(500)));
//! assert_eq!(fault, None);
//!
//! // What the reading spent: work, and the memory the font holds, which
//! // `release` gives back.
//! assert!(budget.work_used() > 0);
//! assert_eq!(budget.working_used(), font.held());
//! font.release(&mut budget);
//! assert_eq!(budget.working_used(), 0);
//! ```
//!
//! # Untrusted input
//!
//! No input makes a call panic, overflow, allocate without a bound or loop
//! without a bound. A call spends a [`Budget`] made of [`Limits`]: the bytes
//! one output may come to ([`Limits::output`]), the working memory it may
//! hold at once ([`Limits::working`]), and the units of work it may do
//! ([`Limits::work`]), each call's docs saying what it charges. A charge past
//! a limit is refused ([`Exhausted`], [`Error::Exhausted`]) and leaves what
//! was spent as it was. A [`Font`], [`charstring::Closure`], [`Outlines`] or
//! [`Subset`] holds the working memory it charged until its `release`.
//!
//! Damage a reader reads past without a guess is a [`Fault`], given to the
//! call's [`Sink`] at its [`Place`] in the data's [`Structure`]: `()` wants
//! none, and a reader skips the work done only for one; an
//! `Option<(Place, F)>` keeps the first; a `Vec<(Place, F)>` keeps every one;
//! and `&mut S` lends a sink of the caller's own. Each fault follows work
//! charged, so a call's faults are no more than its units of work. What
//! stops a call is an [`Error`]: a budget run out, damage that leaves a
//! structure the font is read by unreadable ([`Error::Truncated`],
//! [`Malformed`]), a charstring the analyzer refuses ([`Refusal`]), and
//! the rest its variants name, each with its place.
//!
//! Every limit the crate keeps is one of four kinds, and only the first is
//! the caller's to set:
//!
//! 1. **What hostile input may cost**, [`Limits`]: 64 MiB an output, 128 MiB
//!    of working memory and 2^26 units of work by default
//!    ([`Limits::DEFAULT`]).
//! 2. **A rule of the API:** a glyph and a CID are each a `u16`, so a subset
//!    keeps 65,535 glyphs at most and names CIDs up to 65,535.
//! 3. **Where the Technical Notes stop**, a constant: [`DICT_OPERANDS`] and
//!    [`FONT_DICTS`] (#5176, §§4 and 19); [`ARGUMENT_STACK`],
//!    [`STEM_HINTS`], [`SUBR_DEPTH`], [`CHARSTRING_BYTES`] and
//!    [`TRANSIENT_ARRAY`] (#5177, Appendix B); and [`OUTPUT_BYTES`] (#5176,
//!    §4, Table 3).
//! 4. **What the code can't do**, a constant: [`DECIMAL_DIGITS`].
//!
//! Each constant's docs say what happens past it.
//!
//! # Hazards
//!
//! Each of these is bounded by the caller's [`Limits`], but costs more than
//! its input's size suggests. A CIDFont whose Font DICTs share one Private
//! DICT is analysed as though each had its own: a closure runs the shared
//! subroutines once for each Font DICT its glyphs take ([`Font::closure`]),
//! and a subset writes them once for each, some 250 times the input within
//! the default work ([`Font::subset`]): set [`Limits::work`] to what a
//! closure or a subset may spend, and [`Limits::output`] to what a subset
//! may come to. A glyph's analysis is linear in what it reads
//! ([`Font::glyph`]), but its drawing runs every call of a subroutine, so
//! its work alone bounds it ([`Font::outline`]): give a drawing the work it
//! may spend. A unit of work's time varies with what's run, some eight times
//! over ([`Limits::work`]). And a `Vec` sink keeps a fault each time a
//! subroutine's run gives it, as many as the work allows ([`Sink`]'s
//! implementations): on untrusted data give a reader `()`, an `Option` or a
//! sink of the caller's own.
//!
//! # `no_std`
//!
//! This crate is `#![no_std]` with `alloc` and forbids `unsafe` code. Targets
//! without `std` only need a global allocator, and a `usize` of 32 bits or
//! more.

#![no_std]

extern crate alloc;
#[cfg(test)]
extern crate std;

mod charsets;
pub mod charstring;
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
pub mod outline;
#[cfg(kani)]
mod proofs;
mod reading;
mod set;
mod strings;
mod subset;
#[cfg(test)]
mod witnesses;
mod write;

pub use charsets::PredefinedCharset;
pub use encodings::PredefinedEncoding;
pub use error::{Error, Malformed, Refusal};
pub use fault::{Fault, Place, Sink, Structure};
pub use font::{Charset, CharsetFormat, Encoding, EncodingFormat, Font, Private, Ros, Subrs};
pub use index::Index;
pub use limits::{
    ARGUMENT_STACK, Budget, CHARSTRING_BYTES, DECIMAL_DIGITS, DICT_OPERANDS, Exhausted, FONT_DICTS,
    Limits, OUTPUT_BYTES, STEM_HINTS, SUBR_DEPTH, TRANSIENT_ARRAY,
};
pub use outline::{Outlines, Path, Point};
pub use reading::Reading;
pub use set::{FontSet, Header};
pub use strings::Sid;
pub use subset::{Cids, Collection, Keying, Subset};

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
    use std::vec::Vec;

    /// The README's first example reads a font it types byte by byte: the
    /// bytes of the seed of that name, so the fuzzer begins from it and the
    /// witnesses read it with the other clean seeds.
    #[test]
    fn the_readmes_font_is_the_example_seed() {
        let readme = include_str!("../README.md");
        let literal = "let data: &[u8] = &[\n";
        let start = readme.find(literal).expect("the example's bytes") + literal.len();
        let end = start + readme[start..].find("];").unwrap();
        let bytes: Vec<u8> = (readme[start..end].lines())
            .map(|line| line.split("//").next().unwrap())
            .flat_map(|line| line.split(','))
            .map(str::trim)
            .filter(|token| !token.is_empty())
            .map(|token| {
                let quoted = token.strip_prefix("b'").and_then(|c| c.strip_suffix('\''));
                match quoted {
                    Some(character) => <[u8; 1]>::try_from(character.as_bytes()).unwrap()[0],
                    None => token.parse().unwrap(),
                }
            })
            .collect();
        let seeds = crate::fuzz::seeds();
        let seed = seeds.iter().find(|seed| seed.name == "example").unwrap();
        assert!(seed.clean);
        assert_eq!(bytes, seed.data);
    }

    /// Every public type is `Send` and `Sync`: a font set read on one thread
    /// may be shared with others, and each read its fonts, draw and subset
    /// them under a budget of its own. A field that took either away doesn't
    /// build.
    #[test]
    fn every_public_type_is_send_and_sync() {
        use crate::{charstring, dict, outline};
        const fn shared<T: Send + Sync>() {}
        // The crate's root.
        shared::<crate::Budget>();
        shared::<crate::Charset>();
        shared::<crate::CharsetFormat>();
        shared::<crate::Cids<'static>>();
        shared::<crate::Collection<'static>>();
        shared::<crate::Encoding>();
        shared::<crate::EncodingFormat>();
        shared::<crate::Error>();
        shared::<crate::Exhausted>();
        shared::<crate::Fault>();
        shared::<crate::Font<'static>>();
        shared::<crate::FontSet<'static>>();
        shared::<crate::Header>();
        shared::<crate::Index<'static>>();
        shared::<crate::Keying<'static>>();
        shared::<crate::Limits>();
        shared::<crate::Malformed>();
        shared::<crate::Place>();
        shared::<crate::PredefinedCharset>();
        shared::<crate::PredefinedEncoding>();
        shared::<crate::Private<'static>>();
        shared::<crate::Reading>();
        shared::<crate::Refusal>();
        shared::<crate::Ros>();
        shared::<crate::Sid>();
        shared::<crate::Structure>();
        shared::<crate::Subrs<'static>>();
        shared::<crate::Subset>();
        // `charstring`.
        shared::<charstring::Closure>();
        shared::<charstring::Components>();
        shared::<charstring::Fixed>();
        shared::<charstring::Glyph>();
        shared::<charstring::Operator>();
        shared::<charstring::SubrRef>();
        shared::<charstring::Width>();
        // `dict`.
        shared::<dict::Decimal>();
        shared::<dict::Dict<'static>>();
        shared::<dict::Number>();
        shared::<dict::Operands>();
        shared::<dict::Operator>();
        shared::<dict::Table>();
        // `outline`, `Outlines` and `Point` at the root too.
        shared::<outline::Outlines>();
        shared::<outline::Point>();
    }
}
