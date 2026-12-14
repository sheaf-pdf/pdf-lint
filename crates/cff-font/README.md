# cff-font

Adobe's Compact Font Format (CFF, Technical Note #5176) and its Type 2 charstrings (Technical Note #5177), for untrusted input, in safe `no_std` Rust: every call bounded by limits its caller sets, no input able to make it panic, and each departure from the format said at its place in the data.

**This version reads a font set and its fonts' DICTs, charstrings, subroutines, charsets and encodings, a CIDFont's Font DICTs and FDSelect among them, and analyses a glyph's Type 2 charstring: its stem hints, its advance width, its `seac`'s components, and whether every subroutine it calls is called by a number a subsetter can rewrite; and draws a glyph's outline, the path its charstring draws, to a caller's path; and gives the closure of a set of glyphs, the glyphs and subroutines a subset that keeps them keeps; and writes a subset of a font that keeps a set of glyphs and the subroutines they call, renumbered, keyed as the font is or as a CIDFont of the caller's CIDs.** `FontSet::read` reads the `Header` and the Name, Top DICT, String and Global Subr INDEXes, each an `Index`, a view of the data whose offsets are checked once, at the read. `FontSet::font` reads one `Font` of the set whole: its Top DICT, a `dict::Dict` whose entries are held to what their operators take and decoded once; its CharStrings INDEX; its `Charset`, which names each glyph by a SID, or a CIDFont's by a CID; a name-keyed font's `Encoding`, which gives each code its glyph, and its `Private` DICT and Local Subrs, a `Subrs` with the bias its charstrings call them by; and a CIDFont's `Ros`, its Font DICTs, each with its Private DICT and Local Subrs, and its FDSelect, which gives each glyph its Font DICT. So a font's name, a SID's string, a DICT's operands, a glyph's charstring, its name, the glyph of a SID, a CID or a code, its Private DICT and a subroutine are lookups that can't fail. It reads a font as the note has it; `FontSet::font_as` reads one by the `Reading` the caller chooses, `Reading::Pdfium` reading a font's encoding and charset, and drawing its glyphs, as PDFium does where the two part. What it reads past is a `Fault`, given to a `Sink` at its `Place` in the data's `Structure`; what it can't read is an `Error`. The crate holds what a call is bounded by, `Limits` spent through a `Budget`; and the format's fixed tables, which every font shares and none stores: its 391 standard strings, by `Sid`; the charsets and encodings it predefines, `PredefinedCharset` and `PredefinedEncoding`; and the operators a DICT names its entries by, with their operands and defaults, in `dict`. `Font::glyph` runs a glyph's charstring and the subroutines it calls on Technical Note #5177's machine, giving a `charstring::Glyph`, its stem hints, its width, a `charstring::Width`, and a `seac`'s components, `charstring::Components`; `Font::outline` runs it on the same machine and tells a caller's `Path` the outline it draws, each `Point` in the charstring's own coordinates, exact 16.16 with no matrix applied (`Font::matrix` gives the font's); `Font::closure` runs a set of glyphs and their components, each once, giving a `charstring::Closure`, the glyphs and subroutines a subset that keeps them keeps; the numbers and operators a charstring is written in are `charstring::Fixed` and `charstring::Operator`. `Font::subset` writes a subset of a font that keeps a set of glyphs: a font set of the one font, its glyphs' charstrings, names and codes and its DICTs' entries as the font has them, the subroutines its glyphs call renumbered most called first, each call's number written anew, and each structure it writes itself in its smallest form, giving a `Subset`, each of its glyphs' GID in the font; or, keyed by CIDs (`Keying::Cid`), a CIDFont of the caller's `Collection` whose glyphs are named by the CIDs the caller gives (`Cids`), in their order, a name-keyed font's Private DICT in a Font DICT of its own, and its programs the same bytes as under the font's own keying.

## Quickstart

```rust
use cff_font::charstring::Width;
use cff_font::dict::Number;
use cff_font::{Budget, EncodingFormat, Fault, FontSet, Limits, Place};
use cff_font::{PredefinedEncoding, Sid};

// A font set of one font, `Tiny`, of three glyphs, `.notdef`, `A` and `B`,
// typed byte by byte. An integer from -107 to 107 is one byte, 139 more.
let data: &[u8] = &[
    1, 0, 4, 1, // the header: version 1.0, of 4 bytes, offsets of 1 byte
    0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX: one name
    0, 1, 1, 1, 8, // the Top DICT INDEX: one DICT, of 7 bytes:
    168, 15, // the charset at 29,
    173, 17, // the CharStrings INDEX at 34,
    142, 183, 18, // and the Private DICT, of 3 bytes, at 44
    0, 0, // the String INDEX, empty: the glyphs are named by standard strings
    0, 0, // the Global Subr INDEX, empty
    0, 0, 34, 0, 35, // the charset, format 0: glyphs 1 and 2 are SIDs 34 and 35
    0, 3, 1, 1, 2, 3, 4, 14, 14, 14, // the CharStrings INDEX: each `endchar`
    248, 136, 20, // the Private DICT: defaultWidthX, 500
];

// Read under the default limits, the first fault kept, were there one.
let mut budget = Budget::new(Limits::DEFAULT);
let mut fault: Option<(Place, Fault)> = None;
let set = FontSet::read(data, &mut budget, &mut fault).unwrap();
assert_eq!(set.name(0), Some(b"Tiny".as_slice()));
let font = set.font(0, &mut budget, &mut fault).unwrap();
assert_eq!(fault, None);
assert_eq!(font.glyph_count(), 3);

// A glyph by its name: SID 35 is the standard string `B`, which the charset
// gives glyph 2.
assert_eq!(Sid::new(35).standard(), Some(b"B".as_slice()));
assert_eq!(font.charset().sid_to_gid(Sid::new(35)), Some(2));
assert_eq!(font.glyph_name(2), Some(b"B".as_slice()));

// A glyph by its code: a font without an Encoding takes the Standard
// Encoding, whose code 65 is `A`; its code 97, `a`, shows no glyph here.
let encoding = font.encoding().unwrap();
let standard = EncodingFormat::Predefined(PredefinedEncoding::Standard);
assert_eq!(encoding.format(), standard);
assert_eq!(encoding.gid(65), Some(1));
assert_eq!(encoding.gid(97), None);

// Its charstring, as bytes, and its Private DICT's default width.
assert_eq!(font.charstring(1), Some([14].as_slice()));
let private = font.private_for(1).unwrap();
assert_eq!(private.default_width_x(), Number::Integer(500));

// Its charstring analysed: `endchar` alone, so no stem hints, and no
// width of its own, so the Private DICT's default.
let glyph = font.glyph(1, &mut budget, &mut fault).unwrap();
assert_eq!((glyph.gid(), glyph.stems()), (1, 0));
assert_eq!(glyph.width(), Width::Default(Number::Integer(500)));
assert_eq!(fault, None);

// What the reading spent: work, and the memory the font holds, which
// `release` gives back.
assert!(budget.work_used() > 0);
assert_eq!(budget.working_used(), font.held());
font.release(&mut budget);
assert_eq!(budget.working_used(), 0);
```

## Reading a font set

