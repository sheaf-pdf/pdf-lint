//! Scripts: the ECMAScript a JavaScript action holds (ISO 32000-2,
//! 12.6.4.17), and the document's own (`/Names /JavaScript`; 7.7.4).
//!
//! Finding a script and reading its text are two calls. [`triggered`] gives
//! the scripts an annotation's, a field's, an outline item's or the catalog's
//! actions run on one [`Trigger`], and [`document`] those a viewer runs as it
//! opens the file; each is a [`Script`], which says where the script is and
//! holds none of it. [`Script::text`] decodes it, within a budget: a file can
//! name one large script from every field it has, so a caller that wants few
//! of them pays for few.
//!
//! What's given is the file's text and untrusted: nothing here runs it,
//! parses it, or says what it does.
//!
//! ```
//! use std::collections::BTreeMap;
//!
//! use pdf_semantics::pdf_objects::limits::Budget;
//! use pdf_semantics::pdf_objects::pdf_tokenizer::Rules;
//! use pdf_semantics::pdf_objects::{Object, ObjectId, Unreadable, WithStreams, dict};
//! use pdf_semantics::script::{Trigger, triggered};
//!
//! // A field that formats its value by one script, a stream.
//! let field = dict! {
//!     "AA" => dict! {
//!         "F" => dict! { "S" => Object::name("JavaScript"), "JS" => Object::reference(4) },
//!     },
//! };
//! let objects = BTreeMap::from([(ObjectId::new(4, 0), Object::stream(dict! {}))]);
//! let streams = |_: ObjectId, _: usize| Ok::<_, Unreadable>(b"AFNumber_Format(2)".to_vec());
//! let file = WithStreams::new(&objects, streams);
//!
//! let budget = &mut Budget::default();
//! let (iso, format) = (Rules::Iso, Trigger::Format);
//! let found = triggered(&file, &field, None, format, iso, budget, &mut ()).unwrap();
//! assert_eq!(found[0].id(), Some(ObjectId::new(4, 0)));
//! let text = found[0].text(&file, iso, budget, &mut ()).unwrap();
//! assert_eq!(text.as_deref(), Some("AFNumber_Format(2)"));
//! let none = triggered(&file, &field, None, Trigger::Keystroke, iso, budget, &mut ());
//! assert!(none.unwrap().is_empty());
//! ```

use std::fmt;

use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{self, Budget, BudgetExhausted, Refused};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{
    Data, Dict, ObjectId, Resolve, Span, Str, Stream, Streams, Unreadable, Value, Why, text,
};

use crate::ByRef;
use crate::action::{self, name_entry, walk_chain};
use crate::dest::{TreeSink, Walk, locked_string};
use crate::fault::Fault;
use crate::info::Len;
use crate::limits::Caps;
use crate::tree::{Capped, names};

/// Where a script is: a JavaScript action's `/JS`, a text string or a text
/// stream (12.6.4.17, Table 221). It borrows the file's objects and is
/// `Copy`, nothing of it decoded until [`text`](Self::text) is called.
///
/// Its `Debug` gives where it is and its length as the file holds it, never
/// its text.
#[derive(Clone, Copy, PartialEq)]
pub struct Script<'o> {
    /// The numbered object `held` is in, or is.
    id: Option<ObjectId>,
    /// Where it's written.
    at: Option<Span>,
    held: Held<'o>,
}

/// What holds a script.
#[derive(Clone, Copy, PartialEq)]
enum Held<'o> {
    /// A string, its bytes.
    String(&'o [u8]),
    /// A stream, by its number.
    Stream(ObjectId, &'o Stream),
}

impl fmt::Debug for Script<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut shown = f.debug_struct("Script");
        shown.field("id", &self.id).field("at", &self.at);
        match self.held {
            Held::String(bytes) => shown.field("string", &Len(bytes.len())),
            Held::Stream(_, stream) => match &stream.data {
                Data::At(span) => shown.field("stream", &Len(span.len())),
                Data::Bytes(bytes) => shown.field("stream", &Len(bytes.len())),
                _ => shown.field("stream", &"unplaced"),
            },
        };
        shown.finish()
    }
}

