//! Interactive actions (`/A`, `/Next`, `/AA`, and `/OpenAction`; ISO 32000-2,
//! 7.7.2, 12.6).
//!
//! Actions appear on link and widget annotations (`/A`, `/AA`), document
//! outline items (`/A`), form fields (`/AA`), pages (`/AA`), and the document
//! catalog (`/OpenAction` and `/AA`). [`read_chain`] walks an action dictionary
//! and any `/Next` sequence or tree iteratively with cycle detection and
//! [`ACTION_CHAIN`](crate::ACTION_CHAIN) enforcement.

use std::borrow::Cow;
use std::collections::HashSet;
use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::Sink;
use pdf_objects::limits::{Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Str, Unreadable, Value, text};

use crate::dest::{Dest, Walk, locked_string, parse_dest_value, parse_explicit_array};
use crate::fault::Fault;
use crate::info::{Len, len};
use crate::limits::Caps;
use crate::script::{self, Trigger};
use crate::{ByRef, telling};

/// Standard named actions defined in ISO 32000-2, 12.6.4.12, Table 215, plus
/// viewer-specific extensions.
#[derive(Clone, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum NamedAction {
    /// `/NextPage`: navigate to the next page.
    NextPage,
    /// `/PrevPage`: navigate to the previous page.
    PrevPage,
    /// `/FirstPage`: navigate to the first page.
    FirstPage,
    /// `/LastPage`: navigate to the last page.
    LastPage,
    /// Any other viewer-defined `/N` name (e.g. `Print`, `Find`).
    Other(Box<[u8]>),
}

impl fmt::Debug for NamedAction {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NextPage => f.write_str("NextPage"),
            Self::PrevPage => f.write_str("PrevPage"),
            Self::FirstPage => f.write_str("FirstPage"),
            Self::LastPage => f.write_str("LastPage"),
            Self::Other(bytes) => f.debug_tuple("Other").field(&Len(bytes.len())).finish(),
        }
    }
}

impl NamedAction {
    /// Parses a `/Named` action `/N` name.
    #[must_use]
    pub fn from_name(name: &[u8]) -> Self {
        match name {
            b"NextPage" => Self::NextPage,
            b"PrevPage" => Self::PrevPage,
            b"FirstPage" => Self::FirstPage,
            b"LastPage" => Self::LastPage,
            other => Self::Other(Box::from(other)),
        }
    }

    /// Raw name bytes of this named action.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::NextPage => b"NextPage",
            Self::PrevPage => b"PrevPage",
            Self::FirstPage => b"FirstPage",
            Self::LastPage => b"LastPage",
            Self::Other(b) => b,
        }
    }
}

/// Typed PDF action dictionary (ISO 32000-2, 12.6.4).
///
/// Its `Debug` implementation reports byte lengths rather than URIs, file
/// paths, or scripts.
#[derive(Clone, PartialEq)]
#[non_exhaustive]
pub enum Action {
    /// `/GoTo`: jump to a destination in the current document (12.6.4.2).
    GoTo {
        /// Target destination (`/D`).
        dest: Option<Dest>,
    },
    /// `/GoToR`: jump to a destination in an external PDF file (12.6.4.3).
    GoToR {
        /// Target file path decoded from `/F` (direct string or `/UF`/`/F` in a
        /// file specification dictionary).
        file: Option<String>,
        /// Target destination (`/D`; explicit arrays use 0-based page indices).
        dest: Option<Dest>,
        /// `/NewWindow` preference, if specified.
        new_window: Option<bool>,
    },
    /// `/GoToE`: jump to a destination in an embedded file (12.6.4.4).
    GoToE {
        /// Target file specification name, if specified.
        file: Option<String>,
        /// Target destination (`/D`).
        dest: Option<Dest>,
    },
    /// `/URI`: resolve a Uniform Resource Identifier (12.6.4.8).
    Uri {
        /// Raw URI bytes from `/URI` (UTF-8 / ASCII in ISO 32000-2; preserved as
        /// bytes matching `FPDFAction_GetURIPath`). By PDFium's rules empty
        /// where `/URI` reads as none; by ISO's there's then no action.
        uri: Vec<u8>,
        /// `/IsMap`: whether to append mouse click coordinates (`false` by
        /// default).
        is_map: bool,
    },
    /// `/Named`: execute a predefined viewer action (12.6.4.12).
    Named(NamedAction),
    /// `/Launch`: launch an application or open a file (12.6.4.5).
    Launch {
        /// Target file/application path from `/F` or `/Win/F`.
        file: Option<String>,
        /// `/NewWindow` preference, if specified.
        new_window: Option<bool>,
    },
    /// `/JavaScript`: execute an ECMAScript script (12.6.4.17), whose text
    /// [`script::triggered`] finds.
    JavaScript {
        /// Whether `/JS` holds a string or stream script.
        has_script: bool,
    },
    /// `/Hide`: show or hide one or more annotations (`/H`, 12.6.4.11).
    Hide {
        /// `true` when `/H` hides the target(s) (`true` by default in PDF).
        hide: bool,
    },
    /// `/SubmitForm`: transmit form field values to a URL (12.7.6.2).
    SubmitForm {
        /// Submission destination URL/file specification, if present.
        url: Option<String>,
        /// `/Flags` bitmask (`0` by default).
        flags: u32,
    },
    /// `/ResetForm`: reset form fields to their `/DV` defaults (12.7.6.3).
    ResetForm {
        /// `/Flags` bitmask (`0` by default).
        flags: u32,
    },
    /// Any other action subtype `/S`; by PDFium's rules also a dictionary
    /// whose `/S` reads as no name, its subtype empty.
    Other(Box<[u8]>),
}

