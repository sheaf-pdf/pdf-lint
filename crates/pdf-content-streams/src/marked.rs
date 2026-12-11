//! Marked content (ISO 32000-2, 14.6): the ranges `BMC` and `BDC` open
//! and `EMC` ends, found across a page's streams, which are one stream to
//! marked content (14.6.1), each with its tag and property list. A named
//! property list is looked up in the lists the caller gives
//! ([`Properties`]), its resources' `/Properties` (14.6.2).
//!
//! Marked content must balance: an `EMC` that ends nothing, or a range
//! still open at the end, is an [`Error`], since where a range ends can't
//! be told from the content around it.

use std::collections::HashMap;
use std::fmt;

use pdf_objects::limits::Budget;
use pdf_objects::{Dict, Value};

use crate::error::{Error, ErrorKind};
use crate::inline::ResCx;
use crate::iter;
use crate::limits::{Caps, CodedEnds, MARKED_VALUE, ReadAs};
use crate::operand::{Operand, Within};
use crate::operations::Operation;
use crate::page::{Concat, SpanAcross};
use crate::phases::phase;
use crate::unprinted::Unprinted;

/// The property lists named marked content names: a page's or a form's
/// `/Resources /Properties` (14.6.2), each list under its name, decoded,
/// without its `/`. They're the caller's to read, references resolved as
/// it reads them: no file is read here.
#[derive(Clone, Default)]
pub struct Properties {
    lists: HashMap<Vec<u8>, Dict>,
}

impl Properties {
    /// The lists given, each under its name; of a name given twice, the
    /// last list.
    #[must_use]
    pub fn new(lists: impl IntoIterator<Item = (Vec<u8>, Dict)>) -> Properties {
        Properties {
            lists: lists.into_iter().collect(),
        }
    }

    /// The list named `name`.
    #[must_use]
    pub fn get(&self, name: &[u8]) -> Option<&Dict> {
        self.lists.get(name)
    }

    /// Every list, in no order.
    pub fn lists(&self) -> iter::Lists<'_> {
        iter::Lists::new(self.lists.values())
    }
}

/// Each list under its name, its strings and a stream's data in memory by
/// their length, as they may be a page's text.
impl fmt::Debug for Properties {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let lists = (self.lists.iter()).map(|(name, list)| (name, Unprinted(list)));
        let lists = DebugMap(lists.collect());
        f.debug_struct("Properties").field("lists", &lists).finish()
    }
}

/// Pairs as a map, in the order given.
struct DebugMap<K, V>(Vec<(K, V)>);

impl<K: fmt::Debug, V: fmt::Debug> fmt::Debug for DebugMap<K, V> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_map()
            .entries(self.0.iter().map(|(k, v)| (k, v)))
            .finish()
    }
}

/// A marked range's property list.
///
/// Exhaustive on purpose: a list is written in the content or named in the
/// resources (14.6.2), so a match on both is checked by the compiler.
///
/// Its `Debug` gives a list's strings and a stream's data in memory by
/// their length, as they may be a page's text.
#[derive(Clone, PartialEq)]
pub enum Props<'p> {
    /// Written in the content: `/Tag << … >> BDC`.
    Inline(Dict),
    /// Named there, `/Tag /Name BDC`: the name, decoded, and the list the
    /// resources have under it ([`Properties`]), if they have one,
    /// borrowed, so ranges naming one list share it.
    Named(Vec<u8>, Option<&'p Dict>),
}

impl fmt::Debug for Props<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Props::Inline(dict) => f.debug_tuple("Inline").field(&Unprinted(dict)).finish(),
            Props::Named(name, dict) => (f.debug_tuple("Named"))
                .field(name)
                .field(&dict.map(Unprinted))
                .finish(),
        }
    }
}

impl Props<'_> {
    /// The list itself, wherever it's written.
    #[must_use]
    pub const fn dict(&self) -> Option<&Dict> {
        match self {
            Props::Inline(dict) => Some(dict),
            Props::Named(_, dict) => *dict,
        }
    }
}

/// A marked range: from its tag, before `BMC` or `BDC`, through its `EMC`.
/// A named property list is borrowed from the [`Properties`] it's found
/// in, `'p`.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub struct Marked<'p> {
    /// Its tag, decoded, without its `/`: empty when what's before `BMC`
    /// or `BDC` there isn't a name.
    pub tag: Vec<u8>,
    /// None for `BMC`, or a `BDC` whose list is neither a dictionary nor
    /// a name.
    pub props: Option<Props<'p>>,
    /// Where it is: from the first operand of its `BMC` or `BDC` to the
    /// end of its `EMC`.
    pub span: SpanAcross,
    /// The ranges it's inside: 0 at the top.
    pub depth: u16,
}

