//! The parameters that travel with coded data: what a PDF's `/DecodeParms`
//! says of a `/CCITTFaxDecode` stream, in this crate's terms
//! ([`Params`]) and in the PDF's ([`DecodeParms`]).

use crate::{PDFIUM_MAX_DIMENSION, Refused};

/// Which bit value is a black pixel in the packed rows. There's no
/// default: a caller says it.
///
/// Each variant is named for the pixel a 1 bit is, as a PDF's `/BlackIs1`
/// is. Coded data has its own white and black, each run being of one or
/// the other. TIFF 6.0 has its PhotometricInterpretation change how a fax
/// strip's samples are shown, reversed under BlackIsZero, and not which
/// sample a run decodes to (sections 10 and 11), so a TIFF fax strip's
/// samples are always [`BlackIs1`](Polarity::BlackIs1).
///
/// Exhaustive on purpose: there are two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Polarity {
    /// A white pixel is a 1 bit and a black one a 0 bit: a PDF image's
    /// samples under `/BlackIs1 false`, the default (ISO 32000-2, 7.4.6,
    /// Table 11).
    WhiteIs1,
    /// A black pixel is a 1 bit and a white one a 0 bit: `/BlackIs1 true`.
    /// The key is the filter's alone: it says which samples the filter
    /// gives, and a PDF image shows a 1 sample white unless its own
    /// dictionary says otherwise. So an image of such rows takes `/Decode
    /// [1 0]` beside the filter's `/BlackIs1 true` to show its 1 bits
    /// black (ISO 32000-2, 8.9.5.2) or, as a stencil mask, to paint them
    /// (8.9.6.2).
    BlackIs1,
}

impl Polarity {
    /// The polarity a PDF's `/BlackIs1` says: [`BlackIs1`](Polarity::BlackIs1)
    /// for true, [`WhiteIs1`](Polarity::WhiteIs1) for false (ISO 32000-2,
    /// 7.4.6, Table 11).
    #[must_use]
    pub const fn from_black_is_1(black_is_1: bool) -> Polarity {
        if black_is_1 {
            Polarity::BlackIs1
        } else {
            Polarity::WhiteIs1
        }
    }

    /// What `/BlackIs1` says of samples of this polarity: true for
    /// [`BlackIs1`](Polarity::BlackIs1), false for
    /// [`WhiteIs1`](Polarity::WhiteIs1).
    #[must_use]
    pub const fn black_is_1(self) -> bool {
        matches!(self, Polarity::BlackIs1)
    }
}

/// Which of the three codings the data is in, as the sign of a PDF's `/K`
/// names them (ISO 32000-2, 7.4.6, Table 11).
///
/// Exhaustive on purpose: T.4 and T.6 define these three.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Coding {
    /// Group 4 (T.6, 2.2): every row coded against the row above it, the
    /// first against an imaginary white row (T.6, 2.2.1). `/K` below 0.
    Group4,
    /// Group 3, one-dimensional (T.4, 4.1): every row coded alone, as runs
    /// of white and black. `/K` 0.
    Group3,
    /// Group 3, two-dimensional (T.4, 4.2): each row coded alone or against
    /// the row above it, as the tag bit before it says; T.4 has that bit
    /// follow each end-of-line code (T.4, 4.2.2). `/K` above 0.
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
        /// reads it: the tag bits say how each row is coded, and Table 11
        /// has every positive `/K` read alike. A `k` of 0 is no cadence,
        /// which the encoder refuses, and [`Coding::k`] says it as `/K` 1;
        /// one past 2,147,483,647 it says as that.
        k: u32,
    },
}

impl Coding {
    /// The coding a PDF's `/K` names, by its sign alone:
    /// [`Group4`](Coding::Group4) below 0, [`Group3`](Coding::Group3) at 0,
    /// and above 0 [`Group3Mixed`](Coding::Group3Mixed) with `/K` as its
    /// `k`, a `/K` past `u32::MAX` kept as `u32::MAX`. That's the strict
    /// reading's: PDFium holds `/K` in 32 bits first ([`Params::pdfium`]).
    #[must_use]
    pub const fn from_k(k: i64) -> Coding {
        if k < 0 {
            Coding::Group4
        } else if k == 0 {
            Coding::Group3
        } else if k > u32::MAX as i64 {
            Coding::Group3Mixed { k: u32::MAX }
        } else {
            Coding::Group3Mixed { k: k as u32 }
        }
    }

