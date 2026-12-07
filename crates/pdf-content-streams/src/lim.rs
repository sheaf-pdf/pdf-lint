//! What the tests and the fuzz body read content under, set small to reach
//! what's past a cap: the crate's constants ([`Caps`]), the call's bounds,
//! and how coded data's ends are found, as one value, and the crate's
//! readings under it, each given a fresh budget from its bounds, as a call
//! is. Compiled only for tests and under cargo-fuzz's `--cfg fuzzing`.

use std::borrow::Cow;

use pdf_objects::Object;
use pdf_objects::limits::{Bounds, Budget, WORK_BYTES};

use crate::limits::{Caps, CodedEnds, MARKED_VALUE, ReadAs};
use crate::{
    Balance, Concat, Error, Kept, Marked, NameSet, Operations, Properties, ResCx, Rewrite,
    SpanAcross, SpliceError, Spliced, Tokens,
};

/// The constants a reading stops at, the bounds its budget is made from,
/// and how it finds coded data's ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Lim {
    /// [`OPERANDS`](crate::OPERANDS).
    pub(crate) operands: usize,
    /// [`DEPTH`](crate::DEPTH).
    pub(crate) depth: usize,
    /// [`VALUES`](crate::VALUES).
    pub(crate) values: usize,
    /// [`SPACE_VALUES`](crate::SPACE_VALUES).
    pub(crate) space_values: usize,
    /// The bounds' `stream_bytes`: an inline image's data, and a page's
    /// streams joined.
    pub(crate) stream_bytes: usize,
    /// The bounds' memory: marked content's, [`MARKED_VALUE`] a value.
    pub(crate) memory: usize,
    /// The bounds' work: images' ends found, a unit each `scan_unit`
    /// bytes, color spaces looked up, and a splice's checks.
    pub(crate) work: u64,
    /// How many bytes scanned are a unit of work: [`WORK_BYTES`], or 1 to
    /// count to the byte.
    pub(crate) scan_unit: u64,
    /// How coded data's ends are found.
    pub(crate) coded_ends: CodedEnds,
}

impl Lim {
    /// The constants and the bounds as a call has them.
    pub(crate) const DEFAULT: Lim = Lim {
        operands: Caps::DEFAULT.operands,
        depth: Caps::DEFAULT.depth,
        values: Caps::DEFAULT.values,
        space_values: Caps::DEFAULT.space_values,
        stream_bytes: Bounds::DEFAULT.stream_bytes,
        memory: Bounds::DEFAULT.memory,
        work: Bounds::DEFAULT.work,
        scan_unit: WORK_BYTES,
        coded_ends: CodedEnds::StandIn,
    };

    /// Room for `values` of marked content's, and no more.
    pub(crate) const fn marked(values: usize) -> usize {
        values.saturating_mul(MARKED_VALUE)
    }

    /// Its constants.
    pub(crate) const fn caps(&self) -> Caps {
        Caps {
            operands: self.operands,
            depth: self.depth,
            values: self.values,
            space_values: self.space_values,
            scan_unit: self.scan_unit,
        }
    }

    /// Its constants and how it finds coded data's ends.
    pub(crate) const fn how(&self) -> ReadAs {
        ReadAs {
            caps: self.caps(),
            ends: self.coded_ends,
        }
    }

    /// Its bounds.
    pub(crate) const fn bounds(&self) -> Bounds {
        Bounds::DEFAULT
            .with_stream_bytes(self.stream_bytes)
            .with_memory(self.memory)
            .with_work(self.work)
    }

    /// A fresh budget under its bounds.
    pub(crate) const fn budget(&self) -> Budget {
        Budget::from_bounds(&self.bounds())
    }
}

/// [`tokens`](fn@crate::tokens) under `lim`.
pub(crate) fn tokens<'a, 'r>(s: &'a [u8], res: &'r ResCx, lim: &Lim) -> Tokens<'a, 'r> {
    (crate::tokens(s, res, lim.budget()).caps(lim.caps())).coded_ends(lim.coded_ends)
}

/// [`operations`](fn@crate::operations) under `lim`.
pub(crate) fn operations<'a, 'r>(s: &'a [u8], res: &'r ResCx, lim: &Lim) -> Operations<'a, 'r> {
    Operations::new(tokens(s, res, lim))
}

