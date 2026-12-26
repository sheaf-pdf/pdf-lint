//! Page labels (ISO 32000-2, §12.4.2, Table 161).
//!
//! [`read`] decodes a catalog's `/PageLabels` number tree into sorted
//! [`LabelRange`] spans and formats any 0-based page index via
//! [`PageLabels::format`], matching PDFium (`FPDF_GetPageLabel` as of
//! chromium/8152) while reporting ISO 32000-2 departures as [`Fault`]s.
//! [`write()`] serializes label ranges back to a `/PageLabels` number-tree root
//! dictionary.

use std::borrow::Cow;
use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink, map_sink};
use pdf_objects::limits::{Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::ObjectStore;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Span, Unreadable, dict};

use crate::dest::TreeSink;
use crate::info::Len;
use crate::phases::phase;
use crate::tree::{self, numbers, write_numbers};
use crate::{ByRef, Entries, Fault, told};

/// Numbering style for the numeric portion of a page label (`/S`, ISO 32000-2
/// §12.4.2 Table 161).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum LabelStyle {
    /// `/D`: decimal Arabic numerals (`1`, `2`, `3`, …).
    Decimal,
    /// `/R`: uppercase Roman numerals (`I`, `II`, `III`, …).
    UpperRoman,
    /// `/r`: lowercase Roman numerals (`i`, `ii`, `iii`, …).
    LowerRoman,
    /// `/A`: uppercase letters (`A`..`Z`, `AA`..`ZZ`, `AAA`..`ZZZ`, …).
    UpperAlpha,
    /// `/a`: lowercase letters (`a`..`z`, `aa`..`zz`, `aaa`..`zzz`, …).
    LowerAlpha,
}

impl LabelStyle {
    /// Parses a `/S` name entry.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        match name {
            b"D" => Some(Self::Decimal),
            b"R" => Some(Self::UpperRoman),
            b"r" => Some(Self::LowerRoman),
            b"A" => Some(Self::UpperAlpha),
            b"a" => Some(Self::LowerAlpha),
            _ => None,
        }
    }

    /// Returns the PDF `/S` name token.
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Decimal => "D",
            Self::UpperRoman => "R",
            Self::LowerRoman => "r",
            Self::UpperAlpha => "A",
            Self::LowerAlpha => "a",
        }
    }
}

/// One contiguous page-label numbering range starting at `start_page` (0-based;
/// negative keys tolerated under `Rules::Pdfium` after emitting
/// [`Fault::PageLabelNegativeKey`]).
///
/// Its `Debug` implementation reports `prefix`'s byte length rather than raw
/// prefix text.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct LabelRange {
    /// 0-based page index where this range begins (`>= 0` in ISO 32000-2).
    pub start_page: i64,
    /// Numbering style (`/S`). When `None`, labels in this range consist solely
    /// of [`Self::prefix`].
    pub style: Option<LabelStyle>,
    /// Static label prefix (`/P`, empty by default).
    pub prefix: String,
    /// Value of the numeric portion for the first page in the range (`/St`,
    /// `1` by default; `>= 1` in ISO 32000-2).
    pub start_number: i64,
}

impl fmt::Debug for LabelRange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LabelRange")
            .field("start_page", &self.start_page)
            .field("style", &self.style)
            .field("prefix", &Len(self.prefix.len()))
            .field("start_number", &self.start_number)
            .finish()
    }
}

impl LabelRange {
    /// Creates a range starting at 0-based `start_page` with `style`, empty
    /// prefix, and `start_number = 1`.
    #[must_use]
    pub const fn new(start_page: usize, style: Option<LabelStyle>) -> Self {
        Self {
            start_page: if start_page > i64::MAX as usize {
                i64::MAX
            } else {
                start_page as i64
            },
            style,
            prefix: String::new(),
            start_number: 1,
        }
    }

    /// Sets `/P` prefix text.
    #[must_use]
    pub fn with_prefix(mut self, prefix: impl Into<String>) -> Self {
        self.prefix = prefix.into();
        self
    }

    /// Sets `/St` starting value.
    #[must_use]
    pub const fn with_start_number(mut self, start_number: i64) -> Self {
        self.start_number = start_number;
        self
    }

    fn format_offset(&self, offset: i64) -> String {
        let mut out = self.prefix.clone();
        let Some(style) = self.style else {
            return out;
        };
        let num = self.start_number.saturating_add(offset);
        match style {
            LabelStyle::Decimal => {
                use std::fmt::Write as _;
                let _ = write!(out, "{num}");
            }
            LabelStyle::UpperRoman => push_roman(&mut out, num, true),
            LabelStyle::LowerRoman => push_roman(&mut out, num, false),
            LabelStyle::UpperAlpha => push_alpha(&mut out, num, true),
            LabelStyle::LowerAlpha => push_alpha(&mut out, num, false),
        }
        out
    }
}

