//! TIFF 6.0 (sections 8, 10 and 11) and Class F (RFC 2306) parameters for
//! CCITT fax strips and tiles.
//!
//! [`TiffParams`] holds the TIFF tags that govern a CCITT strip or tile:
//!
//! - [`Compression`] (tag 259): [`ModifiedHuffman`](Compression::ModifiedHuffman)
//!   (2), [`Group3`](Compression::Group3) (3), and [`Group4`](Compression::Group4)
//!   (4).
//! - [`FillOrder`] (tag 266): [`MsbToLsb`](FillOrder::MsbToLsb) (1, the TIFF
//!   default) and [`LsbToMsb`](FillOrder::LsbToMsb) (2, common in Class F fax
//!   TIFFs), mapping directly to [`BitOrder`].
//! - [`T4Options`] (tag 292) for Compression 3 and [`T6Options`] (tag 293) for
//!   Compression 4. Bit 1 (uncompressed mode) is refused cleanly with
//!   [`Refused::Format`].
//! - [`Photometric`] (tag 262): in TIFF 6.0 sections 10 and 11, CCITT white
//!   runs always represent sample value `0` and black runs sample value `1`
//!   ([`Polarity::BlackIs1`]) regardless of `PhotometricInterpretation`;
//!   [`TiffParams`] preserves this rule by default and offers an explicit
//!   [`with_invert_black_is_zero`](TiffParams::with_invert_black_is_zero) opt-in
//!   when a caller wants `BlackIsZero` inverted to visual `1 = black` pixels
//!   during decode/encode.
//!
//! Pair [`TiffParams::to_params`] with [`Reading::Tiff`] (or call
//! [`TiffParams::to_decode`] for both at once) so Compression 2 strips follow
//! TIFF 6.0 section 10's strict framing (no EOL/RTC recognition and non-zero
//! row-end pad bits ignored).
//!
//! ```
//! use ccitt::tiff::{Compression, FillOrder, T4Options, TiffParams};
//! use ccitt::{decode, encode};
//!
//! // Two 8-pixel rows in TIFF Compression 3, 2D mixed with fill bits and
//! // FillOrder = 2 (LSB-first), white row then four black pixels in the middle.
//! let pixels = [0b0000_0000, 0b0011_1100];
//! let strip = TiffParams::new(Compression::Group3, 8)
//!     .with_rows(2)
//!     .with_t4_options(T4Options::TWO_DIMENSIONAL | T4Options::FILL_BITS)
//!     .with_fill_order(FillOrder::LsbToMsb);
//!
//! let (params, options) = strip.to_decode().unwrap();
//! let mut coded = Vec::new();
//! encode(&pixels, &params, &mut coded).unwrap();
//! // Exact bytewise bit-reversal of MSB-first [0x00, 0x01, 0xcc, 0x00, 0x01, 0x17, 0x70].
//! assert_eq!(coded, [0x00, 0x80, 0x33, 0x00, 0x80, 0xe8, 0x0e]);
//!
//! let decoded = decode(&coded, &params, &options).unwrap();
//! assert_eq!(decoded, pixels);
//! ```

use core::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign};

use crate::{Align, BitOrder, Coding, Options, Params, Polarity, Reading, Refused};

/// TIFF `Compression` tag (tag 259) values for CCITT fax strips and tiles
/// (TIFF 6.0, sections 10 and 11).
///
/// Exhaustive on purpose: TIFF 6.0 defines these three CCITT compressions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Compression {
    /// Compression 2: CCITT Group 3 1-Dimensional Modified Huffman run-length
    /// encoding (TIFF 6.0, section 10). Each row starts on a byte boundary;
    /// unused row-end pad bits are ignored; no EOL codes and no RTC are used.
    ModifiedHuffman = 2,
    /// Compression 3: CCITT T.4 bi-level encoding, Group 3 (TIFF 6.0,
    /// section 11; RFC 2306 Class F). Each row is preceded by an EOL code, and
    /// coding/fill flags come from [`T4Options`] (tag 292). Strips do not
    /// require an RTC pattern.
    Group3 = 3,
    /// Compression 4: CCITT T.6 bi-level encoding, Group 4 (TIFF 6.0,
    /// section 11). Governed by [`T6Options`] (tag 293); each strip ends with
    /// an end-of-facsimile block (EOFB).
    Group4 = 4,
}

impl Compression {
    /// The CCITT compression for a raw TIFF tag 259 value, or `None` if it is
    /// not 2, 3, or 4.
    #[must_use]
    pub const fn from_tag(value: u16) -> Option<Compression> {
        match value {
            2 => Some(Compression::ModifiedHuffman),
            3 => Some(Compression::Group3),
            4 => Some(Compression::Group4),
            _ => None,
        }
    }

    /// The raw TIFF tag 259 value (2, 3, or 4).
    #[must_use]
    pub const fn tag(self) -> u16 {
        self as u16
    }
}

/// TIFF `FillOrder` tag (tag 266): the logical order of bits within each
/// compressed byte (TIFF 6.0, section 8).
///
/// Exhaustive on purpose: TIFF 6.0 defines two values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum FillOrder {
    /// `FillOrder = 1`: high bit first ([`BitOrder::MsbFirst`]). The TIFF 6.0
    /// default when tag 266 is absent.
    #[default]
    MsbToLsb = 1,
    /// `FillOrder = 2`: low bit first ([`BitOrder::LsbFirst`]), matching fax
    /// modem wire order and common in Class F TIFFs (RFC 2306).
    LsbToMsb = 2,
}