impl fmt::Debug for Action {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GoTo { dest } => f.debug_struct("GoTo").field("dest", dest).finish(),
            Self::GoToR {
                file,
                dest,
                new_window,
            } => f
                .debug_struct("GoToR")
                .field("file", &len(file))
                .field("dest", dest)
                .field("new_window", new_window)
                .finish(),
            Self::GoToE { file, dest } => f
                .debug_struct("GoToE")
                .field("file", &len(file))
                .field("dest", dest)
                .finish(),
            Self::Uri { uri, is_map } => f
                .debug_struct("Uri")
                .field("uri", &Len(uri.len()))
                .field("is_map", is_map)
                .finish(),
            Self::Named(n) => f.debug_tuple("Named").field(n).finish(),
            Self::Launch { file, new_window } => f
                .debug_struct("Launch")
                .field("file", &len(file))
                .field("new_window", new_window)
                .finish(),
            Self::JavaScript { has_script } => f
                .debug_struct("JavaScript")
                .field("has_script", has_script)
                .finish(),
            Self::Hide { hide } => f.debug_struct("Hide").field("hide", hide).finish(),
            Self::SubmitForm { url, flags } => f
                .debug_struct("SubmitForm")
                .field("url", &len(url))
                .field("flags", flags)
                .finish(),
            Self::ResetForm { flags } => f.debug_struct("ResetForm").field("flags", flags).finish(),
            Self::Other(s) => f.debug_tuple("Other").field(&Len(s.len())).finish(),
        }
    }
}

impl Action {
    /// The bytes it holds beside its own size: its strings.
    fn held(&self) -> usize {
        let text = |text: &Option<String>| text.as_ref().map_or(0, String::len);
        let name = |dest: &Option<Dest>| match dest {
            Some(Dest::Named { name, .. }) => name.len(),
            Some(Dest::Explicit(_)) | None => 0,
        };
        match self {
            Self::GoTo { dest } => name(dest),
            Self::GoToR { file, dest, .. } | Self::GoToE { file, dest } => text(file) + name(dest),
            Self::Uri { uri, .. } => uri.len(),
            Self::Launch { file, .. } => text(file),
            Self::SubmitForm { url, .. } => text(url),
            Self::Named(NamedAction::Other(name)) | Self::Other(name) => name.len(),
            Self::Named(_)
            | Self::JavaScript { .. }
            | Self::Hide { .. }
            | Self::ResetForm { .. } => 0,
        }
    }

    /// Constructs a `/URI` action [`Dict`].
    #[must_use]
    pub fn uri_dict(uri: impl Into<Vec<u8>>) -> Dict {
        let mut d = Dict::new();
        d.set("Type", Object::name("Action"));
        d.set("S", Object::name("URI"));
        d.set("URI", Object::bytes(uri.into()));
        d
    }

    /// Constructs a `/GoTo` action [`Dict`].
    #[must_use]
    pub fn goto_dict(dest: &Dest) -> Dict {
        let mut d = Dict::new();
        d.set("Type", Object::name("Action"));
        d.set("S", Object::name("GoTo"));
        d.set("D", dest.to_object());
        d
    }
}

/// Additional-actions trigger dictionary (`/AA`, ISO 32000-2, 12.6.3, Tables
/// 197–200), covering annotation, page, form-field, and document catalog
/// triggers.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct AdditionalActions {
    /// `/E`: cursor enters active area (annotation).
    pub enter: Vec<Action>,
    /// `/X`: cursor exits active area (annotation).
    pub exit: Vec<Action>,
    /// `/D`: mouse button pressed inside active area (annotation).
    pub mouse_down: Vec<Action>,
    /// `/U`: mouse button released inside active area (annotation).
    pub mouse_up: Vec<Action>,
    /// `/Fo`: widget receives input focus (annotation).
    pub focus: Vec<Action>,
    /// `/Bl`: widget loses input focus (annotation).
    pub blur: Vec<Action>,
    /// `/PO`: page is opened (annotation or page `/AA` `/O`).
    pub page_open: Vec<Action>,
    /// `/PC`: page is closed (annotation or page `/AA` `/C`).
    pub page_close: Vec<Action>,
    /// `/PV`: page becomes visible (annotation).
    pub page_visible: Vec<Action>,
    /// `/PI`: page becomes invisible (annotation).
    pub page_invisible: Vec<Action>,
    /// `/K`: keystroke / selection modification (form field).
    pub keystroke: Vec<Action>,
    /// `/F`: field formatting before display (form field).
    pub format: Vec<Action>,
    /// `/V`: field value validation on change (form field).
    pub validate: Vec<Action>,
    /// `/C`: recalculation when another field changes (form field; note page
    /// `/AA` uses `/O` and `/C`, whereas annotation/field `/AA` uses `/C` for
    /// calculate).
    pub calculate: Vec<Action>,
    /// `/WC`: before closing the document (catalog `/AA`).
    pub will_close: Vec<Action>,
    /// `/WS`: before saving the document (catalog `/AA`).
    pub will_save: Vec<Action>,
    /// `/DS`: after saving the document (catalog `/AA`).
    pub did_save: Vec<Action>,
    /// `/WP`: before printing the document (catalog `/AA`).
    pub will_print: Vec<Action>,
    /// `/DP`: after printing the document (catalog `/AA`).
    pub did_print: Vec<Action>,
}