    /// What `/K` is to say of this coding: -1 for
    /// [`Group4`](Coding::Group4), 0 for [`Group3`](Coding::Group3), and
    /// for [`Group3Mixed`](Coding::Group3Mixed) its `k`, or 1 for a `k` of
    /// 0 and 2,147,483,647 for one past it, so that the sign names the
    /// coding and [`Coding::from_k`] gives it back. A `k` of 0 is a value
    /// the type allows and no cadence to code rows by: 1, the least `/K`
    /// that names the coding, stands for it.
    ///
    /// A `/K` is kept within a signed 32-bit integer, which a PDF
    /// processor may hold its integers in and usually does (ISO 32000-2,
    /// 7.3.3 and Annex C): PDFium reads a `/K` of 2,147,483,648 to
    /// 4,294,967,295 as below 0, and so the data as Group 4 (as of
    /// chromium/8152). Nothing is lost by it: a reader takes the coding
    /// from the sign of `/K` and the rows' coding from their tag bits,
    /// never the cadence.
    #[must_use]
    pub const fn k(self) -> i64 {
        match self {
            Coding::Group4 => -1,
            Coding::Group3 => 0,
            Coding::Group3Mixed { k: 0 } => 1,
            Coding::Group3Mixed { k } if k > i32::MAX as u32 => i32::MAX as i64,
            Coding::Group3Mixed { k } => k as i64,
        }
    }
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
    /// Before each coded row, so that it starts on a byte:
    /// `/EncodedByteAlign true` (ISO 32000-2, 7.4.6, Table 11).
    RowStart,
    /// In Group 3, before each end-of-line code, so that the code ends on a
    /// byte: TIFF's fill (TIFF 6.0, section 11, T4Options bit 2), which is
    /// the fill T.4 allows between a row's data and the code after it
    /// (4.1.3, 4.2.3). The encoder writes it where the data has codes
    /// ([`Params::end_of_line`]), the first code too, so that a block opens
    /// with four zeros and the code. Fill needs no flag: a PDF says it as
    /// `/EncodedByteAlign false` ([`Params::decode_parms`]), and a decoder
    /// reads it as [`Unaligned`](Align::Unaligned), the zeros before each
    /// code its fill.
    EndOfLine,
}

/// What must travel with coded data for it to be read as the same pixels,
/// as a PDF's `/DecodeParms` says it of a `/CCITTFaxDecode` stream: the
/// coded bytes hold none of it, not their width, their coding, whether an
/// end-of-block pattern ends them nor which bit value is black.
///
/// Made by [`Params::new`], [`Params::group4`] or from a [`DecodeParms`]
/// ([`Params::from`]; as PDFium reads one, [`Params::pdfium`] and
/// [`Params::pdfium_inline`]), then changed by the `with_` methods or by
/// its fields, which are public.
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
    /// The pixels in a row (`/Columns`).
    pub columns: u32,
    /// The rows, where their count is known (`/Rows`, which is 0 where it
    /// isn't).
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
    /// any row. [`Params::pdfium`] states an image's height, the rows PDFium
    /// asks its decoder for to draw it, and [`Params::pdfium_inline`] the
    /// rows its decoder is made with, which it reads to find where an inline
    /// image's data ends.
    pub rows: Option<u32>,
    /// Which bit value is a black pixel in the packed rows, read by the
    /// encoder and written by the decoder. The coded data has no polarity:
    /// its runs are white and black.
    pub polarity: Polarity,
    /// Whether the coded data must have end-of-line codes (`/EndOfLine`,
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
    /// Where zero bits pad the coded data to a byte (`/EncodedByteAlign`).
    /// The encoder writes [`Align::Unaligned`] in every coding; in Group 3
    /// [`Align::RowStart`] where the data has no end-of-line codes, and
    /// [`Align::EndOfLine`] where it has them; and refuses the rest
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
    /// Whether the coded data ends in its end-of-block pattern
    /// (`/EndOfBlock`): T.6's end-of-facsimile block in Group 4 (T.6,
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
}

