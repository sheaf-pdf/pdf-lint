//! What content is read under: the call's
//! [`Budget`], the constants reading stops at
//! whatever it's given, and how inline images' DCT and CCITTFax data's ends
//! are found ([`CodedEnds`]), a mode of reading, not a limit.
//!
//! A reading spends the call's budget: what finding inline images' data's
//! ends decodes, or reads in vain past an end, one unit of work each
//! [`WORK_BYTES`] bytes; each object an
//! inline image's color space looks up, and each subfunction written in
//! place, a unit, as pdf-color counts it; marked content's ranges and
//! property lists kept, of memory; and what a splice's checks read, a unit
//! each [`WORK_BYTES`] bytes. One item
//! comes to at most the budget's
//! [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes): an inline
//! image's data, and a page's streams joined ([`Join`](crate::Join)).

use pdf_objects::limits::{Budget, BudgetExhausted, WORK_BYTES};

/// Operands before an operator: past them, reading stops
/// ([`ErrorKind::Operands`](crate::ErrorKind::Operands)). A number of ours
/// (kind 4, as [`pdf_objects::limits`] has the kinds): PDFium keeps the last
/// 16, and no operator of ISO 32000-2 takes more than six but `SCN` and
/// `scn`, which take a component for each of a DeviceN space's colorants,
/// to which PDF 2.0 sets no limit, and a pattern's name; and a stream may
/// hold runs of numbers no operator ends.
pub const OPERANDS: usize = 1 << 16;

/// How deep arrays and dictionaries nest, and marked content: past it,
/// reading stops ([`ErrorKind::Depth`](crate::ErrorKind::Depth)). A number
/// of ours (kind 4). PDFium reads arrays and dictionaries 64 levels deep,
/// the outermost at 0, and what's nested deeper as no object, which is an
/// error here too ([`tokens`](fn@crate::tokens)); an array inside an array,
/// outside any dictionary, opens none, so nests no deeper. What's open is
/// kept on the heap, however deep.
pub const DEPTH: usize = 512;

/// How many values reading one operand as an object may build
/// ([`Operand::object`](crate::Operand::object)): it, an array's elements,
/// a dictionary's keys and values, and theirs; past it, it reads as none.
/// What a value holds in memory grows with its count of values more than
/// with its bytes (an empty array is two bytes written, and tens in
/// memory), so this caps that. As pdf-objects' parser has it (kind 4), and,
/// as the parser's does a reading's bounds, apart from the budget the
/// operand was read with: one operand can come to some 8 GiB at the worst
/// whatever the budget. An inline image's color space written as an array
/// is read so, under [`SPACE_VALUES`] too.
pub const VALUES: usize = 1 << 25;

/// How many values an inline image's color space written as an array may
/// hold, as [`VALUES`] counts them: a number of ours (kind 4). They're
/// counted before the array is read into an object, nothing kept; past it,
/// the space counts as one that doesn't load, 3 components, and the image
/// is capped ([`InlineImage::capped`](crate::InlineImage::capped)). PDFium
/// opens no array in an array outside a dictionary, and the dictionaries
/// such a space holds are CalGray's, CalRGB's or Lab's, so one written
/// honestly holds a few dozen.
pub const SPACE_VALUES: usize = 4096;

/// How deep forms draw forms: PDFium's `kMaxFormLevel`, past which it
/// draws no further (kind 3). The readers that follow a form into the
/// forms it draws, pdf-fonts' and pdf-gfx's, stop there.
pub const FORM_DEPTH: usize = 40;

/// What one value of marked content's is charged to the call's memory, in
/// bytes: each range one, and each value reading a property list written
/// in the content built ([`MarkedNest`](crate::MarkedNest)). About what one
/// holds in memory, measured: 2^22 of them came to some 400 to 470 MB.
pub(crate) const MARKED_VALUE: usize = 112;

/// The constants reading stops at, as a value of the crate's own: the
/// public paths read under [`Caps::DEFAULT`], and the crate's tests and fuzz
/// body set them small to reach what's past them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Caps {
    /// [`OPERANDS`].
    pub(crate) operands: usize,
    /// [`DEPTH`].
    pub(crate) depth: usize,
    /// [`VALUES`].
    pub(crate) values: usize,
    /// [`SPACE_VALUES`].
    pub(crate) space_values: usize,
    /// How many bytes scanned are a unit of work:
    /// [`WORK_BYTES`], and 1 in the tests
    /// that count a reading's budget to the byte.
    pub(crate) scan_unit: u64,
}

impl Caps {
    /// The constants themselves.
    pub(crate) const DEFAULT: Caps = Caps {
        operands: OPERANDS,
        depth: DEPTH,
        values: VALUES,
        space_values: SPACE_VALUES,
        scan_unit: WORK_BYTES,
    };
}