/// Formats Roman numerals matching PDFium's `MakeRoman` (`num %= 1_000_000`,
/// empty for `<= 0`, bounded to at most ~1,015 characters).
fn push_roman(out: &mut String, raw_num: i64, upper: bool) {
    if raw_num <= 0 {
        return;
    }
    let mut num = (raw_num % 1_000_000) as u32;
    if num == 0 {
        return;
    }
    const UPPER_TABLE: [(u32, &str); 13] = [
        (1000, "M"),
        (900, "CM"),
        (500, "D"),
        (400, "CD"),
        (100, "C"),
        (90, "XC"),
        (50, "L"),
        (40, "XL"),
        (10, "X"),
        (9, "IX"),
        (5, "V"),
        (4, "IV"),
        (1, "I"),
    ];
    const LOWER_TABLE: [(u32, &str); 13] = [
        (1000, "m"),
        (900, "cm"),
        (500, "d"),
        (400, "cd"),
        (100, "c"),
        (90, "xc"),
        (50, "l"),
        (40, "xl"),
        (10, "x"),
        (9, "ix"),
        (5, "v"),
        (4, "iv"),
        (1, "i"),
    ];
    let table = if upper { &UPPER_TABLE } else { &LOWER_TABLE };
    for &(val, sym) in table {
        while num >= val {
            out.push_str(sym);
            num -= val;
        }
    }
}

/// Formats repeated alphabetic numerals matching ISO 32000-2 §12.4.2 Table 161
/// and PDFium's `MakeLetters` (`A`..`Z`, `AA`..`ZZ`, with repetition count
/// modulo `1_000` so untrusted `/St` values never allocate more than 999 bytes).
fn push_alpha(out: &mut String, raw_num: i64, upper: bool) {
    if raw_num <= 0 {
        return;
    }
    let zero_based = (raw_num - 1) as u64;
    let count = (((zero_based / 26) + 1) % 1000) as usize;
    if count == 0 {
        return;
    }
    let letter_offset = (zero_based % 26) as u8;
    let base = if upper { b'A' } else { b'a' };
    let ch = char::from(base + letter_offset);
    out.reserve(count);
    for _ in 0..count {
        out.push(ch);
    }
}

/// Decoded `/PageLabels` table for a document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PageLabels {
    ranges: Vec<LabelRange>,
}

impl PageLabels {
    /// Constructs a [`PageLabels`] table from ranges, sorting by `start_page`
    /// (keeping the last entry on duplicate `start_page` keys).
    #[must_use]
    pub fn from_ranges(ranges: impl IntoIterator<Item = LabelRange>) -> Self {
        let mut vec: Vec<LabelRange> = ranges.into_iter().collect();
        vec.sort_by_key(|r| r.start_page);
        // Deduplicate keeping the last entry for equal `start_page`.
        let mut deduped: Vec<LabelRange> = Vec::with_capacity(vec.len());
        for range in vec {
            if let Some(last) = deduped.last_mut()
                && last.start_page == range.start_page
            {
                *last = range;
            } else {
                deduped.push(range);
            }
        }
        Self { ranges: deduped }
    }

    /// Sorted page-label ranges.
    #[must_use]
    pub fn ranges(&self) -> &[LabelRange] {
        &self.ranges
    }

    /// Returns `true` if no ranges were decoded.
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Formats the page label for 0-based `page_index`.
    ///
    /// If the first range starts after page `0`, pages before it receive
    /// 1-based decimal labels (`"1"`, `"2"`, …), matching PDFium's
    /// `FPDF_GetPageLabel`.
    #[must_use]
    pub fn format(&self, page_index: usize) -> String {
        let p = i64::try_from(page_index).unwrap_or(i64::MAX);
        let idx = self.ranges.partition_point(|r| r.start_page <= p);
        if idx == 0 {
            return (page_index.saturating_add(1)).to_string();
        }
        let range = &self.ranges[idx - 1];
        range.format_offset(p.saturating_sub(range.start_page))
    }
}

/// Why the page labels didn't read ([`read`]).
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call's budget ran out: its work, by the tree's nodes, or its memory,
    /// by the ranges kept and their prefixes.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object doesn't read for the reader's own reason: a cap, a password,
    /// or its source. Its words and its `source()` are the resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