/// `content`'s marked ranges, in the order they open, its operations read
/// with `res`, inline images' coded data's ends found as `ends` says,
/// spending `budget`. Named lists are looked up in `props`.
///
/// ```
/// use pdf_content_streams::pdf_objects::limits::Budget;
/// use pdf_content_streams::pdf_objects::{Object, dict};
/// use pdf_content_streams::{CodedEnds, Concat, Properties, Props, ResCx, marked};
///
/// let header = dict! { "Subtype" => Object::name("Header") };
/// let props = Properties::new([(b"P0".to_vec(), header)]);
/// let page = Concat::new(&[b"/Artifact /P0 BDC q", b"/Span BMC EMC Q EMC"]);
/// let (res, mut budget) = (ResCx::none(), Budget::default());
/// let found = marked(&page, &props, &res, CodedEnds::StandIn, &mut budget).unwrap();
/// assert_eq!(found.len(), 2);
/// assert_eq!((&found[0].tag[..], found[0].depth), (&b"Artifact"[..], 0));
/// // The first runs from the first stream into the second.
/// let span = found[0].span.to_string();
/// assert_eq!(span, "stream 0 byte 0 to stream 1 byte 19");
/// let list = found[0].props.as_ref().and_then(Props::dict).unwrap();
/// assert!(list.get(b"Subtype").is_some());
/// assert_eq!((&found[1].tag[..], found[1].depth), (&b"Span"[..], 1));
/// ```
///
/// # Errors
///
/// The [`Error`] that stops its operations, or that [`MarkedNest::step`] or
/// [`MarkedNest::done`] gives: an `EMC` that ends none, a range past
/// [`DEPTH`](crate::DEPTH) or the budget's memory, or one still open at
/// the end.
pub fn marked<'p>(
    content: &Concat,
    props: &'p Properties,
    res: &ResCx,
    ends: CodedEnds,
    budget: &mut Budget,
) -> Result<Vec<Marked<'p>>, Error> {
    marked_as(content, props, res, ReadAs::new(ends), budget)
}

/// [`marked`], its operations read as `how` says.
pub(crate) fn marked_as<'p>(
    content: &Concat,
    props: &'p Properties,
    res: &ResCx,
    how: ReadAs,
    budget: &mut Budget,
) -> Result<Vec<Marked<'p>>, Error> {
    phase!(
        DEBUG,
        "marked",
        len = content.bytes().len(),
        streams = content.stream_count(),
    );
    let mut nest = MarkedNest::new(props).under(how.caps);
    content.lend(res, how, budget, |operations| {
        while let Some(op) = operations.next() {
            nest.step(content, &op?, operations.budget_mut())?;
        }
        nest.done()
    })
}

/// Marked content as content is stepped through, an operation at a time
/// ([`step`](MarkedNest::step)): the ranges open, and every range found,
/// in the order they open. [`marked`] steps a page's; a caller stepping
/// through content for more than its marked ranges finds them in the same
/// pass, and is told as each range opens and ends ([`MarkedEvent`]).
///
/// ```
/// use pdf_content_streams::pdf_objects::limits::Budget;
/// use pdf_content_streams::{Concat, MarkedEvent, MarkedNest, Properties, ResCx};
///
/// let (props, res) = (Properties::default(), ResCx::none());
/// let page = Concat::new(&[b"/Artifact BMC 0 0 9 9 re f EMC"]);
/// let mut nest = MarkedNest::new(&props);
/// let mut events = Vec::new();
/// // The marked content's memory spent from the operations' budget.
/// let mut read = page.operations(&res, Budget::default());
/// while let Some(op) = read.next() {
///     match nest.step(&page, &op.unwrap(), read.budget_mut()).unwrap() {
///         Some(MarkedEvent::Opened(i)) => events.push(("opened", i)),
///         Some(MarkedEvent::Ended(i)) => events.push(("ended", i)),
///         None => {}
///     }
/// }
/// assert_eq!(events, [("opened", 0), ("ended", 0)]);
/// let found = nest.done().unwrap();
/// let span = found[0].span.to_string();
/// assert_eq!(span, "stream 0 byte 0 to stream 0 byte 30");
/// ```
#[derive(Debug, Clone)]
pub struct MarkedNest<'p> {
    props: &'p Properties,
    caps: Caps,
    /// Each range open: where it is in `found`, and where it starts.
    open: Vec<(usize, usize)>,
    found: Vec<Marked<'p>>,
}

/// What an operation did to marked content: the range it opened or
/// ended, by its index among those found ([`MarkedNest::get`]).
///
/// Exhaustive on purpose: an operation opens a range or ends one, so a
/// match on both is checked by the compiler.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MarkedEvent {
    /// A `BMC` or `BDC` opened it.
    Opened(usize),
    /// An `EMC` ended it.
    Ended(usize),
}

impl<'p> MarkedNest<'p> {
    /// None open and none found yet, named lists to be looked up in
    /// `props`, ranges nested up to [`DEPTH`](crate::DEPTH) deep, and
    /// property lists read as an operand is
    /// ([`Operand::object`](crate::Operand::object)).
    #[must_use]
    pub const fn new(props: &'p Properties) -> MarkedNest<'p> {
        MarkedNest {
            props,
            caps: Caps::DEFAULT,
            open: Vec::new(),
            found: Vec::new(),
        }
    }

    /// The same, under `caps`.
    pub(crate) const fn under(mut self, caps: Caps) -> MarkedNest<'p> {
        self.caps = caps;
        self
    }

