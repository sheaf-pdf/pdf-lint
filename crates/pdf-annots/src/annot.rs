//! Core annotation wrapper (`Annot`), markup metadata (`MarkupInfo`), and page
//! `/Annots` + `/Tabs` traversal (ISO 32000-2 §12.5.2 & §12.5.6.2).

use std::collections::HashSet;
use std::fmt;

use pdf_gfx::Rect;
use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve, Value};
use pdf_semantics::action::AdditionalActions;
use pdf_semantics::info::Dated;

use crate::ap::{Appearances, read_appearances};
use crate::error::Error;
use crate::fault::Fault;
use crate::flags::AnnotFlags;
use crate::phases::phase;
use crate::replies::{ReplyKind, ReplyTarget, read_reply_target};
use crate::resolve::Reader;
use crate::style::{AnnotColor, Border, read_borders, read_color};
use crate::subtypes::{AnnotSubtype, TypedAnnot, read_typed};

/// Page tabbing order (`/Tabs` on a `/Page` dictionary, ISO 32000-2 §7.7.3.3
/// Table 31; required to be `/S` on annotated pages in PDF/UA-1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum TabOrder {
    /// `/R`: row order.
    Row,
    /// `/C`: column order.
    Column,
    /// `/S`: structure order.
    Structure,
    /// `/A`: `/Annots` array order (PDF 2.0).
    Annotations,
    /// `/W`: widget order (PDF 2.0).
    Widget,
}

impl TabOrder {
    /// Parses a `/Tabs` name byte slice.
    #[must_use]
    pub const fn from_name(name: &[u8]) -> Option<Self> {
        Some(match name {
            b"R" => Self::Row,
            b"C" => Self::Column,
            b"S" => Self::Structure,
            b"A" => Self::Annotations,
            b"W" => Self::Widget,
            _ => return None,
        })
    }
}

/// Reads the `/Tabs` entry on `page_dict`, if present.
///
/// # Errors
///
/// Returns [`Error::Unreadable`] if an indirect `/Tabs` object cannot be read.
pub fn page_tabs<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    rules: Rules,
    sink: &mut S,
) -> Result<Option<TabOrder>, Error> {
    // A name, kept by nobody: nothing a budget bounds.
    let mut reader = Reader {
        objects,
        rules,
        budget: &mut Budget::unlimited(),
        sink,
    };
    let Some(name) = reader.name_entry(page_dict, page_id, "Tabs")? else {
        return Ok(None);
    };
    match TabOrder::from_name(&name) {
        Some(tab) => Ok(Some(tab)),
        None => {
            reader.say(page_id, None, Fault::WrongType { key: "Tabs" });
            Ok(None)
        }
    }
}

/// Common entries shared by markup annotations (ISO 32000-2 §12.5.6.2 Table
/// 172).
///
/// `/T`, the author's label, is [`Annot::author`], since files give it on
/// other annotations too.
///
/// Its `Debug` implementation reports string lengths rather than subjects or
/// rich text.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub struct MarkupInfo {
    /// `/Subj`: short description of the subject being addressed.
    pub subject: Option<String>,
    /// `/CA`: constant stroking/overall opacity (`1.0` by default).
    pub opacity: f32,
    /// `/ca`: nonstroking opacity (PDF 2.0; falls back to `opacity` when
    /// absent).
    pub fill_opacity: Option<f32>,
    /// `/RC`: rich text string, if present (streams are omitted here and can be
    /// inspected via [`Annot::dict`]).
    pub rich_text: Option<String>,
    /// `/CreationDate`: when the annotation was created.
    pub created: Option<Dated>,
    /// `/Popup`: indirect `ObjectId` of the associated `/Popup` annotation.
    pub popup: Option<ObjectId>,
    /// `/IRT`: the annotation this one is in reply to, as the entry names it.
    pub in_reply_to: Option<ReplyTarget>,
    /// `/RT`: relationship to `in_reply_to` (`Reply` vs. `Group`).
    pub reply_kind: ReplyKind,
}

