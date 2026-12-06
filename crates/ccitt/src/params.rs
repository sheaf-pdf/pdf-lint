//! The parameters that travel with CCITT-coded data ([`Params`], [`Coding`],
//! [`Polarity`], [`Align`], [`BitOrder`]).
//!
//! For PDF `/CCITTFaxDecode` Table 11 dictionaries and PDFium parameter
//! resolution, see [`crate::pdf`]. For TIFF 6.0 / Class F strip and tile tags,
//! see [`crate::tiff`].

/// Which bit value is a black pixel in the packed rows. There's no
/// default: a caller says it.
///
/// Each variant is named for the pixel a 1 bit is. Coded data has its own
/// white and black, each run being of one or the other. TIFF 6.0 has its
/// `PhotometricInterpretation` change how a fax strip's samples are shown,
/// reversed under `BlackIsZero`, and not which sample a run decodes to
/// (sections 10 and 11), so a TIFF fax strip's samples are always
/// [`BlackIs1`](Polarity::BlackIs1).
///
/// Exhaustive on purpose: there are two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Polarity {
    /// A white pixel is a 1 bit and a black one a 0 bit: a PDF image's
    /// samples under `/BlackIs1 false`, the default (ISO 32000-2, 7.4.6,
    /// Table 11).
    WhiteIs1,
    /// A black pixel is a 1 bit and a white one a 0 bit: TIFF fax strips and
    /// PDF `/BlackIs1 true`. In PDF the key is the filter's alone: it says
    /// which samples the filter gives, and a PDF image shows a 1 sample white
    /// unless its own dictionary says otherwise. So a PDF image of such rows
    /// takes `/Decode [1 0]` beside the filter's `/BlackIs1 true` to show its
    /// 1 bits black (ISO 32000-2, 8.9.5.2) or, as a stencil mask, to paint
    /// them (8.9.6.2).
    BlackIs1,
}

impl Polarity {
    /// The polarity where `black_is_1` says whether a 1 bit is black:
    /// [`BlackIs1`](Polarity::BlackIs1) for `true`,
    /// [`WhiteIs1`](Polarity::WhiteIs1) for `false` (matching PDF's
    /// `/BlackIs1`, ISO 32000-2, 7.4.6, Table 11).
    #[must_use]
    pub const fn from_black_is_1(black_is_1: bool) -> Polarity {
        if black_is_1 {
            Polarity::BlackIs1
        } else {
            Polarity::WhiteIs1
        }
    }

    /// Whether a 1 bit is a black pixel: `true` for
    /// [`BlackIs1`](Polarity::BlackIs1), `false` for
    /// [`WhiteIs1`](Polarity::WhiteIs1).
    #[must_use]
    pub const fn black_is_1(self) -> bool {
        matches!(self, Polarity::BlackIs1)
    }
}

/// Which of the three CCITT fax codings the data is in.
///
/// Exhaustive on purpose: ITU-T T.4 and T.6 define these three. For converting
/// to and from a PDF `/K` integer, see [`crate::pdf::coding_from_k`] and
/// [`crate::pdf::coding_k`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Coding {
    /// Group 4 (T.6, 2.2): every row coded against the row above it, the
    /// first against an imaginary white row (T.6, 2.2.1).
    Group4,
    /// Group 3, one-dimensional (T.4, 4.1): every row coded alone, as runs
    /// of white and black.
    Group3,
    /// Group 3, two-dimensional (T.4, 4.2): each row coded alone or against
    /// the row above it, as the tag bit before it says; T.4 has that bit
    /// follow each end-of-line code (T.4, 4.2.2).
    ///
    /// The encoder writes it with end-of-line codes alone
    /// ([`Params::with_end_of_line`]), the tag after each: as
    /// [`Params::new`] makes it, with none, it's refused
    /// ([`Unencodable::Format`](crate::Unencodable::Format)).
    Group3Mixed {
        /// An encoder's cadence: a row coded alone, then at most `k - 1`
        /// rows coded against the row above (T.4, 4.2.1.1). The encoder
        /// codes the block's first row alone and every `k`th row after it,
        /// and never another: the rest against the row above, so that
        /// `u32::MAX` is the first row alone and no other. A decoder never
        /// reads it: the tag bits say how each row is coded. A `k` of 0 is no
        /// cadence, which the encoder refuses, and [`crate::pdf::coding_k`]
        /// says it as `/K` 1; one past 2,147,483,647 it says as that.
        k: u32,
    },
}