/// How content is read: under what constants, and how inline images' DCT
/// and CCITTFax data's ends are found. What every reading of content in
/// the crate is given, beside the budget it spends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ReadAs {
    /// The constants.
    pub(crate) caps: Caps,
    /// How inline images' DCT and CCITTFax data's ends are found.
    pub(crate) ends: CodedEnds,
}

impl ReadAs {
    /// Under the constants themselves, coded data's ends found as `ends`
    /// says.
    pub(crate) const fn new(ends: CodedEnds) -> ReadAs {
        ReadAs {
            caps: Caps::DEFAULT,
            ends,
        }
    }
}

/// Bytes scanned rather than kept, charged to a budget's work, a unit each
/// [`WORK_BYTES`] bytes ([`Caps::scan_unit`]), as they add up: what's
/// scanned in all, never a unit more than that rounded up, however many
/// pieces it comes in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Scanned {
    /// The bytes scanned so far.
    bytes: u64,
    /// The bytes a unit of work is: never 0.
    unit: u64,
}

impl Scanned {
    /// None scanned yet, `unit` bytes a unit of work.
    pub(crate) fn new(unit: u64) -> Scanned {
        Scanned {
            bytes: 0,
            unit: unit.max(1),
        }
    }

    /// `bytes` more scanned, the units they round up to charged to
    /// `budget`; refused, as the budget refuses it, with nothing counted,
    /// where they're past what's left.
    pub(crate) fn charge(
        &mut self,
        budget: &mut Budget,
        bytes: u64,
    ) -> Result<(), BudgetExhausted> {
        let total = self.bytes.saturating_add(bytes);
        let units = total.div_ceil(self.unit) - self.bytes.div_ceil(self.unit);
        budget.charge_work(units)?;
        self.bytes = total;
        Ok(())
    }

    /// How many bytes more may be scanned under `budget`: its work left, and
    /// what's left of the last unit charged.
    pub(crate) fn room(&self, budget: &Budget) -> u64 {
        let paid = self.bytes.div_ceil(self.unit).saturating_mul(self.unit) - self.bytes;
        (budget.work_remaining().saturating_mul(self.unit)).saturating_add(paid)
    }

    /// The bytes scanned so far.
    #[cfg(test)]
    pub(crate) fn bytes(&self) -> u64 {
        self.bytes
    }
}

/// How an inline image's DCT and CCITTFax data's end is found, an option
/// of the reading ([`Tokens::coded_ends`](crate::Tokens::coded_ends)):
/// PDFium decodes the data to find it, every row, and ends it where its
/// decoder then stands. Flate's and LZW's ends are found by decoding them
/// always.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[non_exhaustive]
pub enum CodedEnds {
    /// Found in the data's bytes, standing in for PDFium's decoders: a
    /// JPEG's past its first end of image (FF D9) from its start, and fax
    /// data's, or a JPEG's with none, at the first `EI` with white-space
    /// before it and white-space, a delimiter or the end after it. The
    /// default, and, without the `image-ends` feature, the only way.
    #[default]
    StandIn,
    /// Found by decoding the data as PDFium does, DCT data on zune-jpeg
    /// and CCITTFax data on ccitt, what's decoded not kept
    /// ([`tokens`](fn@crate::tokens) says where each ends). Only with the
    /// `image-ends` feature.
    #[cfg(feature = "image-ends")]
    Decoded,
}

#[cfg(test)]
mod tests {
    use pdf_objects::limits::Bounds;

    use super::*;

    /// Bytes scanned in pieces are charged as their sum is, rounded up
    /// once; past the work left, refused, nothing counted.
    #[test]
    fn bytes_scanned_are_charged_as_they_add_up() {
        let mut budget = Bounds::DEFAULT.with_work(3).budget();
        let mut scanned = Scanned::new(WORK_BYTES);
        assert_eq!(scanned.room(&budget), 192);
        scanned.charge(&mut budget, 1).unwrap();
        assert_eq!((budget.work_used(), scanned.room(&budget)), (1, 191));
        scanned.charge(&mut budget, 63).unwrap();
        assert_eq!((budget.work_used(), scanned.room(&budget)), (1, 128));
        scanned.charge(&mut budget, 65).unwrap();
        assert_eq!((budget.work_used(), scanned.room(&budget)), (3, 63));
        assert!(scanned.charge(&mut budget, 64).is_err());
        assert_eq!((budget.work_used(), scanned.bytes()), (3, 129));
        scanned.charge(&mut budget, 63).unwrap();
        assert_eq!((budget.work_used(), scanned.room(&budget)), (3, 0));
    }
}