/// Catalog `/OpenAction` entry (ISO 32000-2, 7.7.2, Table 29): either an
/// explicit destination array or an action chain.
#[derive(Debug, Clone, PartialEq)]
#[non_exhaustive]
pub enum OpenAction {
    /// Direct destination (`[page /Fit ...]` or named under `Rules::Pdfium`).
    Dest(Dest),
    /// Action chain starting at `/OpenAction`.
    Actions(Vec<Action>),
}

/// Why reading an action chain, `/AA`, or `/OpenAction` failed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// An action `/Next` chain or tree exceeded
    /// [`ACTION_CHAIN`](crate::ACTION_CHAIN).
    #[error("an action chain exceeds ACTION_CHAIN")]
    TooLong,
    /// The call's budget ran out: its work, by the actions gone through, or
    /// its memory, by what's kept of them.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object or string could not be read due to reader caps, a missing
    /// password, or an I/O failure. Its words and its `source()` are the
    /// resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

/// Reads the document catalog's `/OpenAction` entry (ISO 32000-2, 7.7.2, Table
/// 29).
///
/// # Errors
///
/// Returns [`Error::Unreadable`] on locked/capped/I/O failures,
/// [`Error::TooLong`] if an action chain exceeds
/// [`ACTION_CHAIN`](crate::ACTION_CHAIN), or [`Error::Budget`] as
/// [`read_chain`] has it.
pub fn open_action<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<OpenAction>, Error> {
    let caps = &Caps::DEFAULT;
    let Some(raw) = catalog.get(b"OpenAction") else {
        return Ok(None);
    };
    let mut w = Walk {
        objects,
        rules,
        sink,
    };
    // By PDFium's rules `GetDictFor` reads it first, through two references,
    // and then `GetArrayFor`, through one, as the form filler's open action
    // does.
    let dict = match rules {
        Rules::Pdfium => {
            let mut sink = telling(&mut *w.sink, None);
            access::dict_of_with(ByRef(&w.objects), raw, None, rules, &mut sink)?
        }
        _ => None,
    };
    if dict.is_some() {
        let chain = read_chain_inner(&mut w, raw, None, caps, budget)?;
        return Ok((!chain.is_empty()).then_some(OpenAction::Actions(chain)));
    }
    let found = match rules {
        Rules::Pdfium => {
            let read = access::direct_with(ByRef(&w.objects), raw, None, &mut ())?;
            read.filter(|read| !read.object.is_null())
                .map(|read| (read.object, read.owner))
        }
        _ => w.reached(raw, None)?,
    };
    let Some((obj, id)) = found else {
        return Ok(None);
    };
    match obj.value() {
        Value::Array(arr) => Ok(parse_explicit_array(&mut w, arr, id, obj.at(), true)?
            .map(|exp| OpenAction::Dest(Dest::Explicit(exp)))),
        Value::Dict(_) => {
            let chain = read_chain_inner(&mut w, raw, None, caps, budget)?;
            if chain.is_empty() {
                Ok(None)
            } else {
                Ok(Some(OpenAction::Actions(chain)))
            }
        }
        Value::String(_, _) | Value::Name(_) if matches!(rules, Rules::Pdfium) => {
            w.say(id, obj.at(), Fault::DestInvalid);
            Ok(parse_dest_value(&mut w, raw, None, true)?.map(OpenAction::Dest))
        }
        _ => {
            w.say(id, obj.at(), Fault::ActionInvalid);
            Ok(None)
        }
    }
}

/// Reads an action dictionary (and any `/Next` sequence or tree) rooted at
/// `root`: through its chain of references by ISO's rules; by PDFium's, the
/// first as `GetDictFor` reads the key that holds it (through two
/// references, or a stream's dictionary), and each `/Next` through one.
///
/// Each action, and each element of a `/Next` array, costs a unit of
/// `budget`'s work, and each action kept its size and its strings' in memory,
/// for the caller to give back once it lets them go
/// ([`Budget::release_memory`]): a file can name one chain, or one long
/// string, from many places.
///
/// # Errors
///
/// Returns [`Error::TooLong`] if the chain exceeds
/// [`ACTION_CHAIN`](crate::ACTION_CHAIN), [`Error::Budget`] where it's past
/// what's left of `budget`, or [`Error::Unreadable`] on locked/capped/I/O
/// failures.
pub fn read_chain<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    root: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<Action>, Error> {
    read_chain_under(objects, root, within, rules, &Caps::DEFAULT, budget, sink)
}