/// Reads catalog `/PageLabels` (ISO 32000-2 §12.4.2), its number tree
/// walked spending `budget`, a unit of its work a node
/// ([`numbers`]), and each range's size and its prefix's in memory, for the
/// caller to give back once it lets them go ([`Budget::release_memory`]).
///
/// Returns `Ok(None)` when `/PageLabels` is absent, `null`, a dangling
/// reference, or not a dictionary.
///
/// # Errors
///
/// Returns [`Error::Budget`] past what's left of `budget`, so a table cut
/// short is never given as a whole one, or [`Error::Unreadable`] on reader
/// caps, locked objects/strings, or reference loops.
pub fn read<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<PageLabels>, Error> {
    let Some(raw_root) = catalog.get(b"PageLabels") else {
        return Ok(None);
    };
    let mut read = Entries {
        objects: ByRef(&objects),
        rules,
        sink: &mut *sink,
    };
    let Some((_, root_id)) = read.dict(catalog, None, "PageLabels", Fault::PageLabelsInvalid)?
    else {
        return Ok(None);
    };
    // The root's place: the dictionary as written in the catalog, or the
    // object it's reached in.
    let root_at = raw_root
        .as_reference()
        .is_none()
        .then(|| raw_root.at())
        .flatten();

    // Listed whole first, as the walk holds the budget its ranges are charged
    // to. Each entry is one the file wrote, so the list is no longer than it.
    let mut listed = Vec::new();
    let (mut deep, mut spent) = (false, false);
    {
        let sink = TreeSink {
            inner: &mut *sink,
            deep: &mut deep,
            spent: &mut spent,
        };
        let mut walk = numbers(ByRef(&objects), raw_root, budget.take(), sink);
        let read = walk.try_for_each(|entry| {
            listed.push(entry?);
            Ok::<_, Unreadable>(())
        });
        *budget = walk.into_budget();
        read?;
    }
    if spent {
        // The walk stopped where no work was left, so a unit more is
        // refused, saying what was spent.
        budget.charge_work(1)?;
    }

    let mut ranges = Vec::new();
    for (key, val) in listed {
        if key < 0 {
            say(sink, root_id, val.at(), Fault::PageLabelNegativeKey);
            if matches!(rules, Rules::Iso) {
                continue;
            }
        }
        // A range's dictionary, as `GetDictFor` reads one by PDFium's
        // rules: through two references, or a stream's. One that reaches
        // another object is told where it's reached.
        let mut other = None;
        let range = {
            let mut quiet = map_sink(&mut *sink, |at, fault| match fault {
                access::Fault::WrongType => {
                    other = Some(at);
                    None
                }
                fault => told(fault, None).map(|fault| (at, fault)),
            });
            access::dict_of_with(ByRef(&objects), val, root_id, rules, &mut quiet)?
        };
        let Some((dict, val_id)) = range else {
            if sink.wants() {
                let place = other.unwrap_or_else(|| Place::new(root_id, val.at()));
                sink.fault(place, Fault::PageLabelsInvalid);
            }
            continue;
        };
        let mut read = Entries {
            objects: ByRef(&objects),
            rules,
            sink: &mut *sink,
        };
        if let Some(range) = read_range(&mut read, dict, val_id, key)? {
            budget.charge_memory(size_of::<LabelRange>() + range.prefix.len())?;
            ranges.push(range);
        }
    }

    let labels = PageLabels::from_ranges(ranges);
    if sink.wants() && !labels.ranges().iter().any(|r| r.start_page == 0) {
        say(sink, root_id, root_at, Fault::PageLabelsInvalid);
    }
    phase!(DEBUG, "labels::read", ranges = labels.ranges().len());
    Ok(Some(labels))
}

/// A range's entries, each read as PDFium reads it by its rules: `/S` as a
/// byte string (`GetByteStringFor`), `/P` as text (`GetUnicodeTextFor`) and
/// `/St` as an integer (`GetIntegerFor`, 1 where it's missing).
fn read_range<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    read: &mut Entries<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    start_page: i64,
) -> Result<Option<LabelRange>, Unreadable> {
    let wrong = Fault::PageLabelWrongType { key: "S" };
    let style = if read.rules == Rules::Iso {
        read.name(dict, within, "S", wrong)?.map(Cow::Borrowed)
    } else {
        read.byte_string(dict, within, "S", wrong)?
    };
    let style = style.and_then(|name| {
        let style = LabelStyle::from_name(&name);
        if style.is_none() {
            say(
                read.sink,
                within,
                dict.get(b"S").and_then(Object::at),
                wrong,
            );
        }
        style
    });

    let wrong = Fault::PageLabelWrongType { key: "P" };
    let prefix = read.text(dict, within, "P", wrong)?.unwrap_or_default();

    let wrong = Fault::PageLabelWrongType { key: "St" };
    let start_number = match read.integer(dict, within, "St", wrong)? {
        Some(n) if n < 1 => {
            let at = dict.get(b"St").and_then(Object::at);
            say(read.sink, within, at, Fault::PageLabelInvalidStart);
            if read.rules == Rules::Iso {
                1
            } else {
                i64::from(n)
            }
        }
        Some(n) => i64::from(n),
        None => 1,
    };

    Ok(Some(LabelRange {
        start_page,
        style,
        prefix,
        start_number,
    }))
}