    /// Marked content after `op`, content's next operation, read from
    /// `content`: a range opened by a `BMC` or `BDC`, its span from its
    /// first operand and, until its `EMC`, empty; or ended by an `EMC`,
    /// its span then through it. An error for an `EMC` with none open
    /// ([`ErrorKind::Emc`]), a range opened past [`DEPTH`](crate::DEPTH)
    /// ([`ErrorKind::Depth`]), or one that, with its property list, would
    /// hold more than is left of `budget`'s memory
    /// ([`ErrorKind::MarkedSize`]): each range is one value, and a list
    /// written in the content the values reading it built, each charged
    /// what one holds in memory, about 112 bytes, and read under what's
    /// left, so a list past it is read no further, never built whole first,
    /// and never dropped, as a range whose list is dropped loses what it
    /// marks (its `/MCID`, say); the error is where its operator is. A list
    /// past [`VALUES`](crate::VALUES) alone, where that's the lesser, reads
    /// as none, as an operand does. What's charged stays charged, as the
    /// ranges are kept.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Emc`], [`ErrorKind::Depth`] or [`ErrorKind::MarkedSize`],
    /// where `op` is, as above.
    pub fn step(
        &mut self,
        content: &Concat,
        op: &Operation,
        budget: &mut Budget,
    ) -> Result<Option<MarkedEvent>, Error> {
        let at = op.at();
        let name = op.name();
        if name == b"EMC" {
            let (index, start) = self.open.pop().ok_or(Error {
                at: at.start,
                kind: ErrorKind::Emc,
            })?;
            self.found[index].span = content.span(start..at.end);
            return Ok(Some(MarkedEvent::Ended(index)));
        }
        if name != b"BMC" && name != b"BDC" {
            return Ok(None);
        }
        if self.open.len() >= self.caps.depth {
            return Err(Error {
                at: at.start,
                kind: ErrorKind::Depth,
            });
        }
        let past = Error {
            at: at.start,
            kind: ErrorKind::MarkedSize,
        };
        // The values what's left of the budget's memory holds, the range one
        // of them.
        let left = (budget.memory_remaining() / MARKED_VALUE)
            .checked_sub(1)
            .ok_or(past)?;
        let (tag, props, held) = match (name, op.arg(0)) {
            (b"BDC", Some(list)) => {
                let (props, held) = self.props(&list, left).ok_or(past)?;
                (op.arg(1), props, held)
            }
            (b"BDC", None) => (op.arg(1), None, 0),
            _ => (op.arg(0), None, 0),
        };
        let bytes = (held + 1).saturating_mul(MARKED_VALUE);
        budget.charge_memory(bytes).map_err(|_| past)?;
        let start = op.range().start;
        let index = self.found.len();
        self.found.push(Marked {
            tag: tag
                .and_then(|t| t.name())
                .map(|t| t.into_owned())
                .unwrap_or_default(),
            props,
            span: content.span(start..start),
            depth: u16::try_from(self.open.len()).unwrap_or(u16::MAX),
        });
        self.open.push((index, start));
        Ok(Some(MarkedEvent::Opened(index)))
    }

    /// A `BDC`'s list, `operand` as written, and the values it holds of
    /// those `left`: a list written in the content read under them, the
    /// values reading it built, and None where it's past them. Only what
    /// opens a dictionary reads as one, so nothing else is read.
    fn props(&self, operand: &Operand, left: usize) -> Option<(Option<Props<'p>>, usize)> {
        if let Some(name) = operand.name() {
            let list = self.props.get(&name);
            return Some((Some(Props::Named(name.into_owned(), list)), 0));
        }
        if !operand.is_dict() {
            return Some((None, 0));
        }
        match operand.object_within(self.caps, left, true) {
            Within::Read(Some(object), held) => match object.into_value() {
                Value::Dict(dict) => Some((Some(Props::Inline(dict)), held)),
                _ => Some((None, 0)),
            },
            Within::Read(None, _) | Within::Values => Some((None, 0)),
            Within::Cap => None,
        }
    }

    /// The range at `index` among those found, in the order they open:
    /// one still open spans its start alone.
    #[must_use]
    pub fn get(&self, index: usize) -> Option<&Marked<'p>> {
        self.found.get(index)
    }

    /// The ranges still open, by their index among those found
    /// ([`get`](MarkedNest::get)), the outermost first: at content's end,
    /// those it leaves open, which [`done`](MarkedNest::done) gives the
    /// first of.
    pub fn open(&self) -> iter::Open<'_> {
        iter::Open::new(&self.open)
    }

    /// Every range found, once content has ended; an error when one is
    /// still open ([`ErrorKind::Marked`]), where the first of those
    /// starts.
    ///
    /// # Errors
    ///
    /// [`ErrorKind::Marked`] where a range is still open, where the first of
    /// those starts.
    pub fn done(self) -> Result<Vec<Marked<'p>>, Error> {
        match self.open.first() {
            Some(&(_, start)) => Err(Error {
                at: start,
                kind: ErrorKind::Marked,
            }),
            None => Ok(self.found),
        }
    }
}