impl Script<'_> {
    /// The numbered object it's in: its stream's own number, or that of the
    /// object its string is written in, none where that isn't numbered. Two
    /// scripts of one stream have one number, two strings of one object too.
    #[must_use]
    pub const fn id(&self) -> Option<ObjectId> {
        self.id
    }

    /// Its text, decoded by `rules`: a string's bytes, or its stream's data,
    /// asked of `objects`, read as a text string (7.9.2.2, 7.9.3), UTF-16BE or
    /// UTF-8 where a mark says so and else `PDFDocEncoding`.
    ///
    /// None where its stream is gone without: the file broke its data, or it's
    /// behind a filter `objects` don't take
    /// ([`Unreadable::goes_without`]), told as [`Fault::Damaged`]. An empty
    /// script is an empty text.
    ///
    /// Its bytes are at most `budget`'s
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes), a string's
    /// too, and its text is charged to `budget`'s memory, for the caller to
    /// give back once it lets it go ([`Budget::release_memory`]).
    ///
    /// # Errors
    ///
    /// [`Error::Unreadable`] for one past `budget`'s `stream_bytes`
    /// ([`Why::Limit`]), its [`Unreadable::id`] `0 0`, which is no object's,
    /// where [`id`](Self::id) is none, and for a stream that doesn't read for the reader's
    /// own reason; [`Error::Budget`] past what's left of `budget`'s memory, or
    /// where the work of a decode that failed is past what's left of its work.
    pub fn text<R: Streams, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<String>, Error> {
        match self.held {
            Held::String(bytes) => {
                if bytes.len() > budget.stream_limit() {
                    let cap = budget.stream_bytes();
                    let message = match self.id {
                        Some(id) => format!("a script in {id} R is past {cap} bytes"),
                        None => format!("a script is past {cap} bytes"),
                    };
                    let id = self.id.unwrap_or(ObjectId::new(0, 0));
                    let past = Unreadable::new(id, Why::Limit, message);
                    return Err(Refused::past(budget, id, Some(past)).into());
                }
                let text = text::decode_str(bytes, rules);
                budget.charge_memory(text.len())?;
                Ok(Some(text))
            }
            Held::Stream(id, _) => {
                let data = match limits::decoded_charged(&objects, id, budget) {
                    Ok(data) => data,
                    Err(Refused::Unreadable(unreadable)) if unreadable.goes_without() => {
                        if sink.wants() {
                            sink.fault(Place::new(self.id, self.at), Fault::Damaged { id });
                        }
                        return Ok(None);
                    }
                    Err(refused) => return Err(refused.into()),
                };
                let text = text::decode_str(&data, rules);
                // The data is held until here, beside its text.
                let charged = budget.charge_memory(text.len());
                budget.release_memory(data.len());
                charged?;
                Ok(Some(text))
            }
        }
    }
}

/// What sets off an action: the holder's own `/A`, or one entry of its
/// additional actions, `/AA` (12.6.3, Tables 197 to 200), as
/// [`action::AdditionalActions`] has them.
///
/// A page's own `/O` and `/C`, run as it opens and closes, aren't among them:
/// by [`Calculate`](Self::Calculate) `/C` is read as a field's.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Trigger {
    /// `/A`: the holder activated, as an annotation or an outline item
    /// clicked.
    Activate,
    /// `/AA /E`: the cursor enters an annotation.
    Enter,
    /// `/AA /X`: the cursor leaves an annotation.
    Exit,
    /// `/AA /D`: the mouse button is pressed in an annotation.
    MouseDown,
    /// `/AA /U`: the mouse button is released in an annotation.
    MouseUp,
    /// `/AA /Fo`: a widget takes the input focus.
    Focus,
    /// `/AA /Bl`: a widget loses the input focus.
    Blur,
    /// `/AA /PO`: an annotation's page is opened.
    PageOpen,
    /// `/AA /PC`: an annotation's page is closed.
    PageClose,
    /// `/AA /PV`: an annotation's page becomes visible.
    PageVisible,
    /// `/AA /PI`: an annotation's page is no longer visible.
    PageInvisible,
    /// `/AA /K`: a field's text or selection is changed by the user.
    Keystroke,
    /// `/AA /F`: a field's value is about to be shown.
    Format,
    /// `/AA /V`: a field's value is changed.
    Validate,
    /// `/AA /C`: a field's value is calculated anew, as another field's
    /// changes.
    Calculate,
    /// `/AA /WC`: the document is about to be closed (the catalog's).
    WillClose,
    /// `/AA /WS`: the document is about to be saved (the catalog's).
    WillSave,
    /// `/AA /DS`: the document was saved (the catalog's).
    DidSave,
    /// `/AA /WP`: the document is about to be printed (the catalog's).
    WillPrint,
    /// `/AA /DP`: the document was printed (the catalog's).
    DidPrint,
}

impl Trigger {
    /// The key its action is under: of the holder for
    /// [`Activate`](Self::Activate), else of its `/AA`.
    pub(crate) const fn key(self) -> &'static str {
        match self {
            Trigger::Activate => "A",
            Trigger::Enter => "E",
            Trigger::Exit => "X",
            Trigger::MouseDown => "D",
            Trigger::MouseUp => "U",
            Trigger::Focus => "Fo",
            Trigger::Blur => "Bl",
            Trigger::PageOpen => "PO",
            Trigger::PageClose => "PC",
            Trigger::PageVisible => "PV",
            Trigger::PageInvisible => "PI",
            Trigger::Keystroke => "K",
            Trigger::Format => "F",
            Trigger::Validate => "V",
            Trigger::Calculate => "C",
            Trigger::WillClose => "WC",
            Trigger::WillSave => "WS",
            Trigger::DidSave => "DS",
            Trigger::WillPrint => "WP",
            Trigger::DidPrint => "DP",
        }
    }
}