fn say<S: Sink<Fault> + ?Sized>(
    sink: &mut S,
    id: Option<ObjectId>,
    at: Option<Span>,
    fault: Fault,
) {
    if sink.wants() {
        sink.fault(Place::new(id, at), fault);
    }
}

/// Reason [`write()`] refused a page-label table.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum WriteError {
    /// A range had `start_page < 0` (forbidden by ISO 32000-2 §12.4.2).
    #[error("a page-label range has negative start_page {start_page}")]
    NegativeStartPage {
        /// Offending 0-based page index.
        start_page: i64,
    },
    /// A range had `start_number < 1` (forbidden by ISO 32000-2 §12.4.2 Table 161).
    #[error("a page-label range has start_number {start_number} (< 1)")]
    InvalidStartNumber {
        /// Offending `/St` value.
        start_number: i64,
    },
    /// Two ranges shared the same `start_page` index.
    #[error("two page-label ranges start at page {start_page}")]
    DuplicateStartPage {
        /// Repeated 0-based page index.
        start_page: usize,
    },
}

/// Serializes `ranges` into a flat `/PageLabels` number-tree root dictionary.
///
/// # Errors
///
/// Returns [`WriteError`] if any range has `start_page < 0`, `start_number < 1`,
/// or duplicate `start_page` indices.
pub fn write(ranges: &[LabelRange]) -> Result<Dict, WriteError> {
    let mut entries = Vec::with_capacity(ranges.len());
    for range in ranges {
        if range.start_page < 0 {
            return Err(WriteError::NegativeStartPage {
                start_page: range.start_page,
            });
        }
        if range.start_number < 1 {
            return Err(WriteError::InvalidStartNumber {
                start_number: range.start_number,
            });
        }
        let mut d = dict! {
            "Type" => Object::name("PageLabel"),
        };
        if let Some(style) = range.style {
            d.set("S", Object::name(style.as_name()));
        }
        if !range.prefix.is_empty() {
            d.set("P", Object::text(&range.prefix));
        }
        if range.start_number != 1 {
            d.set("St", range.start_number);
        }
        entries.push((range.start_page, Object::from(d)));
    }
    write_numbers(entries).map_err(|err| match err {
        tree::WriteError::RepeatedNumber { key } => WriteError::DuplicateStartPage {
            start_page: usize::try_from(key).unwrap_or(0),
        },
        _ => WriteError::DuplicateStartPage { start_page: 0 },
    })
}