/// Where zero bits pad the coded data to a byte.
///
/// `#[non_exhaustive]`: another kind of fill may join it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Align {
    /// Nowhere: the coded rows are one unbroken stream of bits (ISO
    /// 32000-2, 7.4.6).
    Unaligned,
    /// Before each coded row, so that it starts on a byte: TIFF's
    /// compression 2 (TIFF 6.0, section 10) and PDF's `/EncodedByteAlign
    /// true` (ISO 32000-2, 7.4.6, Table 11).
    RowStart,
    /// In Group 3, before each end-of-line code, so that the code ends on a
    /// byte: TIFF's fill (TIFF 6.0, section 11, T4Options bit 2), which is
    /// the fill T.4 allows between a row's data and the code after it
    /// (4.1.3, 4.2.3). The encoder writes it where the data has codes
    /// ([`Params::end_of_line`]), the first code too, so that a block opens
    /// with four zeros and the code. Fill needs no flag: a PDF says it as
    /// `/EncodedByteAlign false`
    /// ([`DecodeParms::from_params`](crate::pdf::DecodeParms::from_params)),
    /// and a decoder reads it as [`Unaligned`](Align::Unaligned), the zeros
    /// before each code its fill.
    EndOfLine,
}

/// Which bit of each coded byte comes first in the bitstream.
///
/// Governs the coded bytes read by the decoder and written by the encoder, not
/// the packed pixel rows (whose leftmost pixel is always in the high bit of
/// its byte).
///
/// Exhaustive on purpose: there are two.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BitOrder {
    /// High bit (`0x80`) first, low bit (`0x01`) last: ITU-T T.4/T.6's
    /// canonical byte packing, PDF `/CCITTFaxDecode` (ISO 32000-2, 7.4.6),
    /// and TIFF `FillOrder = 1` (TIFF 6.0, section 8). The default.
    #[default]
    MsbFirst,
    /// Low bit (`0x01`) first, high bit (`0x80`) last: the wire order fax
    /// modems transmit in, TIFF `FillOrder = 2` (TIFF 6.0, section 8;
    /// RFC 2306 Class F). Each coded byte is the bit-reversal of its
    /// [`MsbFirst`](BitOrder::MsbFirst) counterpart.
    LsbFirst,
}