CFF data is a font set (Technical Note #5176, §2): a header, then four INDEXes in fixed places, then each font's own structures, which its Top DICT gives the offsets of. `FontSet::read` reads the first five:

- **The header** (§6, Table 8), a `Header`: the format's version, of which a major version other than 1 is refused (`Error::Version`) and any minor one read; the header's size, which says where the Name INDEX begins, past any bytes a later version puts after the four this one knows; and the size of offsets counted from the data's first byte, which no field of the format is sized by, so that one outside 1 to 4 is a fault read past (`Fault::HeaderOffsetSize`).
- **The INDEXes** (§5, Table 7), each an `Index`: a count, an offset size of 1 to 4 bytes, the count's offsets and one, and the objects' bytes they divide. Each offset is read once, at the read, and held to the format: the first is 1, none is less than the one before it, and the last reaches no further than the data. So `Index::get` gives an object's bytes, `Index::offset` where it begins in the data, and `Index::iter` each in turn, with nothing left to fail. An empty INDEX is its count alone, two bytes.
- **The Name INDEX** (§7): each font's name, which `FontSet::name` gives as stored. The names are sorted by their bytes, and one that sorts before the one before it is a fault (`Fault::NamesUnsorted`), checked only where the sink wants faults; a font deleted from the set without its data being taken out has a name whose first byte is NUL, which is left out of the order.
- **The Top DICT INDEX** (§8): each font's Top DICT, one for each name. Where the two counts differ, that's a fault (`Fault::FontCount`), and the set's fonts are the lesser count (`FontSet::font_count`). A set with no name or no Top DICT has no font (`Error::NoFont`).
- **The String INDEX** (§10): the strings past the 391 standard ones, SID 391 its first. `FontSet::string` gives any SID's string, a standard one or the font set's own, and `None` for a SID past them.
- **The Global Subr INDEX** (§16): the subroutines every font's charstrings may call.

## Reading a font

`FontSet::font` reads one font of the set whole, each structure once, so that what it gives is lookups that can't fail:

- **The Top DICT** (§§4, 9), a `dict::Dict`. A DICT is a run of entries, each its operands, numbers, then its operator. Each entry is held to what its operator takes: its count (`Operator::takes`: the kind's, and six for `FontMatrix` and four for `FontBBox`), its kind (Table 6: an integer of 0 or more for an offset, a size, a count or a charstring type; 0 or 1 for a boolean; 0 to 65,535 for a SID), at most 48 operands (`DICT_OPERANDS`), and the DICT it's in (Table 23's operators only in a Private DICT, and Table 10's only in a Top DICT with `ROS`). An entry that isn't is set aside with a fault, and so is one with a byte the format reserves among its operands or a real that Table 5's nibbles don't write; of an operator given twice, the later good entry is kept. An entry set aside is read as though the DICT lacked it, but that a Top DICT's `ROS` or `SyntheticBase` says the kind of font by being there (§§17, 18), kept or set aside, and that an offset to a structure the font is read by (`charset`, `Encoding`, `CharStrings`, `Private`, `FDArray`, `FDSelect`, `Subrs`) set aside is an error (`Malformed::Offset`), as one past the data's end is: its default would read a structure the font didn't give. The entries kept are decoded once into the `Dict`, so `Dict::get` gives an operator's operands as a slice of `dict::Number`s, `Dict::iter` each operator with its operands, and `number`, `integer`, `boolean`, `sid` and `array` an operator's value, or the Technical Note's default where the DICT lacks it and the operator is its own (a Top DICT's Table 9's, and Table 10's where it's a CIDFont's, but `Encoding` then; a Font DICT's Tables 9 and 10; a Private DICT's Table 23), and `None` for another DICT's. A real keeps 19 significant digits (`DECIMAL_DIGITS`), with a fault where it had more and one dropped isn't 0.
- **The CharStrings INDEX** (§14): each glyph's charstring, by GID, as bytes, which `Font::glyph` analyses. A Top DICT without `CharStrings` (`Error::Missing`) and an empty INDEX (`Error::NoGlyphs`) are errors, as a font has a glyph at least.
- **The charset** (§§11, 13), a `Charset` (`Font::charset`): each glyph's name, a SID, or a CIDFont's CID, GID 0 `.notdef`'s 0. It's a predefined one where the Top DICT's `charset` gives its ID, ISOAdobe where there's no `charset` (`CharsetFormat::Predefined`), or the font's own where it gives an offset: format 0, a name a glyph, or formats 1 and 2, ranges of names in order, each its first and how many follow it, a Card8 or a Card16, until every glyph is named. It's read once into a table of each glyph's name and its inverse, sorted, so `Charset::sid` and `cid` give a glyph's name, `sid_to_gid` and `cid_to_gid` a name's glyph, and `Font::glyph_name` a glyph's name's string, without a walk of the charset; of a name given two glyphs, its glyph is the first. Another format (`Malformed::Format`) and data that ends before every glyph is named (`Error::Truncated`) are errors. A CIDFont of a predefined charset (`Fault::CidFontPredefinedCharset`), read as given; a predefined charset that names fewer glyphs than the font has (`Fault::CharsetShort`), the rest unnamed (read as PDFium reads it, refused: below); a last range past the glyphs (`Fault::CharsetLong`), its excess set aside; a range past name 65,535 (`Fault::CharsetRange`), its glyphs past it unnamed (read as PDFium reads it, named by the next range: below); a name given a glyph before (`Fault::RepeatedGlyph`); a CID at or past the CIDFont's `CIDCount` (`Fault::CidPastCount`); and a name-keyed font's SID past 64,999 or of no string (`Fault::SidPastMax`, `Fault::NoString`) are faults read past.
- **The encoding** (§§11, 12), a name-keyed font's `Encoding` (`Font::encoding`): the glyph each of the 256 one-byte codes shows, or none. It's a predefined one where the Top DICT's `Encoding` gives its ID, the Standard Encoding where there's no `Encoding` (`EncodingFormat::Predefined`), each code giving a SID and showing the glyph the charset names by it; or the font's own where it gives an offset, which gives each code a glyph: format 0, a code a glyph, or format 1, ranges of codes in order, each its first and how many follow it, for the glyphs in order from GID 1; either with supplements (`Encoding::has_supplements`), more codes, each for a glyph named by its SID; and its main table's count of codes or ranges is `Encoding::entries`. It's read once into a table of each code's glyph, held inline, so `Encoding::gid` gives a code's glyph by an index; no code shows `.notdef`, GID 0, and of a code given two glyphs, its glyph is the first (read as PDFium reads it, the last: below). Another format (`Malformed::Format`) and data that ends inside it (`Error::Truncated`) are errors. Codes for glyphs past the font's (`Fault::CodePastGlyphs`), set aside; a range past code 255 (`Fault::CodeRange`), its glyphs past it unencoded and counted; a code given a glyph before (`Fault::RepeatedCode`); a supplement of a SID the charset names no glyph by, or `.notdef`'s (`Fault::UnknownGlyph`), set aside; and a supplement's SID past 64,999 or of no string (`Fault::SidPastMax`, `Fault::NoString`) are faults read past. A CIDFont has none, and isn't given the Standard Encoding, the operator's default: its Top DICT's `Encoding` is set aside with a fault (`Fault::CidFontEncoding`), and `Font::encoding` is `None`.
- **The Private DICT** (§15), a `Private`: a name-keyed font's hinting values and widths (`default_width_x`, `nominal_width_x`), where its Top DICT's `Private` says, of any length, 0 included. One without `Private` is read as a Private DICT of no bytes, with a fault (`Fault::NoPrivate`). Its `OtherBlues` and `FamilyOtherBlues` come after `BlueValues` and `FamilyBlues`, or that's a fault.
- **The Local Subrs** (§16), where the Private DICT's `Subrs` says, from the Private DICT's first byte: a `Subrs`, as `Font::global_subrs` is for the Global Subr INDEX, with the bias a charstring's subroutine numbers are given by, 107, 1,131 or 32,768 by the count (0 for Type 1 charstrings), and `Subrs::get` a subroutine by its biased number.
- **A CIDFont** (§18), whose Top DICT has `ROS` first, which `Font::ros` gives (a `Ros`: the registry's and ordering's SIDs and the supplement; `None` where the entry was set aside), keeps its Private DICTs in its Font DICTs, each a DICT of Tables 9's and 10's operators for the glyphs that take it (`Font::font_dict`), with a Private DICT and Local Subrs of its own where its `Private` says, or one of no bytes with a fault (`Fault::NoPrivate`), as a name-keyed font's. A Private DICT that Font DICTs share, the same bytes, is read once, for the first, its faults told once; and Private DICTs of more bytes in all than the data has, which only Private DICTs that overlap are, are an error (`Malformed::Privates`), so reading a CIDFont's Private DICTs is never more work than its data's length. The Font DICT INDEX is where the Top DICT's `FDArray` says (`Error::Missing` without one, `Error::NoFontDicts` where it's empty), and its first 256 Font DICTs are read, as a glyph's Font DICT is a Card8 (`FONT_DICTS`), with a fault where it holds more (`Fault::FontDicts`). **The FDSelect** (§19), where `FDSelect` says, gives each glyph its Font DICT: format 0, a byte a glyph, or format 3, ranges of glyphs, each its first GID and its Font DICT, from GID 0 in increasing order, and a sentinel, the glyph count. Another format (`Malformed::Format`, CFF2's format 4 among them), ranges that don't begin at 0 (`Malformed::FirstRange`), none, out of order or short of the glyphs (`Malformed::Ranges`), and a Font DICT past the font's (`Malformed::FontDict`) are errors; a range of no glyphs (`Fault::EmptyRange`) and a sentinel past the glyphs (`Fault::SentinelPastGlyphs`) are faults read past. A CIDFont of one Font DICT without FDSelect gives each glyph that one, with a fault (`Fault::NoFdSelect`); one of more is refused (`Error::Missing`). The FDSelect is read once into a table of a byte a glyph, so `Font::fd_index` gives a glyph's Font DICT and `Font::private_for` its Private DICT without a search. A name-keyed font has one Private DICT, `fd_count` 1, and `fd_index` 0 for each glyph. **A synthetic font** (§17), whose Top DICT has `SyntheticBase`, is refused (`Error::Synthetic`, with its base where the entry was kept).

A font holds the working memory its DICTs' kept operands take, a charset of its own its tables, and a CIDFont its table of Font DICTs and its FDSelect's table (`Font::held`), each charged before it's allocated; `Font::release` gives it back to a budget that's used again, and a call that fails gives back what it charged before it returns.

**Two readings.** `FontSet::font` reads a font as Technical Note #5176 has it, `Reading::Strict`. `FontSet::font_as` reads it by the `Reading` the caller chooses: `Reading::Strict`, or `Reading::Pdfium`, which reads a font's encoding and charset as PDFium does, as of chromium/8152, where it reads them otherwise than the note's strict reading. A code given more than one glyph shows the one given last, the main table's codes or ranges in order and then the supplements, where the strict reading keeps the first; a supplement of `.notdef` takes its code's glyph away, where the strict reading keeps it; and an encoding of format 1 and no ranges gives no code a glyph, its supplements' neither, as PDFium makes no use of it, where the strict reading gives the supplements' codes. PDFium also loads no program of a font whose encoding is of format 0 with no codes and ends the file it reads: as the data read here needn't be that file (an OpenType font's `CFF ` table is followed by others), that's left to a caller who has the file, by the encoding's format and entries (`Encoding::entries`, its main table's codes or ranges) and the Top DICT's `Encoding`. A charset's range past name 65,535 ends there, and the next range names the glyph after it, where the strict reading counts the glyphs it would name past it, unnamed; and a font whose predefined charset names fewer glyphs than it has is refused (`Error::CharsetShort`), as PDFium loads no program of it, where the strict reading leaves the rest unnamed. Under either reading a font reads the same structures, tells the same faults, holds the same working memory and charges the same work, but for a charset's ranges after one past 65,535, which each reads as its own, and a predefined charset short of the glyphs, refused after the same faults. `Font::reading` says which a font was read by, and a subset writes the codes its font was read with.

**How a font opens.** `Reading::Pdfium` also opens a font as PDFium loads a program of it or loads none, as of chromium/8152. It refuses data whose header's offSize is past 4 (`Malformed::OffsetSize`), though no field is sized by it; a font with an entry of its Top DICT, a Private DICT or a Font DICT that has fewer operands than PDFium reads its operator with (`Error::Operands`: four for `FontBBox`, six for `FontMatrix`, two for `Private`, three for `ROS`, and one for each other operator but `XUID`, `BaseFontName`, `BaseFontBlend` and a Private DICT's arrays; the operands counted since the last operator, a real that writes no number and the reserved byte 27 among them, any other reserved byte emptying the count); a font one of whose DICTs ends in an escape byte, the first of an operator's two (`Malformed::Escape`); and a CIDFont without FDSelect, whatever Font DICTs it has (`Error::Missing`). The strict reading reads past each with a fault. And it reads on two fonts PDFium draws and the strict reading refuses, telling each as a fault: a synthetic font (§17), read by its own CharStrings, charset, encoding and Private DICT whatever its `SyntheticBase` names (`Fault::Synthetic`), whose subset writes no such entry; and a format 3 FDSelect whose first range begins after GID 0, the glyphs before it taking Font DICT 0 (`Fault::FirstRange`). PDFium reads none of the Font DICTs of a CIDFont with more than 256, so the rules for a DICT aren't held to such a font's Font DICTs. Where one reading refuses a font the other reads on, it has told the other's faults to there, for no more work; and a font `Reading::Pdfium` reads on is whole for every lookup, and its subset is one the strict reading reads.

## Analysing a charstring

A glyph's charstring is a program of Technical Note #5177's stack machine: each number it writes is pushed onto an argument stack, and each operator takes its arguments from it (§3). `Font::glyph` runs a glyph's program and every subroutine it calls, giving a `charstring::Glyph`:

- **Its tokens** (§§3.2, 3.3, Appendix A): a number in one of five forms, each a `charstring::Fixed` (16.16 fixed point): a byte 32 to 246 for -107 to 107; a byte 247 to 250 or 251 to 254 and one more for 108 to 1,131 or -108 to -1,131; 28 and a 16-bit integer; or 255 and a 16.16 number. An operator is a byte 0 to 31 but 28, or the escape, 12, and a second, one of Appendix A's 48 `charstring::Operator`s; a code the appendix reserves (CFF2's `blend` among them) is refused (`Refusal::Reserved`), as is a token cut short by its program's end (`Refusal::Truncated`). A `hintmask` or `cntrmask` is followed by its mask, as many bytes as the stems declared before it need (§4.3), so a program's tokens are found by running it, not by a scan of its bytes.
- **The machine** (§§3, 4): an argument stack of 48 numbers (`ARGUMENT_STACK`; one more is `Refusal::StackOverflow`, and an operator of more arguments than it holds `Refusal::StackUnderflow`), from whose bottom each path, hint and `endchar` operator takes its arguments and which it clears (§4's `|-`), and from whose top the arithmetic, storage and conditional operators take theirs and push their results; a transient array of 32 numbers for `put` and `get` (`TRANSIENT_ARRAY`; an index outside it is `Refusal::TransientIndex`); and calls nested 10 deep (`SUBR_DEPTH`, the glyph's own program at 0; one deeper is `Refusal::TooDeep`).
- **Its stem hints** (§4.3, `Glyph::stems`): half the arguments of each `hstem`, `vstem`, `hstemhm` and `vstemhm`, rounded down, and of each `hintmask` and `cntrmask` that has arguments before it, its implicit `vstem`s, the width aside, 96 at most (`STEM_HINTS`; more is `Refusal::TooManyStems`). A mask is a bit a stem, as many bytes as the stems declared before it need, so the count is what the glyph's masks are read by. A mask's bits past its stems are zero (`Fault::MaskBits`), and a mask before any stem is declared is read as no bytes (`Fault::MaskWithoutStems`). A stem hint operator after the glyph's first `hintmask` or its first moveto is refused, and so is a mask with two numbers or more before it there (`Refusal::HintOrder`): PDFium counts no stem after either, so its masks keep their length, and the bytes after such an operator are cut one way by the note's count and another by PDFium's, a subset cut by one lacking what the other reads.
- **Its width** (§4.1 Note 4, `Glyph::width`, a `charstring::Width`): the first of the operators Note 4 lists that the glyph runs (`hstem`, `hstemhm`, `vstem`, `vstemhm`, `cntrmask`, `hintmask`, `hmoveto`, `vmoveto`, `rmoveto` and `endchar`) is given the width where it's given one more argument than its pattern takes, by parity: an odd count, but an even one for `hmoveto` and `vmoveto`. Then the width is `Width::Stated`, the glyph's Private DICT's `nominalWidthX` with that number, kept apart and exact; otherwise `Width::Default`, its `defaultWidthX`. `Width::to_f64` is the advance as one number.
- **Its paths and their order** (§§3.1, 4.1): each operator that clears the stack is held to its pattern of arguments (`rmoveto` 2, `hlineto` k, `rrcurveto` 6k, `hvcurveto` 4+8k, 5+8k, 8k or 8k+1, `flex` 13, a stem operator 2k, `endchar` 0 or 4, and so on, the width aside), another count a fault (`Fault::Arguments`), the stack cleared and a hint operator's stems counted all the same; but a count PDFium draws nothing of the glyph at is refused (`Refusal::Arguments`): an `rmoveto` of fewer than two arguments, an `hmoveto` or `vmoveto` of none, an `rlineto` of an odd count, an `hhcurveto`, `vvcurveto`, `hvcurveto` or `vhcurveto` of one, an `rcurveline` of none or one more than a multiple of six, an `rlinecurve` of an odd count or fewer than six, a `flex` of fewer than twelve, an `hflex` of fewer than seven, an `hflex1` of fewer than nine, a `flex1` of fewer than eleven, and an `endchar` of two or three. A path operator before the glyph's first moveto (`Fault::NoMoveto`) decides no width; a stem hint after a mask or a path operator, `hstem` after `vstem`, or a mask's implicit `vstem`s after a mask or a path operator are out of the hints' order (`Fault::HintOrder`), where it isn't refused (above).
- **Its calls** (§4.7): `callsubr` through the Local Subrs of the glyph's Private DICT, a CIDFont's glyph's Font DICT's, and `callgsubr` through the Global Subrs, each number with its INDEX's bias. A number past the INDEX, or a local call where the Private DICT has no Local Subrs, is refused (`Refusal::NoSuchSubr`): the note calls the result undefined. A local call in a global subroutine is of the calling glyph's Local Subrs. A subroutine is named by a `charstring::SubrRef`, its INDEX and its place, and each call's number is held to the rule below.
- **Its end:** `endchar`, from any depth, ends the glyph, and `return` a subroutine (§§4.2, 4.7); a `return` in the glyph's own program is refused (`Refusal::ReturnInGlyph`). A program that ends without its last operator is read as ending there, with a fault (`Fault::NoEnd`): a subroutine returns, and a glyph's program ends as if `endchar` were last, so a charstring of no bytes reads; one that leaves two or three numbers there is refused as an `endchar` of two or three is (`Refusal::Arguments`). Bytes after a program's end never run (`Fault::AfterEnd`). After a call whose subroutine's `endchar` ended the glyph, the program that made it, and each that called it, may have its own last operator alone, `endchar` or a subroutine's `return`, as §§2.3 and 3.1 ask a program to end, read with no fault; any other byte there is refused (`Refusal::AfterEndingCall`): the note never runs it, and a reader that ends only the subroutine at its `endchar` returns and runs it, so a subset cut by one reading would lack what the other calls. A program of more than 65,535 bytes, a glyph's or a subroutine's, is refused where it's first read (`CHARSTRING_BYTES`, `Refusal::TooLong`).
- **Its components** (Appendix C, `Glyph::components`, a `charstring::Components`): an `endchar` given four arguments past the width, `adx ady bchar achar`, is a `seac`'s (given more, its last four are read so, as other readers read them, with `Fault::Arguments`), the glyph drawn of a base and an accent, the accent's origin moved by (`adx`, `ady`). Each code is a whole number 0 to 255 that the Standard Encoding encodes, whatever the font's own encoding, and its glyph is the one the charset names by that code's SID, whatever its GID. A code past them is refused (`Refusal::SeacCode`), as is a name the charset gives no glyph (`Refusal::SeacGlyph`, by its SID) and a `seac` in a CIDFont, whose glyphs have no names (`Refusal::SeacInCidFont`). `Font::glyph` names the components and doesn't analyse them.
- **§4.4-4.6's operators**, the arithmetic, storage and conditional ones, are run on their numbers: a sum, a difference, a negation and an absolute value wrap; a product and a quotient round to the nearest unit, a half away from zero; a square root is the floor of the exact one; `index` and `roll` take their operands' integer parts, and an `index` of an element past the stack's, or a `roll` of a negative count or of more elements than the stack holds, is refused (`Refusal::OutOfRange`). `random` is refused (`Refusal::Random`): the note leaves its number to the interpreter, and a reader that doesn't run it clears the stack there, so that the stems a later hint declares, and the bytes a mask is read as, would be that reader's. A division by zero, the root of a negative number and a `get` before its `put` are 0, with a fault (`Fault::DivideByZero`, `Fault::NegativeSqrt`, `Fault::TransientUnset`). `dotsection` (Appendix C) leaves the stack as it is; the path operators take their arguments and clear it.

**A subroutine number a subsetter can rewrite.** A subset that keeps a font's subroutines, renumbered, rather than writing their programs into each glyph's, rewrites the number each call it keeps is given. So **each call's number must be the number token written immediately before the `callsubr` or `callgsubr`, in the same program, a whole number in any of §3.2's forms.** Then the program's own bytes say which subroutine it calls, the same for every glyph that runs it and every state it's run in, and a subsetter rewrites that one token, in whatever form the new number needs. Any other number is a value of the run, not of the bytes, which a rewrite of the bytes can't follow, and is refused, `Refusal::ComputedSubr`, naming what came before the call: an arithmetic, storage or conditional operator (`add`, `get`, `index`, `roll`, `ifelse` and the rest), whose result is the number; a call, whose subroutine left it; `dotsection`, which leaves the stack, so the number was written for the operator after it; or nothing, where the call is its program's first token, so its number was carried in from its caller, and the subroutine called from two places could be given two. A number with a fraction is refused too (`Refusal::FractionalSubr`), as a subroutine's number is an integer (§4.7). Two cases the rule reads but a subset must know of are the closure's to report (below): a global subroutine whose own local calls are made for glyphs of two Font DICTs, in two numberings; and a subroutine whose masks are read at two widths, whose bytes are then two programs.

A program whose bytes have no reading the note gives is refused, `Error::Charstring`, which names the glyph, the subroutine where it's in one, its `Place` (the byte, in its INDEX, with the glyph) and what's refused, a `Refusal`: a token past the program's end, an operator Appendix A reserves, an operator of more arguments than the stack holds, a count of arguments or a hint operator PDFium parts from the note at (above), a call of a subroutine the INDEX hasn't, a call whose number the rule above refuses, a `return` in a glyph's own program, bytes after a call whose subroutine ended the glyph, an `index` or `roll` of elements the stack hasn't, `random`, a `seac` whose components aren't found, and each of Appendix B's limits (Bounds, below). A font whose charstrings aren't Type 2's is refused (`Error::CharstringType`), as is a glyph past the font's (`Error::NoSuchGlyph`). The analysis charges a unit of work for the glyph, one for each byte its programs read, one for each call and one for each fault, whatever the sink wants, and one for each number a subroutine's summary leaves; its work is linear in what it reads, not in the paths through its subroutines (Bounds, below). The machine's stack, transient array and call frames are arrays of Appendix B's sizes, and the summaries it keeps while it runs are charged to the working memory and given back when it ends.

`Font::closure` gives what a subset that keeps a set of glyphs keeps of the font's charstrings, a `charstring::Closure`: each glyph asked, analysed as `Font::glyph` analyses it, once however often it's asked, and each of its `seac`'s components, added and analysed once too; and the subroutines their programs call, by their places in their INDEXes, the global ones (`Closure::global_subrs`) and each Private DICT's local ones (`Closure::local_subrs`, by Font DICT). A global subroutine whose own program makes a local call is of the calling glyph's Font DICT's Local Subrs, so one run by glyphs of two Font DICTs is called in two numberings and is shared (`Closure::shared_global_subrs`). `Closure::glyphs` and the others give GIDs and places ascending, and `Closure::contains` asks of a glyph; `.notdef` is in it where it's asked. What a subset can't keep is refused, `Error::Charstring` at the byte: a `seac` whose component is a `seac` itself, which Appendix C says may not be nested (`Refusal::SeacNested`), and a subroutine whose masks are read at two widths in bytes, as the stems before two of its masks need (`Refusal::MaskWidths`), which `Font::glyph` reads. It charges the working memory of its sets before it makes them, a bit a glyph and a subroutine in `u64` words and a byte a subroutine for its masks' width, and a unit of work for each eight bytes of them; the closure holds its sets (`Closure::held`) until `Closure::release` gives them back, and a call that fails holds nothing.

```rust
use cff_font::charstring::{Fixed, Operator, Width};
use cff_font::dict::Number;

// 10 is a subroutine call, 12 26 a square root; 12 0 is `dotsection`,
// and 0 and 12 1 are reserved.
assert_eq!(Operator::from_byte(10), Some(Operator::Callsubr));
assert_eq!(Operator::from_escaped(26), Some(Operator::Sqrt));
assert_eq!(Operator::Dotsection.name(), "dotsection");
assert_eq!(Operator::from_byte(0), None);
assert_eq!(Operator::from_escaped(1), None);

// A number of the 255 form is 16.16: 0x00018000 is 1.5.
let half = Fixed::from_bits(0x0001_8000);
assert_eq!(half.to_string(), "1.5");
assert_eq!(half.integer(), None);
assert_eq!(Fixed::from_i16(-3).integer(), Some(-3));

// A width a charstring gives is its number with `nominalWidthX`.
let nominal = Number::Integer(120);
let width = Width::Stated { nominal, delta: half };
assert_eq!(width.to_f64(), 121.5);
```

## Drawing an outline

`Font::outline` draws a glyph's outline (Technical Note #5177, §4.1): it runs the glyph's charstring on the machine `Font::glyph` analyses it on, tells a `Path` of the caller's each subpath as the program draws it, and gives the `charstring::Glyph` the analysis gives (its width, its stem hints, a `seac`'s components).