/// Writes `ranges` as the page labels of the document whose catalog is
/// object `catalog` in `store`: the number tree [`write()`] writes, set as
/// the catalog's own `/PageLabels`, in place of any it had (ISO 32000-2,
/// 12.4.2).
///
/// The catalog is read whole at its number by the read triage (pdf-objects'
/// [`store::dict_at`](pdf_objects::store::dict_at)), before anything's put,
/// and put back whole, changed.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_semantics::labels::{self, LabelRange, LabelStyle};
/// use pdf_semantics::pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_semantics::pdf_objects::{Object, ObjectId, dict};
///
/// let catalog = ObjectId::new(1, 0);
/// let file = BTreeMap::from([(catalog, Object::from(dict! { "Type" => Object::name("Catalog") }))]);
/// let mut store = Overlay::new(&file, 1);
/// let roman = LabelRange::new(0, Some(LabelStyle::LowerRoman));
/// labels::set(&mut store, catalog, &[roman]).unwrap();
/// let written = store.lookup(catalog).unwrap().unwrap().as_dict().unwrap();
/// assert!(written.get(b"PageLabels").and_then(Object::as_dict).is_some());
/// ```
///
/// # Errors
///
/// With nothing put: [`Error::NoCatalog`](crate::Error::NoCatalog) where
/// object `catalog` holds no dictionary, or one the file damaged;
/// [`Error::Unreadable`](crate::Error::Unreadable) where it doesn't read for
/// the caller's reason; and [`Error::LabelsWrite`](crate::Error::LabelsWrite)
/// where [`write()`] refuses `ranges`.
pub fn set<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    ranges: &[LabelRange],
) -> Result<(), crate::Error> {
    let mut object = crate::catalog_object(&*store, catalog)?;
    let tree = write(ranges)?;
    crate::set_in(&mut object, "PageLabels", tree);
    store.put(catalog, object);
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::pdf_tokenizer::Rules;
    use pdf_objects::{Object, ObjectId, dict};

    use pdf_objects::limits::Budget;
    use pdf_objects::parse::Parser;

    use super::{LabelRange, LabelStyle, read, write};
    use crate::Fault;
    use crate::tests::spends;

    #[test]
    fn round_trip_page_labels_and_formatting() {
        let ranges = vec![
            LabelRange::new(0, Some(LabelStyle::LowerRoman)),
            LabelRange::new(4, Some(LabelStyle::Decimal)),
            LabelRange::new(7, Some(LabelStyle::Decimal))
                .with_prefix("A-")
                .with_start_number(8),
            LabelRange::new(10, Some(LabelStyle::UpperAlpha)).with_start_number(26),
            LabelRange::new(13, None).with_prefix("Cover"),
        ];
        let tree_dict = write(&ranges).unwrap();
        let catalog = dict! { "PageLabels" => tree_dict };
        let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();

        let mut faults = Vec::new();
        let labels = read(
            &objects,
            &catalog,
            Rules::Iso,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap()
        .unwrap();
        assert!(faults.is_empty(), "{faults:?}");
        let got: Vec<String> = (0..15).map(|i| labels.format(i)).collect();
        assert_eq!(
            got,
            [
                "i", "ii", "iii", "iv", "1", "2", "3", "A-8", "A-9", "A-10", "Z", "AA", "BB",
                "Cover", "Cover"
            ]
        );

        // A `Debug` is bounded: a prefix past 64 bytes never whole.
        let long = ranges[4].clone().with_prefix(crate::hygiene::long());
        crate::hygiene::bounded("LabelRange", &format!("{long:?}"));
    }

    /// A range that reaches an object of another type than a dictionary is
    /// told where it's reached, and one that names nothing at the value in
    /// the tree, by either rules.
    #[test]
    fn a_range_that_is_no_dictionary_is_told_where_it_s_reached() {
        let id = |number| ObjectId::new(number, 0);
        let parsed = |text: &str| Parser::at(text.as_bytes(), 0).value(&mut ()).unwrap();
        let root = "<< /Nums [0 << /S /D >> 2 6 0 R 4 7 0 R] >>";
        let number = "42";
        let objects = BTreeMap::from([(id(1), parsed(root)), (id(6), parsed(number))]);
        let catalog = dict! { "PageLabels" => id(1) };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut faults = Vec::new();
            let labels = read(
                &objects,
                &catalog,
                rules,
                &mut Budget::default(),
                &mut faults,
            );
            assert_eq!(labels.unwrap().unwrap().ranges().len(), 1);
            let told: Vec<_> = (faults.iter())
                .map(|(place, fault)| {
                    let at = place.at().unwrap();
                    (place.object, (at.start(), at.end()), *fault)
                })
                .collect();
            let reference = root.find("7 0 R").unwrap();
            assert_eq!(
                told,
                [
                    (Some(id(6)), (0, number.len()), Fault::PageLabelsInvalid),
                    (
                        Some(id(1)),
                        (reference, reference + 5),
                        Fault::PageLabelsInvalid
                    ),
                ],
                "{rules:?}"
            );
        }
    }

    /// One long prefix that many ranges share is charged for each of them.
    #[test]
    fn a_prefix_many_ranges_share_is_charged_for_each() {
        let id = |number| ObjectId::new(number, 0);
        let (ranges, long) = (20i32, 5000);
        let objects = BTreeMap::from([
            (id(4), Object::text(&"a".repeat(long))),
            (id(5), Object::from(dict! { "P" => id(4) })),
        ]);
        let nums = (0..ranges).flat_map(|n| [Object::from(n), Object::from(id(5))]);
        let catalog = dict! { "PageLabels" => dict! { "Nums" => nums.collect::<Vec<_>>() } };
        for rules in [Rules::Pdfium, Rules::Iso] {
            spends(ranges as usize * long, |budget| {
                read(&objects, &catalog, rules, budget, &mut ())
            });
        }
    }
}