impl Params {
    /// `columns` wide in `coding`, pixels of `polarity`, and the rest as
    /// Table 11's defaults have it: rows not known, no end-of-line codes
    /// promised, no padding, and an end-of-block pattern (ISO 32000-2,
    /// 7.4.6, Table 11).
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
        }
    }

    /// Group 4, `columns` wide, pixels of `polarity`, and the rest as
    /// [`Params::new`] has it: a PDF's `/K -1`.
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

    /// The bytes a row of pixels takes: `columns` over 8, rounded up, as
    /// each row is a whole number of bytes (ISO 32000-2, 7.4.6 and 8.9.3).
    /// The encoder takes rows of this many bytes, or padded past it
    /// ([`Encoder::push_strided`](crate::Encoder::push_strided)), and the
    /// decoder gives them.
    #[must_use]
    pub const fn stride(&self) -> usize {
        (self.columns as usize).div_ceil(8)
    }

    /// The parameters PDFium draws an image `width` by `height` under, from
    /// its `/DecodeParms` as read, as of chromium/8152: what
    /// [`Reading::Pdfium`](crate::Reading::Pdfium) is given to draw the image
    /// as a viewer built on PDFium does. [`Params::from`] and
    /// [`Coding::from_k`] stay the strict reading's.
    ///
    /// PDFium holds each of `/K`, `/Columns` and `/Rows` in a signed 32-bit
    /// integer: one of 2,147,483,648 to 4,294,967,295 is below 0 there, and
    /// one past 32 bits either way is 0. Then the coding is `/K`'s sign
    /// ([`Group3Mixed`](Coding::Group3Mixed)'s `k` the value, which no reader
    /// reads); the columns are `/Columns`, or `width` where that's 0;
    /// `/BlackIs1`, `/EndOfLine`, `/EncodedByteAlign` and `/EndOfBlock` are
    /// as given, the last never read; and `/DamagedRowsBeforeError` isn't
    /// taken.
    ///
    /// **What is read into the [`DecodeParms`] is the caller's**, who holds
    /// what the dictionary wrote, and to draw as PDFium does it's read as
    /// PDFium reads it: every one of these keys as an integer. An integer
    /// written with no sign goes in as it is, and the 32-bit rule above is
    /// of that one. One written with a plus sign that is past 2,147,483,647
    /// is 0 to PDFium, not below 0, so 0 goes in for it. A real is its
    /// integer part, toward 0: `/K -0.5` is 0, the one-dimensional coding.
    /// And a flag is true where it's `true`, or a number that isn't 0 read
    /// so: `/BlackIs1 1` is true, and `/BlackIs1 0.5` false.
    ///
    /// **The rows are the image's height**, whatever `/Rows` says: PDFium
    /// asks its decoder for that many to draw the image, so one taller than
    /// its `/Rows` is drawn to its last row, and one shorter no further than
    /// its height. The count its decoder is made with is another, `/Rows`,
    /// or `height` where that's 0 or past [`PDFIUM_MAX_DIMENSION`]: it's what
    /// is refused here where it's out of range, and what the end of an
    /// inline image's data is found with ([`Params::pdfium_inline`]).
    ///
    /// What's around the decoder stays the caller's: PDFium makes no image
    /// where the decoder's rows are fewer bytes than the image's, nor of no
    /// data. Rows wider than the image are cut to it, rows narrower are
    /// white past their end, and rows that never came are sample 0.
    ///
    /// # Errors
    ///
    /// [`Refused::Pdfium`] where the columns, or the rows the decoder is
    /// made with, are below 1 or past `PDFIUM_MAX_DIMENSION`: PDFium makes
    /// no decoder of them, and draws nothing of the image.
    ///
    /// ```
    /// use pdf_ccitt::{Coding, DecodeParms, Params, Refused};
    ///
    /// // /K 2147483648 is below 0 in 32 bits; /Columns left out is 1728; /Rows
    /// // left out is the image's height.
    /// let parms = DecodeParms { k: 1 << 31, ..DecodeParms::default() };
    /// let params = Params::pdfium(parms, 1728, 40).unwrap();
    /// assert_eq!(params.coding, Coding::Group4);
    /// assert_eq!((params.columns, params.rows), (1728, Some(40)));
    ///
    /// // An image of 40 rows whose /Rows says 30 is drawn from 40 rows; as an
    /// // inline image, its data's end is found 30 rows in.
    /// let short = DecodeParms { rows: 30, ..parms };
    /// assert_eq!(Params::pdfium(short, 1728, 40).unwrap().rows, Some(40));
    /// assert_eq!(Params::pdfium_inline(short, 1728, 40).unwrap().rows, Some(30));
    ///
    /// // /Columns 70000 is past what PDFium decodes.
    /// let wide = DecodeParms { columns: 70_000, ..DecodeParms::default() };
    /// assert_eq!(Params::pdfium(wide, 70_000, 40), Err(Refused::Pdfium));
    /// ```
    pub const fn pdfium(parms: DecodeParms, width: u32, height: u32) -> Result<Params, Refused> {
        match Params::pdfium_inline(parms, width, height) {
            Ok(params) => Ok(params.with_rows(height)),
            Err(refused) => Err(refused),
        }
    }

    /// The parameters PDFium reads an inline image's data under to find
    /// where it ends, as of chromium/8152: [`Params::pdfium`]'s, refused
    /// where those are, but for the rows, which are those PDFium's decoder
    /// is made with: `/Rows` as 32 bits hold it, or `height` where that's 0
    /// or past [`PDFIUM_MAX_DIMENSION`].
    ///
    /// PDFium gives its decoder everything after `ID` and reads that many
    /// rows, so [`scan`](crate::scan) of the same bytes under these and
    /// [`Reading::Pdfium`](crate::Reading::Pdfium) stops where it stops
    /// ([`Decoded::read`](crate::Decoded::read)), where the decode ends at
    /// the rows stated or the data's end. A cap ends it sooner, and
    /// [`Limits::output`](crate::Limits::output) counts the rows though
    /// none is made, PDFium having no such bound: a caller fits the cap to
    /// the rows ([`Options::for_params`](crate::Options::for_params), under
    /// 512 MiB at the most, where the default is 256 MiB), or takes
    /// [`End::Cap`](crate::End::Cap) as an end not found. Where the image
    /// ends from there is PDFium's page parser's, and the caller's: at the
    /// end of the last word before the next `EI`. The bytes kept are then
    /// drawn under [`Params::pdfium`].
    ///
    /// # Errors
    ///
    /// [`Refused::Pdfium`], as [`Params::pdfium`].
    pub const fn pdfium_inline(
        parms: DecodeParms,
        width: u32,
        height: u32,
    ) -> Result<Params, Refused> {
        let most = PDFIUM_MAX_DIMENSION as i64;
        let k = in_32_bits(parms.k);
        let columns = match in_32_bits(parms.columns) {
            0 => width as i64,
            columns => columns,
        };
        let rows = match in_32_bits(parms.rows) {
            rows if rows == 0 || rows > most => height as i64,
            rows => rows,
        };
        if columns < 1 || columns > most || rows < 1 || rows > most {
            return Err(Refused::Pdfium);
        }
        Ok(Params {
            coding: if k < 0 {
                Coding::Group4
            } else if k == 0 {
                Coding::Group3
            } else {
                Coding::Group3Mixed { k: k as u32 }
            },
            columns: columns as u32,
            rows: Some(rows as u32),
            polarity: Polarity::from_black_is_1(parms.black_is_1),
            end_of_line: parms.end_of_line,
            align: if parms.encoded_byte_align {
                Align::RowStart
            } else {
                Align::Unaligned
            },
            end_of_block: parms.end_of_block,
        })
    }

    /// These as a PDF's `/DecodeParms` says them: rows not known as `/Rows`
    /// 0, and `/DamagedRowsBeforeError` 0, as what a reader tolerates isn't
    /// of the data.
    ///
    /// [`Params::from`] gives these back but in four cases: rows stated as
    /// `Some(0)`, which come back not known, as `/Rows` 0 says that; a
    /// [`Group3Mixed`](Coding::Group3Mixed) `k` of 0, which comes back as
    /// 1, as `/K` is above 0 to name that coding ([`Coding::k`]); a `k`
    /// past 2,147,483,647, which comes back as that, as `/K` is kept
    /// within a signed 32-bit integer and a decoder never reads the
    /// cadence; and [`Align::EndOfLine`], which is `/EncodedByteAlign
    /// false` and comes back as [`Align::Unaligned`], as fill needs no
    /// flag and a decoder reads the two alike.
    #[must_use]
    pub const fn decode_parms(&self) -> DecodeParms {
        DecodeParms {
            k: self.coding.k(),
            end_of_line: self.end_of_line,
            encoded_byte_align: matches!(self.align, Align::RowStart),
            columns: self.columns as i64,
            rows: match self.rows {
                Some(rows) => rows as i64,
                None => 0,
            },
            end_of_block: self.end_of_block,
            black_is_1: self.polarity.black_is_1(),
            damaged_rows_before_error: 0,
        }
    }
}