- **Its points** are each a `Point`, two `charstring::Fixed`, in the charstring's own coordinates: the exact 16.16 sum of the numbers the program gives, from the glyph's origin, with no matrix, scale or rounding applied. A sum past what 16.16 holds wraps, and is told once a glyph (`Fault::Coordinate`). `Font::matrix` gives the matrix that takes a glyph's points to text space, six `f64`s: a name-keyed font's `FontMatrix`, Table 9's `0.001 0 0 0.001 0 0` by default; and for a CIDFont's glyph its Font DICT's `FontMatrix` and then the Top DICT's, their product, one that isn't written the identity, which is the CIDFont format's rule (Technical Note #5176 gives none). `Font::font_matrix` and a Font DICT's entry (`Font::font_dict`) give the two apart, each number exactly as it's written.
- **Its path:** every moveto is told (`Path::move_to`), each line and each curve (`line_to`, `curve_to`), a flex (`flex`, `hflex`, `hflex1`, `flex1`) as its two curves, and each subpath's end (`close`), before the next moveto and at the glyph's end. The stem hints are read, for `Glyph::stems` and the masks' lengths, and not told: the path is unhinted. A `hintmask`'s and a `cntrmask`'s bytes are told where they stand, to a path that wants them (`Path::hint_mask` and `Path::counter_mask`, which do nothing unless a path implements them).
- **What a path may rest on,** whatever the bytes: every line and curve lies in a subpath, one drawn before any moveto opening a subpath at the current point (`Fault::NoMoveto`); each `move_to` has exactly one `close`, and a glyph that moves nowhere tells neither; a mask is told where it stands; an operator given a count of arguments its pattern doesn't take (`Fault::Arguments`) draws the whole groups its pattern takes, from its first argument, and nothing for the rest, as `Path`'s docs say of each operator (a font read as PDFium reads one draws such a count as PDFium does, below); on an error the path has been told what was drawn before it; and the calls are no more than the units of work charged.
- **A `seac`** (Appendix C) is drawn by its components, after what its own program drew: the base, from the glyph's origin, then the accent, each of its points moved by (`adx`, `ady`); each a glyph of its own, run from its first byte with its own stem hints and its own width, read and left. The glyph given is the `seac`'s own. A component that is a `seac` itself is refused (`Refusal::SeacNested`).
- **As PDFium draws** (`Reading::Pdfium`, as of chromium/8152): `Font::outline` and `Outlines::draw` of a font read by `Reading::Pdfium` draw a charstring as PDFium does where it parts from the note, by the rules `Reading::Pdfium`'s docs list, each measured of PDFium: a moveto moves by its last arguments and takes the width by its count; `hhcurveto`, `vvcurveto`, `hvcurveto` and `vhcurveto` skip a first pair they can't take; a `flex` of twelve is drawn; no stem is counted after the first `hintmask` or moveto; a mask its program cuts short is the bytes it has; a number or an escape its program's end cuts short is read with a 0 for each byte it's missing; a reserved operator and `dotsection` empty the stack; `endchar` in a subroutine ends the glyph whatever follows its call; `neg`, `abs`, `div` by 0, `sqrt`, `random`, `index` and `roll` are PDFium's; `put` outside the transient array stores nothing and `get` outside it leaves nothing; calls nest 16 deep and a charstring is of any length; and a `seac`'s components are PDFium's table's (`Outlines::component`), a CIDFont's too, run with the `seac` glyph's Local Subrs. What such a drawing reads past that the note's refuses is a fault, `Fault::ReadPast`, which holds the `Refusal`. A glyph PDFium draws nothing of is `Error::Undrawn`, which names what `Error::Charstring` names: a count below an operator's least, a number an operator takes that isn't an integer as written (`Refusal::Operand`: a subroutine's number, `index`'s, `roll`'s, `put`'s and `get`'s, a `seac`'s codes), a seventeenth nested call, 20,000,000 numbers and operators (`Refusal::TooManyOperations`), and what the note's limits and reading refuse that PDFium refuses too. So a caller drawing beside PDFium is told a glyph PDFium leaves blank by an error of its own (`Error::Undrawn`), where the note's drawing gives `Error::Charstring`, which a drawing as PDFium draws gives for none. The analysis, a closure and a subset are the note's whatever the font's reading.
- **Its calls:** a drawing rewrites nothing, so where `Font::glyph` refuses a call whose number isn't a whole number written just before it, `Font::outline` calls the subroutine the stack's top names, by its integer part. Everything else it reads, tells and refuses as the analysis does.

It charges what the analysis charges, a unit of work for the glyph, and for each component, one for each byte its programs read, one for each call and one for each fault, but that it runs every call of a subroutine and summarises none, so its work is that of the path it tells. It allocates nothing and holds no working memory.

```rust
use cff_font::{Budget, FontSet, Limits, Path, Point};

/// Keeps what a path is told, as text.
#[derive(Debug, Default)]
struct Told(String);

impl Path for Told {
    fn move_to(&mut self, to: Point) {
        self.0 += &format!("M {} {} ", to.x, to.y);
    }
    fn line_to(&mut self, to: Point) {
        self.0 += &format!("L {} {} ", to.x, to.y);
    }
    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        self.0 += &format!("C {} {} {} {} {} {} ", c1.x, c1.y, c2.x, c2.y, to.x, to.y);
    }
    fn close(&mut self) {
        self.0 += "Z ";
    }
}

// The Quickstart's `Tiny`, its `A` now a triangle:
// `100 0 rmoveto 300 700 300 -700 rlineto endchar`.
let data: &[u8] = &[
    1, 0, 4, 1, 0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', 0, 1, 1, 1, 8, 168, 15, 173, 17,
    142, 195, 18, 0, 0, 0, 0, 0, 0, 34, 0, 35, // the Private DICT now at 56
    0, 3, 1, 1, 2, 15, 16, // the CharStrings INDEX: three charstrings,
    14, // `.notdef`: `endchar`
    239, 139, 21, // `A`: 100 0 rmoveto
    247, 192, 249, 80, 247, 192, 253, 80, 5, // 300 700 300 -700 rlineto
    14, // endchar
    14, // `B`: `endchar`
    248, 136, 20,
];
let mut budget = Budget::new(Limits::DEFAULT);
let set = FontSet::read(data, &mut budget, ()).unwrap();
let font = set.font(0, &mut budget, ()).unwrap();

// `A`, glyph 1, drawn: a subpath of two lines, closed at `endchar`.
let mut told = Told::default();
let glyph = font.outline(1, &mut told, &mut budget, ()).unwrap();
assert_eq!(told.0, "M 100 0 L 400 700 L 700 0 Z ");

// What the analysis gives of it, and the matrix its points are placed by.
assert_eq!(glyph.width().to_f64(), 500.0);
assert_eq!(font.matrix(1), Some([0.001, 0.0, 0.0, 0.001, 0.0, 0.0]));

// `B` draws nothing, and a path is told nothing.
let mut told = Told::default();
font.outline(2, &mut told, &mut budget, ()).unwrap();
assert_eq!(told.0, "");

// The font's charstrings kept apart from it: a handle that borrows
// nothing, and draws over the data it's given again.
let outlines = font.outlines(&mut budget).unwrap();
font.release(&mut budget);
let mut told = Told::default();
outlines.draw(data, 1, &mut told, &mut budget, ()).unwrap();
assert_eq!(told.0, "M 100 0 L 400 700 L 700 0 Z ");
// `A`, code 65, is the glyph a `seac`'s component of that code names.
assert_eq!(outlines.component(65), Some(1));
outlines.release(&mut budget);
```

**A caller that owns a font's bytes** can't keep a `Font`, which borrows them, beside them. `Font::outlines` gives an `Outlines`, the font's charstrings as a drawing needs them, which borrows nothing: where the CharStrings INDEX and the Subr INDEXes are, the Font DICT each glyph takes, each Private DICT's `defaultWidthX` and `nominalWidthX`, and the glyph each code of a `seac`'s components names, read once, so no Private DICT is read again for a glyph. `Outlines::draw` is given the data the font was read from and draws a glyph as `Font::outline` does, by the same code: the same path, glyph, faults and work.

- **What it holds** is no byte of the data: places, counts, and tables of its own, the 256 codes' glyphs, an entry a Font DICT and a byte a glyph of a CIDFont's, some 90 KiB for the largest font. `Font::outlines` charges it to the working memory before it's made, with a unit of work for each code, each Font DICT and each glyph's byte; `Outlines::held` says it, and `Outlines::release` gives it back. So it isn't `Clone`.
- **Other data** is refused by its length (`Error::OtherData`), a guard against a slip and not a proof of the same bytes. Over other bytes of the same length a drawing is as bounded as over the font's own: every offset is read from the data as the call finds it, checked, and nothing is read outside it. A glyph whose charstring no longer lies in the data is an error (`Error::Truncated`), never a glyph of no path; a subroutine that doesn't is one the font hasn't (`Refusal::NoSuchSubr`).
- **`Outlines::component`** gives the glyph a `seac`'s component code names, by the reading the font was read by: the note's under `Reading::Strict` (the Standard Encoding's name for the code, and the charset's first glyph of that name; none in a CIDFont), and PDFium's under `Reading::Pdfium`, whose docs give its rules. A drawing finds a `seac`'s components by the font's reading too.

## Writing a subset

`Font::subset` writes a subset of a font that keeps a set of glyphs, their `seac`s' components (Technical Note #5177, Appendix C) and `.notdef`, glyph 0, as a font set of the one font (Technical Note #5176), appended to a `Vec<u8>` of the caller's, which is left as it was where the subset is refused. It gives a `Subset`, each of its glyphs' GID in the font, in the subset's order (the font's, or keyed by CIDs, theirs), holding two bytes of working memory a glyph until `Subset::release` gives them back.

- **Its glyphs** are the closure `Font::closure` gives, so a glyph whose charstring the analyzer refuses refuses the subset; under `Keying::Source` each is written as the font has it: its charstring, its name or CID, and a name-keyed font's codes. A glyph kept that the font's charset gives no name a subset can write, a SID naming no string, say, is refused (`Error::Unkeyed`).
- **Keyed by CIDs** (`Keying::Cid { cids, collection }`), as a PDF's CIDFontType0C font is, the subset is a CIDFont whose glyphs are named by the CIDs `cids` gives, in their order, in a charset of its own (never a predefined one, #5176 §18): `Cids::Gid`, each glyph's GID in the font, or `Cids::Map`, a CID for each of the font's glyphs by GID, which gives `.notdef` 0 and no two glyphs kept one CID (`Error::CidMap` for a map shorter than the font, `Error::NotdefCid`, `Error::CidTwice`). Its `ROS`, written first, is `collection`, a `Collection` (`Collection::ADOBE_IDENTITY`, or `Collection::new(registry, ordering, supplement)`): its registry and ordering found among the standard strings and the strings the subset keeps, by their bytes, or added after them. Its `CIDCount` is the font's where that counts every CID written (a CIDFont's entry, or none, whose default is 8,720; a name-keyed font's none), and else the largest CID and one. A CIDFont keeps its Font DICTs and FDSelect; a name-keyed font is written with one Font DICT, which holds its Private DICT alone (one of no bytes where it had none), an FDSelect, and no encoding, its Top DICT's other entries, `FontMatrix` among them, where they were. `UniqueID`, `XUID` and `UIDBase`, which identify a font's glyphs to a cache, are left out, and a `seac` (Appendix C), whose components a CIDFont has no names for, is refused (`Refusal::SeacInCidFont`). Its programs and subroutines are the same bytes under every keying.
- **Its subroutines** are those the closure keeps, never written into the glyphs that call them, renumbered as Technical Note #5176's §16 suggests: most called first (each counted by the calls the kept programs make of it), each takes the number whose token is shortest under the bias of the kept count, a tie kept in the order the font's own numbers rank them, so a subset of a subset moves none. Each kept call's number, the token written just before its `callsubr` or `callgsubr`, is written anew in its least form (Technical Note #5177, §3.2), and a Private DICT whose Local Subrs the subset keeps none of has no `Subrs`. Where a global subroutine calls the Local Subrs of two Font DICTs (`Closure::shared_global_subrs`), one token can't hold two numberings: each Font DICT a global subroutine calls into keeps its own numbering, each subroutine the subset leaves out a lone `return`. A program's bytes after its own `endchar` or `return`, which no run reads, are left out; a program written anew past a charstring's 65,535 bytes is refused (`Refusal::TooLong`).
- **Its DICTs** are the font's, each entry copied as the font has it but an offset, written for the subset's structure, and a SID, written for the subset's string, so no real number is written anew. A subset leaves out the strings nothing it writes names, the Font DICTs no glyph it keeps takes, the entries the font's read set aside, and an offset to a structure it doesn't write, such as a CIDFont's Top DICT's own `Private` or a Font DICT's `charset`. A CIDFont whose `ROS` didn't read is written `Adobe`, `Identity` and 0, a CIDFont still.
- **The structures it writes itself** are each in the smallest form: a charset of formats 0, 1 and 2, or a predefined one where it names the glyphs, by its ID (ISOAdobe's too, whose entry a Top DICT may leave out but some readers want); an encoding of formats 0 and 1, with supplements for a glyph's other codes, or the font's predefined one where each of its codes still shows the glyph it showed; an FDSelect of formats 0 and 3; and each INDEX's and DICT's offsets in the fewest bytes that hold them, found by widening each from a byte until none needs more. Every code the subset gives a glyph, the font gives it; and every code the font gives a glyph kept, the subset gives it, unless the font's read gave a fault for its charset (a name it gives two glyphs, which a supplement finds the first of).
- **Its size** is known before a byte of it is written: one past `Limits::output` is refused (`Exhausted::Output`), as is one past `OUTPUT_BYTES` (`Error::TooLarge`), and `out` grows once, to it.

```rust
use cff_font::{Budget, FontSet, Keying, Limits};

// The Quickstart's `Tiny`: `.notdef`, `A` and `B`, each an `endchar`.
let data: &[u8] = &[
    1, 0, 4, 1, 0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', 0, 1, 1, 1, 8, 168, 15, 173, 17,
    142, 183, 18, 0, 0, 0, 0, 0, 0, 34, 0, 35, 0, 3, 1, 1, 2, 3, 4, 14, 14, 14, 248, 136, 20,
];
let mut budget = Budget::new(Limits::DEFAULT);
let set = FontSet::read(data, &mut budget, ()).unwrap();
let font = set.font(0, &mut budget, ()).unwrap();

// A subset that keeps `B`, glyph 2, and `.notdef`.
let mut out = Vec::new();
let subset = font.subset(&[2], Keying::Source, &mut budget, (), &mut out).unwrap();
assert_eq!(subset.glyphs(), [0, 2]);
assert_eq!(out, [
    1, 0, 4, 1, // the header: offsets of 1 byte
    0, 1, 1, 1, 5, b'T', b'i', b'n', b'y', // the Name INDEX: the font's name
    0, 1, 1, 1, 8, // the Top DICT INDEX: one DICT, of 7 bytes:
    168, 15, // the charset at 29,
    171, 17, // the CharStrings INDEX at 32,
    142, 179, 18, // and the Private DICT, of 3 bytes, at 40
    0, 0, // the String INDEX, empty
    0, 0, // the Global Subr INDEX, empty: no glyph calls one
    0, 0, 35, // the charset, format 0: glyph 1 is `B`, SID 35
    0, 2, 1, 1, 2, 3, 14, 14, // the CharStrings INDEX: two `endchar`s
    248, 136, 20, // the Private DICT, the font's
]);

// It reads back: `B` is glyph 1 now.
let written = FontSet::read(&out, &mut budget, ()).unwrap();
let written = written.font(0, &mut budget, ()).unwrap();
assert_eq!(written.glyph_name(1), Some(b"B".as_slice()));

// What it holds, its table of glyphs, `release` gives back.
subset.release(&mut budget);
written.release(&mut budget);
font.release(&mut budget);
assert_eq!(budget.working_used(), 0);
```

## The format's tables

What every CFF font shares and none stores, as Technical Note #5176 gives it. Each table is typed from the note as printed, and the build checks every row: a standard string's SID, an encoding's code and an operator's row are its place; a charset's or encoding's name is its SID's standard string; no two operators have one code, and each operator's default is one its operands' kind allows; and each table's count is the note's.

- **The standard strings** (§10, Appendix A). `Sid` is the number a font names a string by. `Sid::standard` gives SIDs 0 to 390 their strings, `.notdef` to `Semibold`, as bytes; `Sid::string_index` gives a SID past them its place in the font's String INDEX, the SID less 391.
- **The predefined charsets** (§13, Table 22, Appendix C). `PredefinedCharset::IsoAdobe`, `Expert` and `ExpertSubset`, IDs 0 to 2, name a font's glyphs by SID: GID 0 is `.notdef`, and 228, 165 and 86 glyphs follow it. `sid` gives a glyph's SID and `gid` a SID's glyph, each by a table. Both answer for the charset whole: a font may have fewer glyphs than its charset names, but not more (§13), and a reader holds the answers to the font's own glyph count and says what it makes of a font with more.
- **The predefined encodings** (§12, Table 16, Appendix B). `PredefinedEncoding::Standard` and `Expert`, IDs 0 and 1, give each of the 256 codes a SID, `.notdef`'s where a code isn't encoded: 149 codes are encoded in the Standard Encoding, 165 in the Expert. The glyph a code names is the one the font's charset names by that SID. The Standard Encoding is also how a Type 2 charstring's `seac` names the glyphs it's built of (#5177, Appendix C).
- **The DICT operators** (§4; Tables 9, 10 and 23; Appendix H). A DICT is a font's key-value pairs, each written as its value's operands, numbers, followed by its key, an operator. `dict::Operator` is one of the 52 operators the note gives: the Top DICT's 25 (Table 9), the 9 a CIDFont's Top DICT adds (Table 10) and the Private DICT's 18 (Table 23). `Operator::from_code` takes a one-byte operator's byte, 0 to 21 but 12, or `0x0C00` and a two-byte operator's second byte, for the bytes `12 b1`, and gives `None` for a code Appendix H reserves, for the escape (12) alone and for a byte that begins a number; `Operator::code` gives the code back. Each operator has its name as the Tables print it (`Operator::name`, such as `isFixedPitch` or `BlueScale`), the kind of operands it takes (`Operator::operands`, a `dict::Operands`: Table 6's number, boolean, SID, array and delta, and the lists `ROS` and `Private` take), the table that gives it (`Operator::table`, a `dict::Table`), and, for 24 of the 52, the default a DICT without it implies (`Operator::default_operands`, `dict::Number`s, which `Display` writes as the Tables print them). A `dict::Number` is an integer or a real, and a real is the exact decimal Table 5's nibbles write, a `dict::Decimal`, ±significand × 10^exponent, not the `f64` nearest it: so a writer can write a real back as it was written, and a reader that rounds it its own way rounds the digits. `Decimal::to_f64` gives the nearest `f64`, and `Display` writes the decimal exactly, as the Tables print a real (`0.039625`), or in Table 5's E form (`1.5E25`) where that would add more than 20 zeros to its digits.

```rust
use cff_font::dict::{Decimal, Number, Operator, Table};
use cff_font::{PredefinedCharset, PredefinedEncoding, Sid};

// The standard strings, which every font shares, by SID: 34 is `A`. A SID
// past the 391 of them names a string of the font's own, in its String INDEX.
assert_eq!(Sid::new(34).standard(), Some(b"A".as_slice()));
assert_eq!(Sid::new(400).string_index(), Some(9));

// A predefined encoding gives a code its glyph's SID, and a charset gives
// the SID its glyph: the Standard Encoding's code 65 is `A`, which is
// glyph 34 of the ISOAdobe charset.
let a = PredefinedEncoding::Standard.sid(65);
assert_eq!(a, Sid::new(34));
assert_eq!(PredefinedCharset::IsoAdobe.gid(a), Some(34));
assert_eq!(PredefinedCharset::IsoAdobe.sid(34), Some(a));

// A DICT names its entries by operator, a code of one byte or two: 12 9 is
// the Private DICT's BlueScale, a number, 0.039625 where a DICT lacks it, a
// real kept as the decimal it's written as, 39625 × 10^-6.
let blue_scale = Operator::from_code(0x0C09).unwrap();
assert_eq!(blue_scale.name(), "BlueScale");
assert_eq!(blue_scale.table(), Table::PrivateDict);
let default = blue_scale.default_operands().unwrap();
assert_eq!(default, [Number::Real(Decimal::new(false, 39625, -6))]);
assert_eq!(default[0].to_string(), "0.039625");
assert_eq!(default[0].to_f64(), 0.039625);
```

## Bounds

Every limit is one of four kinds, and only the first is the caller's to set:

1. **What hostile input may cost (`Limits`):** `output`, the bytes one output may come to (64 MiB by default), which a subset's size is held to before a byte of it is written; `working`, the working memory a call may hold at once (128 MiB); and `work`, the units of work a call may do (2^26). A call spends them through one `Budget`, handed down as `&mut Budget` through its parts, which a caller may share between calls too. A charge past a limit is refused (`Exhausted`, `Error::Exhausted`) and leaves what's spent as it was. The defaults read a CJK font of 65,535 glyphs, 24.5 MB of CFF data, in some 1.3 million units of work and 630 KB of working memory, and make the closure of all its glyphs in some 27 million more and 9 MB, under half the default work, or write a subset of all its glyphs in some 34 million more and 24 MB, just over half.
2. **A rule of the API:** a glyph and a CID are each a `u16`, so a subset keeps 65,535 glyphs at most, as a font has, and names CIDs up to 65,535; the types say it, and no constant does.
3. **Where the Technical Notes stop**, a constant: a DICT operator takes 48 operands at most (#5176, §4), `DICT_OPERANDS`, and an entry of more is set aside with a fault (`Fault::TooManyOperands`); a CIDFont's glyphs take 256 Font DICTs at most, an FDSelect's Card8 (#5176, §19), `FONT_DICTS`, and a Font DICT INDEX of more has its first 256 read, with a fault (`Fault::FontDicts`); and a Type 2 charstring's interpreter has an argument stack of 48 (`ARGUMENT_STACK`), 96 stem hints (`STEM_HINTS`), calls nested 10 deep, the glyph's own program at 0 (`SUBR_DEPTH`), a charstring of 65,535 bytes, a glyph's or a subroutine's (`CHARSTRING_BYTES`), and a transient array of 32 elements (`TRANSIENT_ARRAY`) (#5177, Appendix B), which `Font::glyph` refuses a program past (`Error::Charstring`: `Refusal::StackOverflow`, `TooManyStems`, `TooDeep`, `TooLong` and `TransientIndex`). And a DICT gives a structure's offset as an integer, whose largest is Table 3's five-byte form's, 2^31 − 1 (#5176, §4), `OUTPUT_BYTES`: a subset of more is refused (`Error::TooLarge`).
4. **What the code can't do**, a constant: `DECIMAL_DIGITS`, the 19 significant digits of a real number a `u64` always holds; a real of more keeps 19, with a fault where one dropped isn't 0 (`Fault::DecimalDigits`), and one whose power of ten is past an `i32` is set aside (`Fault::Real`).

A constant comes with the reader that stops at it, whose docs say what happens past it. `FontSet::read` charges a unit of work for the header and one for each of an INDEX's offsets, its count and one, before it reads them, and one for each byte of the names, whose order it checks, and holds no working memory, as its INDEXes are views of the data. `FontSet::font` charges a unit for each byte of a DICT, before it reads it, a unit for each operand a DICT keeps; for a charset of the font's own a unit for its format, one for each entry or range, one for each glyph's rows of its tables and ⌈log2 n⌉ for each of the n rows its inverse sorts; for an encoding of its own a unit for its format, one for each entry or range, one for each code it gives a glyph and three for each supplement, and for a predefined one a unit for each of its 256 codes; and for a CIDFont's FDSelect a unit for its format, one for each entry or range and one for each glyph's row of its table; and the working memory the kept operands, a charset's tables (eight bytes a glyph, none for a predefined charset), a CIDFont's Font DICTs and its FDSelect's table (a byte a glyph) take, each before it's allocated, which the font holds until `Font::release` gives it back. An encoding holds none: its table of 256 codes is inline. `Font::glyph` charges a unit for the glyph, one for each byte its programs read, one for each call, one for each fault and one for each number a summary leaves, and holds its summaries' working memory until it ends; `Font::outline` charges the same, each of a `seac`'s components a glyph of its own, but that it runs every call of a subroutine, a unit a byte each time, and summarises none, and one more for a coordinate that wrapped, and holds no working memory; `Font::outlines` charges a unit for each of the 256 codes a `seac`'s component may have, one for each Font DICT and one for each glyph's byte of a CIDFont's table, and the working memory of its tables, before they're made, which it holds until `Outlines::release`, and `Outlines::draw` charges what `Font::outline` does; `Font::closure` charges the working memory of its sets, before they're made, and a unit of work for each eight bytes of them, and each glyph's analysis once, and holds its sets until `Closure::release`. `Font::subset` charges what `Font::closure` does, and beside it a unit of work for each glyph asked, for the Font DICTs they take, one for each eight bytes of its table of the font's glyphs and global subroutines and the local subroutines of the Private DICTs those take (four bytes each), one for each place a kept program calls a subroutine or ends with bytes after it, one for each program and each such place to group them, one for each subroutine of a Subr INDEX it keeps one of and n·⌈log2 n⌉ for the order of the n it keeps, and one for each glyph and subroutine kept and each call they make, for their lengths written anew; then a unit for each glyph kept for each pass over them, one for each of the set's strings, two for each of the 256 codes of an encoding it writes, one for each DICT entry for each pass of its layout, and one for each eight bytes written, charged before `out` grows; keyed by a map of CIDs, ⌈log2 n⌉ for each of the n glyphs kept, their sort into the order of their CIDs, and keyed by CIDs, one for each standard string and each of the set's for each of the collection's two strings it looks for among them; and the working memory of its table of glyphs, two bytes a glyph, held until `Subset::release`, and of its plan, given back when it returns.

**A glyph's analysis is linear in what it reads,** not in the paths through its subroutines: subroutines that each call the next eight times, ten deep, are 8^10 calls for a reading that runs every one. A subroutine's run that computes nothing is summarised: one that runs no arithmetic, storage or conditional operator (§§4.4-4.6), no `endchar`, and decides no width reads how many arguments the stack holds and never their values, so what it leaves is the same each time it's entered in the same state (the subroutine, the glyph's Private DICT, the stack's depth, what of §3.1's order the glyph has read, and the stem hints where the run reads them). It's run the first time, its faults given then, and each later call from the same state takes its summary for a unit of work and one a number it left, unless the run's own calls would then nest past `SUBR_DEPTH`, where it's run again to the refusal. A run that computes is run each time it's called, a unit a byte, as what it leaves is a value of the glyph's, not of the bytes', so a font built of them spends the work limit and is refused there. The summaries are kept for one call, `Font::glyph`'s or `Font::closure`'s, which shares them across its glyphs, each charged to the working memory before it's kept (a bound on its share of the table: a fifth of a node of eleven entries, some 76 bytes on a 64-bit target), and all given back when the call ends. **A glyph's drawing is linear in what it runs:** each call of a subroutine draws, so `Font::outline` runs every one, a unit a byte, and a path's calls are no more than the units charged; a font built to draw the 8^10 calls spends the work limit and is refused there, as one that computes is.

## Faults and errors

A departure from the format that a reader can read past is a fault, given to the call's `Sink` with its `Place`, the `Structure` it's in and its offset from the data's first byte, and in a charstring's analysis the glyph:

- `()` wants no fault, and a reader skips the work done only for one.
- `Option<(Place, F)>` keeps the first fault and wants none after it.
- `Vec<(Place, F)>` keeps every one, in order: one entry a fault, each after work charged to the budget, so `Limits::work` bounds how many. Its memory is the caller's, not counted in `Limits::working`: at the default 2^26 units of work, a call that faults at every unit fills it with 2.5 GiB of entries on a 64-bit target, 40 bytes a fault (a `Place`, 16 bytes, and a `Fault`), and more while it grows. How many there are is bounded by the work, not by the data. A font's read faults a byte at a time at the most: a DICT of a reserved byte repeated gives a fault a byte, so data of 60 MiB may come to forty times as much. But a charstring's analysis runs a subroutine that computes each time it's called, and gives its faults each time, so a font of a few hundred bytes, of subroutines that call each other, gives the same fault at the same place as many times as the work allows: one of 302 bytes gave 20 million, 800 MB of entries, before the default work stopped it. On untrusted data, take `()`, an `Option` or a sink of your own that keeps no more faults than you choose.
- `&mut S` lends a sink of the caller's own, `dyn` or not.

A reader's faults are a `Fault`, each variant's docs saying what the reader makes of it, and each follows work the reader charged, so a call's faults are no more than its units of work.

What stops a call is an `Error`: a budget run out (`Error::Exhausted`), a version this reader doesn't read (`Error::Version`), data that ends inside a structure (`Error::Truncated`), a structure the format can't read (`Error::Malformed`, with a `Malformed` saying what), a set with no font (`Error::NoFont`), a font asked for past the set's (`Error::NoSuchFont`), a font with no glyph (`Error::NoGlyphs`) or without the `CharStrings` it's read by (`Error::Missing`), a CIDFont without its Font DICTs (`Error::Missing`, `Error::NoFontDicts`) or, of more than one, its FDSelect (`Error::Missing`), or a synthetic font (`Error::Synthetic`), or, read as PDFium reads it, a DICT's entry short of the operands PDFium reads it with (`Error::Operands`) or a predefined charset short of the font's glyphs (`Error::CharsetShort`); and in a glyph's analysis or a closure's, a charstring the analyzer refuses (`Error::Charstring`, with a `Refusal` saying what, a closure's nested `seac` and a subroutine's masks of two widths among them), charstrings other than Type 2's (`Error::CharstringType`), or a glyph the font hasn't (`Error::NoSuchGlyph`); in a drawing as PDFium draws, a glyph PDFium draws nothing of (`Error::Undrawn`, with the `Refusal`); and in a subset, a glyph kept that the font's charset gives no name a subset can write (`Error::Unkeyed`), a map of CIDs shorter than the font (`Error::CidMap`), that gives `.notdef` a CID but 0 (`Error::NotdefCid`) or two glyphs kept one CID (`Error::CidTwice`), a `seac` kept in a subset keyed by CIDs (`Error::Charstring`, `Refusal::SeacInCidFont`), a program its calls' numbers, written anew, take past `CHARSTRING_BYTES` (`Error::Charstring`, `Refusal::TooLong`), or a subset of more than `OUTPUT_BYTES` (`Error::TooLarge`) or `Limits::output` (`Exhausted::Output`). A subset gives no fault of its own, only its closure's. Damage is an error where it leaves a structure the font is read by unreadable, and a fault where the reader can read past it without a guess; in a charstring, an error where its bytes have no reading the note gives, or the note's limits stop it. A fault comes with its place, and an error about a structure names its place too: the structure, and the offset of the field that's wrong; in a charstring's analysis, the glyph as well.

## Requirements & License

- **MSRV:** Rust 1.92 (`edition = "2024"`).
- **`no_std`:** `#![no_std]` with `alloc` (a target without `std` must provide a global allocator); `unsafe` code forbidden; one dependency, `thiserror`, without its `std`.

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
