//! PDF `/CCITTFaxDecode` parameters (ISO 32000-2, 7.4.6, Table 11) and
//! PDFium's reading parameters (as of chromium/8152).
//!
//! [`DecodeParms`] holds the eight keys of ISO 32000-2 Table 11 as plain
//! integers and booleans, with `Default` giving the table's defaults:
//!
//! - [`Params::from`] and [`DecodeParms::to_params`] convert them to the
//!   codec's [`Params`] under ISO 32000-2's strict rules; [`DecodeParms::from_params`]
//!   and [`DecodeParms::from`] convert [`Params`] back to Table 11 keys.
//! - [`DecodeParms::damaged_rows`] settles `/DamagedRowsBeforeError` for
//!   [`Options::with_damaged_rows`](crate::Options::with_damaged_rows).
//! - [`DecodeParms::pdfium_params`] and [`DecodeParms::pdfium_inline_params`]
//!   settle `/K`, `/Columns`, and `/Rows` as PDFium's fax decoder does
//!   (bounded by [`PDFIUM_MAX_DIMENSION`]), paired with
//!   [`Reading::Pdfium`](crate::Reading::Pdfium).
//!
//! ```
//! use ccitt::pdf::{DecodeParms, coding_from_k};
//! use ccitt::{Align, Coding, Params, Polarity};
//!
//! // A Group 4 stream's `/DecodeParms`, read from its dictionary by the caller.
//! let parms = DecodeParms {
//!     k: -1,
//!     columns: 2550,
//!     rows: 3300,
//!     black_is_1: true,
//!     ..DecodeParms::default()
//! };
//!
//! // What must travel with the coded bytes, in this crate's terms.
//! let params = Params::from(parms);
//! assert_eq!(params.coding, Coding::Group4);
//! assert_eq!(params.polarity, Polarity::BlackIs1);
//! assert_eq!((params.columns, params.rows), (2550, Some(3300)));
//! assert!(params.end_of_block);
//!
//! // Each row of pixels is a whole number of bytes: 2,550 pixels in 319.
//! assert_eq!(params.stride(), 319);
//!
//! // And back, as a PDF writes them.
//! assert_eq!(DecodeParms::from_params(&params), parms);
//!
//! // As PDFium reads them for an image 2,550 by 3,300: here the same.
//! assert_eq!(parms.pdfium_params(2550, 3300), Ok(params));
//!
//! // Group 3, one-dimensional, no end-of-line codes, each row starting on a byte.
//! let fax = Params::new(coding_from_k(0), 1728, Polarity::WhiteIs1).with_align(Align::RowStart);
//! let written = DecodeParms::from_params(&fax);
//! assert_eq!((written.k, written.end_of_line, written.encoded_byte_align), (0, false, true));
//! ```

use crate::{Align, BitOrder, Coding, Params, Polarity, Refused};

/// The most columns and the most rows PDFium's fax decoder takes, as of
/// chromium/8152. [`DecodeParms::pdfium_params`] and
/// [`DecodeParms::pdfium_inline_params`] hold its rule for the decoder PDFium
/// makes: its columns are an image's `/Columns`, or the image's width where
/// that is 0, and its rows the image's `/Rows`, or the image's height where
/// that is 0, absent or past this; where either is past this, it's refused
/// ([`Refused::Pdfium`]), as PDFium draws nothing of the image, nor does
/// Chrome, which is built on it. So an image wider or taller than this whose
/// `/Columns` and `/Rows` are its own size, as [`DecodeParms::from_params`]
/// gives them for what was encoded, draws nothing there. The encoder takes
/// any `u32` width and height and doesn't refuse past it; whoever writes such
/// an image for a PDF has this to test against. Under
/// [`Reading::Pdfium`](crate::Reading::Pdfium) a decoder takes no more columns
/// than this, and any count of rows: PDFium asks its decoder for an image's
/// own height of rows, whatever `/Rows` says.
pub const PDFIUM_MAX_DIMENSION: u32 = 65_535;