impl FillOrder {
    /// The fill order for a raw TIFF tag 266 value, or `None` if it is not
    /// 1 or 2.
    #[must_use]
    pub const fn from_tag(value: u16) -> Option<FillOrder> {
        match value {
            1 => Some(FillOrder::MsbToLsb),
            2 => Some(FillOrder::LsbToMsb),
            _ => None,
        }
    }

    /// The raw TIFF tag 266 value (1 or 2).
    #[must_use]
    pub const fn tag(self) -> u16 {
        self as u16
    }

    /// The corresponding codec [`BitOrder`].
    #[must_use]
    pub const fn bit_order(self) -> BitOrder {
        match self {
            FillOrder::MsbToLsb => BitOrder::MsbFirst,
            FillOrder::LsbToMsb => BitOrder::LsbFirst,
        }
    }

    /// The TIFF `FillOrder` corresponding to `bit_order`.
    #[must_use]
    pub const fn from_bit_order(bit_order: BitOrder) -> FillOrder {
        match bit_order {
            BitOrder::MsbFirst => FillOrder::MsbToLsb,
            BitOrder::LsbFirst => FillOrder::LsbToMsb,
        }
    }
}

impl From<FillOrder> for BitOrder {
    fn from(order: FillOrder) -> BitOrder {
        order.bit_order()
    }
}

impl From<BitOrder> for FillOrder {
    fn from(order: BitOrder) -> FillOrder {
        FillOrder::from_bit_order(order)
    }
}

/// TIFF `T4Options` bitfield (tag 292, formerly `Group3Options`), governing
/// [`Compression::Group3`] (TIFF 6.0, section 11).
///
/// Preserves raw tag bits via [`T4Options::from_bits`] so callers can inspect
/// [`unknown_bits`](T4Options::unknown_bits); [`TiffParams::to_params`] refuses
/// [`T4Options::UNCOMPRESSED`] with [`Refused::Format`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct T4Options(u32);

impl T4Options {
    /// No flags set (`0`): 1-dimensional coding, no uncompressed mode,
    /// unaligned EOL codes. The TIFF 6.0 default when tag 292 is absent.
    pub const NONE: T4Options = T4Options(0);
    /// Bit 0 (`0x01`): 2-dimensional coding ([`Coding::Group3Mixed`]).
    pub const TWO_DIMENSIONAL: T4Options = T4Options(1 << 0);
    /// Bit 1 (`0x02`): uncompressed mode allowed. This crate does not decode
    /// or encode uncompressed mode, so [`TiffParams::to_params`] refuses this
    /// bit with [`Refused::Format`].
    pub const UNCOMPRESSED: T4Options = T4Options(1 << 1);
    /// Bit 2 (`0x04`): zero fill bits added before each EOL code so the EOL
    /// ends on a byte boundary ([`Align::EndOfLine`]).
    pub const FILL_BITS: T4Options = T4Options(1 << 2);

    /// Mask of the three bits defined by TIFF 6.0 section 11 (bits 0, 1, 2).
    const KNOWN_MASK: u32 = 0b111;

    /// Wraps a raw TIFF tag 292 value, preserving all bits.
    #[must_use]
    pub const fn from_bits(bits: u32) -> T4Options {
        T4Options(bits)
    }

    /// The raw 32-bit tag value.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every bit set in `other` is also set in `self`.
    #[must_use]
    pub const fn contains(self, other: T4Options) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Whether bit 0 ([`TWO_DIMENSIONAL`](T4Options::TWO_DIMENSIONAL)) is set.
    #[must_use]
    pub const fn is_two_dimensional(self) -> bool {
        self.contains(T4Options::TWO_DIMENSIONAL)
    }

    /// Whether bit 1 ([`UNCOMPRESSED`](T4Options::UNCOMPRESSED)) is set.
    #[must_use]
    pub const fn is_uncompressed(self) -> bool {
        self.contains(T4Options::UNCOMPRESSED)
    }

    /// Whether bit 2 ([`FILL_BITS`](T4Options::FILL_BITS)) is set.
    #[must_use]
    pub const fn has_fill_bits(self) -> bool {
        self.contains(T4Options::FILL_BITS)
    }

    /// Any reserved bits (bits 3..31) set in `self`, which TIFF 6.0 section 11
    /// defines as unused (`0`).
    #[must_use]
    pub const fn unknown_bits(self) -> u32 {
        self.0 & !T4Options::KNOWN_MASK
    }

    /// Returns `self` with bit 0 ([`TWO_DIMENSIONAL`](T4Options::TWO_DIMENSIONAL))
    /// set or cleared.
    #[must_use]
    pub const fn with_two_dimensional(self, two_dimensional: bool) -> T4Options {
        if two_dimensional {
            T4Options(self.0 | T4Options::TWO_DIMENSIONAL.0)
        } else {
            T4Options(self.0 & !T4Options::TWO_DIMENSIONAL.0)
        }
    }

    /// Returns `self` with bit 1 ([`UNCOMPRESSED`](T4Options::UNCOMPRESSED))
    /// set or cleared.
    #[must_use]
    pub const fn with_uncompressed(self, uncompressed: bool) -> T4Options {
        if uncompressed {
            T4Options(self.0 | T4Options::UNCOMPRESSED.0)
        } else {
            T4Options(self.0 & !T4Options::UNCOMPRESSED.0)
        }
    }