/// A PDF's `/CCITTFaxDecode` parameters: the eight keys of ISO 32000-2's
/// Table 11 by their names, each a plain value, and [`Default`] the
/// table's defaults (7.4.6).
///
/// Seven describe the coded data and make a [`Params`]
/// ([`Params::from`]). The eighth, `/DamagedRowsBeforeError`, is how many
/// damaged rows a reader tolerates, which isn't of the data, so a
/// [`Params`] doesn't keep it.
///
/// Exhaustive on purpose: the table's keys, each public, so one is made
/// by a literal, `DecodeParms { k: -1, columns: 2550, ..DecodeParms::default() }`.
/// Reading the dictionary is the caller's: a key absent, a reference to
/// follow or a value of another type is settled before one is made, and
/// for PDFium's reading as PDFium settles it, which [`Params::pdfium`]
/// says. The four integers are `i64`, so that one goes in as it was read,
/// whatever its sign and size, with no cast: [`Params::from`] settles a
/// width or a row count that is out of range, the same for every caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodeParms {
    /// `/K`, the coding by its sign: below 0 Group 4, 0 Group 3
    /// one-dimensional, above 0 Group 3 two-dimensional
    /// ([`Coding::from_k`]). Default 0.
    pub k: i64,
    /// `/EndOfLine`: whether the coded data must have end-of-line codes
    /// ([`Params::end_of_line`]). Default false.
    pub end_of_line: bool,
    /// `/EncodedByteAlign`: whether zero bits come before each coded row
    /// so that it starts on a byte ([`Align::RowStart`]). Default false.
    pub encoded_byte_align: bool,
    /// `/Columns`: the pixels in a row. Default 1728. A `/Columns` of 0
    /// is a row of no pixels and is kept as that: a caller that reads it
    /// as the image's own width puts that width here before a [`Params`]
    /// is made.
    pub columns: i64,
    /// `/Rows`: the rows, or 0 where their count isn't known. Default 0.
    pub rows: i64,
    /// `/EndOfBlock`: whether the coded data ends in its end-of-block
    /// pattern ([`Params::end_of_block`]). Default true.
    pub end_of_block: bool,
    /// `/BlackIs1`: whether a 1 bit is a black pixel
    /// ([`Polarity::from_black_is_1`]). Default false. It says what the
    /// filter gives, not what the image shows: [`Polarity::BlackIs1`].
    pub black_is_1: bool,
    /// `/DamagedRowsBeforeError`: how many damaged rows a reader tolerates
    /// before it gives an error. Default 0, which tolerates none: a damaged
    /// row ends a decode, the rows before it standing. The decoder takes it
    /// in its options, as [`DecodeParms::damaged_rows`] settles it
    /// ([`Options::damaged_rows`](crate::Options::damaged_rows)), and
    /// applies it in Group 3 with end-of-line codes promised alone.
    pub damaged_rows_before_error: i64,
}