/// The coding a PDF's `/K` names, by its sign alone:
/// [`Coding::Group4`] below 0, [`Coding::Group3`] at 0, and above 0
/// [`Coding::Group3Mixed`] with `/K` as its `k`, a `/K` past `u32::MAX` kept
/// as `u32::MAX`. That's the strict reading's: PDFium holds `/K` in 32 bits
/// first ([`DecodeParms::pdfium_params`]).
#[must_use]
pub const fn coding_from_k(k: i64) -> Coding {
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

/// What a PDF's `/K` is to say of `coding`: -1 for [`Coding::Group4`], 0 for
/// [`Coding::Group3`], and for [`Coding::Group3Mixed`] its `k`, or 1 for a `k`
/// of 0 and 2,147,483,647 for one past it, so that the sign names the coding
/// and [`coding_from_k`] gives it back. A `k` of 0 is a value the type allows
/// and no cadence to code rows by: 1, the least `/K` that names the coding,
/// stands for it.
///
/// A `/K` is kept within a signed 32-bit integer, which a PDF processor may
/// hold its integers in and usually does (ISO 32000-2, 7.3.3 and Annex C):
/// PDFium reads a `/K` of 2,147,483,648 to 4,294,967,295 as below 0, and so
/// the data as Group 4 (as of chromium/8152). Nothing is lost by it: a reader
/// takes the coding from the sign of `/K` and the rows' coding from their tag
/// bits, never the cadence.
#[must_use]
pub const fn coding_k(coding: Coding) -> i64 {
    match coding {
        Coding::Group4 => -1,
        Coding::Group3 => 0,
        Coding::Group3Mixed { k: 0 } => 1,
        Coding::Group3Mixed { k } if k > i32::MAX as u32 => i32::MAX as i64,
        Coding::Group3Mixed { k } => k as i64,
    }
}

/// A PDF's `/CCITTFaxDecode` parameters: the eight keys of ISO 32000-2's
/// Table 11 by their names, each a plain value, and [`Default`] the
/// table's defaults (7.4.6).
///
/// Seven describe the coded data and make a [`Params`]
/// ([`DecodeParms::to_params`], [`Params::from`]). The eighth,
/// `/DamagedRowsBeforeError`, is how many damaged rows a reader tolerates,
/// which isn't of the data, so a [`Params`] doesn't keep it.
///
/// Exhaustive on purpose: the table's keys, each public, so one is made
/// by a literal, `DecodeParms { k: -1, columns: 2550, ..DecodeParms::default() }`.
/// Reading the dictionary is the caller's: a key absent, a reference to
/// follow or a value of another type is settled before one is made, and
/// for PDFium's reading as PDFium settles it, which
/// [`DecodeParms::pdfium_params`] says. The four integers are `i64`, so that
/// one goes in as it was read, whatever its sign and size, with no cast:
/// [`DecodeParms::to_params`] settles a width or a row count that is out of
/// range, the same for every caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct DecodeParms {
    /// `/K`, the coding by its sign: below 0 Group 4, 0 Group 3
    /// one-dimensional, above 0 Group 3 two-dimensional
    /// ([`coding_from_k`]). Default 0.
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
    /// The coded data `self` describes under ISO 32000-2's strict rules: the
    /// coding by `/K`'s sign ([`coding_from_k`]), `/Rows` 0 as not known,
    /// `/EncodedByteAlign` as [`Align::RowStart`], and `/BlackIs1` as a
    /// [`Polarity`]. `/DamagedRowsBeforeError` isn't of the data and isn't
    /// kept.
    ///
    /// A `/Columns` or `/Rows` outside a `u32` is settled here: one below
    /// 0 is read as 0, so a row of no pixels and rows not known, and one
    /// past `u32::MAX` is kept as `u32::MAX`, as [`coding_from_k`] keeps
    /// `/K`.
    #[must_use]
    pub const fn to_params(&self) -> Params {
        Params {
            coding: coding_from_k(self.k),
            columns: within_u32(self.columns),
            rows: match within_u32(self.rows) {
                0 => None,
                rows => Some(rows),
            },
            polarity: Polarity::from_black_is_1(self.black_is_1),
            end_of_line: self.end_of_line,
            align: if self.encoded_byte_align {
                Align::RowStart
            } else {
                Align::Unaligned
            },
            end_of_block: self.end_of_block,
            bit_order: BitOrder::MsbFirst,
        }
    }

    /// `params` as a PDF's `/DecodeParms` says them: rows not known as `/Rows`
    /// 0, and `/DamagedRowsBeforeError` 0, as what a reader tolerates isn't
    /// of the data.
    ///
    /// [`DecodeParms::to_params`] gives `params` back except in five cases:
    /// rows stated as `Some(0)`, which come back not known, as `/Rows` 0 says
    /// that; a [`Coding::Group3Mixed`] `k` of 0, which comes back as 1, as
    /// `/K` is above 0 to name that coding ([`coding_k`]); a `k` past
    /// 2,147,483,647, which comes back as that, as `/K` is kept within a
    /// signed 32-bit integer and a decoder never reads the cadence;
    /// [`Align::EndOfLine`], which is `/EncodedByteAlign false` and comes back
    /// as [`Align::Unaligned`], as fill needs no flag and a decoder reads the
    /// two alike; and [`BitOrder::LsbFirst`], which comes back as
    /// [`BitOrder::MsbFirst`], as PDF `/CCITTFaxDecode` has no bit-order key
    /// and is always MSB-first.
    #[must_use]
    pub const fn from_params(params: &Params) -> DecodeParms {
        DecodeParms {
            k: coding_k(params.coding),
            end_of_line: params.end_of_line,
            encoded_byte_align: matches!(params.align, Align::RowStart),
            columns: params.columns as i64,
            rows: match params.rows {
                Some(rows) => rows as i64,
                None => 0,
            },
            end_of_block: params.end_of_block,
            black_is_1: params.polarity.black_is_1(),
            damaged_rows_before_error: 0,
        }
    }

    /// `/DamagedRowsBeforeError` as a decoder's options take it
    /// ([`Options::with_damaged_rows`](crate::Options::with_damaged_rows)):
    /// one below 0 is read as 0, none tolerated, and one past `u32::MAX` is
    /// kept as `u32::MAX`, as [`DecodeParms::to_params`] settles `/Columns`
    /// and `/Rows`.
    #[must_use]
    pub const fn damaged_rows(&self) -> u32 {
        within_u32(self.damaged_rows_before_error)
    }

    /// The parameters PDFium draws an image `width` by `height` under, from
    /// its `/DecodeParms` as read, as of chromium/8152: what
    /// [`Reading::Pdfium`](crate::Reading::Pdfium) is given to draw the image
    /// as a viewer built on PDFium does. [`Params::from`] and
    /// [`coding_from_k`] stay the strict reading's.
    ///
    /// PDFium holds each of `/K`, `/Columns` and `/Rows` in a signed 32-bit
    /// integer: one of 2,147,483,648 to 4,294,967,295 is below 0 there, and
    /// one past 32 bits either way is 0. Then the coding is `/K`'s sign
    /// ([`Coding::Group3Mixed`]'s `k` the value, which no reader reads); the
    /// columns are `/Columns`, or `width` where that's 0; `/BlackIs1`,
    /// `/EndOfLine`, `/EncodedByteAlign` and `/EndOfBlock` are as given, the
    /// last never read; and `/DamagedRowsBeforeError` isn't taken.
    ///
    /// **What is read into [`DecodeParms`] is the caller's**, who holds what
    /// the dictionary wrote, and to draw as PDFium does it's read as PDFium
    /// reads it: every one of these keys as an integer. An integer written
    /// with no sign goes in as it is, and the 32-bit rule above is of that
    /// one. One written with a plus sign that is past 2,147,483,647 is 0 to
    /// PDFium, not below 0, so 0 goes in for it. A real is its integer part,
    /// toward 0: `/K -0.5` is 0, the one-dimensional coding. And a flag is true
    /// where it's `true`, or a number that isn't 0 read so: `/BlackIs1 1` is
    /// true, and `/BlackIs1 0.5` false.
    ///
    /// **The rows are the image's height**, whatever `/Rows` says: PDFium
    /// asks its decoder for that many to draw the image, so one taller than
    /// its `/Rows` is drawn to its last row, and one shorter no further than
    /// its height. The count its decoder is made with is another, `/Rows`,
    /// or `height` where that's 0 or past [`PDFIUM_MAX_DIMENSION`]: it's what
    /// is refused here where it's out of range, and what the end of an
    /// inline image's data is found with
    /// ([`DecodeParms::pdfium_inline_params`]).
    ///
    /// What's around the decoder stays the caller's: PDFium makes no image
    /// where the decoder's rows are fewer bytes than the image's, nor of no
    /// data. Rows wider than the image are cut to it, rows narrower are
    /// white past their end, and rows that never came are sample 0.
    ///
    /// # Errors
    ///
    /// [`Refused::Pdfium`] where the columns, or the rows the decoder is
    /// made with, are below 1 or past [`PDFIUM_MAX_DIMENSION`]: PDFium makes
    /// no decoder of them, and draws nothing of the image.
    ///
    /// ```
    /// use ccitt::pdf::DecodeParms;
    /// use ccitt::{Coding, Refused};
    ///
    /// // /K 2147483648 is below 0 in 32 bits; /Columns left out is 1728; /Rows
    /// // left out is the image's height.
    /// let parms = DecodeParms { k: 1 << 31, ..DecodeParms::default() };
    /// let params = parms.pdfium_params(1728, 40).unwrap();
    /// assert_eq!(params.coding, Coding::Group4);
    /// assert_eq!((params.columns, params.rows), (1728, Some(40)));
    ///
    /// // An image of 40 rows whose /Rows says 30 is drawn from 40 rows; as an
    /// // inline image, its data's end is found 30 rows in.
    /// let short = DecodeParms { rows: 30, ..parms };
    /// assert_eq!(short.pdfium_params(1728, 40).unwrap().rows, Some(40));
    /// assert_eq!(short.pdfium_inline_params(1728, 40).unwrap().rows, Some(30));
    ///
    /// // /Columns 70000 is past what PDFium decodes.
    /// let wide = DecodeParms { columns: 70_000, ..DecodeParms::default() };
    /// assert_eq!(wide.pdfium_params(70_000, 40), Err(Refused::Pdfium));
    /// ```
    pub const fn pdfium_params(&self, width: u32, height: u32) -> Result<Params, Refused> {
        match self.pdfium_inline_params(width, height) {
            Ok(params) => Ok(params.with_rows(height)),
            Err(refused) => Err(refused),
        }
    }

    /// The parameters PDFium reads an inline image's data under to find
    /// where it ends, as of chromium/8152: [`DecodeParms::pdfium_params`]'s,
    /// refused where those are, but for the rows, which are those PDFium's
    /// decoder is made with: `/Rows` as 32 bits hold it, or `height` where
    /// that's 0 or past [`PDFIUM_MAX_DIMENSION`].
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
    /// drawn under [`DecodeParms::pdfium_params`].
    ///
    /// # Errors
    ///
    /// [`Refused::Pdfium`], as [`DecodeParms::pdfium_params`].
    pub const fn pdfium_inline_params(&self, width: u32, height: u32) -> Result<Params, Refused> {
        let most = PDFIUM_MAX_DIMENSION as i64;
        let k = in_32_bits(self.k);
        let columns = match in_32_bits(self.columns) {
            0 => width as i64,
            columns => columns,
        };
        let rows = match in_32_bits(self.rows) {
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
            polarity: Polarity::from_black_is_1(self.black_is_1),
            end_of_line: self.end_of_line,
            align: if self.encoded_byte_align {
                Align::RowStart
            } else {
                Align::Unaligned
            },
            end_of_block: self.end_of_block,
            bit_order: BitOrder::MsbFirst,
        })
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
    /// Calls [`DecodeParms::to_params`].
    fn from(parms: DecodeParms) -> Params {
        parms.to_params()
    }
}