    /// Returns `self` with bit 2 ([`FILL_BITS`](T4Options::FILL_BITS)) set or
    /// cleared.
    #[must_use]
    pub const fn with_fill_bits(self, fill_bits: bool) -> T4Options {
        if fill_bits {
            T4Options(self.0 | T4Options::FILL_BITS.0)
        } else {
            T4Options(self.0 & !T4Options::FILL_BITS.0)
        }
    }
}

impl BitOr for T4Options {
    type Output = T4Options;

    fn bitor(self, rhs: T4Options) -> T4Options {
        T4Options(self.0 | rhs.0)
    }
}

impl BitOrAssign for T4Options {
    fn bitor_assign(&mut self, rhs: T4Options) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for T4Options {
    type Output = T4Options;

    fn bitand(self, rhs: T4Options) -> T4Options {
        T4Options(self.0 & rhs.0)
    }
}

impl BitAndAssign for T4Options {
    fn bitand_assign(&mut self, rhs: T4Options) {
        self.0 &= rhs.0;
    }
}

/// TIFF `T6Options` bitfield (tag 293, formerly `Group4Options`), governing
/// [`Compression::Group4`] (TIFF 6.0, section 11).
///
/// Preserves raw tag bits via [`T6Options::from_bits`] so callers can inspect
/// [`unknown_bits`](T6Options::unknown_bits); [`TiffParams::to_params`] refuses
/// [`T6Options::UNCOMPRESSED`] with [`Refused::Format`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct T6Options(u32);

impl T6Options {
    /// No flags set (`0`): standard T.6 coding without uncompressed mode. The
    /// TIFF 6.0 default when tag 293 is absent.
    pub const NONE: T6Options = T6Options(0);
    /// Bit 1 (`0x02`): uncompressed mode allowed. This crate does not decode
    /// or encode uncompressed mode, so [`TiffParams::to_params`] refuses this
    /// bit with [`Refused::Format`].
    pub const UNCOMPRESSED: T6Options = T6Options(1 << 1);

    /// Wraps a raw TIFF tag 293 value, preserving all bits.
    #[must_use]
    pub const fn from_bits(bits: u32) -> T6Options {
        T6Options(bits)
    }

    /// The raw 32-bit tag value.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every bit set in `other` is also set in `self`.
    #[must_use]
    pub const fn contains(self, other: T6Options) -> bool {
        (self.0 & other.0) == other.0
    }

    /// Whether bit 1 ([`UNCOMPRESSED`](T6Options::UNCOMPRESSED)) is set.
    #[must_use]
    pub const fn is_uncompressed(self) -> bool {
        self.contains(T6Options::UNCOMPRESSED)
    }

    /// Any reserved bits (bit 0 and bits 2..31) set in `self`, which TIFF 6.0
    /// section 11 defines as unused (`0`).
    #[must_use]
    pub const fn unknown_bits(self) -> u32 {
        self.0 & !T6Options::UNCOMPRESSED.0
    }

    /// Returns `self` with bit 1 ([`UNCOMPRESSED`](T6Options::UNCOMPRESSED))
    /// set or cleared.
    #[must_use]
    pub const fn with_uncompressed(self, uncompressed: bool) -> T6Options {
        if uncompressed {
            T6Options(self.0 | T6Options::UNCOMPRESSED.0)
        } else {
            T6Options(self.0 & !T6Options::UNCOMPRESSED.0)
        }
    }
}

impl BitOr for T6Options {
    type Output = T6Options;

    fn bitor(self, rhs: T6Options) -> T6Options {
        T6Options(self.0 | rhs.0)
    }
}

impl BitOrAssign for T6Options {
    fn bitor_assign(&mut self, rhs: T6Options) {
        self.0 |= rhs.0;
    }
}

impl BitAnd for T6Options {
    type Output = T6Options;

    fn bitand(self, rhs: T6Options) -> T6Options {
        T6Options(self.0 & rhs.0)
    }
}

impl BitAndAssign for T6Options {
    fn bitand_assign(&mut self, rhs: T6Options) {
        self.0 &= rhs.0;
    }
}

/// TIFF `PhotometricInterpretation` tag (tag 262) values for bi-level fax
/// images (TIFF 6.0, sections 8, 10 and 11).
///
/// **TIFF 6.0 guardrail:** in sections 10 and 11, CCITT "white" runs always
/// represent sample value `0` and "black" runs always represent sample value
/// `1` ([`Polarity::BlackIs1`]), regardless of `PhotometricInterpretation`.
/// [`BlackIsZero`](Photometric::BlackIsZero) reverses how those samples are
/// displayed (0 = visual black, 1 = visual white), not which sample value a
/// CCITT run codes to.
///
/// - Use [`Photometric::sample_polarity`] (the default in [`TiffParams`]) for
///   raw TIFF sample bits as stored in the strip.
/// - Use [`Photometric::visual_polarity`] (or
///   [`TiffParams::with_invert_black_is_zero(true)`](TiffParams::with_invert_black_is_zero))
///   only when you explicitly want packed rows normalized to visual `1 = black`
///   during decode/encode without a second inversion pass.
///
/// Exhaustive on purpose: bi-level fax TIFFs use these two values.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
#[repr(u16)]
pub enum Photometric {
    /// `PhotometricInterpretation = 0` (`WhiteIsZero`): sample `0` is visual
    /// white and sample `1` is visual black. Standard for fax TIFFs (RFC 2306).
    #[default]
    WhiteIsZero = 0,
    /// `PhotometricInterpretation = 1` (`BlackIsZero`): sample `0` is visual
    /// black and sample `1` is visual white. CCITT white runs still code
    /// sample `0` and black runs sample `1`.
    BlackIsZero = 1,
}

impl Photometric {
    /// The photometric interpretation for a raw TIFF tag 262 value, or `None`
    /// if it is not 0 (`WhiteIsZero`) or 1 (`BlackIsZero`).
    #[must_use]
    pub const fn from_tag(value: u16) -> Option<Photometric> {
        match value {
            0 => Some(Photometric::WhiteIsZero),
            1 => Some(Photometric::BlackIsZero),
            _ => None,
        }
    }