/// [`read_chain`], under `caps`.
pub(crate) fn read_chain_under<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    root: &'o Object,
    within: Option<ObjectId>,
    rules: Rules,
    caps: &Caps,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<Action>, Error> {
    let mut w = Walk {
        objects,
        rules,
        sink,
    };
    read_chain_inner(&mut w, root, within, caps, budget)
}

/// Reads the `/AA` additional-actions dictionary on `dict`, if present, each
/// entry's chain charged to `budget` as [`read_chain`] charges one, and the
/// [`AdditionalActions`] its size in memory.
///
/// # Errors
///
/// Same error conditions as [`read_chain`].
pub fn read_additional<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    dict: &'o Dict,
    within: Option<ObjectId>,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Option<AdditionalActions>, Error> {
    let caps = &Caps::DEFAULT;
    let mut w = Walk {
        objects,
        rules,
        sink,
    };
    let Some((aa, aa_id)) = w.dict_entry(dict, within, "AA")? else {
        return Ok(None);
    };
    budget.charge_memory(size_of::<AdditionalActions>())?;
    let mut slot = |trigger: Trigger| -> Result<Vec<Action>, Error> {
        match aa.get(trigger.key().as_bytes()) {
            Some(raw) => read_chain_inner(&mut w, raw, aa_id, caps, budget),
            None => Ok(Vec::new()),
        }
    };
    Ok(Some(AdditionalActions {
        enter: slot(Trigger::Enter)?,
        exit: slot(Trigger::Exit)?,
        mouse_down: slot(Trigger::MouseDown)?,
        mouse_up: slot(Trigger::MouseUp)?,
        focus: slot(Trigger::Focus)?,
        blur: slot(Trigger::Blur)?,
        page_open: slot(Trigger::PageOpen)?,
        page_close: slot(Trigger::PageClose)?,
        page_visible: slot(Trigger::PageVisible)?,
        page_invisible: slot(Trigger::PageInvisible)?,
        keystroke: slot(Trigger::Keystroke)?,
        format: slot(Trigger::Format)?,
        validate: slot(Trigger::Validate)?,
        calculate: slot(Trigger::Calculate)?,
        will_close: slot(Trigger::WillClose)?,
        will_save: slot(Trigger::WillSave)?,
        did_save: slot(Trigger::DidSave)?,
        will_print: slot(Trigger::WillPrint)?,
        did_print: slot(Trigger::DidPrint)?,
    }))
}

/// An action's file specification (`/F`; ISO 32000-2, 7.11.3) as a path to
/// show, reading `/UF` first, then `/F`, `/DOS`, `/Unix`, or `/Mac` (matching
/// PDFium's `CPDF_FileSpec::GetFileName`).
fn read_file_spec<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    raw: &'o Object,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<String>, Unreadable> {
    let Some((obj, id)) = w.reached(raw, within)? else {
        return Ok(None);
    };
    match obj.value() {
        Value::String(Str::Bytes(bytes), _) => Ok(Some(text::decode_str(bytes, w.rules))),
        Value::String(Str::Encrypted(_), _) => Err(locked_string(id, key)),
        Value::Dict(fs) => {
            for sub in ["UF", "F", "DOS", "Unix", "Mac"] {
                if let Some(val) = text_entry(w, fs, id, sub)? {
                    return Ok(Some(val));
                }
            }
            Ok(None)
        }
        _ => {
            w.say(id, obj.at(), Fault::ActionWrongType { key });
            Ok(None)
        }
    }
}

fn read_chain_inner<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    root: &'o Object,
    within: Option<ObjectId>,
    caps: &Caps,
    budget: &mut Budget,
) -> Result<Vec<Action>, Error> {
    let mut out = Vec::new();
    walk_chain(w, root, within, caps, budget, |w, budget, d, id| {
        let action = parse_single_action(w, d, id)?;
        if let Some(action) = &action {
            budget.charge_memory(size_of::<Action>() + action.held())?;
        }
        let read = action.is_some();
        out.extend(action);
        Ok(read)
    })?;
    Ok(out)
}