impl fmt::Debug for MarkupInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MarkupInfo")
            .field("subject_len", &self.subject.as_ref().map(String::len))
            .field("opacity", &self.opacity)
            .field("fill_opacity", &self.fill_opacity)
            .field("rich_text_len", &self.rich_text.as_ref().map(String::len))
            .field("created", &self.created)
            .field("popup", &self.popup)
            .field("in_reply_to", &self.in_reply_to)
            .field("reply_kind", &self.reply_kind)
            .finish()
    }
}

/// The state an annotation says it sets on the one it replies to
/// (`/StateModel` and `/State`, ISO 32000-2 §12.5.6.3 and §12.5.6.4 Table
/// 175), as written: the standard gives the two to a `/Text` annotation
/// alone, and files put them on others.
///
/// Its `Debug` implementation reports byte lengths rather than the strings.
#[derive(Clone, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct AnnotState {
    /// `/StateModel`: `"Marked"` or `"Review"` in the standard's words. `None`
    /// where a `/State` has none beside it, which the standard asks for: what
    /// to take for one is the caller's to say.
    pub model: Option<String>,
    /// `/State`: the state in that model (`"Accepted"`, `"Marked"`). `None`
    /// where a `/StateModel` has none beside it, which stands for the model's
    /// first (`"Unmarked"`, `"None"`).
    pub state: Option<String>,
}

impl fmt::Debug for AnnotState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AnnotState")
            .field("model_len", &self.model.as_ref().map(String::len))
            .field("state_len", &self.state.as_ref().map(String::len))
            .finish()
    }
}

/// Decoded PDF annotation backed by a borrowed `&'o Dict` (standalone
/// annotation object, direct dictionary, or merged Field+Widget dictionary).
///
/// Its `Debug` implementation reports counts, geometry, flags, and byte/char
/// lengths without printing `/Contents`, `/NM`, or author text.
#[derive(Clone, PartialEq)]
pub struct Annot<'o> {
    dict: &'o Dict,
    id: Option<ObjectId>,
    index: Option<usize>,
    subtype: AnnotSubtype,
    raw_rect: [f32; 4],
    rect: Rect,
    has_valid_rect: bool,
    contents: Option<String>,
    name: Option<String>,
    modified: Option<Dated>,
    flags: AnnotFlags,
    color: Option<AnnotColor>,
    border: Border,
    legacy_border: Option<[f32; 3]>,
    appearances: Option<Appearances>,
    struct_parent: Option<i32>,
    oc: Option<ObjectId>,
    additional_actions: Option<AdditionalActions>,
    author: Option<String>,
    state: Option<AnnotState>,
    markup: Option<MarkupInfo>,
    typed: TypedAnnot,
}

impl fmt::Debug for Annot<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Annot")
            .field("id", &self.id)
            .field("index", &self.index)
            .field("subtype", &self.subtype)
            .field("rect", &self.rect)
            .field("has_valid_rect", &self.has_valid_rect)
            .field("contents_len", &self.contents.as_ref().map(String::len))
            .field("name_len", &self.name.as_ref().map(String::len))
            .field("modified", &self.modified)
            .field("flags", &self.flags)
            .field("color", &self.color)
            .field("border", &self.border)
            .field("appearances", &self.appearances)
            .field("struct_parent", &self.struct_parent)
            .field("oc", &self.oc)
            .field("author_len", &self.author.as_ref().map(String::len))
            .field("state", &self.state)
            .field("markup", &self.markup)
            .field("typed", &self.typed)
            .finish()
    }
}