impl DecodeParms {
    /// `/DamagedRowsBeforeError` as a decoder's options take it
    /// ([`Options::with_damaged_rows`](crate::Options::with_damaged_rows)):
    /// one below 0 is read as 0, none tolerated, and one past `u32::MAX` is
    /// kept as `u32::MAX`, as [`Params::from`] settles `/Columns` and
    /// `/Rows`.
    #[must_use]
    pub const fn damaged_rows(&self) -> u32 {
        within_u32(self.damaged_rows_before_error)
    }
}

impl Default for DecodeParms {
    /// Table 11's defaults: `/K` 0, no end-of-line codes, no padding,
    /// 1728 columns, rows not known, an end-of-block pattern, a 0 bit
    /// black, and no damaged row tolerated.
    fn default() -> DecodeParms {
        DecodeParms {
            k: 0,
            end_of_line: false,
            encoded_byte_align: false,
            columns: 1728,
            rows: 0,
            end_of_block: true,
            black_is_1: false,
            damaged_rows_before_error: 0,
        }
    }
}

impl From<DecodeParms> for Params {
    /// The coded data `parms` describe: the coding by `/K`'s sign
    /// ([`Coding::from_k`]), `/Rows` 0 as not known, `/EncodedByteAlign` as
    /// [`Align::RowStart`] and `/BlackIs1` as a [`Polarity`].
    /// `/DamagedRowsBeforeError` isn't of the data and isn't kept.
    ///
    /// A `/Columns` or `/Rows` outside a `u32` is settled here: one below
    /// 0 is read as 0, so a row of no pixels and rows not known, and one
    /// past `u32::MAX` is kept as `u32::MAX`, as [`Coding::from_k`] keeps
    /// `/K`.
    fn from(parms: DecodeParms) -> Params {
        Params {
            coding: Coding::from_k(parms.k),
            columns: within_u32(parms.columns),
            rows: match within_u32(parms.rows) {
                0 => None,
                rows => Some(rows),
            },
            polarity: Polarity::from_black_is_1(parms.black_is_1),
            end_of_line: parms.end_of_line,
            align: if parms.encoded_byte_align {
                Align::RowStart
            } else {
                Align::Unaligned
            },
            end_of_block: parms.end_of_block,
        }
    }
}

/// `value` as PDFium holds a dictionary's integer, in 32 bits: as it is
/// from -2,147,483,648 to 2,147,483,647, 2³² less from 2,147,483,648 to
/// 4,294,967,295, and 0 past 32 bits either way.
const fn in_32_bits(value: i64) -> i64 {
    if value >= i32::MIN as i64 && value <= i32::MAX as i64 {
        value
    } else if value > i32::MAX as i64 && value <= u32::MAX as i64 {
        value - (1 << 32)
    } else {
        0
    }
}