/// What must travel with coded data for it to be read as the same pixels: the
/// coded bytes hold none of it, not their width, their coding, whether an
/// end-of-block pattern ends them nor which bit value is black.
///
/// Made by [`Params::new`], [`Params::group4`], from a PDF
/// [`DecodeParms`](crate::pdf::DecodeParms) ([`Params::from`],
/// [`DecodeParms::to_params`](crate::pdf::DecodeParms::to_params),
/// [`DecodeParms::pdfium_params`](crate::pdf::DecodeParms::pdfium_params),
/// [`DecodeParms::pdfium_inline_params`](crate::pdf::DecodeParms::pdfium_inline_params)),
/// or from a TIFF [`TiffParams`](crate::tiff::TiffParams)
/// ([`TiffParams::to_params`](crate::tiff::TiffParams::to_params),
/// [`Params::try_from`]),
/// then changed by the `with_` methods or by its fields, which are public.
/// `#[non_exhaustive]`, so that a field it gains breaks no caller: outside
/// the crate, one is never made by a literal.
///
/// The encoder takes one ([`encode`](crate::encode),
/// [`Encoder::new`](crate::Encoder::new)) and gives one back, the same with
/// its rows counted ([`Encoder::finish`](crate::Encoder::finish)), so that
/// what reads the block back is what wrote it: the decoder takes the same
/// ([`decode`](crate::decode), [`Decoder::new`](crate::Decoder::new)).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Params {
    /// The coding.
    pub coding: Coding,
    /// The pixels in a row.
    pub columns: u32,
    /// The rows, where their count is known.
    ///
    /// To an encoder a count stated is one to keep: it must be given that
    /// many rows exactly, and refuses more at a push and fewer at the end
    /// ([`Unencodable::Rows`](crate::Unencodable::Rows)), and an
    /// [`Encoder`](crate::Encoder) ends the block itself at the last of
    /// them. Not stated, the encoder counts the rows, and gives the count
    /// back here.
    ///
    /// To a decoder a count stated is the most rows it gives: none past it,
    /// even where the data codes more, and after the last of them nothing is
    /// read but the codes that are the block's own, where they're next: the
    /// end-of-block pattern where it's promised, and in Group 3, where it
    /// isn't, the last row's own end-of-line code where the data has codes
    /// ([`End::Rows`](crate::End::Rows)). Fewer is
    /// [`FaultKind::MissingRows`](crate::FaultKind::MissingRows). Not
    /// stated, the rows run to the end-of-block pattern or to the data's end
    /// (ISO 32000-2, 7.4.6, Table 11).
    ///
    /// Under [`Reading::Pdfium`](crate::Reading::Pdfium) a count is required,
    /// any count, and after the last row nothing more is read than after
    /// any row. [`DecodeParms::pdfium_params`](crate::pdf::DecodeParms::pdfium_params)
    /// states an image's height, the rows PDFium asks its decoder for to draw
    /// it, and
    /// [`DecodeParms::pdfium_inline_params`](crate::pdf::DecodeParms::pdfium_inline_params)
    /// the rows its decoder is made with, which it reads to find where an
    /// inline image's data ends.
    pub rows: Option<u32>,
    /// Which bit value is a black pixel in the packed rows, read by the
    /// encoder and written by the decoder. The coded data has no polarity:
    /// its runs are white and black.
    pub polarity: Polarity,
    /// Whether the coded data must have end-of-line codes (PDF `/EndOfLine`,
    /// ISO 32000-2, 7.4.6, Table 11). In Group 3 the encoder writes one
    /// before each row where this is `true`, and none between rows where
    /// it's `false`; in the mixed coding it writes `true` alone, as T.4's
    /// tag bit follows a code. In Group 4 it writes none, and refuses
    /// `true` ([`Unencodable::Format`](crate::Unencodable::Format)).
    ///
    /// T.4 puts one before the first row and one after each row (T.4,
    /// 4.1.2); in two-dimensional Group 3 each is followed by a tag bit
    /// that says how the next row is coded (T.4, 4.2.2); and fill, zero
    /// bits, goes between a row's data and the code after it, never inside
    /// the data (T.4, 4.1.3 and 4.2.3). `true` says, as Table 11 does, that
    /// the codes are in the data, and no more: it doesn't promise the one
    /// after the last row. `false` doesn't say that none is there: the
    /// codes aren't promised, and Table 11 has a reader take them where
    /// they are.
    ///
    /// So a decoder takes end-of-line codes before any row whatever this
    /// says, and in Group 4, where T.6 has none, two of them one after the
    /// other are the end-of-facsimile block. `true` has it say a row with
    /// none between it and the row before
    /// ([`FaultKind::NoEndOfLine`](crate::FaultKind::NoEndOfLine)), and
    /// nothing of the first row or after the last.
    ///
    /// In Group 3 the data has codes where this is `true` or the data
    /// opens with one; then the zeros before a code are its fill, where rows
    /// start on a byte too ([`align`](Params::align)), and after the last
    /// row stated its own code is read where it's next, and is no fault
    /// where it isn't.
    ///
    /// Under [`Reading::Pdfium`](crate::Reading::Pdfium), `true` has a code
    /// taken after each row too, wherever it is, the last row's among them,
    /// and nothing said where none is there.
    pub end_of_line: bool,
    /// Where zero bits pad the coded data to a byte (PDF `/EncodedByteAlign`
    /// or TIFF fill). The encoder writes [`Align::Unaligned`] in every coding;
    /// in Group 3 [`Align::RowStart`] where the data has no end-of-line codes,
    /// and [`Align::EndOfLine`] where it has them; and refuses the rest
    /// ([`Unencodable::Format`](crate::Unencodable::Format)).
    ///
    /// A decoder reads [`Align::EndOfLine`] as [`Align::Unaligned`]: it
    /// says where an encoder put the fill, which a decoder takes wherever
    /// it is.
    ///
    /// Under [`Align::RowStart`] a decoder skips the bits to the byte
    /// before each row, whatever they are, as Table 11 has the filter do,
    /// and says those that aren't zeros
    /// ([`FaultKind::Fill`](crate::FaultKind::Fill)); then the row, or the
    /// end-of-line codes before it, begin on the byte.
    ///
    /// In Group 3, where the data has end-of-line codes
    /// ([`end_of_line`](Params::end_of_line)), the zeros that put a code on
    /// a byte are its fill, since T.4 puts fill between a row and the code
    /// after it, never between a code and its row (4.1.3, 4.2.3): a code is
    /// read where it's next before anything is skipped, whether the zeros
    /// came before it so that it begins on the byte or ended it on the
    /// byte, as TIFF's fill bit has it; only where no code is next is the
    /// pad skipped, a code on the byte then read. **Zeros between a code
    /// and its row aren't read**: the row's first code is met in them,
    /// which misreads the row. Zeros after a code can't be told from a row
    /// that opens with zero bits, as some white run codes do, and T.4 has
    /// no fill there, only before a code (4.1.3). And where the data has
    /// codes and a row's own is missing, the row's pad and the zeros its
    /// first code opens with, in the mixed coding its tag's 0 among them,
    /// are read as a code wherever they come to eleven or more, and the row
    /// is read from after them, which misreads it. In the one-dimensional
    /// coding that's a row opening with a white run of 13, 23, 47 or 48
    /// pixels after a pad of 7 bits, of 22, 45 or 46 after 6 or 7, of 29 or
    /// 30 after 5 to 7, or of 1792 or more after 4 to 7 (T.4, Tables 2 and
    /// 3); in the mixed coding a row tagged 0 opening with the pass code
    /// after 7, a vertical code of two pixels either way after 6 or 7, or
    /// of three after 5 to 7 (Table 4). The extensions' codes, which end a
    /// decode either way, meet it too. Where the data has none, the pad is
    /// skipped before each row, as in Group 4: so a code that ends on a
    /// byte, fill before it, is read only where the data has codes. With
    /// none promised and none opening the data, the skip cuts such a code's
    /// fill, and where fewer than eleven zeros are left before its one,
    /// they're met as the next row's first code, and that row is misread.
    /// The encoder never writes that: it ends codes on a byte
    /// ([`Align::EndOfLine`]) with codes promised alone, and opens the data
    /// with one.
    ///
    /// Of those three layouts with rows on a byte and codes, PDFium, as of
    /// chromium/8152, reads each soundly one way and can misread it the
    /// other. After a row it takes a code where codes are promised, then
    /// the bits to the byte where they're zeros; where they aren't, it
    /// takes none and puts no row on a byte again. So the pad before each
    /// code is read where no codes are promised; where they are, the bits
    /// after a code to its byte's end are its row's first, and a row that
    /// opens with zeros there loses them. Fill that ends each code on the
    /// byte is read where codes are promised; where they aren't, the skip
    /// cuts the fill, and the code is lost where fewer than eleven zeros are
    /// left before its one. Zeros between a code and its row are skipped
    /// with the code after each row where codes are promised, so that only
    /// the first row, whose zeros nothing skips, is read from them; where
    /// none are promised, every row is read from them, or from what the
    /// skip left of its code. A row read from the wrong bit may be misread,
    /// and the rows after it with it.
    ///
    /// Under [`Reading::Pdfium`](crate::Reading::Pdfium),
    /// [`Align::RowStart`] has the bits to a byte taken after each row where
    /// they're zeros, and where they aren't, no row is put on a byte again;
    /// [`Align::EndOfLine`] is read as [`Align::Unaligned`].
    pub align: Align,
    /// Whether the coded data ends in its end-of-block pattern (PDF
    /// `/EndOfBlock`): T.6's end-of-facsimile block in Group 4 (T.6,
    /// 2.4.1.1), T.4's return to control in Group 3 (T.4, 4.1.4 and 4.2.4).
    /// The encoder writes it where this is true, and leaves it out where
    /// it's false: in Group 3 the six codes after the last row, the first
    /// the last row's own (T.4, 4.1.2), and in the mixed coding each with a
    /// tag of 1.
    ///
    /// In Group 3 the pattern is six end-of-line codes one after another,
    /// in the mixed coding each with its tag bit, the sixth's taken where
    /// it's a 1. Two to five are no pattern: they're read as codes that
    /// repeat, said
    /// ([`FaultKind::RepeatedEndOfLine`](crate::FaultKind::RepeatedEndOfLine)),
    /// and end nothing, the rows after them decoding. Of seven or more, the
    /// first six are the pattern, and the rest isn't read.
    ///
    /// A decoder looks for it after the last row stated, and reads it
    /// there only where this is true; but under
    /// [`Reading::Pdfium`](crate::Reading::Pdfium) never, its codes being
    /// read as rows, or what comes of them. Met before that, or where no
    /// count is stated, it ends the data whatever this says, and where this
    /// is false that's said
    /// ([`FaultKind::StrayEndOfBlock`](crate::FaultKind::StrayEndOfBlock)).
    /// Promised and not there,
    /// [`FaultKind::NoEndOfBlock`](crate::FaultKind::NoEndOfBlock), or
    /// [`FaultKind::DataAfterRows`](crate::FaultKind::DataAfterRows) where
    /// the rows stated are followed by other data.
    pub end_of_block: bool,
    /// Which bit of each coded byte comes first in the bitstream:
    /// [`BitOrder::MsbFirst`] by default (PDF and TIFF `FillOrder = 1`), or
    /// [`BitOrder::LsbFirst`] (TIFF `FillOrder = 2` / Class F).
    ///
    /// Packed pixel rows are always MSB-first regardless of this setting; only
    /// the coded bitstream's bytes are affected.
    pub bit_order: BitOrder,
}