    /// The raw TIFF tag 262 value (0 or 1).
    #[must_use]
    pub const fn tag(self) -> u16 {
        self as u16
    }

    /// The codec polarity for raw TIFF sample bits: always
    /// [`Polarity::BlackIs1`] (CCITT white run -> `0`, black run -> `1`) under
    /// both `WhiteIsZero` and `BlackIsZero` (TIFF 6.0, sections 10 and 11).
    #[must_use]
    pub const fn sample_polarity(self) -> Polarity {
        let _ = self;
        Polarity::BlackIs1
    }

    /// The codec polarity that produces visual `1 = black` / `0 = white`
    /// packed rows directly: [`Polarity::BlackIs1`] for `WhiteIsZero`, and
    /// [`Polarity::WhiteIs1`] for `BlackIsZero` (folding the display inversion
    /// into the codec's polarity mask).
    #[must_use]
    pub const fn visual_polarity(self) -> Polarity {
        match self {
            Photometric::WhiteIsZero => Polarity::BlackIs1,
            Photometric::BlackIsZero => Polarity::WhiteIs1,
        }
    }
}

/// Parameters for a TIFF CCITT fax strip or tile, in TIFF 6.0 tag terms.
///
/// Made by [`TiffParams::new`] and adjusted with its `with_` methods (or its
/// public fields), then converted to codec [`Params`] via
/// [`TiffParams::to_params`] (or `TryFrom`) and decoding [`Options`] via
/// [`TiffParams::to_options`] / [`TiffParams::to_decode`].
///
/// `#[non_exhaustive]`, so that a field it gains breaks no caller.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct TiffParams {
    /// TIFF `Compression` tag (tag 259): 2, 3, or 4.
    pub compression: Compression,
    /// Strip or tile width in pixels (`ImageWidth` tag 256, or `TileWidth`
    /// tag 322).
    pub width: u32,
    /// Rows in this strip or tile (`RowsPerStrip` tag 278 clamped to remaining
    /// image height for the final strip, or `TileLength` tag 323). `None` if
    /// unknown.
    pub rows: Option<u32>,
    /// TIFF `FillOrder` tag (tag 266). Default: [`FillOrder::MsbToLsb`].
    pub fill_order: FillOrder,
    /// TIFF `T4Options` tag (tag 292), applied when `compression` is
    /// [`Compression::Group3`]. Default: [`T4Options::NONE`].
    pub t4_options: T4Options,
    /// TIFF `T6Options` tag (tag 293), applied when `compression` is
    /// [`Compression::Group4`]. Default: [`T6Options::NONE`].
    pub t6_options: T6Options,
    /// TIFF `PhotometricInterpretation` tag (tag 262). Default:
    /// [`Photometric::WhiteIsZero`].
    pub photometric: Photometric,
    /// Explicit opt-in to invert [`Photometric::BlackIsZero`] into visual
    /// `1 = black` rows ([`Photometric::visual_polarity`]) instead of raw TIFF
    /// sample bits ([`Photometric::sample_polarity`], always
    /// [`Polarity::BlackIs1`]). Default: `false`.
    pub invert_black_is_zero: bool,
    /// Encoder cadence `k` for 2D Group 3 ([`Compression::Group3`] with
    /// [`T4Options::TWO_DIMENSIONAL`]): a 1D row every `k` rows (T.4 4.2.1.1;
    /// `libtiff` uses 2 at <= 150 dpi and 4 above 150 dpi). Ignored when
    /// decoding; `0` is accepted by [`to_params`](TiffParams::to_params) and
    /// [`Decoder::new`](crate::Decoder::new) but refused by
    /// [`Encoder::new`](crate::Encoder::new) with
    /// [`Unencodable::Format`](crate::Unencodable::Format). Default: `2`.
    pub group3_2d_k: u32,
}

impl TiffParams {
    /// Strip or tile parameters for `compression` and `width` pixels with TIFF
    /// 6.0 defaults: unknown row count, [`FillOrder::MsbToLsb`],
    /// [`T4Options::NONE`], [`T6Options::NONE`], [`Photometric::WhiteIsZero`],
    /// `invert_black_is_zero: false`, and `group3_2d_k: 2`.
    #[must_use]
    pub const fn new(compression: Compression, width: u32) -> TiffParams {
        TiffParams {
            compression,
            width,
            rows: None,
            fill_order: FillOrder::MsbToLsb,
            t4_options: T4Options::NONE,
            t6_options: T6Options::NONE,
            photometric: Photometric::WhiteIsZero,
            invert_black_is_zero: false,
            group3_2d_k: 2,
        }
    }