/// `value` as a `u32`: 0 below 0, and `u32::MAX` past it.
const fn within_u32(value: i64) -> u32 {
    if value < 0 {
        0
    } else if value > u32::MAX as i64 {
        u32::MAX
    } else {
        value as u32
    }
}

#[cfg(test)]
mod tests {
    use super::{Align, Coding, DecodeParms, Params, Polarity};

    /// Every coding, a `k` of each kind among them.
    const CODINGS: [Coding; 5] = [
        Coding::Group4,
        Coding::Group3,
        Coding::Group3Mixed { k: 1 },
        Coding::Group3Mixed { k: 4 },
        Coding::Group3Mixed { k: u32::MAX },
    ];

    /// The largest cadence `/K` says as it is: a signed 32-bit integer's
    /// most.
    const MOST_K: u32 = i32::MAX as u32;

    /// `coding` as it comes back from the `/K` said of it: a cadence past
    /// [`MOST_K`] as that, the rest as they are.
    fn comes_back(coding: Coding) -> Coding {
        match coding {
            Coding::Group3Mixed { k } if k > MOST_K => Coding::Group3Mixed { k: MOST_K },
            coding => coding,
        }
    }

    /// `value` with `change` made to it.
    fn changed<T: Copy>(value: T, change: impl FnOnce(&mut T)) -> T {
        let mut value = value;
        change(&mut value);
        value
    }

    /// Table 11's defaults, key by key, and the parameters they describe
    /// are what `Params::new` gives for the rest.
    #[test]
    fn the_defaults_are_table_11s() {
        let parms = DecodeParms::default();
        assert_eq!(parms.k, 0);
        assert!(!parms.end_of_line);
        assert!(!parms.encoded_byte_align);
        assert_eq!(parms.columns, 1728);
        assert_eq!(parms.rows, 0);
        assert!(parms.end_of_block);
        assert!(!parms.black_is_1);
        assert_eq!(parms.damaged_rows_before_error, 0);
        let params = Params::new(Coding::Group3, 1728, Polarity::WhiteIs1);
        assert_eq!(params.rows, None);
        assert!(!params.end_of_line);
        assert_eq!(params.align, Align::Unaligned);
        assert!(params.end_of_block);
        assert_eq!(Params::from(parms), params);
        assert_eq!(params.decode_parms(), parms);
    }

    /// `/K` names the coding by its sign, and each flag, the width and the
    /// row count become their field and nothing else, a width or a count
    /// outside a `u32` kept at the end it is past;
    /// `/DamagedRowsBeforeError` changes nothing.
    #[test]
    fn decode_parms_make_the_params_they_say() {
        let base = DecodeParms::default();
        let default = Params::from(base);
        for (k, coding) in [
            (i64::MIN, Coding::Group4),
            (-1, Coding::Group4),
            (0, Coding::Group3),
            (1, Coding::Group3Mixed { k: 1 }),
            (4, Coding::Group3Mixed { k: 4 }),
            (i64::MAX, Coding::Group3Mixed { k: u32::MAX }),
        ] {
            let params = Params::from(changed(base, |d| d.k = k));
            assert_eq!(params, changed(default, |p| p.coding = coding), "/K {k}");
        }
        type Key = fn(&mut DecodeParms);
        type Field = fn(&mut Params);
        let keys: [(Key, Field); 19] = [
            (|d| d.end_of_line = true, |p| p.end_of_line = true),
            (
                |d| d.encoded_byte_align = true,
                |p| p.align = Align::RowStart,
            ),
            (|d| d.end_of_block = false, |p| p.end_of_block = false),
            (|d| d.black_is_1 = true, |p| p.polarity = Polarity::BlackIs1),
            (|d| d.columns = 2550, |p| p.columns = 2550),
            (|d| d.rows = 1, |p| p.rows = Some(1)),
            (|d| d.rows = 0xffff_ffff, |p| p.rows = Some(u32::MAX)),
            (|d| d.columns = 0, |p| p.columns = 0),
            (|d| d.columns = -1, |p| p.columns = 0),
            (|d| d.columns = i64::MIN, |p| p.columns = 0),
            (|d| d.columns = 0xffff_ffff, |p| p.columns = u32::MAX),
            (|d| d.columns = 0x1_0000_0000, |p| p.columns = u32::MAX),
            (|d| d.columns = i64::MAX, |p| p.columns = u32::MAX),
            (|d| d.rows = -1, |p| p.rows = None),
            (|d| d.rows = i64::MIN, |p| p.rows = None),
            (|d| d.rows = 0x1_0000_0000, |p| p.rows = Some(u32::MAX)),
            (|d| d.rows = i64::MAX, |p| p.rows = Some(u32::MAX)),
            (|d| d.damaged_rows_before_error = i64::MAX, |_| {}),
            (|d| d.damaged_rows_before_error = -1, |_| {}),
        ];
        for (key, field) in keys {
            assert_eq!(Params::from(changed(base, key)), changed(default, field));
        }
    }

