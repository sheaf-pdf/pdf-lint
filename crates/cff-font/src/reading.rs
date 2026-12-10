//! Which reading a font is read by: Technical Note #5176's, or PDFium's,
//! where the two read a name-keyed font's encoding otherwise.

/// How [`FontSet::font_as`] reads a font where readers part: as Technical
/// Note #5176 has it, or as PDFium reads it, so that a caller drawing a font
/// beside PDFium finds each code the glyph PDFium finds.
///
/// The two read every structure alike but a name-keyed font's encoding
/// (§12), and that only where [`Reading::Pdfium`]'s rules say: either reads
/// the same bytes, tells the same faults and holds the same working memory,
/// and they charge the same work but where [`FontSet::font_as`] says. A
/// font says which it was read by ([`Font::reading`]), and a subset of it
/// ([`Font::subset`]) writes the codes it was read with.
///
/// [`FontSet::font_as`]: crate::FontSet::font_as
/// [`Font::reading`]: crate::Font::reading
/// [`Font::subset`]: crate::Font::subset
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Reading {
    /// Technical Note #5176's (the default), [`FontSet::font`]'s: a code an
    /// encoding of the font's own gives more than one glyph shows the first
    /// ([`Fault::RepeatedCode`]); and an encoding of the font's own gives
    /// the codes its tables give, none where they give none.
    ///
    /// [`FontSet::font`]: crate::FontSet::font
    /// [`Fault::RepeatedCode`]: crate::Fault::RepeatedCode
    #[default]
    Strict,
    /// As PDFium reads a font's encoding, as of chromium/8152, where it reads
    /// it otherwise than the note's strict reading (§12, Tables 11-16):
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