/// Walks the actions of the chain at `root`, written in object `within`,
/// each action's dictionary and the object it's in given to `each`, in the
/// order they run: an action, then what its `/Next` names (12.6.2). `each`
/// says whether the action counts towards `caps`' length of a chain, past
/// which it's the error; an object reached again isn't read again. The root
/// and each `/Next` and element of one gone to costs a unit of `budget`'s work.
pub(crate) fn walk_chain<'s, 'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'s, R, S>,
    root: &'o Object,
    within: Option<ObjectId>,
    caps: &Caps,
    budget: &mut Budget,
    mut each: impl FnMut(
        &mut Walk<'s, R, S>,
        &mut Budget,
        &'o Dict,
        Option<ObjectId>,
    ) -> Result<bool, Error>,
) -> Result<(), Error> {
    let mut counted = 0;
    let mut visited: HashSet<ObjectId> = HashSet::new();
    let mut stack: Vec<(&'o Object, Option<ObjectId>)> = Vec::new();
    // The action `d`, in object `id`, given, and its `/Next` put on the stack.
    let mut action = |w: &mut Walk<'s, R, S>,
                      budget: &mut Budget,
                      d: &'o Dict,
                      id: Option<ObjectId>,
                      stack: &mut Vec<(&'o Object, Option<ObjectId>)>|
     -> Result<(), Error> {
        if counted >= caps.action_chain {
            return Err(Error::TooLong);
        }
        counted += usize::from(each(w, budget, d, id)?);
        if let Some(next) = d.get(b"Next") {
            stack.push((next, id));
        }
        Ok(())
    };
    if w.rules == Rules::Pdfium {
        // By PDFium's rules the first action is read as `GetDictFor` reads
        // the key that holds it: a dictionary through two references, or a
        // stream's; `/Next` and its elements through one, as
        // `GetDirectObjectFor` and `GetDictAt` read them.
        budget.charge_work(1)?;
        if let Some((d, id)) = w.entries().dict_of(root, within, Fault::ActionInvalid)? {
            visited.extend(root.as_reference().and(id));
            action(w, budget, d, id, &mut stack)?;
        }
    } else {
        stack.push((root, within));
    }

    while let Some((raw, parent_id)) = stack.pop() {
        budget.charge_work(1)?;
        let Some((obj, id)) = w.reached(raw, parent_id)? else {
            continue;
        };
        // One written in place is in an object read already, and is no
        // object of its own to reach again.
        if let Some(oid) = raw.as_reference().and(id)
            && !visited.insert(oid)
        {
            w.say(parent_id, raw.at(), Fault::ActionInvalid);
            continue;
        }
        match obj.value() {
            Value::Dict(d) => action(w, budget, d, id, &mut stack)?,
            Value::Array(arr) => {
                for item in arr.iter().rev() {
                    stack.push((item, id));
                }
            }
            _ => {
                w.say(id, obj.at(), Fault::ActionInvalid);
            }
        }
    }
    Ok(())
}

fn parse_single_action<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    d: &'o Dict,
    id: Option<ObjectId>,
) -> Result<Option<Action>, Unreadable> {
    let Some(s) = name_entry(w, d, id, "S")? else {
        w.say(id, None, Fault::ActionInvalid);
        // PDFium takes any dictionary for an action, of a type it doesn't
        // know where its `/S` reads as no name (`CPDF_Action::GetType`).
        return Ok((w.rules == Rules::Pdfium).then(|| Action::Other(Box::default())));
    };
    let action = match s {
        b"GoTo" => {
            let dest = match d.get(b"D") {
                Some(raw) => parse_dest_value(w, raw, id, true)?,
                None => {
                    w.say(id, None, Fault::ActionInvalid);
                    None
                }
            };
            Action::GoTo { dest }
        }
        b"GoToR" => {
            let file = match d.get(b"F") {
                Some(f) => read_file_spec(w, f, id, "F")?,
                None => {
                    w.say(id, None, Fault::ActionInvalid);
                    None
                }
            };
            let dest = match d.get(b"D") {
                Some(raw) => parse_dest_value(w, raw, id, false)?,
                None => None,
            };
            let new_window = unread_bool_entry(w, d, id, "NewWindow")?;
            Action::GoToR {
                file,
                dest,
                new_window,
            }
        }
        b"GoToE" => {
            let file = match d.get(b"F") {
                Some(f) => read_file_spec(w, f, id, "F")?,
                None => None,
            };
            let dest = match d.get(b"D") {
                Some(raw) => parse_dest_value(w, raw, id, false)?,
                None => None,
            };
            Action::GoToE { file, dest }
        }
        b"URI" => {
            // PDFium keeps a URI action whose `/URI` reads as none, its
            // URI empty (`CPDF_Action::GetURI`).
            let uri = match byte_string_entry(w, d, id, "URI")? {
                Some(uri) => uri.into_owned(),
                None if w.rules == Rules::Pdfium => {
                    w.say(id, None, Fault::ActionInvalid);
                    Vec::new()
                }
                None => {
                    w.say(id, None, Fault::ActionInvalid);
                    return Ok(None);
                }
            };
            let is_map = unread_bool_entry(w, d, id, "IsMap")?.unwrap_or(false);
            Action::Uri { uri, is_map }
        }
        b"Named" => {
            let Some(n) = word_entry(w, d, id, "N")? else {
                w.say(id, None, Fault::ActionInvalid);
                return Ok(None);
            };
            Action::Named(NamedAction::from_name(&n))
        }
        b"Launch" => {
            let mut file = match d.get(b"F") {
                Some(f) => read_file_spec(w, f, id, "F")?,
                None => None,
            };
            if file.is_none()
                && let Some((win, win_id)) = w.dict_entry(d, id, "Win")?
                && let Some(wf) = win.get(b"F")
            {
                file = read_file_spec(w, wf, win_id, "F")?;
            }
            let new_window = unread_bool_entry(w, d, id, "NewWindow")?;
            Action::Launch { file, new_window }
        }
        b"JavaScript" => {
            let has_script = script::of_action(w, d, id)?.is_some();
            Action::JavaScript { has_script }
        }
        b"Hide" => {
            let hide = bool_entry(w, d, id, "H")?.unwrap_or(true);
            Action::Hide { hide }
        }
        b"SubmitForm" => {
            let url = match d.get(b"F") {
                Some(f) => read_file_spec(w, f, id, "F")?,
                None => None,
            };
            let flags = flags_entry(w, d, id, "Flags")?;
            Action::SubmitForm { url, flags }
        }
        b"ResetForm" => {
            let flags = flags_entry(w, d, id, "Flags")?;
            Action::ResetForm { flags }
        }
        other => Action::Other(Box::from(other)),
    };
    Ok(Some(action))
}

/// `key` as a name (`GetNameFor`: in place by PDFium's rules).
pub(crate) fn name_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<&'o [u8]>, Unreadable> {
    w.entries()
        .name(dict, within, key, Fault::ActionWrongType { key })
}