/// [`balance`](fn@crate::balance) under `lim`.
pub(crate) fn balance(content: &Concat, res: &ResCx, lim: &Lim) -> Result<Balance, Error> {
    crate::balance::balance_as(content, res, lim.how(), &mut lim.budget())
}

/// [`marked`](fn@crate::marked) under `lim`.
pub(crate) fn marked<'p>(
    content: &Concat,
    props: &'p Properties,
    res: &ResCx,
    lim: &Lim,
) -> Result<Vec<Marked<'p>>, Error> {
    crate::marked::marked_as(content, props, res, lim.how(), &mut lim.budget())
}

/// [`names_used`](crate::names_used) under `lim`.
pub(crate) fn names_used(
    content: &Concat,
    res: &ResCx,
    lim: &Lim,
    except: &[SpanAcross],
) -> Result<NameSet, Error> {
    crate::names::names_used_as(content, res, lim.how(), &mut lim.budget(), except)
}

/// [`kept`](crate::kept) under `lim`.
pub(crate) fn kept(
    content: &Concat,
    res: &ResCx,
    lim: &Lim,
    drop: &[SpanAcross],
) -> Result<Kept, Error> {
    crate::names::kept_as(content, res, lim.how(), &mut lim.budget(), drop)
}

/// [`splice`](fn@crate::splice) under `lim`.
pub(crate) fn splice<'a>(
    content: &'a Concat,
    res: &ResCx,
    lim: &Lim,
    drop: &[SpanAcross],
) -> Result<Vec<Cow<'a, [u8]>>, SpliceError> {
    crate::splice::splice_as(content, res, lim.how(), &mut lim.budget(), drop)
}

/// [`splice_each`](crate::splice_each) under `lim`.
pub(crate) fn splice_each(
    content: &Concat,
    res: &ResCx,
    lim: &Lim,
    groups: &[Vec<SpanAcross>],
) -> Result<Spliced, SpliceError> {
    each(content, res, lim, groups, &mut 0)
}

/// [`splice_each`](crate::splice_each) under `lim`, what its checks read
/// added to `spent`.
pub(crate) fn each(
    content: &Concat,
    res: &ResCx,
    lim: &Lim,
    groups: &[Vec<SpanAcross>],
    spent: &mut u64,
) -> Result<Spliced, SpliceError> {
    crate::splice::each(content, res, lim.how(), &mut lim.budget(), groups, spent)
}

/// [`without_keys`](crate::without_keys) under `lim`.
pub(crate) fn without_keys(
    content: &Concat,
    res: &ResCx,
    lim: &Lim,
    span: SpanAcross,
    keys: &[&[u8]],
) -> Result<Option<Rewrite>, SpliceError> {
    crate::splice::without_keys_as(content, res, lim.how(), &mut lim.budget(), span, keys)
}

/// [`object`](crate::object) under `lim`'s constants.
pub(crate) fn object(operand: &[u8], lim: &Lim) -> Option<Object> {
    crate::operand::object_under(operand, lim.caps())
}

/// [`Concat`]'s and [`Spliced`]'s readings under a [`Lim`].
pub(crate) trait Under<'s> {
    /// The joined bytes' tokens under `lim`.
    fn tokens_under<'r>(&'s self, res: &'r ResCx, lim: &Lim) -> Tokens<'s, 'r>;

    /// The joined bytes' operations under `lim`.
    fn operations_under<'r>(&'s self, res: &'r ResCx, lim: &Lim) -> Operations<'s, 'r> {
        Operations::new(self.tokens_under(res, lim))
    }
}

impl<'s> Under<'s> for Concat<'_> {
    fn tokens_under<'r>(&'s self, res: &'r ResCx, lim: &Lim) -> Tokens<'s, 'r> {
        self.tokens_as(res, lim.how(), lim.budget())
    }
}

/// [`Spliced::streams`] under `lim`.
pub(crate) fn streams<'a>(
    spliced: &Spliced,
    content: &'a Concat,
    res: &ResCx,
    lim: &Lim,
    rewrites: &[Rewrite],
) -> Result<Option<Vec<Cow<'a, [u8]>>>, SpliceError> {
    spliced.streams_as(content, res, lim.how(), &mut lim.budget(), rewrites)
}