impl<'o> Annot<'o> {
    /// Parses a single annotation dictionary `dict` (including standalone
    /// annotations and merged Field+Widget dictionaries) without collecting
    /// non-fatal [`Fault`]s.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unreadable`] on locked/I/O/reader-cap failures,
    /// [`Error::Limit`] if an action chain or a destination tree is past
    /// pdf-semantics' constants, or [`Error::Budget`] if what it keeps, its
    /// text, points, quadrilaterals and actions, is past what's left of
    /// `budget`'s memory.
    pub fn from_dict<R: Resolve<'o>>(
        objects: R,
        dict: &'o Dict,
        id: Option<ObjectId>,
        rules: Rules,
        budget: &mut Budget,
    ) -> Result<Self, Error> {
        Self::from_dict_with(objects, dict, id, rules, budget, &mut ())
    }

    /// Parses a single annotation dictionary `dict`, reporting recoverable ISO
    /// 32000-2 departures to `sink`.
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Self::from_dict`].
    pub fn from_dict_with<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        dict: &'o Dict,
        id: Option<ObjectId>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Self, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        read_one(&mut reader, dict, id, None)
    }

    /// Underlying annotation [`Dict`].
    #[must_use]
    pub const fn dict(&self) -> &'o Dict {
        self.dict
    }

    /// Indirect `ObjectId` of this annotation, or `None` if direct.
    #[must_use]
    pub const fn id(&self) -> Option<ObjectId> {
        self.id
    }

    /// Zero-based index in the enclosing page's `/Annots` array, when read via
    /// [`page_annots`] / [`page_annots_with`].
    #[must_use]
    pub const fn index(&self) -> Option<usize> {
        self.index
    }

    /// Annotation `/Subtype`.
    #[must_use]
    pub const fn subtype(&self) -> &AnnotSubtype {
        &self.subtype
    }

    /// Normalized annotation bounding rectangle in PageSpace (`Rect::ZERO` when
    /// `/Rect` was missing or invalid).
    #[must_use]
    pub const fn rect(&self) -> Rect {
        self.rect
    }

    /// Raw 4-element `/Rect` `[a, b, c, d]` in written order (`[0.0; 4]` when
    /// missing or invalid), matching PDFium's `FPDFAnnot_GetRect`.
    #[must_use]
    pub const fn raw_rect(&self) -> [f32; 4] {
        self.raw_rect
    }

    /// Returns `true` if `/Rect` was present and parsed into four numbers.
    #[must_use]
    pub const fn has_valid_rect(&self) -> bool {
        self.has_valid_rect
    }

    /// `/Contents`: text description or comment body, if present.
    #[must_use]
    pub fn contents(&self) -> Option<&str> {
        self.contents.as_deref()
    }

    /// `/NM`: unique annotation name on the page, if present.
    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    /// `/M`: last-modified date or raw text string, if present.
    #[must_use]
    pub const fn modified(&self) -> Option<&Dated> {
        self.modified.as_ref()
    }

    /// `/F`: annotation flags bitmask.
    #[must_use]
    pub const fn flags(&self) -> AnnotFlags {
        self.flags
    }

    /// Returns `true` if this annotation is visible on screen according to its
    /// [`AnnotFlags`] and subtype.
    #[must_use]
    pub const fn is_visible_on_screen(&self) -> bool {
        self.flags.displays_on_screen(self.subtype.is_standard())
    }

    /// Returns `true` if this annotation should print according to its
    /// [`AnnotFlags`] and subtype.
    #[must_use]
    pub const fn is_printable(&self) -> bool {
        self.flags.prints(self.subtype.is_standard())
    }

    /// `/C`: annotation color (`None` when absent).
    #[must_use]
    pub const fn color(&self) -> Option<AnnotColor> {
        self.color
    }

    /// Effective [`Border`] resolved from `/BS` or `/Border`.
    #[must_use]
    pub const fn border(&self) -> &Border {
        &self.border
    }

    /// Raw 3-number `[horizontal_radius, vertical_radius, border_width]` from a
    /// `/Border` array when `/Border` has at least 3 elements (matching
    /// PDFium's `FPDFAnnot_GetBorder`).
    #[must_use]
    pub const fn legacy_border(&self) -> Option<[f32; 3]> {
        self.legacy_border
    }

    /// `/AP` appearance streams and `/AS` active state, if present.
    #[must_use]
    pub const fn appearances(&self) -> Option<&Appearances> {
        self.appearances.as_ref()
    }

    /// `/StructParent`: key in the structure tree's `/ParentTree`, if present.
    #[must_use]
    pub const fn struct_parent(&self) -> Option<i32> {
        self.struct_parent
    }

    /// `/OC`: indirect optional-content group or membership dictionary ID, if
    /// present.
    #[must_use]
    pub const fn oc(&self) -> Option<ObjectId> {
        self.oc
    }

    /// `/AA`: additional actions triggered by mouse/focus/page events, if
    /// present.
    #[must_use]
    pub const fn additional_actions(&self) -> Option<&AdditionalActions> {
        self.additional_actions.as_ref()
    }

    /// `/T`: the author's label, as a pop-up's title shows it (ISO 32000-2
    /// §12.5.6.2 Table 172), on a markup annotation, and on one of any other
    /// subtype the standard gives no `/T`, since files put one there. Where
    /// the standard gives it another meaning there's no author: a `/Movie`'s
    /// and a `/Screen`'s is the annotation's own title (§12.5.6.17,
    /// §12.5.6.18), and a `/Widget`'s, or an `/XFAWidget`'s, its form field's
    /// partial name (§12.7.4.1).
    #[must_use]
    pub fn author(&self) -> Option<&str> {
        self.author.as_deref()
    }

    /// `/StateModel` and `/State`: the state set on the annotation this one
    /// replies to, on an annotation of any subtype; `None` where it has
    /// neither. [`resolve_threads`](crate::resolve_threads) takes one from a
    /// `/Text` annotation alone, the only subtype the standard gives them to
    /// (ISO 32000-2 §12.5.6.4 Table 175).
    #[must_use]
    pub const fn state(&self) -> Option<&AnnotState> {
        self.state.as_ref()
    }

    /// Common markup metadata (`/Subj`, `/CA`, `/IRT`, `/Popup`, etc.) when
    /// `self.subtype().is_markup()`.
    #[must_use]
    pub const fn markup(&self) -> Option<&MarkupInfo> {
        self.markup.as_ref()
    }

    /// Subtype-specific decoded view.
    #[must_use]
    pub const fn typed(&self) -> &TypedAnnot {
        &self.typed
    }
}

/// Reads every dictionary annotation in `page_dict`'s `/Annots` array without
/// collecting non-fatal [`Fault`]s.
///
/// # Errors
///
/// Returns [`Error::Unreadable`] on locked/I/O/reader-cap failures,
/// [`Error::Limit`] if an action chain or a destination tree is past
/// pdf-semantics' constants, or [`Error::Budget`] if `/Annots` has more
/// entries than `budget` has work left, a unit each, or what's kept of them is
/// past what's left of its memory.
pub fn page_annots<'o, R: Resolve<'o>>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
) -> Result<Vec<Annot<'o>>, Error> {
    page_annots_with(objects, page_dict, page_id, rules, budget, &mut ())
}

/// Reads every dictionary annotation in `page_dict`'s `/Annots` array,
/// reporting recoverable ISO 32000-2 departures to `sink`.
///
/// Entries in `/Annots` that resolve to `null` (dangling references) or
/// non-dictionaries emit a [`Fault`] and are skipped, while `Annot::index()`
/// preserves each annotation's original 0-based slot in `/Annots` (matching
/// `FPDFPage_GetAnnot(page, index)`).
///
/// # Errors
///
/// Same error conditions as [`page_annots`].
pub fn page_annots_with<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<Annot<'o>>, Error> {
    let mut out = Vec::new();
    read_page(
        objects,
        page_dict,
        page_id,
        rules,
        budget,
        sink,
        |_, read| {
            out.push(read.map_err(|unread| unread.error)?);
            Ok(())
        },
    )?;
    Ok(out)
}

/// An annotation of a page that didn't read, or whose appearance didn't:
/// where [`page_annots_each`] has it in the place of an [`Annot`], and
/// [`FlattenPlan::unread`](crate::FlattenPlan::unread) lists it.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("annotation {index} of a page's /Annots doesn't read")]
#[non_exhaustive]
pub struct UnreadAnnot {
    /// Zero-based index in the page's `/Annots` array, as [`Annot::index`]
    /// is.
    pub index: usize,
    /// The number of the object it is: the one the array's element names,
    /// where that object is what doesn't read. `None` for a dictionary written
    /// in the array itself.
    pub id: Option<ObjectId>,
    /// Why: [`Error::Limit`] or [`Error::Unreadable`], for a reason that's its
    /// own ([`page_annots_each`]).
    #[source]
    pub error: Error,
}

/// The work an annotation that didn't read is charged, beside what its action
/// chains were as they were read: as many units as the longest its `/A` and
/// each entry of its `/AA` may have, as not all that was read of it before it
/// failed is charged.
const UNREAD_WORK: u64 = 20 * pdf_semantics::ACTION_CHAIN as u64;

/// Reads each dictionary annotation in `page_dict`'s `/Annots` array as
/// [`page_annots_with`] does, but goes on past one that doesn't read, which
/// is an [`UnreadAnnot`] in its place: a page with one annotation past a
/// constant, or one that names an object past the reader's caps, gives the
/// others.
///
/// What fails an annotation is [`Error::Limit`], or an [`Error::Unreadable`]
/// for a reason that's one object's: the file broke it, it's past a limit or a
/// cap, or behind a filter the reader doesn't take, or its data is held
/// nowhere. One past the reading's own bounds
/// ([`Why::Bounds`](pdf_objects::Why::Bounds)) is among them, and may be many
/// of a page's annotations, where an object stream that holds them is cut
/// off: the file opened again with larger bounds reads them. What was told of
/// an annotation before it failed is told.
///
/// # Errors
///
/// What's no annotation's own: [`Error::Unreadable`] for a password
/// ([`Why::Locked`](pdf_objects::Why::Locked)), the byte source
/// ([`Why::Source`](pdf_objects::Why::Source)) or any other reason, or
/// where `/Annots` itself doesn't read, and [`Error::Budget`] as
/// [`page_annots`] has it, where an annotation that doesn't read spends the
/// work of the longest action chains it could have.
pub fn page_annots_each<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<Result<Annot<'o>, UnreadAnnot>>, Error> {
    let mut out = Vec::new();
    read_page(
        objects,
        page_dict,
        page_id,
        rules,
        budget,
        sink,
        |budget, read| {
            if let Err(unread) = &read {
                if !unread.error.is_one_annotation_s() {
                    return Err(unread.error.clone());
                }
                budget.charge_work(UNREAD_WORK)?;
                budget.charge_memory(size_of::<Annot<'_>>())?;
            }
            out.push(read);
            Ok(())
        },
    )?;
    Ok(out)
}

/// Each dictionary annotation of `page_dict`'s `/Annots`, or why it doesn't
/// read, given to `keep` in order, whose error ends the read.
fn read_page<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    page_dict: &'o Dict,
    page_id: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
    mut keep: impl FnMut(&mut Budget, Result<Annot<'o>, UnreadAnnot>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut reader = Reader {
        objects,
        rules,
        budget,
        sink,
    };
    let Some((items, annots_id, _)) =
        reader.array_as(page_dict, page_id, "Annots", Fault::AnnotsNotArray)?
    else {
        return Ok(());
    };
    phase!(DEBUG, "page_annots", count = items.len());
    reader.budget.charge_work(items.len() as u64)?;

    let mut seen_ids = HashSet::new();
    for (index, item) in items.iter().enumerate() {
        let direct_ref = item.as_reference();
        let unread = |id, error| UnreadAnnot { index, id, error };
        let (entry, said) = match reader.element(item, annots_id, Fault::AnnotNotDict) {
            Ok(reached) => reached,
            Err(error) => {
                keep(reader.budget, Err(unread(direct_ref, error)))?;
                continue;
            }
        };
        let Some((entry_obj, entry_id)) = entry else {
            // A reference to a reference, which PDFium's rules don't follow,
            // was told as no dictionary.
            match direct_ref {
                _ if said => {}
                Some(dangling) => {
                    reader.say(annots_id, item.at(), Fault::DanglingAnnot(dangling));
                }
                None => reader.say(annots_id, item.at(), Fault::AnnotNotDict),
            }
            continue;
        };
        let Value::Dict(dict) = entry_obj.value() else {
            reader.say(entry_id, entry_obj.at(), Fault::AnnotNotDict);
            continue;
        };
        let own_id = if direct_ref.is_some() { entry_id } else { None };
        if let Some(oid) = own_id {
            if !seen_ids.insert(oid) {
                reader.say(annots_id, item.at(), Fault::DuplicateAnnot(oid));
                if rules == Rules::Iso {
                    continue;
                }
            }
        } else {
            reader.say(annots_id, item.at(), Fault::DirectAnnot);
        }
        let read = read_one(&mut reader, dict, own_id, Some(index));
        if read.is_ok() {
            reader.charge(1, size_of::<Annot<'_>>())?;
        }
        keep(reader.budget, read.map_err(|error| unread(own_id, error)))?;
    }
    Ok(())
}

fn read_one<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    dict: &'o Dict,
    id: Option<ObjectId>,
    index: Option<usize>,
) -> Result<Annot<'o>, Error> {
    let subtype = match reader.name_entry(dict, id, "Subtype")? {
        Some(name) => AnnotSubtype::from_name(&name),
        None => {
            reader.say(id, None, Fault::MissingSubtype);
            AnnotSubtype::Other(Box::default())
        }
    };

    let (raw_rect, rect, has_valid_rect) = match reader.rect4(dict, id, "Rect")? {
        Some((raw, norm)) => (raw, norm, true),
        None => {
            if dict.get(b"Rect").is_none() {
                reader.say(id, None, Fault::InvalidRect);
            }
            ([0.0; 4], Rect::new(0.0, 0.0, 0.0, 0.0), false)
        }
    };

    let contents = reader.text_entry(dict, id, "Contents")?;
    let name = reader.text_entry(dict, id, "NM")?;
    let modified = match dict.get(b"M") {
        Some(_) => reader.dated_entry(dict, id, "M")?,
        None => None,
    };
    let flags = reader
        .flags_entry(dict, id, "F")?
        .map_or(AnnotFlags::NONE, AnnotFlags::from_bits);
    let color = read_color(reader, dict, id, "C")?;
    let (legacy_border, border) = read_borders(reader, dict, id)?;
    let appearances = read_appearances(reader, dict, id)?;
    let struct_parent = reader.int_entry(dict, id, "StructParent")?;
    let oc = reader
        .dict_entry(dict, id, "OC")?
        .and_then(|(_, oc_id)| oc_id);
    let additional_actions = reader.additional_actions(dict, id)?;

    let author = match subtype {
        AnnotSubtype::Widget
        | AnnotSubtype::XfaWidget
        | AnnotSubtype::Movie
        | AnnotSubtype::Screen => None,
        _ => reader.text_entry(dict, id, "T")?,
    };
    let markup = if subtype.is_markup() {
        let subject = reader.text_entry(dict, id, "Subj")?;
        let opacity = reader
            .float_entry(dict, id, "CA")?
            .unwrap_or(1.0)
            .clamp(0.0, 1.0);
        let fill_opacity = reader
            .float_entry(dict, id, "ca")?
            .map(|v| v.clamp(0.0, 1.0));
        // A text string or a text stream (ISO 32000-2, Table 172): a
        // stream's text isn't read.
        let rich_text = if reader.holds_stream(dict, id, "RC")? {
            None
        } else {
            reader.text_entry(dict, id, "RC")?
        };
        let created = reader.dated_entry(dict, id, "CreationDate")?;
        let popup = dict.get(b"Popup").and_then(|o| o.as_reference());
        let in_reply_to = read_reply_target(reader, dict, id)?;
        let reply_kind = reader
            .name_entry(dict, id, "RT")?
            .map_or(ReplyKind::Reply, |name| ReplyKind::from_name(&name));
        Some(MarkupInfo {
            subject,
            opacity,
            fill_opacity,
            rich_text,
            created,
            popup,
            in_reply_to,
            reply_kind,
        })
    } else {
        None
    };

    let typed = read_typed(reader, &subtype, dict, id)?;
    let state = AnnotState {
        model: reader.text_entry(dict, id, "StateModel")?,
        state: reader.text_entry(dict, id, "State")?,
    };
    let state = (state != AnnotState::default()).then_some(state);

    Ok(Annot {
        dict,
        id,
        index,
        subtype,
        raw_rect,
        rect,
        has_valid_rect,
        contents,
        name,
        modified,
        flags,
        color,
        border,
        legacy_border,
        appearances,
        struct_parent,
        oc,
        additional_actions,
        author,
        state,
        markup,
        typed,
    })
}