    /// These parameters with `rows` rows stated for this strip or tile.
    #[must_use]
    pub const fn with_rows(mut self, rows: u32) -> TiffParams {
        self.rows = Some(rows);
        self
    }

    /// These parameters with `fill_order` (tag 266).
    #[must_use]
    pub const fn with_fill_order(mut self, fill_order: FillOrder) -> TiffParams {
        self.fill_order = fill_order;
        self
    }

    /// These parameters with `t4_options` (tag 292).
    #[must_use]
    pub const fn with_t4_options(mut self, t4_options: T4Options) -> TiffParams {
        self.t4_options = t4_options;
        self
    }

    /// These parameters with `t6_options` (tag 293).
    #[must_use]
    pub const fn with_t6_options(mut self, t6_options: T6Options) -> TiffParams {
        self.t6_options = t6_options;
        self
    }

    /// These parameters with `photometric` (tag 262).
    ///
    /// Note that by default (`invert_black_is_zero == false`), both
    /// [`Photometric::WhiteIsZero`] and [`Photometric::BlackIsZero`] resolve to
    /// [`Polarity::BlackIs1`] per TIFF 6.0 sections 10 and 11; call
    /// [`with_invert_black_is_zero(true)`](TiffParams::with_invert_black_is_zero)
    /// only to invert `BlackIsZero` into visual `1 = black` packed rows.
    #[must_use]
    pub const fn with_photometric(mut self, photometric: Photometric) -> TiffParams {
        self.photometric = photometric;
        self
    }

    /// Explicit opt-in to invert [`Photometric::BlackIsZero`] into visual
    /// `1 = black` packed rows during decode/encode.
    #[must_use]
    pub const fn with_invert_black_is_zero(mut self, invert: bool) -> TiffParams {
        self.invert_black_is_zero = invert;
        self
    }

    /// These parameters with 2D Group 3 encoder cadence `k`.
    #[must_use]
    pub const fn with_group3_2d_k(mut self, k: u32) -> TiffParams {
        self.group3_2d_k = k;
        self
    }

    /// The codec [`Polarity`] selected by `photometric` and
    /// `invert_black_is_zero`.
    #[must_use]
    pub const fn polarity(&self) -> Polarity {
        if self.invert_black_is_zero {
            self.photometric.visual_polarity()
        } else {
            self.photometric.sample_polarity()
        }
    }

    /// Converts these TIFF strip/tile tags to validated codec [`Params`].
    ///
    /// - [`Compression::ModifiedHuffman`]: `Coding::Group3`, `end_of_line: false`,
    ///   `Align::RowStart`, `end_of_block: false`.
    /// - [`Compression::Group3`]: `Coding::Group3` or
    ///   `Coding::Group3Mixed { k: self.group3_2d_k }`, `end_of_line: true`,
    ///   `Align::EndOfLine` if `T4Options::FILL_BITS` else `Align::Unaligned`,
    ///   `end_of_block: false` (so with `rows: Some(n)` a trailing Class F RTC
    ///   is cleanly tolerated, while with `rows: None` a trailing RTC ends the
    ///   decode with [`FaultKind::StrayEndOfBlock`](crate::FaultKind::StrayEndOfBlock);
    ///   callers decoding unstated-height Class F strips that promise an RTC
    ///   can set `.with_end_of_block(true)` on the returned [`Params`]).
    /// - [`Compression::Group4`]: `Coding::Group4`, `end_of_line: false`,
    ///   `Align::Unaligned`, `end_of_block: true`.
    ///
    /// # Errors
    ///
    /// - [`Refused::Columns`] if `self.width == 0`.
    /// - [`Refused::Format`] if uncompressed mode (bit 1) is set in
    ///   `t4_options` (under [`Compression::Group3`]) or `t6_options` (under
    ///   [`Compression::Group4`]).
    pub const fn to_params(&self) -> Result<Params, Refused> {
        if self.width == 0 {
            return Err(Refused::Columns);
        }
        let (coding, end_of_line, align, end_of_block) = match self.compression {
            Compression::ModifiedHuffman => (Coding::Group3, false, Align::RowStart, false),
            Compression::Group3 => {
                if self.t4_options.is_uncompressed() {
                    return Err(Refused::Format);
                }
                let coding = if self.t4_options.is_two_dimensional() {
                    Coding::Group3Mixed {
                        k: self.group3_2d_k,
                    }
                } else {
                    Coding::Group3
                };
                let align = if self.t4_options.has_fill_bits() {
                    Align::EndOfLine
                } else {
                    Align::Unaligned
                };
                (coding, true, align, false)
            }
            Compression::Group4 => {
                if self.t6_options.is_uncompressed() {
                    return Err(Refused::Format);
                }
                (Coding::Group4, false, Align::Unaligned, true)
            }
        };
        Ok(Params {
            coding,
            columns: self.width,
            rows: self.rows,
            polarity: self.polarity(),
            end_of_line,
            align,
            end_of_block,
            bit_order: self.fill_order.bit_order(),
        })
    }

