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
    /// - **Format 1 of no ranges is the Standard Encoding** (§12, Tables 12
    ///   and 16; Appendix B). An encoding of format 1 whose `nRanges` is 0 is
    ///   read as the Standard Encoding, each code showing the glyph the
    ///   charset names by the code's SID, as a font with no `Encoding` is
    ///   read; its supplements are read, and their faults told, but give no
    ///   code a glyph. [`Encoding::format`] is then the Standard Encoding's,
    ///   and [`Encoding::has_supplements`] `false`.
    /// - **Format 0 of no codes is refused where it ends the data** (§12,
    ///   Table 11). A font whose encoding is of format 0 with `nCodes` 0, and
    ///   ends the data, is refused ([`Error::Truncated`] at the data's end),
    ///   as PDFium reads no program of such a font; with a byte after it, it
    ///   gives no code a glyph, as under [`Reading::Strict`].
    ///
    /// Under either reading, an entry, a range or a supplement that gives a
    /// code a glyph the font hasn't, or `.notdef`, gives it nothing, and
    /// takes no code another gave.
    ///
    /// [`Fault::RepeatedCode`]: crate::Fault::RepeatedCode
    /// [`Encoding::format`]: crate::Encoding::format
    /// [`Encoding::has_supplements`]: crate::Encoding::has_supplements
    /// [`Error::Truncated`]: crate::Error::Truncated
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
