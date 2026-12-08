//! The resource names content uses (ISO 32000-2, 7.8.3): what a page's or
//! a form's `/Resources` must have for it, by category; and what content
//! keeps once ranges of it are taken out, its balance and the names it
//! still uses, beside those only the ranges used, in one pass ([`kept`]).

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::ops::{Bound, Range};

use pdf_objects::limits::Budget;

use crate::balance::Balance;
use crate::error::Error;
use crate::inline::{ResCx, expanded};
use crate::iter;
use crate::limits::{CodedEnds, ReadAs};
use crate::operations::Operation;
use crate::page::{Concat, SpanAcross};
use crate::phases::phase;

/// A resource category: a key of `/Resources` (7.8.3, Table 34) whose
/// dictionary maps the names content uses to what they name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ResKind {
    /// Color spaces: `CS`'s, `cs`'s and an inline image's.
    ColorSpace,
    /// Graphics state parameter dictionaries: `gs`'s.
    ExtGState,
    /// Fonts: `Tf`'s.
    Font,
    /// Patterns: `SCN`'s and `scn`'s.
    Pattern,
    /// Marked content's property lists: `BDC`'s and `DP`'s.
    Properties,
    /// Shadings: `sh`'s.
    Shading,
    /// External objects, images and forms: `Do`'s.
    XObject,
}

impl ResKind {
    /// Every category, in order.
    pub const ALL: &'static [ResKind] = &[
        ResKind::ColorSpace,
        ResKind::ExtGState,
        ResKind::Font,
        ResKind::Pattern,
        ResKind::Properties,
        ResKind::Shading,
        ResKind::XObject,
    ];

    /// Its key in `/Resources`.
    #[must_use]
    pub const fn key(self) -> &'static [u8] {
        match self {
            ResKind::ColorSpace => b"ColorSpace",
            ResKind::ExtGState => b"ExtGState",
            ResKind::Font => b"Font",
            ResKind::Pattern => b"Pattern",
            ResKind::Properties => b"Properties",
            ResKind::Shading => b"Shading",
            ResKind::XObject => b"XObject",
        }
    }
}

/// Resource names, each in its category, decoded.
///
/// It's filled an operation at a time ([`take`](NameSet::take)), so a
/// caller stepping through content for more than its names finds them in
/// the same pass; [`names_used`] fills one from a page's.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct NameSet {
    names: BTreeSet<(ResKind, Vec<u8>)>,
}

impl NameSet {
    /// Whether `name`, decoded, without its `/`, is among those of `kind`.
    #[must_use]
    pub fn contains(&self, kind: ResKind, name: &[u8]) -> bool {
        self.names.contains(&(kind, name.to_vec()))
    }

    /// The names of `kind`, in order.
    pub fn of(&self, kind: ResKind) -> iter::NamesOf<'_> {
        // From the category's first name to the next category's, which
        // `ALL` has in order.
        let start = Bound::Included((kind, Vec::new()));
        let end = match ResKind::ALL.iter().find(|&&next| next > kind) {
            Some(&next) => Bound::Excluded((next, Vec::new())),
            None => Bound::Unbounded,
        };
        iter::NamesOf::new(self.names.range((start, end)))
    }

    /// Every name, each in its category, in order.
    pub fn iter(&self) -> iter::Names<'_> {
        iter::Names::new(self.names.iter())
    }

    /// How many names there are, each category's counted.
    #[must_use]
    pub fn len(&self) -> usize {
        self.names.len()
    }

    /// Whether there are none.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.names.is_empty()
    }

    /// `name` of `kind` taken out, if it's there.
    pub fn remove(&mut self, kind: ResKind, name: &[u8]) {
        self.names.remove(&(kind, name.to_vec()));
    }

    /// The name `op`, content's next operation, uses, if it uses one
    /// ([`Operation::resource`]), put in.
    pub fn take(&mut self, op: &Operation) {
        if let Some((kind, name)) = op.resource() {
            self.names.insert((kind, name.into_owned()));
        }
    }
}

/// Every name, each in its category, in order, as [`NameSet::iter`].
impl<'s> IntoIterator for &'s NameSet {
    type Item = (ResKind, &'s [u8]);
    type IntoIter = iter::Names<'s>;

    fn into_iter(self) -> iter::Names<'s> {
        self.iter()
    }
}