    /// Default decoding [`Options`] for TIFF strips: [`Limits::DEFAULT`](crate::Limits::DEFAULT)
    /// under [`Reading::Tiff`].
    ///
    /// Callers who want Class F damaged-row recovery or custom limits can
    /// chain [`Options::with_damaged_rows`], [`Options::with_damaged_row_policy`],
    /// or [`Options::new`] with [`Reading::Tiff`].
    #[must_use]
    pub const fn to_options(&self) -> Options {
        let _ = self;
        Options::DEFAULT.with_reading(Reading::Tiff)
    }

    /// Convenience for `(self.to_params()?, self.to_options())`.
    ///
    /// # Errors
    ///
    /// Same as [`TiffParams::to_params`].
    pub const fn to_decode(&self) -> Result<(Params, Options), Refused> {
        match self.to_params() {
            Ok(params) => Ok((params, self.to_options())),
            Err(refused) => Err(refused),
        }
    }

    /// Converts canonical TIFF-compatible codec [`Params`] back into TIFF tag
    /// values (for example, from the [`Params`] returned by
    /// [`encode`](crate::encode) or [`Encoder::finish`](crate::Encoder::finish)).
    ///
    /// [`Polarity::BlackIs1`] maps to [`Photometric::WhiteIsZero`] with
    /// `invert_black_is_zero: false`; [`Polarity::WhiteIs1`] maps to
    /// [`Photometric::BlackIsZero`] with `invert_black_is_zero: true` so
    /// [`to_params`](TiffParams::to_params) reproduces `params` identically.
    ///
    /// # Errors
    ///
    /// - [`Refused::Columns`] if `params.columns == 0`.
    /// - [`Refused::Format`] if `params` is not one of the three canonical
    ///   TIFF 6.0 strip layouts (Compression 2: `Group3`, `!end_of_line`,
    ///   `Align::RowStart`, `!end_of_block`; Compression 3: `Group3` or
    ///   `Group3Mixed`, `end_of_line`, `Align::Unaligned` or
    ///   `Align::EndOfLine`, `!end_of_block`; Compression 4: `Group4`,
    ///   `!end_of_line`, `Align::Unaligned`, `end_of_block`).
    pub const fn from_params(params: &Params) -> Result<TiffParams, Refused> {
        if params.columns == 0 {
            return Err(Refused::Columns);
        }
        let (compression, t4_options, group3_2d_k) = match (
            params.coding,
            params.end_of_line,
            params.align,
            params.end_of_block,
        ) {
            (Coding::Group3, false, Align::RowStart, false) => {
                (Compression::ModifiedHuffman, T4Options::NONE, 2)
            }
            (Coding::Group3, true, Align::Unaligned, false) => {
                (Compression::Group3, T4Options::NONE, 2)
            }
            (Coding::Group3, true, Align::EndOfLine, false) => {
                (Compression::Group3, T4Options::FILL_BITS, 2)
            }
            (Coding::Group3Mixed { k }, true, Align::Unaligned, false) => {
                (Compression::Group3, T4Options::TWO_DIMENSIONAL, k)
            }
            (Coding::Group3Mixed { k }, true, Align::EndOfLine, false) => (
                Compression::Group3,
                T4Options::from_bits(
                    T4Options::TWO_DIMENSIONAL.bits() | T4Options::FILL_BITS.bits(),
                ),
                k,
            ),
            (Coding::Group4, false, Align::Unaligned, true) => {
                (Compression::Group4, T4Options::NONE, 2)
            }
            _ => return Err(Refused::Format),
        };
        let (photometric, invert_black_is_zero) = match params.polarity {
            Polarity::BlackIs1 => (Photometric::WhiteIsZero, false),
            Polarity::WhiteIs1 => (Photometric::BlackIsZero, true),
        };
        Ok(TiffParams {
            compression,
            width: params.columns,
            rows: params.rows,
            fill_order: FillOrder::from_bit_order(params.bit_order),
            t4_options,
            t6_options: T6Options::NONE,
            photometric,
            invert_black_is_zero,
            group3_2d_k,
        })
    }
}

impl TryFrom<TiffParams> for Params {
    type Error = Refused;

    /// Calls [`TiffParams::to_params`].
    fn try_from(tiff: TiffParams) -> Result<Params, Refused> {
        tiff.to_params()
    }
}

impl TryFrom<Params> for TiffParams {
    type Error = Refused;

