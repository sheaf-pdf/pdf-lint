//! Reply chains (`/IRT`, `/RT`) and review/marked state aggregation across a
//! page's annotations (ISO 32000-2 §12.5.6.2 & §12.5.6.4 Table 174).

use std::collections::{HashMap, HashSet};
use std::fmt;

use pdf_objects::fault::{Place, Sink};
use pdf_objects::{Dict, ObjectId, Resolve, Value};

use crate::annot::{Annot, AnnotState};
use crate::error::Error;
use crate::fault::Fault;
use crate::limits::REPLY_DEPTH;
use crate::resolve::Reader;
use crate::subtypes::TypedAnnot;

/// Relationship of an `/IRT` annotation to its target (`/RT`, ISO 32000-2
/// §12.5.6.2 Table 172).
///
/// Exhaustive on purpose: `/RT` specifies either `/R` (reply, default) or
/// `/Group`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum ReplyKind {
    /// `/R`: distinct reply comment attached to the target annotation.
    #[default]
    Reply,
    /// `/Group`: grouped together with the target annotation so viewers treat
    /// them as a single logical unit.
    Group,
}

impl ReplyKind {
    #[must_use]
    pub(crate) fn from_name(name: &[u8]) -> Self {
        match name {
            b"Group" => Self::Group,
            _ => Self::Reply,
        }
    }
}

/// What an annotation's `/IRT` says it's in reply to
/// ([`MarkupInfo::in_reply_to`](crate::MarkupInfo::in_reply_to)).
///
/// ISO 32000-2 has a reference to the annotation in a PDF file, and its
/// `/NM` in an FDF file (§12.5.6.2 Table 172). Files give either, and the
/// annotation's dictionary written in place, each of which but the reference
/// is told as [`Fault::WrongType`].
///
/// Its `Debug` implementation reports a name's byte length.
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReplyTarget {
    /// A reference, to the object of this number: nothing is read of it.
    Object(ObjectId),
    /// A dictionary written in place, which is no annotation of a page: its
    /// `/NM` is all that says which one it's a copy of.
    Inline {
        /// The dictionary's `/NM`, if present.
        name: Option<String>,
    },
    /// The `/NM` of the annotation, as an FDF file names it.
    Name(String),
}

impl fmt::Debug for ReplyTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Object(id) => f.debug_tuple("Object").field(id).finish(),
            Self::Inline { name } => (f.debug_struct("Inline"))
                .field("name_len", &name.as_ref().map(String::len))
                .finish(),
            Self::Name(name) => (f.debug_struct("Name"))
                .field("name_len", &name.len())
                .finish(),
        }
    }
}

/// `dict`'s `/IRT`, as it's written: a reference isn't followed.
pub(crate) fn read_reply_target<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
) -> Result<Option<ReplyTarget>, Error> {
    let Some(raw) = dict.get(b"IRT") else {
        return Ok(None);
    };
    let target = match raw.value() {
        Value::Ref(id) => return Ok(Some(ReplyTarget::Object(*id))),
        Value::Null => return Ok(None),
        Value::Dict(copy) => Some(ReplyTarget::Inline {
            name: reader.text_entry(copy, within, "NM")?,
        }),
        Value::String(..) => reader
            .text_entry(dict, within, "IRT")?
            .map(ReplyTarget::Name),
        _ => None,
    };
    reader.say(within, raw.at(), Fault::WrongType { key: "IRT" });
    Ok(target)
}

/// Effective `/StateModel (Marked)` state (ISO 32000-2 §12.5.6.4 Table 174).
///
/// Exhaustive on purpose.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
pub enum MarkedState {
    /// `/Unmarked` (default initial state).
    #[default]
    Unmarked,
    /// `/Marked`.
    Marked,
}

/// Effective `/StateModel (Review)` state (ISO 32000-2 §12.5.6.4 Table 174).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum ReviewState {
    /// `/None` (default initial state).
    #[default]
    None,
    /// `/Accepted`.
    Accepted,
    /// `/Rejected`.
    Rejected,
    /// `/Cancelled`.
    Cancelled,
    /// `/Completed`.
    Completed,
}

impl ReviewState {
    /// Parses a `/State` value under `/StateModel (Review)`.
    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "None" => Self::None,
            "Accepted" => Self::Accepted,
            "Rejected" => Self::Rejected,
            "Cancelled" => Self::Cancelled,
            "Completed" => Self::Completed,
            _ => return None,
        })
    }
}

/// Resolved reply-tree and effective state summary for one root annotation on a
/// page.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnnotThread {
    /// Index of the root annotation in the slice passed to [`resolve_threads`].
    pub root_index: usize,
    /// Indirect `ObjectId` of the root annotation, if numbered.
    pub root_id: Option<ObjectId>,
    /// Indices of direct and transitive `/RT /R` reply annotations (excluding
    /// state-only `/Text` updates), in `/Annots` order.
    pub replies: Vec<usize>,
    /// Indices of `/RT /Group` member annotations, in `/Annots` order.
    pub group_members: Vec<usize>,
    /// Effective `Marked` state after applying all state updates in `/Annots`
    /// order.
    pub marked: MarkedState,
    /// Effective `Review` state after applying all state updates in `/Annots`
    /// order.
    pub review: ReviewState,
}