    /// `/DamagedRowsBeforeError` as the decoder's options take it: below 0
    /// none tolerated, and past `u32::MAX` kept at it, as `/Columns` and
    /// `/Rows` are; the default none; and it goes into the options as it
    /// comes out.
    #[test]
    fn the_damaged_rows_tolerated_are_settled_as_the_widths_are() {
        for (key, rows) in [
            (i64::MIN, 0),
            (-1, 0),
            (0, 0),
            (1, 1),
            (100, 100),
            (0xffff_ffff, u32::MAX),
            (0x1_0000_0000, u32::MAX),
            (i64::MAX, u32::MAX),
        ] {
            let parms = DecodeParms {
                damaged_rows_before_error: key,
                ..DecodeParms::default()
            };
            assert_eq!(parms.damaged_rows(), rows, "{key}");
            let options = crate::Options::DEFAULT.with_damaged_rows(parms.damaged_rows());
            assert_eq!(options.damaged_rows, rows, "{key}");
        }
        assert_eq!(DecodeParms::default().damaged_rows(), 0);
        assert_eq!(crate::Options::DEFAULT.damaged_rows, 0);
        assert_eq!(crate::Options::new(crate::Limits::DEFAULT).damaged_rows, 0);
    }

    /// The way back says each field as Table 11's key, rows not known as
    /// `/Rows` 0 and no damaged row tolerated, and comes back as it was
    /// but for its named cases: the three here, and fill that ends each
    /// code on a byte, which has a test of its own.
    #[test]
    fn params_come_back_from_their_decode_parms() {
        let mut seen = 0;
        for coding in CODINGS {
            for columns in [0, 1, 1728, u32::MAX] {
                for rows in [None, Some(1), Some(3300), Some(u32::MAX)] {
                    for flags in 0..16 {
                        let params = Params {
                            coding,
                            columns,
                            rows,
                            polarity: Polarity::from_black_is_1(flags & 1 != 0),
                            end_of_line: flags & 2 != 0,
                            align: [Align::Unaligned, Align::RowStart][flags >> 2 & 1],
                            end_of_block: flags & 8 != 0,
                        };
                        let parms = params.decode_parms();
                        assert_eq!(parms.k, params.coding.k());
                        assert_eq!(parms.end_of_line, params.end_of_line);
                        assert_eq!(parms.encoded_byte_align, params.align == Align::RowStart);
                        assert_eq!(parms.columns, i64::from(params.columns));
                        assert_eq!(parms.rows, i64::from(params.rows.unwrap_or(0)));
                        assert_eq!(parms.end_of_block, params.end_of_block);
                        assert_eq!(parms.black_is_1, params.polarity == Polarity::BlackIs1);
                        assert_eq!(parms.damaged_rows_before_error, 0);
                        // The largest cadence is said as the largest `/K`.
                        let back = Params {
                            coding: comes_back(coding),
                            ..params
                        };
                        assert_eq!(Params::from(parms), back, "{params:?}");
                        seen += 1;
                    }
                }
            }
        }
        assert_eq!(seen, 5 * 4 * 4 * 16);
        // The three that don't come back as they were.
        let stated_none = Params::group4(8, Polarity::WhiteIs1).with_rows(0);
        assert_eq!(stated_none.decode_parms().rows, 0);
        assert_eq!(Params::from(stated_none.decode_parms()).rows, None);
        let all_alone = Params::new(Coding::Group3Mixed { k: 0 }, 8, Polarity::WhiteIs1);
        assert_eq!(all_alone.decode_parms().k, 1);
        let back = Params::from(all_alone.decode_parms());
        assert_eq!(back.coding, Coding::Group3Mixed { k: 1 });
        let first_alone = Params::new(Coding::Group3Mixed { k: u32::MAX }, 8, Polarity::WhiteIs1);
        assert_eq!(first_alone.decode_parms().k, 2_147_483_647);
        let back = Params::from(first_alone.decode_parms());
        assert_eq!(back.coding, Coding::Group3Mixed { k: MOST_K });
    }