impl From<Params> for DecodeParms {
    /// Calls [`DecodeParms::from_params`].
    fn from(params: Params) -> DecodeParms {
        DecodeParms::from_params(&params)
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
    use super::{DecodeParms, coding_from_k, coding_k};
    use crate::{Align, BitOrder, Coding, Params, Polarity};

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
        assert_eq!(parms.to_params(), params);
        assert_eq!(DecodeParms::from_params(&params), parms);
        assert_eq!(DecodeParms::from(params), parms);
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
    /// but for its named cases: the four here, and fill that ends each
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
                            bit_order: BitOrder::MsbFirst,
                        };
                        let parms = DecodeParms::from_params(&params);
                        assert_eq!(parms, DecodeParms::from(params));
                        assert_eq!(parms.k, coding_k(params.coding));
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
        // The four that don't come back as they were (plus Align::EndOfLine below).
        let stated_none = Params::group4(8, Polarity::WhiteIs1).with_rows(0);
        assert_eq!(DecodeParms::from_params(&stated_none).rows, 0);
        assert_eq!(
            Params::from(DecodeParms::from_params(&stated_none)).rows,
            None
        );
        let all_alone = Params::new(Coding::Group3Mixed { k: 0 }, 8, Polarity::WhiteIs1);
        assert_eq!(DecodeParms::from_params(&all_alone).k, 1);
        let back = Params::from(DecodeParms::from_params(&all_alone));
        assert_eq!(back.coding, Coding::Group3Mixed { k: 1 });
        let first_alone = Params::new(Coding::Group3Mixed { k: u32::MAX }, 8, Polarity::WhiteIs1);
        assert_eq!(DecodeParms::from_params(&first_alone).k, 2_147_483_647);
        let back = Params::from(DecodeParms::from_params(&first_alone));
        assert_eq!(back.coding, Coding::Group3Mixed { k: MOST_K });
        let lsb = Params::group4(8, Polarity::WhiteIs1).with_bit_order(BitOrder::LsbFirst);
        let back = Params::from(DecodeParms::from_params(&lsb));
        assert_eq!(back.bit_order, BitOrder::MsbFirst);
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
            assert_eq!(coding_k(coding), said, "k {k}");
            let params = Params::new(coding, 1728, Polarity::BlackIs1).with_end_of_line(true);
            let parms = DecodeParms::from_params(&params);
            assert_eq!(parms.k, said, "k {k}");
            assert!(i32::try_from(parms.k).is_ok_and(|k| k > 0), "k {k}");
            let back = Coding::Group3Mixed { k: k.min(MOST_K) };
            assert_eq!(comes_back(coding), back, "k {k}");
            assert_eq!(coding_from_k(parms.k), back, "k {k}");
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
                let parms = DecodeParms::from_params(&params);
                let unaligned = params.with_align(Align::Unaligned);
                assert_eq!(parms, DecodeParms::from_params(&unaligned), "{params:?}");
                assert!(!parms.encoded_byte_align);
                let back = Params {
                    coding: comes_back(coding),
                    ..unaligned
                };
                assert_eq!(Params::from(parms), back, "{params:?}");
            }
        }
    }

    /// `coding_from_k` at each sign and at the ends of `u32` and `i64`, and
    /// `coding_k` giving back a `/K` of the same sign.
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
            assert_eq!(coding_from_k(k), coding, "/K {k}");
        }
        for (coding, k) in [
            (Coding::Group4, -1),
            (Coding::Group3, 0),
            (Coding::Group3Mixed { k: 0 }, 1),
            (Coding::Group3Mixed { k: 1 }, 1),
            (Coding::Group3Mixed { k: 7 }, 7),
            (Coding::Group3Mixed { k: u32::MAX }, i64::from(MOST_K)),
        ] {
            assert_eq!(coding_k(coding), k, "{coding:?}");
        }
        for coding in CODINGS {
            assert_eq!(coding_from_k(coding_k(coding)), comes_back(coding));
        }
    }

    /// `DecodeParms` can be sent and shared between threads, and copied.
    #[test]
    fn decode_parms_is_send_sync_and_copy() {
        fn holds<T: Send + Sync + Copy>() {}
        holds::<DecodeParms>();
    }
}