/// Groups a page's parsed [`Annot`]s into reply threads by `/IRT` and computes
/// each root annotation's effective [`MarkedState`] and [`ReviewState`].
///
/// A state is taken from a `/Text` annotation alone, as ISO 32000-2
/// (§12.5.6.4) has it: a reply of another subtype that has one
/// ([`Annot::state`]) is a reply.
///
/// An `/IRT` is followed to the annotation whose object it names, and a name
/// ([`ReplyTarget::Name`], or a dictionary's written in place) to the first of
/// `annots` whose `/NM` it is, an empty one being nobody's.
///
/// Cycles, chains past [`REPLY_DEPTH`] hops, or dangling `/IRT` targets
/// report [`Fault::InvalidReplyChain`] to `sink` and treat the affected
/// annotation as a standalone root.
pub fn resolve_threads<S: Sink<Fault> + ?Sized>(
    annots: &[Annot<'_>],
    sink: &mut S,
) -> Vec<AnnotThread> {
    let mut by_id: HashMap<ObjectId, usize> = HashMap::with_capacity(annots.len());
    let mut by_name: HashMap<&str, usize> = HashMap::new();
    for (idx, a) in annots.iter().enumerate() {
        if let Some(id) = a.id() {
            by_id.entry(id).or_insert(idx);
        }
        if let Some(name) = a.name().filter(|name| !name.is_empty()) {
            by_name.entry(name).or_insert(idx);
        }
    }
    let target_of = |idx: usize| annots[idx].markup()?.in_reply_to.as_ref();
    let find = |target: &ReplyTarget| match target {
        ReplyTarget::Object(id) => by_id.get(id).copied(),
        ReplyTarget::Inline { name } => by_name.get(name.as_deref()?).copied(),
        ReplyTarget::Name(name) => by_name.get(name.as_str()).copied(),
    };

    // Map each annotation index to `(root_index, ReplyKind)`.
    let mut root_of: Vec<usize> = (0..annots.len()).collect();
    let mut visited = HashSet::new();
    for idx in 0..annots.len() {
        let mut next = target_of(idx);
        if next.is_none() {
            continue;
        }
        // The annotations on the way, by their place in `annots`: one written
        // in the page's array itself has no number to tell it by.
        visited.clear();
        visited.insert(idx);
        let mut resolved = idx;
        let mut hops = 0usize;
        while let Some(target) = next {
            let parent =
                find(target).filter(|&parent| hops < REPLY_DEPTH && visited.insert(parent));
            let Some(parent) = parent else {
                if sink.wants() {
                    sink.fault(Place::new(annots[idx].id(), None), Fault::InvalidReplyChain);
                }
                resolved = idx;
                break;
            };
            resolved = parent;
            next = target_of(parent);
            hops += 1;
        }
        root_of[idx] = resolved;
    }

    // Popups are attached UI windows, not independent comment threads.
    let mut threads: Vec<AnnotThread> = Vec::new();
    let mut thread_pos: HashMap<usize, usize> = HashMap::new();

    for (idx, annot) in annots.iter().enumerate() {
        if matches!(annot.typed(), TypedAnnot::Popup(_)) {
            continue;
        }
        if root_of[idx] == idx {
            let pos = threads.len();
            thread_pos.insert(idx, pos);
            let mut marked = MarkedState::Unmarked;
            let mut review = ReviewState::None;
            if let Some(set) = state_set(annot) {
                apply_state(set, &mut marked, &mut review);
            }
            threads.push(AnnotThread {
                root_index: idx,
                root_id: annot.id(),
                replies: Vec::new(),
                group_members: Vec::new(),
                marked,
                review,
            });
        }
    }

    for (idx, annot) in annots.iter().enumerate() {
        let root_idx = root_of[idx];
        if root_idx == idx || matches!(annot.typed(), TypedAnnot::Popup(_)) {
            continue;
        }
        let Some(&pos) = thread_pos.get(&root_idx) else {
            continue;
        };
        let thread = &mut threads[pos];
        if let Some(set) = state_set(annot) {
            apply_state(set, &mut thread.marked, &mut thread.review);
            continue;
        }
        let kind = annot.markup().map_or(ReplyKind::Reply, |m| m.reply_kind);
        match kind {
            ReplyKind::Group => thread.group_members.push(idx),
            ReplyKind::Reply => thread.replies.push(idx),
        }
    }

    threads
}

/// The state `annot` sets on its thread: a `/Text` annotation's alone, the
/// one subtype that may have a `/State` (ISO 32000-2 §12.5.6.4 Table 175).
fn state_set<'a>(annot: &'a Annot<'_>) -> Option<&'a AnnotState> {
    match annot.typed() {
        TypedAnnot::Text(_) => annot.state(),
        _ => None,
    }
}

fn apply_state(set: &AnnotState, marked: &mut MarkedState, review: &mut ReviewState) {
    let Some(state) = set.state.as_deref() else {
        return;
    };
    match set.model.as_deref() {
        Some("Marked") => match state {
            "Marked" => *marked = MarkedState::Marked,
            "Unmarked" => *marked = MarkedState::Unmarked,
            _ => {}
        },
        Some("Review") => {
            if let Some(r) = ReviewState::parse(state) {
                *review = r;
            }
        }
        None => {
            if state == "Marked" {
                *marked = MarkedState::Marked;
            } else if state == "Unmarked" {
                *marked = MarkedState::Unmarked;
            } else if let Some(r) = ReviewState::parse(state) {
                *review = r;
            }
        }
        Some(_) => {}
    }
}