    /// The `/K` said of a cadence is the cadence up to 2,147,483,647, the
    /// most a signed 32-bit integer holds, and that for every one past it:
    /// a `/K` of 2,147,483,648 or more is below 0 to a reader that holds it
    /// in 32 bits, which names Group 4. What comes back names the mixed
    /// coding at each.
    #[test]
    fn the_k_said_of_a_cadence_stays_within_a_signed_32_bit_integer() {
        for (k, said) in [
            (1, 1),
            (65_536, 65_536),
            (MOST_K - 1, 2_147_483_646),
            (MOST_K, 2_147_483_647),
            (MOST_K + 1, 2_147_483_647),
            (u32::MAX - 1, 2_147_483_647),
            (u32::MAX, 2_147_483_647),
        ] {
            let coding = Coding::Group3Mixed { k };
            assert_eq!(coding.k(), said, "k {k}");
            let params = Params::new(coding, 1728, Polarity::BlackIs1).with_end_of_line(true);
            let parms = params.decode_parms();
            assert_eq!(parms.k, said, "k {k}");
            assert!(i32::try_from(parms.k).is_ok_and(|k| k > 0), "k {k}");
            let back = Coding::Group3Mixed { k: k.min(MOST_K) };
            assert_eq!(comes_back(coding), back, "k {k}");
            assert_eq!(Coding::from_k(parms.k), back, "k {k}");
            let back = Params {
                coding: back,
                ..params
            };
            assert_eq!(Params::from(parms), back, "k {k}");
        }
    }

    /// Fill that ends each end-of-line code on a byte is said as no
    /// alignment, `/EncodedByteAlign false`, whatever else the parameters
    /// say, and comes back as no alignment, the one field that moves but
    /// for the largest cadence, said as the largest `/K`.
    #[test]
    fn fill_that_ends_each_code_on_a_byte_is_said_as_no_alignment() {
        for coding in CODINGS {
            for flags in 0..8 {
                let params = Params::new(coding, 1728, Polarity::from_black_is_1(flags & 1 != 0))
                    .with_end_of_line(flags & 2 != 0)
                    .with_end_of_block(flags & 4 != 0)
                    .with_rows(3300)
                    .with_align(Align::EndOfLine);
                let parms = params.decode_parms();
                let unaligned = params.with_align(Align::Unaligned);
                assert_eq!(parms, unaligned.decode_parms(), "{params:?}");
                assert!(!parms.encoded_byte_align);
                let back = Params {
                    coding: comes_back(coding),
                    ..unaligned
                };
                assert_eq!(Params::from(parms), back, "{params:?}");
            }
        }
    }

    /// `from_k` at each sign and at the ends of `u32` and `i64`, and `k`
    /// giving back a `/K` of the same sign.
    #[test]
    fn from_k_names_the_coding_by_the_sign() {
        let u32_max = i64::from(u32::MAX);
        for (k, coding) in [
            (i64::MIN, Coding::Group4),
            (-1, Coding::Group4),
            (0, Coding::Group3),
            (1, Coding::Group3Mixed { k: 1 }),
            (u32_max, Coding::Group3Mixed { k: u32::MAX }),
            (u32_max + 1, Coding::Group3Mixed { k: u32::MAX }),
            (i64::MAX, Coding::Group3Mixed { k: u32::MAX }),
        ] {
            assert_eq!(Coding::from_k(k), coding, "/K {k}");
        }
        for (coding, k) in [
            (Coding::Group4, -1),
            (Coding::Group3, 0),
            (Coding::Group3Mixed { k: 0 }, 1),
            (Coding::Group3Mixed { k: 1 }, 1),
            (Coding::Group3Mixed { k: 7 }, 7),
            (Coding::Group3Mixed { k: u32::MAX }, i64::from(MOST_K)),
        ] {
            assert_eq!(coding.k(), k, "{coding:?}");
        }
        for coding in CODINGS {
            assert_eq!(Coding::from_k(coding.k()), comes_back(coding));
        }
    }

    /// A row's bytes are its columns over 8, rounded up, to the widest.
    #[test]
    fn a_row_is_its_columns_over_8_rounded_up() {
        for (columns, stride) in [(0, 0), (1, 1), (8, 1), (9, 2), (u32::MAX, 536_870_912)] {
            let params = Params::group4(columns, Polarity::WhiteIs1);
            assert_eq!(params.stride(), stride, "{columns}");
        }
    }

    /// `/BlackIs1` and the polarity, each way.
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
    }

    /// Every public type can be sent and shared between threads, and
    /// copied.
    #[test]
    fn every_type_is_send_sync_and_copy() {
        fn holds<T: Send + Sync + Copy>() {}
        holds::<Polarity>();
        holds::<Coding>();
        holds::<Align>();
        holds::<Params>();
        holds::<DecodeParms>();
    }
}
