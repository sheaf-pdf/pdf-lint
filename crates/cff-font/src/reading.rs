//! Which reading a font is read by: Technical Note #5176's, or PDFium's,
//! where the two open a font otherwise, read its encoding or charset
//! otherwise, name a `seac`'s components otherwise, or draw a glyph's
//! charstring otherwise.

/// How [`FontSet::font_as`] reads a font where readers part: as Technical
/// Note #5176 has it, or as PDFium reads it, so that a caller drawing a font
/// beside PDFium finds each code the glyph PDFium finds.
///
/// The two read every structure alike but where [`Reading::Pdfium`]'s
/// rules say: where it refuses a font PDFium loads no program of, or reads
/// on a font PDFium draws, and in a name-keyed font's encoding (§12) and a
/// font's charset (§13). Where one reading refuses a font the other reads
/// on, it has told the other's faults to there, for no more work. An
/// encoding either reads from the same
/// bytes, with the same faults and work; so does a charset, but of a range
/// past 65,535, after which [`Reading::Pdfium`] reads on as its rule says,
/// and of a predefined one short of the font's glyphs, which it refuses
/// after the same faults. A font says which it was read by
/// ([`Font::reading`]), and a subset of it ([`Font::subset`]) writes the
/// codes and names it was read with. And the glyph each code of a `seac`'s
/// components names (Technical Note #5177, Appendix C), which a font's
/// handle gives ([`Outlines::component`]), is each reading's own, and so
/// is a drawing of a glyph ([`Font::outline`], [`Outlines::draw`]), where
/// PDFium draws a charstring otherwise than Technical Note #5177 has it.
/// The analysis of a charstring ([`Font::glyph`], [`Font::closure`],
/// [`Font::subset`]) is the note's under either.
///
/// [`FontSet::font_as`]: crate::FontSet::font_as
/// [`Outlines::component`]: crate::Outlines::component
/// [`Font::reading`]: crate::Font::reading
/// [`Font::subset`]: crate::Font::subset
/// [`Font::outline`]: crate::Font::outline
/// [`Outlines::draw`]: crate::Outlines::draw
/// [`Font::glyph`]: crate::Font::glyph
/// [`Font::closure`]: crate::Font::closure
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Reading {
    /// Technical Note #5176's (the default), [`FontSet::font`]'s: a code an
    /// encoding of the font's own gives more than one glyph shows the first
    /// ([`Fault::RepeatedCode`]); an encoding of the font's own gives the
    /// codes its tables give, none where they give none; a charset's range
    /// past 65,535 counts the glyphs it would name past it, which are
    /// unnamed ([`Fault::CharsetRange`]); and a predefined charset short of
    /// the font's glyphs leaves the rest unnamed ([`Fault::CharsetShort`]).
    ///
    /// [`FontSet::font`]: crate::FontSet::font
    /// [`Fault::RepeatedCode`]: crate::Fault::RepeatedCode
    /// [`Fault::CharsetRange`]: crate::Fault::CharsetRange
    /// [`Fault::CharsetShort`]: crate::Fault::CharsetShort
    #[default]
    Strict,
    /// As PDFium reads a font's encoding and its charset, as of
    /// chromium/8152, where it reads them otherwise than the note's strict
    /// reading (§§12, 13):
    ///
    /// - **A code given twice shows the glyph given last** (§12, Tables 11,
    ///   13 and 15). A code an encoding of the font's own gives more than one
    ///   glyph shows the one given last, in the order the encoding is read:
    ///   its main table's codes, or ranges, in order, then its supplements in
    ///   order, so a supplement of a code the main table gave takes the code.
    ///   Each later one is told as a fault ([`Fault::RepeatedCode`]), as
    ///   under [`Reading::Strict`], which keeps the first.
    /// - **A supplement of `.notdef` takes its code's glyph away** (§12,
    ///   Table 15; §11). A supplement whose SID is 0, `.notdef`'s, which no
    ///   code shows, leaves its code showing none, whatever gave it a glyph
    ///   before; told as a fault ([`Fault::UnknownGlyph`]), as under
    ///   [`Reading::Strict`], which keeps the glyph.
    /// - **Format 1 of no ranges gives no code a glyph** (§12, Tables 12 and
    ///   13). An encoding of format 1 whose `nRanges` is 0 gives no code a
    ///   glyph: its supplements are read, and their faults told, but give
    ///   none, as PDFium makes no use of such an encoding.
    ///
    /// - **A charset's range past 65,535 ends there** (§13, Tables 19 and
    ///   21). A range of format 1 or 2 that would name glyphs past SID or CID
    ///   65,535, the last a Card16 holds, names those it can, and the next
    ///   range names the glyph after them, as the strict reading's would the
    ///   glyph after all it counts. Told as a fault ([`Fault::CharsetRange`]),
    ///   as under [`Reading::Strict`]; the ranges read after it, and their
    ///   faults and work, are this reading's own.
    /// - **A predefined charset short of the font's glyphs is refused**
    ///   (§13). A font whose charset is a predefined one that names fewer
    ///   glyphs than it has is refused ([`Error::CharsetShort`]), after the
    ///   fault the strict reading tells and reads past
    ///   ([`Fault::CharsetShort`]), as PDFium loads no program of it.
    ///
    /// Under either reading, an entry or a range that gives a code a glyph
    /// the font hasn't, or a supplement of a SID no glyph has, gives the code
    /// nothing, and takes no code another gave.
    ///
    /// And whether a font opens at all, as PDFium loads a program of it or
    /// loads none, as of chromium/8152:
    ///
    /// - **A header's offSize past 4 is refused** (§6, Table 8). Data whose
    ///   header gives an offSize of 5 or more has no font read
    ///   ([`Malformed::OffsetSize`], at the field), though no field is sized
    ///   by it; [`Reading::Strict`] reads past it
    ///   ([`Fault::HeaderOffsetSize`]), as both do an offSize of 0.
    /// - **An entry short of its operands is refused** (§4; Tables 9, 10
    ///   and 23). A font is refused ([`Error::Operands`]) where an entry of
    ///   its Top DICT, of a Private DICT, or of a Font DICT has fewer
    ///   operands than PDFium reads its operator with: four for `FontBBox`,
    ///   six for `FontMatrix`, two for `Private`, three for `ROS`, and one
    ///   for each other operator of a Top DICT or a Font DICT but `XUID`,
    ///   `BaseFontName` and `BaseFontBlend`, and for each of a Private DICT
    ///   that takes a number or a boolean (`ForceBoldThreshold`, 12 15, and
    ///   `lenIV`, 12 16, among them), its arrays read with any count. More
    ///   operands than an operator takes are read. The operands counted are
    ///   the numbers since the last operator, whichever it is, a real whose
    ///   nibbles write none and the reserved byte 27 among them; any other
    ///   reserved byte empties the count. [`Reading::Strict`] sets such an
    ///   entry aside ([`Fault::Operands`], or the fault of what else is
    ///   wrong with it).
    /// - **A DICT that ends in an escape is refused** (§4). A font is
    ///   refused ([`Malformed::Escape`]) where its Top DICT, a Private DICT
    ///   or a Font DICT ends in the byte 12, the first of an operator's two;
    ///   a number the DICT's end cuts is read past, as by
    ///   [`Reading::Strict`], which reads past both
    ///   ([`Fault::DictTruncated`]).
    /// - **A CIDFont without FDSelect is refused** (§19). A CIDFont whose
    ///   Top DICT gives no `FDSelect` is refused ([`Error::Missing`]),
    ///   whatever Font DICTs it has; [`Reading::Strict`] gives the glyphs of
    ///   one with a single Font DICT that Font DICT
    ///   ([`Fault::NoFdSelect`]).
    /// - **A synthetic font is read by its own entries** (§17). A font whose
    ///   Top DICT has a `SyntheticBase` entry is read by its own
    ///   CharStrings, charset, encoding and Private DICT, whatever the entry
    ///   names, told as a fault ([`Fault::Synthetic`]); and a subset of it
    ///   ([`Font::subset`]) writes no such entry. [`Reading::Strict`]
    ///   refuses it ([`Error::Synthetic`]).
    /// - **The glyphs before FDSelect's first range take the first Font
    ///   DICT** (§19, Table 28). Where a format 3 FDSelect's first range
    ///   begins after GID 0, the glyphs before it take Font DICT 0, told as
    ///   a fault ([`Fault::FirstRange`]); what else is wrong with the ranges
    ///   is refused as [`Reading::Strict`] refuses it, which refuses this
    ///   too ([`Malformed::FirstRange`]).
    ///
    /// PDFium reads none of the Font DICTs of a CIDFont with more than
    /// [`FONT_DICTS`], 256, and draws none of its glyphs, so the rules for a
    /// DICT's entries and its end aren't held to such a font's Font DICTs or
    /// their Private DICTs; this reading draws its glyphs by its first 256,
    /// as [`Reading::Strict`] does.
    ///
    /// And damage both readings refuse is refused under this one too, where
    /// PDFium, as of chromium/8152, loads a program of the font and draws
    /// all of its glyphs, some or none: an INDEX whose first offset is 0
    /// ([`Malformed::FirstOffset`]) or whose offsets go back
    /// ([`Malformed::Offsets`]); an FDSelect that gives a glyph a Font DICT
    /// the font hasn't ([`Malformed::FontDict`]) or whose ranges end short
    /// of its glyphs ([`Malformed::Ranges`]); a font of no glyph
    /// ([`Error::NoGlyphs`]) and a CIDFont of no Font DICT
    /// ([`Error::NoFontDicts`]); and, in a CIDFont of more than 256 Font
    /// DICTs, a Font DICT's Private DICT that reaches past the data
    /// ([`Malformed::Offset`], [`Error::Truncated`]) or whose `Subrs` has no
    /// operand.
    ///
    /// [`Font::subset`]: crate::Font::subset
    /// [`Malformed::OffsetSize`]: crate::Malformed::OffsetSize
    /// [`Malformed::Escape`]: crate::Malformed::Escape
    /// [`Malformed::FirstRange`]: crate::Malformed::FirstRange
    /// [`Malformed::FirstOffset`]: crate::Malformed::FirstOffset
    /// [`Malformed::Offsets`]: crate::Malformed::Offsets
    /// [`Malformed::FontDict`]: crate::Malformed::FontDict
    /// [`Malformed::Ranges`]: crate::Malformed::Ranges
    /// [`Malformed::Offset`]: crate::Malformed::Offset
    /// [`Error::NoGlyphs`]: crate::Error::NoGlyphs
    /// [`Error::NoFontDicts`]: crate::Error::NoFontDicts
    /// [`Error::Truncated`]: crate::Error::Truncated
    /// [`Fault::HeaderOffsetSize`]: crate::Fault::HeaderOffsetSize
    /// [`Fault::Operands`]: crate::Fault::Operands
    /// [`Fault::DictTruncated`]: crate::Fault::DictTruncated
    /// [`Fault::NoFdSelect`]: crate::Fault::NoFdSelect
    /// [`Fault::Synthetic`]: crate::Fault::Synthetic
    /// [`Fault::FirstRange`]: crate::Fault::FirstRange
    /// [`Error::Operands`]: crate::Error::Operands
    /// [`Error::Missing`]: crate::Error::Missing
    /// [`Error::Synthetic`]: crate::Error::Synthetic
    /// [`FONT_DICTS`]: crate::FONT_DICTS
    ///
    /// And the glyph a `seac`'s component code names (Technical Note #5177,
    /// Appendix C: an `endchar` of four arguments more, the last two the
    /// Standard Encoding's codes of a base and an accent), as PDFium draws
    /// one, as of chromium/8152; [`Outlines::component`] gives it:
    ///
    /// - **A component is the first glyph of its code's name** (Technical
    ///   Note #5176, Appendix B; §13). The Standard Encoding gives the code
    ///   its name, a SID, and the component is the first glyph the font's
    ///   charset gives that SID, where it gives it to more than one; as
    ///   under [`Reading::Strict`].
    /// - **A code the Standard Encoding doesn't encode names glyph 0.** Its
    ///   name is `.notdef`'s, SID 0, and the component is glyph 0. Under
    ///   [`Reading::Strict`] it names none.
    /// - **In a CIDFont, a component is the glyph whose CID is its name's
    ///   SID** (§18). The SID the Standard Encoding gives the code is read
    ///   as a CID, and the component is the glyph the charset gives that
    ///   CID, glyph 0 for a code that isn't encoded. Under
    ///   [`Reading::Strict`] a CIDFont's code names none, as its glyphs
    ///   have no names.
    /// - **A name no glyph has names none.** A code whose SID, or in a
    ///   CIDFont whose CID, the charset gives no glyph has no component,
    ///   and PDFium draws nothing of such a glyph; as under
    ///   [`Reading::Strict`].
    ///
    /// And drawing a glyph ([`Font::outline`], [`Outlines::draw`]), where
    /// PDFium draws a Type 2 charstring otherwise than Technical Note #5177
    /// has it, as of chromium/8152. Where it reads on past what
    /// [`Reading::Strict`]'s drawing refuses, the refusal is told as a
    /// fault ([`Fault::ReadPast`]); where it draws nothing of the glyph,
    /// the drawing ends in [`Error::Undrawn`], which holds the reason, and
    /// not in [`Error::Charstring`], damage either reading stops at:
    ///
    /// - **A moveto moves by its last arguments** (§4.1). `rmoveto` moves by
    ///   its last two arguments and `hmoveto` and `vmoveto` by their last
    ///   one, whatever is before them, as of chromium/8152; a count the
    ///   pattern doesn't take is told ([`Fault::Arguments`]), as under
    ///   [`Reading::Strict`], which moves by the first.
    /// - **A first moveto takes the width by its count** (§3.1). The first
    ///   operator that clears the stack takes the glyph's width where it's
    ///   an `rmoveto` of more than two arguments, an `hmoveto` or `vmoveto`
    ///   of more than one, or an `endchar` of one or of five, and where
    ///   it's a stem hint or a mask operator of an odd count; no other
    ///   takes one, and none is taken after another, `dotsection` and a
    ///   reserved operator among them, as of chromium/8152.
    ///   [`Reading::Strict`] takes it by the count's parity.
    /// - **The curves of one direction skip a pair they can't take**
    ///   (§4.1). `hhcurveto` and `vvcurveto` of a count two or three more
    ///   than a multiple of four draw from their third argument, as of
    ///   chromium/8152. [`Reading::Strict`] draws their whole groups from
    ///   the first.
    /// - **The turning curves skip a pair too** (§4.1). `hvcurveto` and
    ///   `vhcurveto` of a count two more than a multiple of four draw from
    ///   their third argument, and of three more from their third without
    ///   the last, as of chromium/8152. [`Reading::Strict`] draws their
    ///   whole groups from the first.
    /// - **A `flex` of twelve arguments is drawn** (§4.1). `flex` given
    ///   its two curves and no depth draws them, as of chromium/8152.
    ///   [`Reading::Strict`] draws nothing of one short of thirteen.
    /// - **A count below an operator's least fails the glyph** (§4.1,
    ///   §4.2). PDFium draws nothing of a glyph, as of chromium/8152, at an
    ///   `rmoveto` of fewer than two arguments or an `hmoveto` or
    ///   `vmoveto` of none; an `rlineto` of an odd count; an `hhcurveto`,
    ///   `vvcurveto`, `hvcurveto` or `vhcurveto` of one; an `rcurveline`
    ///   of none or one more than a multiple of six; an `rlinecurve` of an
    ///   odd count or fewer than six; a `flex` of fewer than twelve, an
    ///   `hflex` of fewer than seven, an `hflex1` of fewer than nine and a
    ///   `flex1` of fewer than eleven; or an `endchar` of two or of three.
    ///   The analysis and either drawing refuse each
    ///   ([`Refusal::Arguments`]).
    /// - **No stem is counted after the first `hintmask` or moveto**
    ///   (§4.3). A stem hint operator after either counts no stem and
    ///   empties the stack, so a mask keeps its length, as of
    ///   chromium/8152; told as a fault ([`Fault::HintOrder`]). The
    ///   analysis and [`Reading::Strict`]'s drawing, which would count the
    ///   stems and so read the bytes after it otherwise, refuse it
    ///   ([`Refusal::HintOrder`]).
    /// - **A mask with two numbers before it then reads no byte** (§4.3).
    ///   After the first `hintmask` or moveto, a `hintmask` or `cntrmask`
    ///   with two or more numbers before it drops them and reads no mask
    ///   byte, so the bytes after it are operators, as of chromium/8152;
    ///   told as a fault ([`Fault::HintOrder`]), and the mask as one of no
    ///   byte. The analysis and [`Reading::Strict`]'s drawing refuse it
    ///   ([`Refusal::HintOrder`]).
    /// - **A mask its program's end cuts short is the bytes it has**
    ///   (§4.3). The program ends there, as of chromium/8152;
    ///   [`Reading::Strict`] refuses it ([`Refusal::Truncated`]).
    /// - **A number or an escape its program's end cuts short is read**
    ///   (§3.2, §3.3). Each byte it's missing is a 0, as of chromium/8152:
    ///   28 alone is the number 0, 247 alone is 108, and 12 alone is
    ///   `dotsection`; told ([`Fault::ReadPast`]). [`Reading::Strict`]
    ///   refuses it ([`Refusal::Truncated`]).
    /// - **A reserved operator empties the stack** (§3.3). An operator
    ///   the note gives no meaning is read past with the stack emptied, but
    ///   12 16 and 12 17, which leave it, as of chromium/8152.
    ///   [`Reading::Strict`] refuses each ([`Refusal::Reserved`]).
    /// - **`dotsection` empties the stack** (Appendix C). The numbers
    ///   before it are dropped, as of chromium/8152, and told
    ///   ([`Fault::Arguments`]). [`Reading::Strict`] leaves them for the
    ///   next operator.
    /// - **`endchar` in a subroutine ends the glyph** (§4.2, §4.7),
    ///   whatever bytes follow its call, as of chromium/8152.
    ///   [`Reading::Strict`] refuses bytes after such a call
    ///   ([`Refusal::AfterEndingCall`]).
    /// - **An operator's own number is an integer as written** (§3.2,
    ///   §4.4, §4.5, §4.7; Appendix C). A subroutine's number, `index`'s
    ///   element, `roll`'s two numbers, `put`'s and `get`'s element and a
    ///   `seac`'s two codes are each a number written in an integer's form
    ///   that no operator has made or copied; at one of the 16.16 form,
    ///   whole or not, or one an operator left, PDFium draws nothing of
    ///   the glyph, as of chromium/8152 ([`Refusal::Operand`]). A number
    ///   `roll` moves is as it was written.
    ///   [`Reading::Strict`]'s drawing takes each by its integer part.
    /// - **`neg` and `abs` of the least number give the most** (§4.4), as
    ///   of chromium/8152, where [`Reading::Strict`]'s wrap to the least.
    /// - **`div` by 0 gives the most** (§4.4): the most a number holds, or
    ///   its negative for a dividend below 0, as of chromium/8152; told
    ///   ([`Fault::DivideByZero`]), as under [`Reading::Strict`], which
    ///   gives 0.
    /// - **`sqrt` is to the nearest** (§4.4). The root is rounded to the
    ///   nearest 65,536th, as of chromium/8152, where [`Reading::Strict`]
    ///   cuts it down.
    /// - **`random` is read** (§4.4). It leaves a number above 0 and no
    ///   more than 1, as of chromium/8152: here always 1, told
    ///   ([`Fault::ReadPast`]). [`Reading::Strict`] refuses it
    ///   ([`Refusal::Random`]), as a glyph it draws is the same each time.
    /// - **`index` past the stack takes the bottom** (§4.4). An element
    ///   deeper than the stack holds is the stack's first number, as of
    ///   chromium/8152. [`Reading::Strict`] refuses it
    ///   ([`Refusal::OutOfRange`]).
    /// - **`roll` of a count below 0 rolls nothing** (§4.4), as of
    ///   chromium/8152, its two numbers taken. [`Reading::Strict`] refuses
    ///   it ([`Refusal::OutOfRange`]).
    /// - **`put` outside the transient array stores nothing, and `get`
    ///   outside it leaves nothing** (§4.5; Appendix B). Each takes its
    ///   numbers and the glyph is drawn, as of chromium/8152, told
    ///   ([`Fault::ReadPast`]). [`Reading::Strict`] refuses both
    ///   ([`Refusal::TransientIndex`]).
    /// - **Calls nest 16 deep** (§4.7; Appendix B). A seventeenth call
    ///   draws nothing of the glyph, as of chromium/8152
    ///   ([`Refusal::TooDeep`]); each past Appendix B's tenth is told.
    ///   [`Reading::Strict`] refuses the eleventh.
    /// - **A charstring is of any length** (Appendix B). One past 65,535
    ///   bytes is run, as of chromium/8152, and told once; the caller's
    ///   [`Budget`] bounds it. [`Reading::Strict`] refuses it
    ///   ([`Refusal::TooLong`]).
    /// - **A glyph of 20,000,000 numbers and operators isn't drawn**
    ///   (Appendix B). Each number and each operator a glyph's run reads,
    ///   through every call, is counted, and at the 20,000,000th PDFium
    ///   draws nothing of the glyph, as of chromium/8152
    ///   ([`Refusal::TooManyOperations`]). [`Reading::Strict`] counts none.
    /// - **A `seac`'s components are the table's** (Appendix C). A
    ///   drawing finds each component by the rules above, as of
    ///   chromium/8152: glyph 0 for a code that isn't encoded, and in a
    ///   CIDFont the glyph whose CID is the code's name's SID, each told
    ///   ([`Fault::ReadPast`]). [`Reading::Strict`]'s drawing refuses each
    ///   ([`Refusal::SeacCode`], [`Refusal::SeacInCidFont`]).
    /// - **A CIDFont's component runs with the `seac` glyph's
    ///   subroutines** (Appendix C; Technical Note #5176, §§16, 19). A
    ///   component is run with the Local Subrs of the Font DICT of the
    ///   glyph whose `seac` names it, not its own, as of chromium/8152.
    ///
    /// The argument stack's 48, the stems' 96 and the transient array's 32
    /// (Appendix B) are PDFium's too, and a glyph past the stack's or the
    /// stems' is one it draws nothing of. Every other rule of a drawing is
    /// the note's under either reading: a count a pattern doesn't take, of
    /// those not listed, is drawn by its whole groups from the first.
    ///
    /// PDFium also loads no program of a font whose encoding is of format 0
    /// with `nCodes` 0 and ends the file it reads, and loads one with a byte
    /// after it. The data a font is read from here needn't end where that
    /// file does (an OpenType font's `CFF ` table is followed by others), so
    /// that's for a caller who has the file to tell, from the encoding's
    /// [`Encoding::format`], [`Encoding::entries`] and place
    /// ([`Font::top_dict`]'s `Encoding`).
    ///
    /// [`Fault::RepeatedCode`]: crate::Fault::RepeatedCode
    /// [`Fault::UnknownGlyph`]: crate::Fault::UnknownGlyph
    /// [`Fault::CharsetRange`]: crate::Fault::CharsetRange
    /// [`Fault::CharsetShort`]: crate::Fault::CharsetShort
    /// [`Error::CharsetShort`]: crate::Error::CharsetShort
    /// [`Encoding::format`]: crate::Encoding::format
    /// [`Encoding::entries`]: crate::Encoding::entries
    /// [`Font::top_dict`]: crate::Font::top_dict
    /// [`Font::outline`]: crate::Font::outline
    /// [`Outlines::component`]: crate::Outlines::component
    /// [`Outlines::draw`]: crate::Outlines::draw
    /// [`Refusal::SeacCode`]: crate::Refusal::SeacCode
    /// [`Refusal::SeacInCidFont`]: crate::Refusal::SeacInCidFont
    /// [`Fault::ReadPast`]: crate::Fault::ReadPast
    /// [`Fault::Arguments`]: crate::Fault::Arguments
    /// [`Fault::HintOrder`]: crate::Fault::HintOrder
    /// [`Fault::DivideByZero`]: crate::Fault::DivideByZero
    /// [`Error::Undrawn`]: crate::Error::Undrawn
    /// [`Error::Charstring`]: crate::Error::Charstring
    /// [`Refusal::Arguments`]: crate::Refusal::Arguments
    /// [`Refusal::HintOrder`]: crate::Refusal::HintOrder
    /// [`Refusal::Truncated`]: crate::Refusal::Truncated
    /// [`Refusal::Reserved`]: crate::Refusal::Reserved
    /// [`Refusal::AfterEndingCall`]: crate::Refusal::AfterEndingCall
    /// [`Refusal::Operand`]: crate::Refusal::Operand
    /// [`Refusal::Random`]: crate::Refusal::Random
    /// [`Refusal::OutOfRange`]: crate::Refusal::OutOfRange
    /// [`Refusal::TransientIndex`]: crate::Refusal::TransientIndex
    /// [`Refusal::TooDeep`]: crate::Refusal::TooDeep
    /// [`Refusal::TooLong`]: crate::Refusal::TooLong
    /// [`Refusal::TooManyOperations`]: crate::Refusal::TooManyOperations
    /// [`Budget`]: crate::Budget
    Pdfium,
}

#[cfg(test)]
mod tests {
    use super::Reading;

    /// A font is read strictly unless the caller asks otherwise.
    #[test]
    fn the_default_reading_is_strict() {
        assert_eq!(Reading::default(), Reading::Strict);
    }
}