/// `key` as a word: a name by ISO's rules, a byte string by PDFium's
/// (`GetByteStringFor`, one reference).
fn word_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<Cow<'o, [u8]>>, Unreadable> {
    let wrong = Fault::ActionWrongType { key };
    if w.rules == Rules::Iso {
        return Ok(w
            .entries()
            .name(dict, within, key, wrong)?
            .map(Cow::Borrowed));
    }
    w.entries().byte_string(dict, within, key, wrong)
}

/// `key` as a boolean (`GetBooleanFor`: in place by PDFium's rules).
fn bool_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<bool>, Unreadable> {
    w.entries()
        .bool(dict, within, key, Fault::ActionWrongType { key })
}

/// `key` as a boolean PDFium reads no getter of (`/NewWindow`, `/IsMap`):
/// through its references, as ISO 32000-2 reads it, by either rules.
fn unread_bool_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<bool>, Unreadable> {
    let wrong = Fault::ActionWrongType { key };
    w.entries().bool_by(dict, within, key, Rules::Iso, wrong)
}

/// `key` as a word of flags: by PDFium's rules an integer (`GetIntegerFor`,
/// 0 where it reads as none), by ISO's any integer, its low 32 bits.
fn flags_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<u32, Unreadable> {
    let wrong = Fault::ActionWrongType { key };
    if w.rules == Rules::Iso {
        let mut sink = telling(&mut *w.sink, Some(wrong));
        let objects = ByRef(&w.objects);
        let read = access::i64_for_with(objects, dict, within, key.as_bytes(), w.rules, &mut sink)?;
        return Ok(read.unwrap_or(0) as i32 as u32);
    }
    Ok(w.entries().integer(dict, within, key, wrong)?.unwrap_or(0) as u32)
}

/// `key` as a string, decoded: through one reference by PDFium's rules, as
/// `CPDF_FileSpec::GetFileName` reads a file name (`GetDirectObjectFor`),
/// and its chain by ISO's; any other type none, and told.
fn text_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<String>, Unreadable> {
    let Some(found) = w.entries().entry(dict, within, key)? else {
        return Ok(None);
    };
    match found.object.value() {
        Value::String(Str::Bytes(bytes), _) => Ok(Some(text::decode_str(bytes, w.rules))),
        Value::String(Str::Encrypted(_), _) => Err(locked_string(found.owner, key)),
        Value::Null => Ok(None),
        _ => {
            w.say(
                found.owner,
                found.object.at(),
                Fault::ActionWrongType { key },
            );
            Ok(None)
        }
    }
}