impl<'a> Operation<'a> {
    /// The resource it names, by category, and its name, decoded as PDFium
    /// decodes it ([`name`](crate::name)), without its `/`: what a
    /// `/Resources` it's drawn with must have under that
    /// category ([`names_used`] lists each operator's), its keys read as
    /// PDFium reads them. Read by ISO 32000-2's rules, as pdf-structure
    /// reads a file, a key is the same name wherever the two readings
    /// agree: where neither it nor this name has a `#` that ISO reads
    /// otherwise, or is longer than PDFium reads
    /// ([`Fault::Name`](crate::fault::Fault::Name),
    /// [`Fault::Long`](crate::fault::Fault::Long)). Where one is, the key's
    /// bytes as written, read by [`name`](crate::name), give PDFium's. None
    /// for an operation that names none.
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::limits::Budget;
    /// use pdf_content_streams::{ResCx, ResKind, operations};
    ///
    /// let content = b"/F1 12 Tf /DeviceRGB cs /Im#201 Do";
    /// let res = ResCx::none();
    /// let named: Vec<_> = operations(content, &res, Budget::default())
    ///     .map(|op| op.unwrap().resource())
    ///     .collect();
    /// assert_eq!(named[0], Some((ResKind::Font, b"F1"[..].into())));
    /// // A device space is no resource.
    /// assert_eq!(named[1], None);
    /// assert_eq!(named[2], Some((ResKind::XObject, b"Im 1"[..].into())));
    /// ```
    #[must_use]
    pub fn resource(&self) -> Option<(ResKind, Cow<'a, [u8]>)> {
        let name = |i| self.arg(i).and_then(|o| o.name());
        let (kind, name) = match self.name() {
            b"Tf" => (ResKind::Font, name(1)),
            b"Do" => (ResKind::XObject, name(0)),
            b"gs" => (ResKind::ExtGState, name(0)),
            b"sh" => (ResKind::Shading, name(0)),
            b"cs" | b"CS" => (ResKind::ColorSpace, name(0).filter(|n| !device(n))),
            b"scn" | b"SCN" => (ResKind::Pattern, name(0)),
            b"BDC" | b"DP" => (ResKind::Properties, name(0)),
            _ => {
                // By the name PDFium looks it up by: an abbreviation read
                // as the full name, so `/I` as `/Indexed`.
                let space = self.inline_image()?.entry(b"ColorSpace");
                let space = space
                    .and_then(|s| s.name())
                    .map(|n| expanded(&n).map_or(n, Cow::Borrowed))
                    .filter(|n| !device(n));
                (ResKind::ColorSpace, space)
            }
        };
        Some((kind, name?))
    }
}

/// The resource names `content` uses, its operations read with `res`,
/// inline images' coded data's ends found as `ends` says, spending
/// `budget`, but for those only operations inside `except` use
/// (ranges to be taken out, whole streams among them):
/// - `Tf`'s font, `Do`'s XObject, `gs`'s ExtGState and `sh`'s shading;
/// - `cs` and `CS`'s color space, and an inline image's, but for the
///   device spaces and `/Pattern`, which aren't resources: an inline
///   image's as PDFium reads its dictionary
///   ([`InlineImage::entry`](crate::InlineImage::entry)), by the name it
///   looks it up by, an abbreviation read as the full name (8.9.7, Table
///   92), so `/G` is none and `/I` is `/Indexed`;
/// - `scn` and `SCN`'s pattern, when the last operand is a name;
/// - `BDC` and `DP`'s property list, when it's named.
///
/// An operation is inside a range when everything from its first operand
/// to its operator is.
///
/// ```
/// use pdf_content_streams::pdf_objects::limits::Budget;
/// use pdf_content_streams::{CodedEnds, Concat, ResCx, ResKind, names_used};
///
/// let first: &[u8] = b"/GS0 gs /F1 9 Tf";
/// let page = Concat::new(&[first, b"/Artifact BMC /F2 9 Tf EMC"]);
/// let (res, ends, mut budget) = (ResCx::none(), CodedEnds::StandIn, Budget::default());
/// let names = names_used(&page, &res, ends, &mut budget, &[]).unwrap();
/// let fonts: Vec<_> = names.of(ResKind::Font).collect();
/// assert_eq!(fonts, [b"F1", b"F2"]);
///
/// // The second stream to be taken out.
/// let second = page.span(page.range(1));
/// let names = names_used(&page, &res, ends, &mut budget, &[second]).unwrap();
/// let fonts: Vec<_> = names.of(ResKind::Font).collect();
/// assert_eq!(fonts, [b"F1"]);
/// assert!(names.contains(ResKind::ExtGState, b"GS0"));
/// ```
///
/// # Errors
///
/// The [`Error`] that stops its operations.
pub fn names_used(
    content: &Concat,
    res: &ResCx,
    ends: CodedEnds,
    budget: &mut Budget,
    except: &[SpanAcross],
) -> Result<NameSet, Error> {
    names_used_as(content, res, ReadAs::new(ends), budget, except)
}

