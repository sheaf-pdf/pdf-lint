//! Adobe's Compact Font Format (CFF, Technical Note #5176) and its Type 2
//! charstrings (Technical Note #5177), for untrusted input, in safe `no_std`
//! Rust.
//!
//! This version reads a font set and its fonts' DICTs, charstrings,
//! subroutines, charsets and encodings, a CIDFont's Font DICTs and FDSelect
//! among them, and analyses a glyph's Type 2 charstring: its stem hints, its
//! advance width, its `seac`'s components, and whether every subroutine it
//! calls is called by a number a subsetter can rewrite; and draws a glyph's
//! outline, the path its charstring draws, to a caller's [`Path`]; and
//! gives the closure of a set of glyphs, the glyphs and subroutines a subset
//! that keeps them keeps; and writes a subset of a font that keeps a set of
//! glyphs and the subroutines they call, renumbered, keyed as the font is or
//! as a CIDFont of the caller's CIDs. [`FontSet::read`] reads the
//! [`Header`] and the Name, Top DICT, String and Global Subr INDEXes
//! (§§6-10), each an [`Index`], a view of the data whose offsets are checked
//! once, at the read.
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
//! subroutine are lookups that can't fail. It reads a font as the note has
//! it; [`FontSet::font_as`] reads one by the [`Reading`] the caller chooses,
//! [`Reading::Pdfium`] reading a font's encoding and charset, and drawing
//! its glyphs, as PDFium does where the two part. What it reads past is a
//! [`Fault`], given to a [`Sink`] at its [`Place`] in the data's
//! [`Structure`]; what it can't read is an [`Error`]. The crate holds what a
//! call is bounded by, [`Limits`] spent through a [`Budget`]; and what every
//! font shares and none stores, as Technical Note #5176 gives it: the strings
//! a font names things by, a [`Sid`], with the format's 391 standard strings
//! (Appendix A); the charsets and encodings the format predefines,
//! [`PredefinedCharset`] (Appendix C) and [`PredefinedEncoding`] (Appendix
//! B); and the operators a DICT names its entries by, with their operands and
//! defaults, [`dict::Operator`] (Tables 9, 10 and 23). [`Font::glyph`] runs
//! a glyph's charstring and the subroutines it calls on Technical Note
//! #5177's machine, giving a [`charstring::Glyph`], its stem hints and its
//! width, a [`charstring::Width`]: each path operator is held to its pattern
//! of arguments and to the note's order ([`Fault::Arguments`],
//! [`Fault::NoMoveto`], [`Fault::HintOrder`]); each call's subroutine number
//! must be the number written just before the call, which a subsetter
//! renumbering the subroutines rewrites there, and one computed at run time
//! is refused ([`Refusal::ComputedSubr`]); and a `seac`'s `endchar`
//! (Appendix C) names the glyphs it's drawn of,
//! [`charstring::Components`]. [`Font::outline`] runs a glyph's charstring
//! on the same machine and tells a caller's [`Path`] the outline it draws
//! (§4.1): each subpath's moveto, lines and curves and its close, each
//! [`Point`] in the charstring's own coordinates, an exact 16.16 sum with no
//! matrix applied ([`Font::matrix`] gives the font's), a flex as its two
//! curves, each mask where it stands, and a `seac` as its two components,
//! by rules a path may rest on whatever the bytes ([`outline`]); a
//! coordinate past what 16.16 holds wraps, with a fault
//! ([`Fault::Coordinate`]). [`Font::outlines`] keeps a font's charstrings
//! apart from the font and its data, an [`Outlines`] that borrows nothing:
//! where its INDEXes are, each glyph's Font DICT, each Private DICT's
//! widths and the glyph each code of a `seac`'s components names
//! ([`Outlines::component`], by the font's [`Reading`]), read once, for a
//! caller that owns a font's bytes and can't keep a [`Font`] beside them;
//! [`Outlines::draw`], given the data again, draws a glyph as
//! [`Font::outline`] does, by the same code. Either draws a font read by
//! [`Reading::Pdfium`] as PDFium draws a charstring where it parts from
//! the note, by the rules that reading lists: what it reads past is told
//! ([`Fault::ReadPast`]), and a glyph PDFium draws nothing of is
//! [`Error::Undrawn`]. [`Font::closure`] analyses a set of glyphs
//! and their components so, each once, giving a [`charstring::Closure`]:
//! the glyphs and the subroutines their programs call, and the global
//! subroutines glyphs of two Font DICTs call, whose own local calls are of
//! two numberings. The numbers and operators a charstring is written in
//! are [`charstring::Fixed`] and [`charstring::Operator`]. [`Font::subset`]
//! writes a subset of a font that keeps a set of glyphs, their components
//! and `.notdef`: a font set of the one font, its glyphs' charstrings,
//! names and codes and its DICTs' entries as the font has them, the
//! subroutines its glyphs call renumbered most called first, each call's
//! number written anew, and each structure it writes itself in its smallest
//! form, giving a [`Subset`], each of its glyphs' GID in the font; or, keyed
//! by CIDs ([`Keying::Cid`]), a CIDFont of the caller's [`Collection`] whose
//! glyphs are named by the CIDs the caller gives ([`Cids`]), in their
//! order, a name-keyed font's Private DICT in a Font DICT of its own, and
//! its programs the same bytes as under the font's own keying.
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
//! # Bounds
//!
//! Every limit the crate keeps is one of four kinds, and only the first is the
//! caller's to set:
//!
//! 1. **What hostile input may cost**, [`Limits`]: the bytes one output may come
//!    to ([`Limits::output`]), which a subset's size is held to before a byte
//!    of it is written, the working memory a call may hold at once
//!    ([`Limits::working`]), and the units of work a call may do
//!    ([`Limits::work`]). A call spends them through one [`Budget`], handed
//!    down as `&mut Budget` through its parts, which a caller may share
//!    between calls too. A charge past a limit is refused ([`Exhausted`],
//!    [`Error::Exhausted`]) and leaves what's spent as it was. The defaults
//!    ([`Limits::DEFAULT`]) read a CJK font of 65,535 glyphs, 24.5 MB of CFF
//!    data, in some 1.3 million units of work and 630 KB of working memory,
//!    and make the closure of all its glyphs in some 27 million more and
//!    9 MB, under half the default work, or write a subset of all its glyphs
//!    in some 34 million more and 24 MB, just over half.
//! 2. **A rule of the API**: a glyph and a CID are each a `u16`, so a subset
//!    keeps 65,535 glyphs at most, as a font has, and names CIDs up to
//!    65,535; the types say it, and no constant does.
//! 3. **Where the Technical Notes stop**, a constant. Technical Note #5176 lets
//!    a DICT operator take 48 operands at most (§4), [`DICT_OPERANDS`]: an
//!    entry of more is set aside with a fault ([`Fault::TooManyOperands`]);
//!    and a CIDFont's glyphs take 256 Font DICTs at most, an FDSelect's
//!    Card8 (§19), [`FONT_DICTS`]: a Font DICT INDEX of more has its first
//!    256 read, with a fault ([`Fault::FontDicts`]). Technical Note #5177
//!    gives a Type 2 charstring's interpreter its limits (Appendix B), which
//!    [`Font::glyph`] refuses a program past ([`Error::Charstring`]): an
//!    argument stack of 48, [`ARGUMENT_STACK`] ([`Refusal::StackOverflow`]);
//!    96 stem hints, [`STEM_HINTS`] ([`Refusal::TooManyStems`]); calls
//!    nested 10 deep, the glyph's own program at 0, [`SUBR_DEPTH`]
//!    ([`Refusal::TooDeep`]); a charstring of 65,535 bytes, a glyph's or a
//!    subroutine's, [`CHARSTRING_BYTES`] ([`Refusal::TooLong`]); and a
//!    transient array of 32 elements, [`TRANSIENT_ARRAY`]
//!    ([`Refusal::TransientIndex`]). And a DICT gives a structure's offset
//!    as an integer, whose largest is Table 3's five-byte form's, 2^31 − 1
//!    (§4), [`OUTPUT_BYTES`]: a subset of more is refused
//!    ([`Error::TooLarge`]).
//! 4. **What the code can't do**, a constant: [`DECIMAL_DIGITS`], the 19
//!    significant digits of a real number a `u64` always holds; a real of
//!    more keeps 19, with a fault where one dropped isn't 0
//!    ([`Fault::DecimalDigits`]).
//!
//! A constant comes with the reader that stops at it, whose docs say what
//! happens past it. A unit of work is a step a reader takes over the data,
//! each reader saying what it charges: [`FontSet::read`] charges one for the
//! header, one for each of an INDEX's offsets, before it reads them, and one
//! for each byte of the names, whose order it checks;
//! [`FontSet::font`] one for each byte of a DICT, before it reads it, one
//! for each operand a DICT keeps; for a charset of the font's own one for its
//! format, one for each entry or range, one for each glyph's rows of its
//! tables, and ⌈log2 n⌉ for each of the n rows its inverse sorts; for an
//! encoding of its own one for its format, one for each entry or range, one
//! for each code it gives a glyph and three for each supplement, and for a
//! predefined one, one for each of its 256 codes; and for a CIDFont's
//! FDSelect one for its format, one for each entry or range, and one for
//! each glyph's row of its table; [`Font::glyph`] one for the glyph, one for
//! each byte its programs read, one for each call and one for each fault,
//! and one for each number a summary leaves (below); [`Font::outline`]
//! the same, but that it runs every call of a subroutine, a unit a byte
//! each time, and summarises none, each of a `seac`'s components a glyph of
//! its own, and one for a coordinate that wrapped; [`Font::outlines`] one
//! for each of the 256 codes a `seac`'s component may have, one for each
//! Font DICT and one for each glyph's row of a CIDFont's table, and
//! [`Outlines::draw`] what [`Font::outline`] does; and [`Font::closure`]
//! one for each eight bytes of its sets, and each glyph's analysis once; and
//! [`Font::subset`] what [`Font::closure`] does, and beside it one for each
//! glyph asked, for the Font DICTs they take, one for each eight bytes of
//! its table of the font's glyphs and global subroutines and the local
//! subroutines of the Private DICTs those take, one for each place a kept
//! program calls a subroutine or ends with bytes after it, one for each
//! program and each such place to group them, one for each subroutine of a
//! Subr INDEX it keeps one of and n·⌈log2 n⌉ for the order of the n it
//! keeps, and one for each glyph and subroutine kept and each call they
//! make, for their lengths written anew; then one for each glyph kept for
//! each pass over them, one for each of the set's strings, two for each of
//! the 256 codes of an encoding it writes, one for each DICT entry for each
//! pass of its layout, and one for each eight bytes written, before `out`
//! grows; keyed by a map of CIDs, ⌈log2 n⌉ for each of the n glyphs kept,
//! their sort into the order of their CIDs, and keyed by CIDs, one for each
//! standard string and each of the set's for each of the collection's two
//! strings it looks for among them.
//!
//! A font set holds no working memory, as its INDEXes are views of the data,
//! and an encoding none, as its table of 256 codes is inline. A font holds
//! its DICTs' kept operands, a charset of its own's tables, eight bytes a
//! glyph, and a CIDFont its Font DICTs and its FDSelect's table, a byte a
//! glyph, each charged before it's allocated, as long as it's held
//! ([`Font::held`]), and [`Font::release`] gives them back; a call that
//! fails gives back what it charged. A [`charstring::Closure`] holds its
//! sets, charged before they're made, until
//! [`charstring::Closure::release`] gives them back; a [`Subset`] its table
//! of glyphs, two bytes a glyph, until [`Subset::release`] does. A glyph's
//! drawing allocates nothing and holds none. An [`Outlines`] holds its
//! tables, the 256 codes' glyphs, an entry a Font DICT and a byte a glyph
//! of a CIDFont's, charged before they're made, until
//! [`Outlines::release`] gives them back ([`Outlines::held`]).
//!
//! **A glyph's analysis is linear in what it reads,** not in the paths
//! through its subroutines: subroutines that each call the next eight times,
//! ten deep, are 8^10 calls for a reading that runs every one. Its machine's
//! stack, transient array and call frames are fixed arrays of Appendix B's
//! sizes, and a subroutine's run that computes nothing is summarised: one
//! that runs no arithmetic, storage or conditional operator (§§4.4-4.6), no
//! `endchar`, and decides no width reads how many arguments the stack holds
//! and never their values, so what it leaves is the same each time it's
//! entered in the same state (the subroutine, the glyph's Private DICT, the
//! stack's depth, what of §3.1's order the glyph has read, and the stem
//! hints where the run reads them). It's run the first time, its faults
//! given then, and each later call from the same state takes its summary
//! for a unit of work and one a number it left, unless the run's own calls
//! would then nest past [`SUBR_DEPTH`], where it's run again to the refusal.
//! A run that computes is run each time it's called, a unit a byte, as what
//! it leaves is a value of the glyph's, not of the bytes', so a font built of
//! them spends the work limit and is refused there. The summaries are kept
//! for one call, [`Font::glyph`]'s or [`Font::closure`]'s, which shares them
//! across its glyphs, each charged to the working memory before it's kept (a
//! bound on its share of the table: a fifth of a node of eleven entries,
//! some 76 bytes on a 64-bit target), and all given back when the call
//! ends. **A glyph's drawing is linear in what it runs:** each call of a
//! subroutine draws, so [`Font::outline`] runs every one, a unit a byte, and
//! a path's calls are no more than the units charged; a font built to draw
//! the 8^10 calls spends the work limit and is refused there, as one that
//! computes is.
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
//! CIDFont without its Font DICTs or, of more than one, its FDSelect, a
//! synthetic font, which the strict reading doesn't read, or, read as PDFium
//! reads it, a DICT's entry short of the operands PDFium reads it with; and
//! in a glyph's
//! analysis or its drawing, a charstring the analyzer refuses
//! ([`Refusal`]), charstrings other than Type 2's, or a glyph the font
//! hasn't, a drawing's path told up to the error; in a drawing through a
//! font's handle, data of another length than the font's
//! ([`Error::OtherData`]), or, over other bytes of that length, a glyph
//! whose charstring no longer lies in the data ([`Error::Truncated`]);
//! and in a subset, a glyph
//! kept that the font's charset gives no name a subset can write
//! ([`Error::Unkeyed`]), a map of CIDs shorter than the font
//! ([`Error::CidMap`]), that gives `.notdef` a CID but 0
//! ([`Error::NotdefCid`]) or two glyphs kept one CID
//! ([`Error::CidTwice`]), a `seac` kept in a subset keyed by CIDs
//! ([`Refusal::SeacInCidFont`]), a program its calls' numbers, written
//! anew, take past [`CHARSTRING_BYTES`] ([`Refusal::TooLong`]), or a subset
//! of more than [`OUTPUT_BYTES`] ([`Error::TooLarge`]) or [`Limits::output`]
//! ([`Exhausted::Output`]). A subset gives no fault of its own, only its
//! closure's. Damage is an error where it leaves a structure the font is
//! read by unreadable, and a fault where the reader can read past it
//! without a guess; in a charstring, an error where its bytes have no
//! reading the note gives, or the note's limits stop it. A fault comes with
//! its place, and an error about a structure names its place too: the
//! structure, and the offset of the field that's wrong; in a charstring's
//! analysis, the glyph as well.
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
}