/// `key` as a byte string: by ISO's rules a string, by PDFium's
/// (`GetByteStringFor`, one reference) a name's bytes, or a number's or a
/// boolean's text, too.
fn byte_string_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<Cow<'o, [u8]>>, Unreadable> {
    let wrong = Fault::ActionWrongType { key };
    if w.rules == Rules::Iso {
        let mut sink = telling(&mut *w.sink, Some(wrong));
        let objects = ByRef(&w.objects);
        let read =
            access::string_for_with(objects, dict, within, key.as_bytes(), w.rules, &mut sink)?;
        return Ok(read.map(Cow::Borrowed));
    }
    w.entries().byte_string(dict, within, key, wrong)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::limits::{Bounds, Budget};
    use pdf_objects::pdf_tokenizer::Rules;
    use pdf_objects::{Object, ObjectId, dict};

    use super::{
        Action, AdditionalActions, Error, NamedAction, OpenAction, open_action, read_additional,
        read_chain, read_chain_under,
    };
    use crate::Fault;
    use crate::dest::Dest;
    use crate::limits::Caps;

    #[test]
    fn action_types_are_send_sync_and_debug_hygienic() {
        fn check<T: Send + Sync>() {}
        check::<NamedAction>();
        check::<Action>();
        check::<AdditionalActions>();
        check::<OpenAction>();
        check::<Error>();

        // A `Debug` is bounded: a URI or a file past 64 bytes never whole.
        let long = crate::hygiene::long();
        let a = Action::Uri {
            uri: long.clone().into_bytes(),
            is_map: false,
        };
        let b = Action::Launch {
            file: Some(long),
            new_window: Some(true),
        };
        crate::hygiene::bounded("Action", &format!("{a:?} {b:?}"));
    }

    /// What a chain's actions keep is charged, a string the file holds once
    /// for each that names it, and each action and element gone to is a unit
    /// of work, one that's no action among them.
    #[test]
    fn a_chain_is_charged_for_what_it_keeps_and_goes_through() {
        let uri = ObjectId::new(1, 0);
        let act = || dict! { "S" => Object::name("URI"), "URI" => uri };
        let mut first = act();
        let next = [act(), act(), act()].map(Object::from);
        first.set(
            "Next",
            [&next[..], &[Object::from(7), Object::from(7)]].concat(),
        );
        let objects = BTreeMap::from([(uri, Object::bytes(vec![b'u'; 1_000]))]);
        let root = Object::from(first);
        for rules in [Rules::Iso, Rules::Pdfium] {
            let read = |bounds: Bounds| {
                let mut budget = bounds.budget();
                let read = read_chain(&objects, &root, None, rules, &mut budget, &mut ());
                (read, budget.work_used(), budget.memory_used())
            };
            let (chain, work, memory) = read(Bounds::DEFAULT);
            assert_eq!(chain.unwrap().len(), 4);
            // The root, its array and the array's five.
            assert_eq!((work, memory), (7, 4 * (size_of::<Action>() + 1_000)));
            for less in [
                Bounds::DEFAULT.with_work(work - 1),
                Bounds::DEFAULT.with_memory(memory - 1),
            ] {
                assert!(matches!(read(less).0, Err(Error::Budget(_))), "{rules:?}");
            }
        }
    }

    #[test]
    fn cyclic_next_chain_cap_and_open_action() {
        let a1 = ObjectId::new(1, 0);
        let a2 = ObjectId::new(2, 0);
        let mut objects = BTreeMap::new();
        objects.insert(
            a1,
            Object::from(dict! {
                "S" => Object::name("URI"),
                "URI" => Object::text("https://a.example"),
                "Next" => a2,
            }),
        );
        objects.insert(
            a2,
            Object::from(dict! {
                "S" => Object::name("Named"),
                "N" => Object::name("LastPage"),
                "Next" => a1,
            }),
        );
        let mut faults = Vec::new();
        let chain = read_chain(
            &objects,
            &Object::from(a1),
            None,
            Rules::Pdfium,
            &mut Budget::default(),
            &mut faults,
        )
        .unwrap();
        assert_eq!(chain.len(), 2);
        assert!(faults.iter().any(|(_, f)| *f == Fault::ActionInvalid));

        let mut small = Caps::DEFAULT;
        small.action_chain = 1;
        assert_eq!(
            read_chain_under(
                &objects,
                &Object::from(a1),
                None,
                Rules::Pdfium,
                &small,
                &mut Budget::default(),
                &mut ()
            ),
            Err(Error::TooLong)
        );

        let cat_dest = dict! {
            "OpenAction" => vec![Object::from(ObjectId::new(5, 0)), Object::name("Fit")],
        };
        assert_eq!(
            open_action(
                &objects,
                &cat_dest,
                Rules::Iso,
                &mut Budget::default(),
                &mut ()
            )
            .unwrap(),
            Some(OpenAction::Dest(Dest::fit(ObjectId::new(5, 0))))
        );

        let with_aa = dict! {
            "AA" => dict! {
                "WC" => a1,
            },
        };
        let aa = read_additional(
            &objects,
            &with_aa,
            None,
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        )
        .unwrap()
        .unwrap();
        assert_eq!(aa.will_close.len(), 2);
    }

    /// A `/Next` written in place, a dictionary, an array, or one in the
    /// other, is read though it's in the object of the action that names it;
    /// one back to that object is still a loop.
    #[test]
    fn a_next_written_in_place_in_a_numbered_action_is_read() {
        let named = |name: &str| dict! { "S" => Object::name("Named"), "N" => Object::name(name) };
        let mut inner = named("FirstPage");
        inner.set("Next", ObjectId::new(1, 0));
        let mut third = named("LastPage");
        third.set("Next", vec![Object::from(inner)]);
        let mut second = named("NextPage");
        second.set("Next", ObjectId::new(2, 0));
        let mut first = named("PrevPage");
        first.set("Next", vec![Object::from(second), Object::reference(2)]);
        let objects = BTreeMap::from([
            (ObjectId::new(1, 0), Object::from(first)),
            (ObjectId::new(2, 0), Object::from(third)),
        ]);
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut told = Vec::new();
            let root = Object::reference(1);
            let read = read_chain(
                &objects,
                &root,
                None,
                rules,
                &mut Budget::default(),
                &mut told,
            )
            .unwrap();
            let names = [
                NamedAction::PrevPage,
                NamedAction::NextPage,
                NamedAction::LastPage,
                NamedAction::FirstPage,
            ];
            assert_eq!(read, names.map(Action::Named), "{rules:?}");
            // Object 1 again, and 2 again.
            let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
            assert_eq!(told, [Fault::ActionInvalid; 2], "{rules:?}");
        }
    }

    /// By PDFium's rules an action's dictionary is read as `GetDictFor`
    /// reads the key that holds it, through two references, and each
    /// `/Next` through one; an `/OpenAction` as the form filler reads it,
    /// a dictionary through two and then an array through one. By ISO's
    /// each through its chain. And PDFium keeps a dictionary whose `/S`
    /// reads as no name, of a type it doesn't know, and a URI action whose
    /// `/URI` reads as none, its URI empty, where ISO's have no action.
    #[test]
    fn an_action_is_read_as_pdfium_s_getter_for_its_key_reads_it() {
        let uri = |n: u32| {
            dict! {
                "S" => Object::name("URI"),
                "URI" => Object::text("https://a.example"),
                "Next" => Object::reference(n),
            }
        };
        let objects = BTreeMap::from([
            (ObjectId::new(1, 0), Object::reference(2)),
            (ObjectId::new(2, 0), Object::from(uri(3))),
            (ObjectId::new(3, 0), Object::reference(4)),
            (ObjectId::new(4, 0), Object::from(uri(9))),
            (ObjectId::new(5, 0), Object::reference(6)),
            (
                ObjectId::new(6, 0),
                Object::from(vec![Object::reference(2), Object::name("Fit")]),
            ),
        ]);
        let read = |root: u32, rules| {
            let root = Object::reference(root);
            read_chain(
                &objects,
                &root,
                None,
                rules,
                &mut Budget::default(),
                &mut (),
            )
            .unwrap()
            .len()
        };
        // Two references to the first, and two to the `/Next`.
        assert_eq!((read(1, Rules::Pdfium), read(1, Rules::Iso)), (1, 2));
        let open = |root: u32, rules| {
            let catalog = dict! { "OpenAction" => Object::reference(root) };
            open_action(&objects, &catalog, rules, &mut Budget::default(), &mut ()).unwrap()
        };
        assert!(matches!(open(1, Rules::Pdfium), Some(OpenAction::Actions(a)) if a.len() == 1));
        assert!(matches!(open(1, Rules::Iso), Some(OpenAction::Actions(a)) if a.len() == 2));
        assert_eq!(open(5, Rules::Pdfium), None);
        assert!(matches!(open(5, Rules::Iso), Some(OpenAction::Dest(_))));

        let no_name = dict! { "S" => Object::reference(9) };
        let no_uri = dict! { "S" => Object::name("URI"), "URI" => Object::reference(9) };
        for (written, pdfium) in [
            (no_name, Action::Other(Box::default())),
            (
                no_uri,
                Action::Uri {
                    uri: Vec::new(),
                    is_map: false,
                },
            ),
        ] {
            let written = Object::from(written);
            let mut told = Vec::new();
            let read = read_chain(
                &objects,
                &written,
                None,
                Rules::Pdfium,
                &mut Budget::default(),
                &mut told,
            );
            assert_eq!(read.unwrap(), [pdfium]);
            assert!(told.iter().any(|(_, fault)| *fault == Fault::ActionInvalid));
            let read = read_chain(
                &objects,
                &written,
                None,
                Rules::Iso,
                &mut Budget::default(),
                &mut (),
            );
            assert_eq!(read.unwrap(), []);
        }
    }

    /// A boolean PDFium has no getter for, `/IsMap` and `/NewWindow`, is read
    /// through its references by either rules, as ISO 32000-2 reads it; `/H`,
    /// which `GetBooleanFor` reads, where it's written by PDFium's.
    #[test]
    fn a_boolean_pdfium_reads_no_getter_of_is_read_as_iso_reads_it() {
        let objects = BTreeMap::from([
            (ObjectId::new(1, 0), Object::from(true)),
            (ObjectId::new(2, 0), Object::from(false)),
        ]);
        let uri = dict! {
            "S" => Object::name("URI"),
            "URI" => Object::text("https://a.example"),
            "IsMap" => Object::reference(1),
        };
        let launch = dict! {
            "S" => Object::name("Launch"),
            "F" => Object::text("a.pdf"),
            "NewWindow" => Object::reference(1),
        };
        let hide = dict! { "S" => Object::name("Hide"), "H" => Object::reference(2) };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut told = Vec::new();
            let mut read = |written: pdf_objects::Dict| {
                let written = Object::from(written);
                read_chain(
                    &objects,
                    &written,
                    None,
                    rules,
                    &mut Budget::default(),
                    &mut told,
                )
                .unwrap()
            };
            let uri = read(uri.clone());
            let launch = read(launch.clone());
            let hide = read(hide.clone());
            assert!(
                matches!(uri[..], [Action::Uri { is_map: true, .. }]),
                "{rules:?}"
            );
            assert!(
                matches!(
                    launch[..],
                    [Action::Launch {
                        new_window: Some(true),
                        ..
                    }]
                ),
                "{rules:?}"
            );
            let hidden = rules == Rules::Pdfium;
            assert_eq!(hide, [Action::Hide { hide: hidden }], "{rules:?}");
            let wrong = Fault::ActionWrongType { key: "H" };
            let wanted: &[Fault] = if hidden { &[wrong] } else { &[] };
            let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
            assert_eq!(told, wanted, "{rules:?}");
        }
    }
}