    /// Calls [`TiffParams::from_params`].
    fn try_from(params: Params) -> Result<TiffParams, Refused> {
        TiffParams::from_params(&params)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tag_values_round_trip_and_reject_unknowns() {
        for (tag, comp) in [
            (2, Compression::ModifiedHuffman),
            (3, Compression::Group3),
            (4, Compression::Group4),
        ] {
            assert_eq!(Compression::from_tag(tag), Some(comp));
            assert_eq!(comp.tag(), tag);
        }
        for bad in [0, 1, 5, 32773, u16::MAX] {
            assert_eq!(Compression::from_tag(bad), None);
        }

        for (tag, order, bit_order) in [
            (1, FillOrder::MsbToLsb, BitOrder::MsbFirst),
            (2, FillOrder::LsbToMsb, BitOrder::LsbFirst),
        ] {
            assert_eq!(FillOrder::from_tag(tag), Some(order));
            assert_eq!(order.tag(), tag);
            assert_eq!(order.bit_order(), bit_order);
            assert_eq!(BitOrder::from(order), bit_order);
            assert_eq!(FillOrder::from_bit_order(bit_order), order);
            assert_eq!(FillOrder::from(bit_order), order);
        }
        assert_eq!(FillOrder::default(), FillOrder::MsbToLsb);
        for bad in [0, 3, u16::MAX] {
            assert_eq!(FillOrder::from_tag(bad), None);
        }

        for (tag, photo) in [(0, Photometric::WhiteIsZero), (1, Photometric::BlackIsZero)] {
            assert_eq!(Photometric::from_tag(tag), Some(photo));
            assert_eq!(photo.tag(), tag);
            // TIFF 6.0 guardrail: raw sample polarity is always BlackIs1.
            assert_eq!(photo.sample_polarity(), Polarity::BlackIs1);
        }
        assert_eq!(Photometric::default(), Photometric::WhiteIsZero);
        assert_eq!(
            Photometric::WhiteIsZero.visual_polarity(),
            Polarity::BlackIs1
        );
        assert_eq!(
            Photometric::BlackIsZero.visual_polarity(),
            Polarity::WhiteIs1
        );
        for bad in [2, 3, u16::MAX] {
            assert_eq!(Photometric::from_tag(bad), None);
        }
    }

    #[test]
    fn t4_and_t6_options_bit_operations_and_unknown_bits() {
        let mut t4 = T4Options::NONE;
        assert_eq!(t4.bits(), 0);
        assert!(!t4.is_two_dimensional());
        assert!(!t4.is_uncompressed());
        assert!(!t4.has_fill_bits());
        assert_eq!(t4.unknown_bits(), 0);

        t4 |= T4Options::TWO_DIMENSIONAL;
        t4 |= T4Options::FILL_BITS;
        assert_eq!(t4, T4Options::TWO_DIMENSIONAL | T4Options::FILL_BITS);
        assert_eq!(t4.bits(), 0b101);
        assert!(t4.is_two_dimensional());
        assert!(t4.has_fill_bits());
        assert!(!t4.is_uncompressed());
        assert_eq!(t4 & T4Options::FILL_BITS, T4Options::FILL_BITS);

        let mut masked = t4;
        masked &= T4Options::TWO_DIMENSIONAL;
        assert_eq!(masked, T4Options::TWO_DIMENSIONAL);

        let raw = T4Options::from_bits(0x8000_0007);
        assert!(raw.is_two_dimensional());
        assert!(raw.is_uncompressed());
        assert!(raw.has_fill_bits());
        assert_eq!(raw.unknown_bits(), 0x8000_0000);
        assert_eq!(
            raw.with_two_dimensional(false)
                .with_uncompressed(false)
                .with_fill_bits(false)
                .bits(),
            0x8000_0000
        );

        let mut t6 = T6Options::NONE;
        assert!(!t6.is_uncompressed());
        assert_eq!(t6.unknown_bits(), 0);
        t6 |= T6Options::UNCOMPRESSED;
        assert!(t6.is_uncompressed());
        assert_eq!(t6.bits(), 0b10);
        t6 &= T6Options::NONE;
        assert_eq!(t6, T6Options::NONE);
        let raw6 = T6Options::from_bits(0b111);
        assert!(raw6.is_uncompressed());
        assert_eq!(raw6.unknown_bits(), 0b101);
        assert_eq!(raw6.with_uncompressed(false).bits(), 0b101);
        assert_eq!(
            T6Options::NONE.with_uncompressed(true),
            T6Options::UNCOMPRESSED
        );
    }

    #[test]
    fn tiff_params_convert_all_compressions_and_refuse_invalid() {
        // Compression 2 (Modified Huffman).
        let mh = TiffParams::new(Compression::ModifiedHuffman, 1728)
            .with_rows(32)
            .with_fill_order(FillOrder::LsbToMsb);
        let (params, options) = mh.to_decode().unwrap();
        assert_eq!(options.reading, Reading::Tiff);
        assert_eq!(
            params,
            Params::new(Coding::Group3, 1728, Polarity::BlackIs1)
                .with_rows(32)
                .with_align(Align::RowStart)
                .with_end_of_block(false)
                .with_bit_order(BitOrder::LsbFirst)
        );
        assert_eq!(Params::try_from(mh), Ok(params));
        assert_eq!(TiffParams::from_params(&params), Ok(mh));
        assert_eq!(TiffParams::try_from(params), Ok(mh));

        // Compression 3: all 4 T4Options combinations (1D/2D x unaligned/fill).
        for two_d in [false, true] {
            for fill in [false, true] {
                let t4 = T4Options::NONE
                    .with_two_dimensional(two_d)
                    .with_fill_bits(fill);
                let g3 = TiffParams::new(Compression::Group3, 2550)
                    .with_rows(64)
                    .with_t4_options(t4)
                    .with_group3_2d_k(if two_d { 4 } else { 2 })
                    .with_fill_order(FillOrder::LsbToMsb);
                let params = g3.to_params().unwrap();
                assert_eq!(
                    params.coding,
                    if two_d {
                        Coding::Group3Mixed { k: 4 }
                    } else {
                        Coding::Group3
                    }
                );
                assert!(params.end_of_line);
                assert_eq!(
                    params.align,
                    if fill {
                        Align::EndOfLine
                    } else {
                        Align::Unaligned
                    }
                );
                assert!(!params.end_of_block);
                assert_eq!(params.bit_order, BitOrder::LsbFirst);
                assert_eq!(TiffParams::from_params(&params), Ok(g3));
            }
        }

        // Compression 4 (Group 4).
        let g4 = TiffParams::new(Compression::Group4, 2550)
            .with_rows(3300)
            .with_fill_order(FillOrder::MsbToLsb);
        let params = g4.to_params().unwrap();
        assert_eq!(
            params,
            Params::group4(2550, Polarity::BlackIs1).with_rows(3300)
        );
        assert_eq!(TiffParams::from_params(&params), Ok(g4));

        // Uncompressed mode bit 1 refused for Group 3 and Group 4, ignored for Compression 2.
        assert_eq!(
            TiffParams::new(Compression::Group3, 8)
                .with_t4_options(T4Options::UNCOMPRESSED)
                .to_params(),
            Err(Refused::Format)
        );
        assert_eq!(
            TiffParams::new(Compression::Group4, 8)
                .with_t6_options(T6Options::UNCOMPRESSED)
                .to_params(),
            Err(Refused::Format)
        );
        assert!(
            TiffParams::new(Compression::ModifiedHuffman, 8)
                .with_t4_options(T4Options::UNCOMPRESSED)
                .with_t6_options(T6Options::UNCOMPRESSED)
                .to_params()
                .is_ok()
        );

        // Zero width refused.
        assert_eq!(
            TiffParams::new(Compression::Group4, 0).to_params(),
            Err(Refused::Columns)
        );
        assert_eq!(
            TiffParams::from_params(&Params::group4(0, Polarity::BlackIs1)),
            Err(Refused::Columns)
        );

        // Non-TIFF `Params` layouts refused by `from_params`.
        for non_tiff in [
            Params::group4(8, Polarity::BlackIs1).with_end_of_block(false),
            Params::group4(8, Polarity::BlackIs1).with_end_of_line(true),
            Params::group4(8, Polarity::BlackIs1).with_align(Align::RowStart),
            Params::new(Coding::Group3, 8, Polarity::BlackIs1),
            Params::new(Coding::Group3, 8, Polarity::BlackIs1)
                .with_end_of_line(true)
                .with_end_of_block(true),
            Params::new(Coding::Group3, 8, Polarity::BlackIs1)
                .with_end_of_line(true)
                .with_align(Align::RowStart)
                .with_end_of_block(false),
            Params::new(Coding::Group3Mixed { k: 2 }, 8, Polarity::BlackIs1)
                .with_end_of_block(false),
        ] {
            assert_eq!(
                TiffParams::from_params(&non_tiff),
                Err(Refused::Format),
                "{non_tiff:?}"
            );
        }
    }

    #[test]
    fn photometric_guardrail_preserves_black_is_1_unless_explicitly_inverted() {
        let raw_black_is_zero =
            TiffParams::new(Compression::Group4, 16).with_photometric(Photometric::BlackIsZero);
        assert_eq!(raw_black_is_zero.polarity(), Polarity::BlackIs1);
        assert_eq!(
            raw_black_is_zero.to_params().unwrap().polarity,
            Polarity::BlackIs1
        );

        let inverted = raw_black_is_zero.with_invert_black_is_zero(true);
        assert_eq!(inverted.polarity(), Polarity::WhiteIs1);
        let params = inverted.to_params().unwrap();
        assert_eq!(params.polarity, Polarity::WhiteIs1);
        // Round-trips back to BlackIsZero + invert_black_is_zero: true.
        assert_eq!(TiffParams::from_params(&params), Ok(inverted));

        // WhiteIsZero with invert_black_is_zero: true still stays BlackIs1.
        let white_is_zero = TiffParams::new(Compression::Group4, 16)
            .with_photometric(Photometric::WhiteIsZero)
            .with_invert_black_is_zero(true);
        assert_eq!(white_is_zero.polarity(), Polarity::BlackIs1);
    }

    #[test]
    fn group3_2d_k_zero_and_rows_edge_cases() {
        let k0 = TiffParams::new(Compression::Group3, 16)
            .with_t4_options(T4Options::TWO_DIMENSIONAL)
            .with_group3_2d_k(0);
        let (params, options) = k0.to_decode().unwrap();
        assert_eq!(params.coding, Coding::Group3Mixed { k: 0 });
        assert_eq!(params.rows, None);
        assert_eq!(TiffParams::from_params(&params), Ok(k0));
        // Decoder accepts k == 0; Encoder refuses it with Unencodable::Format.
        assert!(crate::Decoder::new(&[], &params, &options).is_ok());
        assert_eq!(
            crate::Encoder::new(&params).err(),
            Some(crate::Unencodable::Format)
        );

        // `rows: None` and `rows: Some(0)` both round-trip losslessly.
        for rows in [None, Some(0)] {
            let p = Params {
                rows,
                ..Params::group4(16, Polarity::BlackIs1)
            };
            let tiff = TiffParams::from_params(&p).unwrap();
            assert_eq!(tiff.rows, rows);
            assert_eq!(tiff.to_params(), Ok(p));
        }
    }

    #[test]
    fn every_tiff_type_is_send_sync_and_copy() {
        fn holds<T: Send + Sync + Copy>() {}
        holds::<Compression>();
        holds::<FillOrder>();
        holds::<T4Options>();
        holds::<T6Options>();
        holds::<Photometric>();
        holds::<TiffParams>();
    }
}
