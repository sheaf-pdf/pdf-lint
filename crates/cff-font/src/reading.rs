//! Which reading a font is read by: Technical Note #5176's, or PDFium's,
//! where the two read a font's encoding or charset otherwise.

/// How [`FontSet::font_as`] reads a font where readers part: as Technical
/// Note #5176 has it, or as PDFium reads it, so that a caller drawing a font
/// beside PDFium finds each code the glyph PDFium finds.
///
/// The two read every structure alike but a name-keyed font's encoding
/// (§12) and a font's charset (§13), and those only where
/// [`Reading::Pdfium`]'s rules say. An encoding either reads from the same
/// bytes, with the same faults and work; so does a charset, but of a range
/// past 65,535, after which [`Reading::Pdfium`] reads on as its rule says,
/// and of a predefined one short of the font's glyphs, which it refuses
/// after the same faults. A font says which it was read by
/// ([`Font::reading`]), and a subset of it ([`Font::subset`]) writes the
/// codes and names it was read with.
///
/// [`FontSet::font_as`]: crate::FontSet::font_as
/// [`Font::reading`]: crate::Font::reading
/// [`Font::subset`]: crate::Font::subset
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