/// [`names_used`], its operations read as `how` says.
pub(crate) fn names_used_as(
    content: &Concat,
    res: &ResCx,
    how: ReadAs,
    budget: &mut Budget,
    except: &[SpanAcross],
) -> Result<NameSet, Error> {
    phase!(
        DEBUG,
        "names_used",
        len = content.bytes().len(),
        streams = content.stream_count(),
        ranges = except.len(),
    );
    Ok(kept_as(content, res, how, budget, except)?.names)
}

/// What's left of content once ranges are taken out, read in one pass
/// ([`kept`]).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct Kept {
    /// How its `q`s and `Q`s balance.
    pub balance: Balance,
    /// The resource names it uses ([`names_used`]).
    pub names: NameSet,
    /// The names only what's taken out uses, which the resources of what's
    /// kept can go without.
    pub dropped: NameSet,
}

/// What `content`, its operations read with `res`, inline images' coded
/// data's ends found as `ends` says, spending `budget`, keeps
/// once the operations inside `drop` (ranges to be taken out, whole
/// streams among them) are taken out: an operation is inside a range when
/// everything from its first operand to its operator is.
///
/// # Errors
///
/// The [`Error`] that stops its operations.
pub fn kept(
    content: &Concat,
    res: &ResCx,
    ends: CodedEnds,
    budget: &mut Budget,
    drop: &[SpanAcross],
) -> Result<Kept, Error> {
    kept_as(content, res, ReadAs::new(ends), budget, drop)
}

/// [`kept`], its operations read as `how` says.
pub(crate) fn kept_as(
    content: &Concat,
    res: &ResCx,
    how: ReadAs,
    budget: &mut Budget,
    drop: &[SpanAcross],
) -> Result<Kept, Error> {
    phase!(
        DEBUG,
        "kept",
        len = content.bytes().len(),
        streams = content.stream_count(),
        ranges = drop.len(),
    );
    let drop = Dropped::new(drop.iter().filter_map(|&s| content.offsets(s)));
    let mut kept = Kept::default();
    let mut inside = NameSet::default();
    content.lend(res, how, budget, |operations| {
        for op in operations {
            let op = op?;
            match drop.holds(op.range()) {
                true => inside.take(&op),
                false => {
                    kept.names.take(&op);
                    kept.balance.take(&op);
                }
            }
        }
        Ok::<_, Error>(())
    })?;
    kept.dropped.names = (inside.names)
        .into_iter()
        .filter(|n| !kept.names.names.contains(n))
        .collect();
    Ok(kept)
}

/// Ranges to be taken out, by where they start, each beside the furthest
/// any of them reaches that starts no later: whether one holds a range is
/// one search, in any order and however they overlap.
struct Dropped {
    starts: Vec<usize>,
    reach: Vec<usize>,
}

impl Dropped {
    fn new(ranges: impl Iterator<Item = Range<usize>>) -> Dropped {
        let mut ranges: Vec<_> = ranges.collect();
        ranges.sort_unstable_by_key(|r| r.start);
        let mut furthest = 0;
        let (starts, reach) = ranges
            .iter()
            .map(|r| {
                furthest = furthest.max(r.end);
                (r.start, furthest)
            })
            .unzip();
        Dropped { starts, reach }
    }

    /// Whether one of them holds `range`: of those starting where it does
    /// or before, the furthest reaches its end.
    fn holds(&self, range: Range<usize>) -> bool {
        let before = self.starts.partition_point(|&s| s <= range.start);
        before > 0 && self.reach[before - 1] >= range.end
    }
}

/// Whether a color space name is a device space or `/Pattern`: no
/// resource.
fn device(name: &[u8]) -> bool {
    matches!(
        name,
        b"DeviceGray" | b"DeviceRGB" | b"DeviceCMYK" | b"Pattern"
    )
}