/// Why a script's text ([`Script::text`]) or the document's scripts
/// ([`document`]) didn't read.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call's budget ran out: its memory, by the texts and the scripts
    /// kept, or its work.
    #[error(transparent)]
    Budget(#[from] BudgetExhausted),
    /// An object, or a script's data, doesn't read for the reader's own
    /// reason, or the script is past the budget's `stream_bytes`
    /// ([`Why::Limit`]). Its words and its `source()` are the resolver's.
    #[error(transparent)]
    Unreadable(#[from] Unreadable),
}

impl From<Refused> for Error {
    fn from(refused: Refused) -> Error {
        match refused {
            Refused::Budget(exhausted) => Error::Budget(exhausted),
            Refused::Unreadable(unreadable) => Error::Unreadable(unreadable),
        }
    }
}

/// The scripts `trigger` runs of `holder`, a dictionary in object `within`:
/// an annotation, a field, an outline item or the catalog. They're those of
/// each JavaScript action of the chain under its key, in the order
/// [`action::read_chain`] gives the chain's actions; none where there's no
/// such chain, or no script in it. One with no `/JS`, or whose `/JS` is
/// neither a string nor a stream, has none, and is told
/// ([`Fault::ActionInvalid`], [`Fault::ActionWrongType`]).
///
/// Nothing is decoded, and of the chain's other actions only the type is
/// read. The chain costs the work [`action::read_chain`] has it cost, whatever
/// its actions' types, and each script given its size in memory.
///
/// # Errors
///
/// As [`action::read_chain`] fails: [`action::Error::TooLong`] past
/// [`ACTION_CHAIN`](crate::ACTION_CHAIN) actions, whatever their type,
/// [`action::Error::Budget`] past what's left of `budget`, and
/// [`action::Error::Unreadable`] for an object that doesn't read for the
/// reader's own reason, a script a password would open among them.
pub fn triggered<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    holder: &'o Dict,
    within: Option<ObjectId>,
    trigger: Trigger,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<Script<'o>>, action::Error> {
    let mut w = Walk {
        objects,
        rules,
        sink,
    };
    let (from, within) = match trigger {
        Trigger::Activate => (holder, within),
        _ => match w.dict_entry(holder, within, "AA")? {
            Some(additional) => additional,
            None => return Ok(Vec::new()),
        },
    };
    let mut out = Vec::new();
    let Some(root) = from.get(trigger.key().as_bytes()) else {
        return Ok(out);
    };
    let caps = &Caps::DEFAULT;
    walk_chain(
        &mut w,
        root,
        within,
        caps,
        budget,
        |w, budget, action, id| {
            match name_entry(w, action, id, "S")? {
                Some(b"JavaScript") => {
                    if let Some(script) = of_action(w, action, id)? {
                        budget.charge_memory(size_of::<Script<'_>>())?;
                        out.push(script);
                    }
                }
                Some(_) => {}
                None => {
                    w.say(id, None, Fault::ActionInvalid);
                    // By PDFium's rules it's an action of no type, and counts.
                    return Ok(w.rules == Rules::Pdfium);
                }
            }
            Ok(true)
        },
    )?;
    Ok(out)
}

/// The script of the JavaScript action `action`, in object `id`: its `/JS`, a
/// string or a stream, through its references as the rules follow an
/// action's entry (`GetDirectObjectFor` by PDFium's). None where it's
/// missing, null or anything else, which is told.
pub(crate) fn of_action<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    w: &mut Walk<'_, R, S>,
    action: &'o Dict,
    id: Option<ObjectId>,
) -> Result<Option<Script<'o>>, Unreadable> {
    let Some(written) = action.get(b"JS") else {
        w.say(id, None, Fault::ActionInvalid);
        return Ok(None);
    };
    let Some((js, id)) = w.reached(written, id)? else {
        return Ok(None);
    };
    let held = match (js.value(), id) {
        (Value::String(Str::Bytes(bytes), _), _) => Held::String(bytes),
        (Value::String(Str::Encrypted(_), _), _) => return Err(locked_string(id, "JS")),
        // A stream is its object's own (7.3.8), its data asked for by that
        // number: one in place, which only a caller's objects hold, has none.
        (Value::Stream(stream), Some(number)) if written.as_reference().is_some() => {
            Held::Stream(number, stream)
        }
        _ => {
            w.say(id, js.at(), Fault::ActionWrongType { key: "JS" });
            return Ok(None);
        }
    };
    Ok(Some(Script {
        id,
        at: js.at(),
        held,
    }))
}