impl Params {
    /// `columns` wide in `coding`, pixels of `polarity`, and the defaults:
    /// rows not known, no end-of-line codes promised, no padding, an
    /// end-of-block pattern, and [`BitOrder::MsbFirst`].
    ///
    /// A decoder reads these in any coding. The encoder writes them in
    /// Group 4 and in Group 3's one-dimensional coding; the mixed coding
    /// ([`Coding::Group3Mixed`]) it writes with end-of-line codes alone, so
    /// there it wants [`with_end_of_line(true)`](Params::with_end_of_line)
    /// too.
    #[must_use]
    pub const fn new(coding: Coding, columns: u32, polarity: Polarity) -> Params {
        Params {
            coding,
            columns,
            rows: None,
            polarity,
            end_of_line: false,
            align: Align::Unaligned,
            end_of_block: true,
            bit_order: BitOrder::MsbFirst,
        }
    }

    /// Group 4, `columns` wide, pixels of `polarity`, and the rest as
    /// [`Params::new`] has it.
    #[must_use]
    pub const fn group4(columns: u32, polarity: Polarity) -> Params {
        Params::new(Coding::Group4, columns, polarity)
    }

    /// These, with `rows` rows stated.
    #[must_use]
    pub const fn with_rows(mut self, rows: u32) -> Params {
        self.rows = Some(rows);
        self
    }