/// One of the document's own scripts ([`document`]): its name in the tree and
/// where it is.
///
/// Its `Debug` gives its name escaped, its first 64 bytes.
#[derive(Clone, Copy, PartialEq)]
#[non_exhaustive]
pub struct DocumentScript<'o> {
    /// Its key in the name tree, a string's bytes as written, whose text
    /// [`decode_str`](pdf_objects::text::decode_str) gives. It says nothing of
    /// what the script does (12.6.4.17), but that one beginning `!ADBE::` is
    /// by Adobe's custom a check of the viewer's version.
    pub name: &'o [u8],
    /// The script.
    pub script: Script<'o>,
}

impl fmt::Debug for DocumentScript<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("DocumentScript")
            .field("name", &Capped(self.name))
            .field("script", &self.script)
            .finish()
    }
}

/// The document's own scripts, which a viewer runs as it opens the file: each
/// JavaScript action of `catalog`'s `/Names /JavaScript` name tree (7.7.4,
/// 12.6.4.17), in the tree's order; none where there's no such tree.
///
/// Every one is given, a name listed twice with each of its scripts, as PDFium
/// runs both. A value that's no JavaScript action is told
/// ([`Fault::ActionInvalid`]) and left out, and so is an action whose `/JS` is
/// no script, as [`triggered`] tells it. An action's `/Next` isn't followed:
/// PDFium runs the tree's own actions alone. Nothing is decoded.
///
/// Each node of the tree costs a unit of `budget`'s work, as
/// [`names`] has it, and each value one more; each script given
/// costs its size in memory. A tree nested past
/// [`TREE_DEPTH`](crate::TREE_DEPTH) is read down to it, which is told
/// ([`Fault::TreeTooDeep`]).
///
/// # Errors
///
/// [`Error::Budget`] past what's left of `budget`'s work or memory, so a list
/// it cut short is never taken for all of them, and [`Error::Unreadable`] for
/// an object that doesn't read for the reader's own reason.
pub fn document<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    budget: &mut Budget,
    sink: &mut S,
) -> Result<Vec<DocumentScript<'o>>, Error> {
    let mut w = Walk {
        objects: ByRef(&objects),
        rules,
        sink,
    };
    let Some((names_dict, names_id)) = w.dict_entry(catalog, None, "Names")? else {
        return Ok(Vec::new());
    };
    let Some(root) = names_dict.get(b"JavaScript") else {
        return Ok(Vec::new());
    };

    let mut listed = Vec::new();
    let (mut deep, mut spent) = (false, false);
    {
        let sink = TreeSink {
            inner: &mut *w.sink,
            deep: &mut deep,
            spent: &mut spent,
        };
        let mut walk = names(ByRef(&objects), root, budget.take(), sink);
        let read = loop {
            match walk.next() {
                Some(Ok((name, value))) => listed.push((name, value, walk.within().or(names_id))),
                Some(Err(unreadable)) => break Err(unreadable),
                None => break Ok(()),
            }
        };
        *budget = walk.into_budget();
        read?;
    }
    if spent {
        // The walk stopped where no work was left, so a unit more is
        // refused, saying what was spent.
        budget.charge_work(1)?;
    }

    let mut out = Vec::new();
    for (name, value, within) in listed {
        budget.charge_work(1)?;
        let Some((action, id)) = w.reached(value, within)? else {
            continue;
        };
        let is_script = match action.value() {
            Value::Dict(dict) => {
                (name_entry(&mut w, dict, id, "S")? == Some(b"JavaScript")).then_some(dict)
            }
            _ => None,
        };
        let Some(dict) = is_script else {
            w.say(id, action.at(), Fault::ActionInvalid);
            continue;
        };
        if let Some(script) = of_action(&mut w, dict, id)? {
            budget.charge_memory(size_of::<DocumentScript<'_>>())?;
            out.push(DocumentScript { name, script });
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_objects::limits::Bounds;
    use pdf_objects::{Object, WithStreams, dict};

    use super::*;
    use crate::TREE_DEPTH;
    use crate::action::{read_additional, read_chain};

    type Objects = BTreeMap<ObjectId, Object>;

    fn id(number: u32) -> ObjectId {
        ObjectId::new(number, 0)
    }

    /// A JavaScript action whose `/JS` is `js`.
    fn runs(js: impl Into<Object>) -> Dict {
        dict! { "S" => Object::name("JavaScript"), "JS" => js.into() }
    }

    /// The streams of a test's file: none asked for.
    fn unasked(id: ObjectId, _: usize) -> Result<Vec<u8>, Unreadable> {
        panic!("{id} R is decoded, and nothing asked for its text")
    }

    /// The script `/A` runs of a holder whose action's `/JS` is `js`.
    fn found<'o>(objects: &'o Objects, holder: &'o Dict) -> Script<'o> {
        let read = triggered(
            objects,
            holder,
            None,
            Trigger::Activate,
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        );
        let [script] = read.unwrap()[..] else {
            panic!("one script")
        };
        script
    }

    fn kinds(told: &[(Place, Fault)]) -> Vec<Fault> {
        told.iter().map(|(_, fault)| *fault).collect()
    }

    /// A string's text and a stream's are read alike, in each encoding a text
    /// string has, by both rules; the text alone is left charged; and an empty
    /// one is an empty text.
    #[test]
    fn a_strings_and_a_streams_text_are_read_in_each_encoding() {
        let written: [(&[u8], &str); 4] = [
            (b"\xFE\xFF\0a\0p\0p\x20\xAC", "app\u{20AC}"),
            (b"\xEF\xBB\xBFapp\xE2\x82\xAC", "app\u{20AC}"),
            (b"app\xA0", "app\u{20AC}"),
            (b"", ""),
        ];
        for (bytes, text) in written {
            let objects = Objects::from([(id(4), Object::stream(dict! {}))]);
            let file = WithStreams::new(&objects, |asked: ObjectId, _: usize| {
                assert_eq!(asked, id(4));
                Ok(bytes.to_vec())
            });
            let string = dict! { "A" => runs(Object::bytes(bytes.to_vec())) };
            let stream = dict! { "A" => runs(id(4)) };
            for (holder, number) in [(&string, None), (&stream, Some(id(4)))] {
                let script = found(&objects, holder);
                assert_eq!(script.id(), number);
                for rules in [Rules::Iso, Rules::Pdfium] {
                    let mut budget = Budget::default();
                    let mut told = Vec::new();
                    let read = script.text(file, rules, &mut budget, &mut told);
                    assert_eq!(read.unwrap().as_deref(), Some(text), "{rules:?}");
                    assert_eq!(budget.memory_used(), text.len());
                    assert_eq!(told, []);
                }
            }
        }
    }

    /// A stream the file broke, or behind a filter not taken, is gone without
    /// and told where it is; one that doesn't read for the reader's own
    /// reason is the error.
    #[test]
    fn a_broken_stream_is_gone_without_and_told_and_any_other_is_the_error() {
        let objects = Objects::from([(id(4), Object::stream(dict! {}))]);
        let holder = dict! { "A" => runs(id(4)) };
        let script = found(&objects, &holder);
        for why in [
            Why::Damaged,
            Why::Filter,
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
            Why::Detached,
        ] {
            let unread = Unreadable::new(id(4), why, "4 0 R doesn't read");
            let file = WithStreams::new(&objects, |_: ObjectId, _: usize| Err(unread.clone()));
            let mut told = Vec::new();
            let mut budget = Budget::default();
            let read = script.text(file, Rules::Iso, &mut budget, &mut told);
            if matches!(why, Why::Damaged | Why::Filter) {
                assert_eq!(read, Ok(None), "{why:?}");
                let place = Place::new(Some(id(4)), None);
                assert_eq!(told, [(place, Fault::Damaged { id: id(4) })], "{why:?}");
            } else {
                assert_eq!(read, Err(Error::Unreadable(unread.clone())), "{why:?}");
                assert_eq!(told, [], "{why:?}");
            }
            assert_eq!(budget.memory_used(), 0, "{why:?}");
        }
    }

    /// A script past the budget's `stream_bytes` is refused alone, a string as
    /// a stream is, one of just as many bytes read; past what's left of the
    /// memory, the budget has run out, by the text as by the data.
    #[test]
    fn a_script_past_the_bounds_is_refused() {
        let objects = Objects::from([(id(4), Object::stream(dict! {}))]);
        let file = WithStreams::new(&objects, |_: ObjectId, _: usize| Ok(vec![b'a'; 9]));
        let string = dict! { "A" => id(5) };
        let holders = Objects::from([(id(5), Object::from(runs(Object::bytes(vec![b'a'; 9]))))]);
        let stream = dict! { "A" => runs(id(4)) };
        for (script, number) in [(found(&holders, &string), 5), (found(&objects, &stream), 4)] {
            let read = |bounds: Bounds| {
                let mut budget = bounds.budget();
                let read = script.text(file, Rules::Iso, &mut budget, &mut ());
                (read, budget.memory_used())
            };
            let nine = Bounds::DEFAULT.with_stream_bytes(9);
            assert_eq!(read(nine), (Ok(Some("a".repeat(9))), 9));
            let (refused, used) = read(Bounds::DEFAULT.with_stream_bytes(8));
            let Err(Error::Unreadable(past)) = refused else {
                panic!("{refused:?}")
            };
            assert_eq!((past.id, past.why, used), (id(number), Why::Limit, 0));
            let (refused, used) = read(Bounds::DEFAULT.with_memory(8));
            assert!(matches!(refused, Err(Error::Budget(_))), "{refused:?}");
            assert_eq!(used, 0);
        }
        // The data fits, and its text, three bytes for each of its own, not.
        let euros = dict! { "A" => runs(Object::bytes(vec![0xA0; 4])) };
        let script = found(&objects, &euros);
        let mut budget = Bounds::DEFAULT.with_memory(11).budget();
        let refused = script.text(file, Rules::Iso, &mut budget, &mut ());
        assert!(matches!(refused, Err(Error::Budget(_))), "{refused:?}");
        assert_eq!(budget.memory_used(), 0);
    }

    /// Each trigger finds the action under its own key and no other's, `/A`
    /// beside `/AA`; a `/JS` through references is followed as the rules
    /// follow an entry, one by PDFium's.
    #[test]
    fn each_trigger_finds_its_own_entrys_script() {
        const AA: [(Trigger, &str); 19] = [
            (Trigger::Enter, "E"),
            (Trigger::Exit, "X"),
            (Trigger::MouseDown, "D"),
            (Trigger::MouseUp, "U"),
            (Trigger::Focus, "Fo"),
            (Trigger::Blur, "Bl"),
            (Trigger::PageOpen, "PO"),
            (Trigger::PageClose, "PC"),
            (Trigger::PageVisible, "PV"),
            (Trigger::PageInvisible, "PI"),
            (Trigger::Keystroke, "K"),
            (Trigger::Format, "F"),
            (Trigger::Validate, "V"),
            (Trigger::Calculate, "C"),
            (Trigger::WillClose, "WC"),
            (Trigger::WillSave, "WS"),
            (Trigger::DidSave, "DS"),
            (Trigger::WillPrint, "WP"),
            (Trigger::DidPrint, "DP"),
        ];
        let mut additional = Dict::new();
        for (_, key) in AA {
            additional.set(key, runs(Object::text(key)));
        }
        let objects = Objects::from([(id(2), Object::from(additional))]);
        let holder = dict! { "A" => runs(Object::text("A")), "AA" => id(2) };
        for (trigger, key) in AA.into_iter().chain([(Trigger::Activate, "A")]) {
            for rules in [Rules::Iso, Rules::Pdfium] {
                let read = triggered(
                    &objects,
                    &holder,
                    None,
                    trigger,
                    rules,
                    &mut Budget::default(),
                    &mut (),
                )
                .unwrap();
                assert_eq!(read.len(), 1, "{trigger:?}");
                let within = (trigger != Trigger::Activate).then_some(id(2));
                assert_eq!(read[0].id(), within, "{trigger:?}");
                let file = WithStreams::new(&objects, unasked);
                let text = read[0].text(file, rules, &mut Budget::default(), &mut ());
                assert_eq!(text.unwrap().as_deref(), Some(key));
            }
        }

        // `read_additional`'s fields go by the same keys.
        let mut additional = Dict::new();
        for (_, key) in AA {
            let uri = dict! { "S" => Object::name("URI"), "URI" => Object::text(key) };
            additional.set(key, uri);
        }
        let holder = dict! { "AA" => additional };
        let read = read_additional(
            &objects,
            &holder,
            None,
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        );
        let aa = read.unwrap().unwrap();
        let fields = [
            aa.enter,
            aa.exit,
            aa.mouse_down,
            aa.mouse_up,
            aa.focus,
            aa.blur,
            aa.page_open,
            aa.page_close,
            aa.page_visible,
            aa.page_invisible,
            aa.keystroke,
            aa.format,
            aa.validate,
            aa.calculate,
            aa.will_close,
            aa.will_save,
            aa.did_save,
            aa.will_print,
            aa.did_print,
        ];
        for (field, (_, key)) in fields.iter().zip(AA) {
            let uri = action::Action::Uri {
                uri: key.into(),
                is_map: false,
            };
            assert_eq!(field[..], [uri], "{key}");
        }

        let bare = dict! {};
        for trigger in [Trigger::Activate, Trigger::Format] {
            let read = triggered(
                &objects,
                &bare,
                None,
                trigger,
                Rules::Iso,
                &mut Budget::default(),
                &mut (),
            );
            assert_eq!(read, Ok(Vec::new()));
        }

        let objects = Objects::from([
            (id(3), Object::reference(4)),
            (id(4), Object::text("by two")),
        ]);
        let holder = dict! { "A" => runs(id(3)) };
        let read = |rules| {
            triggered(
                &objects,
                &holder,
                None,
                Trigger::Activate,
                rules,
                &mut Budget::default(),
                &mut (),
            )
            .unwrap()
            .len()
        };
        assert_eq!((read(Rules::Iso), read(Rules::Pdfium)), (1, 0));
    }

    /// A chain's scripts come in its order, its other actions passed and its
    /// loop ended, as `read_chain` has its actions; past the length of a chain
    /// it's the error, whatever the actions are.
    #[test]
    fn a_chains_scripts_are_in_its_order_and_a_long_one_ends() {
        let mut second = runs(id(9));
        second.set("Next", vec![Object::reference(5), Object::reference(3)]);
        let mut first = runs(Object::text("first"));
        first.set("Next", id(3));
        let uri = dict! {
            "S" => Object::name("URI"), "URI" => Object::text("https://a.example"),
            "JS" => Object::text("a URI action's"),
            "Next" => id(4),
        };
        let objects = Objects::from([
            (id(2), Object::from(first)),
            (id(3), Object::from(uri)),
            (id(4), Object::from(second)),
            (id(5), Object::from(runs(Object::text("third")))),
            (id(9), Object::stream(dict! {})),
        ]);
        let file = WithStreams::new(&objects, unasked);
        let holder = dict! { "A" => id(2) };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut told = Vec::new();
            let read = triggered(
                file,
                &holder,
                None,
                Trigger::Activate,
                rules,
                &mut Budget::default(),
                &mut told,
            )
            .unwrap();
            let ids: Vec<_> = read.iter().map(Script::id).collect();
            assert_eq!(ids, [Some(id(2)), Some(id(9)), Some(id(5))]);
            assert_eq!(kinds(&told), [Fault::ActionInvalid], "the loop is told");
        }

        // As many actions as a chain has, and one more, a script last.
        for (length, ends) in [
            (crate::ACTION_CHAIN, false),
            (crate::ACTION_CHAIN + 1, true),
        ] {
            let last = length as u32;
            let mut objects = Objects::new();
            for number in 1..last {
                let next = dict! {
                    "S" => Object::name("Named"), "N" => Object::name("Print"),
                    "Next" => id(number + 1),
                };
                objects.insert(id(number), Object::from(next));
            }
            objects.insert(id(last), Object::from(runs(Object::text("last"))));
            let holder = dict! { "A" => id(1) };
            let read = triggered(
                &objects,
                &holder,
                None,
                Trigger::Activate,
                Rules::Iso,
                &mut Budget::default(),
                &mut (),
            );
            let chain = read_chain(
                &objects,
                &Object::from(id(1)),
                None,
                Rules::Iso,
                &mut Budget::default(),
                &mut (),
            );
            if ends {
                assert_eq!(read, Err(action::Error::TooLong));
                assert_eq!(chain, Err(action::Error::TooLong));
            } else {
                assert_eq!(read.unwrap().len(), 1);
                assert_eq!(chain.unwrap().len(), length);
            }
        }
    }

    /// A `/JS` that's no script, or isn't there, gives none and is told, a
    /// stream written in place among them, which has no number to ask its data
    /// by; one given as ciphertext takes a password. `Action::JavaScript` says
    /// the same of each.
    #[test]
    fn a_js_thats_no_script_is_told() {
        let wrong = Fault::ActionWrongType { key: "JS" };
        let objects = Objects::new();
        for (action, fault) in [
            (runs(5), wrong),
            (runs(Object::name("Name")), wrong),
            (runs(Object::stream(dict! {})), wrong),
            (
                dict! { "S" => Object::name("JavaScript") },
                Fault::ActionInvalid,
            ),
        ] {
            let holder = dict! { "AA" => dict! { "K" => action } };
            for rules in [Rules::Iso, Rules::Pdfium] {
                let mut told = Vec::new();
                let read = triggered(
                    &objects,
                    &holder,
                    Some(id(8)),
                    Trigger::Keystroke,
                    rules,
                    &mut Budget::default(),
                    &mut told,
                );
                assert_eq!(read, Ok(Vec::new()));
                assert_eq!(told, [(Place::new(Some(id(8)), None), fault)]);
                let mut again = Vec::new();
                let read = read_additional(
                    &objects,
                    &holder,
                    Some(id(8)),
                    rules,
                    &mut Budget::default(),
                    &mut again,
                );
                let keystroke = read.unwrap().unwrap().keystroke;
                assert_eq!(
                    keystroke,
                    [action::Action::JavaScript { has_script: false }]
                );
                assert_eq!(again, told);
            }
        }
        let sealed = Object::new(Value::String(
            Str::Encrypted(b"sealed".to_vec().into()),
            None,
        ));
        let holder = dict! { "A" => runs(sealed) };
        let read = triggered(
            &objects,
            &holder,
            None,
            Trigger::Activate,
            Rules::Iso,
            &mut Budget::default(),
            &mut (),
        );
        let Err(action::Error::Unreadable(locked)) = read else {
            panic!("{read:?}")
        };
        assert_eq!(locked.why, Why::Locked);
    }

    /// The document's scripts come in the tree's order, a name listed twice
    /// with both of its scripts and Adobe's version check among them; a value
    /// that's no JavaScript action, or one with no script, is told and left
    /// out; `/Next` isn't followed.
    #[test]
    fn the_documents_scripts_are_the_trees_in_its_order() {
        let mut chained = runs(Object::text("c"));
        chained.set("Next", id(4));
        let leaf = |names: Vec<Object>| {
            let limits = vec![names[0].clone(), names[names.len() - 2].clone()];
            Object::from(dict! { "Limits" => limits, "Names" => names })
        };
        let objects = Objects::from([
            (id(1), Object::from(dict! { "JavaScript" => id(2) })),
            (
                id(2),
                Object::from(dict! { "Kids" => vec![Object::reference(5), Object::reference(6)] }),
            ),
            (id(3), Object::stream(dict! {})),
            (id(4), Object::from(runs(id(3)))),
            (
                id(5),
                leaf(vec![
                    Object::text("!ADBE::0100_VersChkStrings"),
                    Object::reference(4),
                    Object::text("a"),
                    Object::from(runs(Object::text("a"))),
                    Object::text("a"),
                    Object::from(chained),
                ]),
            ),
            (
                id(6),
                leaf(vec![
                    Object::text("b"),
                    Object::from(dict! { "S" => Object::name("Named"), "JS" => Object::text("b") }),
                    Object::text("c"),
                    Object::text("not an action"),
                    Object::text("d"),
                    Object::from(dict! { "S" => Object::name("JavaScript") }),
                    Object::text("e"),
                    Object::reference(4),
                ]),
            ),
        ]);
        let file = WithStreams::new(&objects, unasked);
        let catalog = dict! { "Names" => id(1) };
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut told = Vec::new();
            let mut budget = Budget::default();
            let read = document(file, &catalog, rules, &mut budget, &mut told).unwrap();
            let names: Vec<(&[u8], _)> = read.iter().map(|s| (s.name, s.script.id())).collect();
            assert_eq!(
                names,
                [
                    (&b"!ADBE::0100_VersChkStrings"[..], Some(id(3))),
                    (b"a", Some(id(5))),
                    (b"a", Some(id(5))),
                    (b"e", Some(id(3))),
                ]
            );
            let left_out = (Place::new(Some(id(6)), None), Fault::ActionInvalid);
            assert_eq!(told.len(), 4, "{told:?}");
            assert_eq!(told[0].1, Fault::TreeKeyOrder);
            assert_eq!(told[1..], [left_out, left_out, left_out]);
            // Three nodes and seven values.
            assert_eq!(budget.work_used(), 10);
            assert_eq!(budget.memory_used(), 4 * size_of::<DocumentScript<'_>>());
        }
        for catalog in [dict! {}, dict! { "Names" => dict! {} }] {
            let read = document(
                &objects,
                &catalog,
                Rules::Iso,
                &mut Budget::default(),
                &mut (),
            );
            assert_eq!(read, Ok(Vec::new()));
        }
    }

    /// A tree that loops ends, what it holds given once; one past the depth is
    /// read down to it, and told; and a budget too small for it is the error,
    /// never a list cut short.
    #[test]
    fn a_looped_or_deep_tree_ends_and_a_small_budget_is_the_error() {
        let node = |kids: Vec<Object>| {
            Object::from(dict! {
                "Names" => vec![Object::text("a"), Object::from(runs(Object::text("a")))],
                "Kids" => kids,
            })
        };
        let looped = Objects::from([
            (
                id(2),
                node(vec![Object::reference(3), Object::reference(2)]),
            ),
            (id(3), node(vec![Object::reference(2)])),
        ]);
        let catalog = dict! { "Names" => dict! { "JavaScript" => id(2) } };
        let read = |objects: &Objects, bounds: Bounds, told: &mut Vec<(Place, Fault)>| {
            let mut budget = bounds.budget();
            document(objects, &catalog, Rules::Iso, &mut budget, told).map(|read| read.len())
        };
        let mut told = Vec::new();
        assert_eq!(read(&looped, Bounds::DEFAULT, &mut told), Ok(2));
        assert!(kinds(&told).contains(&Fault::TreeRepeated { id: id(2) }));

        let levels = TREE_DEPTH as u32 + 2;
        let deep: Objects = (2..2 + levels)
            .map(|number| (id(number), node(vec![Object::reference(number + 1)])))
            .collect();
        let mut told = Vec::new();
        assert_eq!(
            read(&deep, Bounds::DEFAULT, &mut told),
            Ok(TREE_DEPTH + 1),
            "the root, and a node each level below it"
        );
        assert!(kinds(&told).contains(&Fault::TreeTooDeep));

        // Two nodes and two values: each unit short is the error.
        for work in 0..4 {
            let refused = read(&looped, Bounds::DEFAULT.with_work(work), &mut Vec::new());
            let Err(Error::Budget(BudgetExhausted::Work { limit, .. })) = refused else {
                panic!("{work} units: {refused:?}")
            };
            assert_eq!(limit, work);
        }
        let enough = Bounds::DEFAULT.with_work(4);
        assert_eq!(read(&looped, enough, &mut Vec::new()), Ok(2));
        let one = Bounds::DEFAULT.with_memory(size_of::<DocumentScript<'_>>());
        let refused = read(&looped, one, &mut Vec::new());
        assert!(
            matches!(refused, Err(Error::Budget(BudgetExhausted::Memory { .. }))),
            "{refused:?}"
        );
    }
}