    /// These, with end-of-line codes promised or not
    /// ([`end_of_line`](Params::end_of_line)).
    #[must_use]
    pub const fn with_end_of_line(mut self, end_of_line: bool) -> Params {
        self.end_of_line = end_of_line;
        self
    }

    /// These, padded to a byte where `align` says.
    #[must_use]
    pub const fn with_align(mut self, align: Align) -> Params {
        self.align = align;
        self
    }

    /// These, with an end-of-block pattern or without.
    #[must_use]
    pub const fn with_end_of_block(mut self, end_of_block: bool) -> Params {
        self.end_of_block = end_of_block;
        self
    }

    /// These, with pixels of `polarity`.
    #[must_use]
    pub const fn with_polarity(mut self, polarity: Polarity) -> Params {
        self.polarity = polarity;
        self
    }

    /// These, with coded bytes in `bit_order` ([`bit_order`](Params::bit_order)).
    #[must_use]
    pub const fn with_bit_order(mut self, bit_order: BitOrder) -> Params {
        self.bit_order = bit_order;
        self
    }

    /// The bytes a row of pixels takes: `columns` over 8, rounded up, as
    /// each row is a whole number of bytes. The encoder takes rows of this
    /// many bytes, or padded past it
    /// ([`Encoder::push_strided`](crate::Encoder::push_strided)), and the
    /// decoder gives them.
    #[must_use]
    pub const fn stride(&self) -> usize {
        (self.columns as usize).div_ceil(8)
    }
}

#[cfg(test)]
mod tests {
    use super::{Align, BitOrder, Coding, Params, Polarity};

    /// `value` with `change` made to it.
    fn changed<T: Copy>(value: T, change: impl FnOnce(&mut T)) -> T {
        let mut value = value;
        change(&mut value);
        value
    }

    /// A row's bytes are its columns over 8, rounded up, to the widest.
    #[test]
    fn a_row_is_its_columns_over_8_rounded_up() {
        for (columns, stride) in [(0, 0), (1, 1), (8, 1), (9, 2), (u32::MAX, 536_870_912)] {
            let params = Params::group4(columns, Polarity::WhiteIs1);
            assert_eq!(params.stride(), stride, "{columns}");
        }
    }

    /// `black_is_1` and the polarity, each way.
    #[test]
    fn black_is_1_says_the_polarity() {
        assert_eq!(Polarity::from_black_is_1(true), Polarity::BlackIs1);
        assert_eq!(Polarity::from_black_is_1(false), Polarity::WhiteIs1);
        assert!(Polarity::BlackIs1.black_is_1());
        assert!(!Polarity::WhiteIs1.black_is_1());
        for polarity in [Polarity::WhiteIs1, Polarity::BlackIs1] {
            assert_eq!(Polarity::from_black_is_1(polarity.black_is_1()), polarity);
        }
    }

    /// Each `with_` method sets its field and no other, and `group4` is
    /// `new` in Group 4.
    #[test]
    fn each_with_sets_its_field_alone() {
        let base = Params::group4(100, Polarity::WhiteIs1);
        assert_eq!(base, Params::new(Coding::Group4, 100, Polarity::WhiteIs1));
        for rows in [0, 1, u32::MAX] {
            let with = base.with_rows(rows);
            assert_eq!(with, changed(base, |p| p.rows = Some(rows)));
        }
        for end_of_line in [true, false] {
            let with = base.with_end_of_line(end_of_line);
            assert_eq!(with, changed(base, |p| p.end_of_line = end_of_line));
        }
        for align in [Align::RowStart, Align::Unaligned] {
            let with = base.with_align(align);
            assert_eq!(with, changed(base, |p| p.align = align));
        }
        for end_of_block in [false, true] {
            let with = base.with_end_of_block(end_of_block);
            assert_eq!(with, changed(base, |p| p.end_of_block = end_of_block));
        }
        for polarity in [Polarity::BlackIs1, Polarity::WhiteIs1] {
            let with = base.with_polarity(polarity);
            assert_eq!(with, changed(base, |p| p.polarity = polarity));
        }
        assert_eq!(base.bit_order, BitOrder::MsbFirst);
        assert_eq!(BitOrder::default(), BitOrder::MsbFirst);
        for bit_order in [BitOrder::LsbFirst, BitOrder::MsbFirst] {
            let with = base.with_bit_order(bit_order);
            assert_eq!(with, changed(base, |p| p.bit_order = bit_order));
        }
    }

    /// Every public type can be sent and shared between threads, and
    /// copied.
    #[test]
    fn every_type_is_send_sync_and_copy() {
        fn holds<T: Send + Sync + Copy>() {}
        holds::<Polarity>();
        holds::<Coding>();
        holds::<Align>();
        holds::<BitOrder>();
        holds::<Params>();
    }
}
