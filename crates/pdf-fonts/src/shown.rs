//! The strings content shows, in the order it shows them, each in the font it's
//! shown in, the forms it draws followed: what a page's text is, before any
//! layout.

use std::collections::HashMap;
use std::fmt;
use std::ops::Range;
use std::rc::Rc;
use std::sync::Arc;

use pdf_content_streams::{Concat, FORM_DEPTH, Join, Operand, Operator, Pushed, ResCx};
use pdf_objects::limits::{Budget, BudgetExhausted, Refused};
use pdf_objects::object::Stream;
use pdf_objects::{Object, ObjectId, Resolve, Rules, Streams, Unreadable};

use crate::fonts::{FontId, FontScope, Fonts};
use crate::limits::Caps;
use crate::phases::phase;
use crate::reader::{Reader, dict_of};
use crate::{Error, Font};

/// Whose resources the content given is drawn with, as a [`FontScope`] keys them:
/// object 0, which no object is (ISO 32000-2, 7.5.4), so a form's never are.
const GIVEN: ObjectId = ObjectId::new(0, 0);

/// The strings `content` shows, in the order it shows them, each in the font it's
/// shown in, decoded through it, and the forms it draws followed, as PDFium
/// (chromium/8152) reads them for its text: what a page's text is, with no layout.
/// `content` is a page's content, its streams joined (pdf-content-streams'
/// [`Concat`]), drawn with `resources`, its `/Resources` as written, and `res` what
/// lexing it needs of them ([`ResCx::read`]). Each font is picked from `fonts`, read
/// once and kept for every page that draws in it.
///
/// - `Tf` picks a font by its name in the resources' `/Font`; one the resources
///   haven't, as a dictionary, is PDFium's stock Helvetica ([`Fonts::stock`]); one
///   PDFium doesn't load ([`Font::loaded`]) leaves the font as it was.
/// - `gs` picks one too, where the graphics state it sets, a dictionary in the
///   resources' `/ExtGState`, has a `/Font` array: by the name its first element is
///   read as, as PDFium reads it (a name's or a string's bytes, a number as PDFium
///   writes it, each through a reference), so a reference there to a font, as the
///   standard has it (ISO 32000-2, 8.4.5), is the stock Helvetica, as PDFium draws
///   it. One PDFium doesn't load is none: nothing's shown in it.
/// - `q` saves the font and `Q` restores it; a `Q` with nothing saved is passed over.
///   `BT` and `ET` change nothing here.
/// - `Tj`, `'` and `"` show a string, a name or `true` or `false` as written, as
///   PDFium reads their operand; `TJ` shows each string of its array, its numbers
///   passed over. An empty string shows nothing, nor does a string shown before any
///   font is picked: PDFium draws neither.
/// - `Do` of a form (`/Subtype /Form`) shows what the form's content shows, in its
///   own state: it starts in the font of what draws it, its `q` and `Q` its own, and
///   what it picks isn't kept after it. Its resources are its own `/Resources`, else
///   those of what draws it; a category its own lack, such as `/Font`, is looked up
///   in `resources`, the page's. A form is followed each time it's drawn, a form
///   within itself too, to [`FORM_DEPTH`] deep: PDFium draws none deeper.
///
/// What it reads spends `budget`: lexing `content` and
/// each form's content, once a call, as pdf-content-streams' lexing spends it; what
/// it holds while it runs, of memory, given back as it returns: each form's content,
/// decoded once a call, its bytes once, and what it keeps of each operation it
/// reads of `content` and of each form, a step of the walk, its place and the name
/// or the string it holds, as it's lexed; each time a form is drawn, a unit of work,
/// and a unit for each step of it walked; what each font costs, once a call
/// ([`FontScope::font`]); and each string kept, its bytes and its place in
/// [`Shown::strings`], of memory as it's kept, which isn't given back: the strings
/// are the caller's. Forms that each draw another twice are drawn 2 to the 40
/// times, each little work, but not so many: past what's left of `budget`'s work, a
/// form isn't drawn, and past what's left of its memory, a string isn't kept, nor
/// anything shown after it, and the steps of content stop at the operation past
/// it. A Type 3 font's glyphs, which are content, aren't walked: a string in one is
/// its codes' text, as for any font.
/// Nor is anything an annotation draws: only `content` and the forms it draws. Nor is
/// any position, size or order on the page: strings are given as the content shows
/// them, so where PDFium's text orders them by where they are, or leaves out what it
/// can't see, it reads otherwise.
///
/// What isn't read is said ([`Shown::unread`]), never guessed: a form drawn too deep,
/// or past what's left of `budget`'s work; a form or a font past what's left of its
/// memory, or that doesn't read for a reason that's the caller's ([`Error`]), whose
/// strings then aren't shown, and a graphics state that doesn't, after which none are
/// until a font is picked; a string past what's left of its memory, and the rest; an
/// operation whose step is past it, and what follows it in its content;
/// content that doesn't lex past a point, a constant of pdf-content-streams' or
/// what's left of `budget` among it; and a stream whose data doesn't decode, damaged
/// or through a filter the reader doesn't take, one of `content`'s
/// ([`Concat::undecoded`]) or a form's, which shows nothing here, where PDFium reads
/// its data as written, which a [`Streams`] doesn't give. A font's damage is the
/// file's, and it's read as PDFium reads it: a font that doesn't load leaves the one
/// before, or none after `gs`. Nothing in it panics on what a file holds.
///
/// ```
/// use std::collections::BTreeMap;
///
/// use pdf_fonts::pdf_content_streams::{Concat, ResCx};
/// use pdf_fonts::pdf_objects::limits::Bounds;
/// use pdf_fonts::pdf_objects::{Object, ObjectId, Stream, Unreadable, WithStreams, Why, dict};
/// use pdf_fonts::{Fonts, shown};
///
/// // A form, object 1, that shows a string in the font of what draws it.
/// let form = Stream::new(dict! { "Subtype" => Object::name("Form") }, b"(Hi) Tj".to_vec());
/// let objects = BTreeMap::from([(ObjectId::new(1, 0), Object::from(form))]);
/// let file = WithStreams::new(&objects, |id, _| {
///     let data = objects.get(&id).and_then(Object::as_stream);
///     let data = data.and_then(|stream| stream.data.bytes()).map(<[u8]>::to_vec);
///     data.ok_or_else(|| Unreadable::new(id, Why::Damaged, "no such stream"))
/// });
///
/// // A page that picks Helvetica, shows a string and draws the form.
/// let helvetica = dict! {
///     "Subtype" => Object::name("Type1"), "BaseFont" => Object::name("Helvetica"),
/// };
/// let resources = Object::from(dict! {
///     "Font" => dict! { "F1" => helvetica },
///     "XObject" => dict! { "X" => Object::reference(1) },
/// });
/// let content = Concat::new(&[b"BT /F1 12 Tf [(Hel) -20 (lo)] TJ ET /X Do"]);
/// let mut budget = Bounds::DEFAULT.with_memory(1 << 20).budget();
/// let read = shown(
///     file, &Fonts::default(), Some(&resources), &content, &ResCx::none(), &mut budget,
/// );
/// assert!(read.unread.is_empty());
/// assert_eq!(read.text(), "HelloHi");
/// let forms: Vec<_> = read.strings.iter().map(|s| s.form).collect();
/// assert_eq!(forms, [None, None, Some(ObjectId::new(1, 0))]);
/// ```
#[must_use]
pub fn shown<'o, O>(
    objects: O,
    fonts: &Fonts,
    resources: Option<&'o Object>,
    content: &Concat<'_>,
    res: &ResCx,
    budget: &mut Budget,
) -> Shown
where
    O: Resolve<'o> + Streams + Copy,
{
    phase!(DEBUG, "shown", bytes = content.bytes().len());
    let mut held = 0;
    let page = Frame {
        form: None,
        owner: GIVEN,
        resources,
        res: ResOf::Given,
        script: Rc::new(steps_of(content, res, budget, &mut held)),
        next: 0,
        current: Current::None,
        saved: Vec::new(),
    };
    let mut walk = Walk {
        objects,
        scope: fonts.scope(),
        budget,
        given: (resources, res),
        forms: HashMap::new(),
        scripts: HashMap::new(),
        spaces: Vec::new(),
        held,
        shown: Shown::default(),
    };
    for error in content.undecoded() {
        let (form, error) = (None, error.clone());
        walk.shown.unread.push(Unread::Undecoded { form, error });
    }
    let mut frames = vec![page];
    loop {
        let depth = frames.len();
        let Some(frame) = frames.last_mut() else {
            break;
        };
        let script = Rc::clone(&frame.script);
        let Some(step) = script.get(frame.next) else {
            frames.pop();
            continue;
        };
        frame.next += 1;
        let drawn = match step {
            Step::Save => {
                frame.saved.push(frame.current);
                None
            }
            Step::Restore => {
                if let Some(saved) = frame.saved.pop() {
                    frame.current = saved;
                }
                None
            }
            Step::Font(name) => {
                frame.current = walk.pick(frame, name);
                None
            }
            Step::State(name) => {
                if let Some(current) = walk.state(frame, name) {
                    frame.current = current;
                }
                None
            }
            Step::Show { bytes, at } => {
                if let Current::Font(font) = frame.current {
                    // Each string kept is charged to the budget's memory as it's
                    // kept: past what's left, it and what's shown after it aren't.
                    let kept = size_of::<ShownString>().saturating_add(bytes.len());
                    if let Err(exhausted) = walk.budget.charge_memory(kept) {
                        let (form, at, error) = (frame.form, at.clone(), Error::Budget(exhausted));
                        walk.shown.unread.push(Unread::Strings { form, at, error });
                        break;
                    }
                    walk.shown.strings.push(ShownString {
                        bytes: bytes.clone(),
                        font: Arc::clone(walk.scope.shared(font)),
                        form: frame.form,
                        at: at.clone(),
                    });
                }
                None
            }
            Step::Draw(name) => walk.draw(frame, name, depth),
            Step::Stop(error) => {
                let (form, error) = (frame.form, *error);
                walk.shown.unread.push(Unread::Content { form, error });
                None
            }
            Step::Past(past) => {
                let (form, (at, exhausted)) = (frame.form, **past);
                let error = Error::Budget(exhausted);
                walk.shown.unread.push(Unread::Steps { form, at, error });
                None
            }
        };
        frames.extend(drawn);
    }
    // What the walk held while it ran, the forms' content and the steps, is let
    // go with it; the strings kept are the caller's.
    walk.budget.release_memory(walk.held);
    walk.shown
}

/// What content shows ([`shown`]): its strings, in the order it shows them, and what
/// wasn't read. Its `Debug` gives how many strings there are and what wasn't read,
/// never a string's bytes or text.
#[derive(Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct Shown {
    /// Each string shown, in the order the content and the forms it draws show them.
    pub strings: Vec<ShownString>,
    /// What wasn't read, in the order it was met. Empty where every string the
    /// content shows is in [`strings`](Shown::strings).
    pub unread: Vec<Unread>,
}

impl Shown {
    /// The strings' text, joined, each as [`ShownString::text`] reads it, with
    /// nothing between them. A string whose font doesn't say the text of every code is
    /// a U+FFFD for each of its codes ([`Font::codes`]), as what it is isn't known.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = String::new();
        for string in &self.strings {
            match string.text() {
                Some(read) => text.push_str(&read),
                None => {
                    let codes = string.font.codes(&string.bytes).count();
                    text.extend(std::iter::repeat_n(char::REPLACEMENT_CHARACTER, codes));
                }
            }
        }
        text
    }

    /// Whether every string the content shows was read: nothing is
    /// [`unread`](Shown::unread).
    #[must_use]
    pub fn is_whole(&self) -> bool {
        self.unread.is_empty()
    }
}

impl fmt::Debug for Shown {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Shown")
            .field("strings", &self.strings.len())
            .field("unread", &self.unread)
            .finish()
    }
}

/// A string content shows ([`shown`]): its bytes, the font it's shown in, and where
/// it's written. Its `Debug` gives its length, its font's object and where it is,
/// never its bytes or its text.
#[derive(Clone)]
#[non_exhaustive]
pub struct ShownString {
    /// Its bytes, as the operator shows them: its codes in [`font`](ShownString::font).
    pub bytes: Vec<u8>,
    /// The font it's shown in: the one `Tf` or `gs` picked, or PDFium's stock
    /// Helvetica ([`Fonts::stock`]) where the resources have no font by its name.
    pub font: Arc<Font>,
    /// The form whose content shows it, the innermost; none for the content given.
    pub form: Option<ObjectId>,
    /// Where it's written in that content: the operand shown, or, in a `TJ`'s
    /// array, the string's place in it.
    pub at: Range<usize>,
}

impl ShownString {
    /// Its text, through its font ([`Font::text`]): none where the font doesn't say
    /// the text of one of its codes.
    #[must_use]
    pub fn text(&self) -> Option<String> {
        self.font.text(&self.bytes)
    }
}

impl PartialEq for ShownString {
    /// The same bytes, at the same place in the same form, in the same font, by
    /// the [`Arc`]: one font read once.
    fn eq(&self, other: &ShownString) -> bool {
        self.bytes == other.bytes
            && Arc::ptr_eq(&self.font, &other.font)
            && self.form == other.form
            && self.at == other.at
    }
}

impl fmt::Debug for ShownString {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ShownString")
            .field("bytes", &self.bytes.len())
            .field("font", &self.font.id())
            .field("form", &self.form)
            .field("at", &self.at)
            .finish()
    }
}

/// What [`shown`] didn't read, and why. Its `Debug` gives a name by its length, never
/// its bytes.
#[derive(Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Unread {
    /// Form `form`, drawn deeper in forms than
    /// [`FORM_DEPTH`]: not followed, so what it shows
    /// isn't read.
    Deep {
        /// The form.
        form: ObjectId,
    },
    /// Form `form`, drawn once the budget's work was spent, as forms that each draw
    /// another many times spend it: not followed, so what it shows isn't read.
    Many {
        /// The form.
        form: ObjectId,
    },
    /// The form `Do` draws by `name`, which isn't drawn: what its content decodes to
    /// is past what's left of the budget's memory ([`Error::Budget`]), or it, its
    /// resources, or what's on the way to it doesn't read for a reason that's the
    /// caller's ([`Error::Unreadable`]), its content past the budget's
    /// [`stream_bytes`](pdf_objects::limits::Bounds::stream_bytes) among it.
    Form {
        /// Its name in the resources' `/XObject`.
        name: Vec<u8>,
        /// Its object, where that was found.
        form: Option<ObjectId>,
        /// Why it isn't drawn.
        error: Error,
    },
    /// The font `Tf` or `gs` picks by `name`, past what's left of the budget or not
    /// read for a reason that's the caller's: what's shown in it isn't read, until a
    /// `Tf` or `gs` picks another or `Q` restores one.
    Font {
        /// Its name in the resources' `/Font`.
        name: Vec<u8>,
        /// Why it isn't read.
        error: Error,
    },
    /// The graphics state `gs` sets by `name`, which doesn't read for a reason that's
    /// the caller's: as it may pick a font, what's shown after it isn't read, until a
    /// `Tf` or `gs` picks one or `Q` restores one.
    State {
        /// Its name in the resources' `/ExtGState`.
        name: Vec<u8>,
        /// Why it isn't read.
        error: Error,
    },
    /// Content read as far as `error` says, past one of pdf-content-streams' constants
    /// or what's left of the budget, or where it can't be lexed: what it shows after
    /// that isn't read.
    Content {
        /// The form it's of; none for the content given.
        form: Option<ObjectId>,
        /// Where and why its reading stopped (pdf-content-streams').
        error: pdf_content_streams::Error,
    },
    /// The string written at `at` in a form's content or the content given, and
    /// what's shown after it: keeping it is past what's left of the budget's
    /// memory, which each string kept is charged, its bytes and its place in
    /// [`Shown::strings`].
    Strings {
        /// The form whose content shows it, the innermost; none for the content given.
        form: Option<ObjectId>,
        /// Where it's written in that content.
        at: Range<usize>,
        /// Why it isn't kept: the budget run out ([`Error::Budget`]).
        error: Error,
    },
    /// The operation written at `at` in a form's content or the content given, and
    /// what follows it: keeping what the walk reads of it, its step, is past what's
    /// left of the budget's memory, which each operation the walk reads is charged
    /// as it's lexed, so what it shows after that isn't read.
    Steps {
        /// The form whose content it's in; none for the content given.
        form: Option<ObjectId>,
        /// Where the operation starts in that content.
        at: usize,
        /// Why its step isn't kept: the budget run out ([`Error::Budget`]).
        error: Error,
    },
    /// A stream of the content given, or of a form's content, whose data doesn't
    /// decode for the file's own reason, damaged or through a filter the reader
    /// doesn't take ([`Why::Damaged`](pdf_objects::Why::Damaged),
    /// [`Why::Filter`](pdf_objects::Why::Filter)), and is read as one of no
    /// data (pdf-content-streams' [`Concat::undecoded`]). PDFium, as of chromium/8152,
    /// reads its data as written, so what it shows there isn't read here.
    Undecoded {
        /// The form it's of; none for the content given.
        form: Option<ObjectId>,
        /// The stream, and why its data doesn't decode.
        error: Unreadable,
    },
}

impl fmt::Debug for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unread::Deep { form } => f.debug_struct("Deep").field("form", form).finish(),
            Unread::Many { form } => f.debug_struct("Many").field("form", form).finish(),
            Unread::Form { name, form, error } => f
                .debug_struct("Form")
                .field("name", &name.len())
                .field("form", form)
                .field("error", error)
                .finish(),
            Unread::Font { name, error } => f
                .debug_struct("Font")
                .field("name", &name.len())
                .field("error", error)
                .finish(),
            Unread::State { name, error } => f
                .debug_struct("State")
                .field("name", &name.len())
                .field("error", error)
                .finish(),
            Unread::Content { form, error } => f
                .debug_struct("Content")
                .field("form", form)
                .field("error", error)
                .finish(),
            Unread::Strings { form, at, error } => f
                .debug_struct("Strings")
                .field("form", form)
                .field("at", at)
                .field("error", error)
                .finish(),
            Unread::Steps { form, at, error } => f
                .debug_struct("Steps")
                .field("form", form)
                .field("at", at)
                .field("error", error)
                .finish(),
            Unread::Undecoded { form, error } => f
                .debug_struct("Undecoded")
                .field("form", form)
                .field("error", error)
                .finish(),
        }
    }
}

/// What content does that the walk reads, in order: its operations lexed once, so a
/// form drawn many times isn't lexed again. Each is charged to the budget's memory
/// as it's kept ([`Step::kept`]), as many as content of a few bytes an operation
/// makes being many times its length.
#[derive(Debug)]
pub(crate) enum Step {
    /// `q`.
    Save,
    /// `Q`.
    Restore,
    /// `Tf`, by the name it picks.
    Font(Vec<u8>),
    /// `gs`, by the name of the graphics state it sets.
    State(Vec<u8>),
    /// A string shown, not empty, and where it's written.
    Show { bytes: Vec<u8>, at: Range<usize> },
    /// `Do`, by the name it draws.
    Draw(Vec<u8>),
    /// The content lexed no further.
    Stop(pdf_content_streams::Error),
    /// The operation at the place given read, and its step past what's left of the
    /// budget's memory: the steps go no further. Boxed, so that the steps' size is
    /// a string's.
    Past(Box<(usize, BudgetExhausted)>),
}

impl Step {
    /// What keeping it is charged of the budget's memory: its place in the steps,
    /// and the name or the string it holds.
    pub(crate) fn kept(&self) -> usize {
        let held = match self {
            Step::Font(name) | Step::State(name) | Step::Draw(name) => name.len(),
            Step::Show { bytes, .. } => bytes.len(),
            Step::Save | Step::Restore | Step::Stop(_) | Step::Past(_) => 0,
        };
        size_of::<Step>().saturating_add(held)
    }
}

/// `content`'s steps, lexed with `res`, spending `budget`: each step kept charged
/// to its memory as it's kept, and what that comes to added to `held`, for the walk
/// to give back as it returns. Past what's left of its memory, the steps end at the
/// operation that's past it ([`Step::Past`]).
fn steps_of(content: &Concat<'_>, res: &ResCx, budget: &mut Budget, held: &mut usize) -> Vec<Step> {
    let mut steps = Vec::new();
    let mut operations = content.operations(res, budget.take());
    while let Some(operation) = operations.next() {
        let operation = match operation {
            Ok(operation) => operation,
            Err(error) => {
                steps.push(Step::Stop(error));
                break;
            }
        };
        let before = steps.len();
        match operation.operator() {
            Operator::Save => steps.push(Step::Save),
            Operator::Restore => steps.push(Step::Restore),
            Operator::Font => {
                let name = operation.arg(1).and_then(|o| string(o));
                steps.push(Step::Font(name.unwrap_or_default()));
            }
            Operator::ExtGState => {
                let name = operation.arg(0).and_then(|o| string(o));
                steps.push(Step::State(name.unwrap_or_default()));
            }
            Operator::Show | Operator::NextLineShow | Operator::NextLineShowSpaced => {
                if let Some(operand) = operation.arg(0)
                    && let Some(bytes) = string(operand)
                    && !bytes.is_empty()
                {
                    let at = operand.range();
                    steps.push(Step::Show { bytes, at });
                }
            }
            Operator::ShowArray => {
                let array = operation.arg(0).filter(Operand::is_array);
                for element in array.iter().flat_map(Operand::elements) {
                    if !element.is_string() {
                        continue;
                    }
                    let bytes = element.object();
                    if let Some(bytes) = bytes.as_ref().and_then(Object::as_bytes)
                        && !bytes.is_empty()
                    {
                        let at = element.range();
                        let bytes = bytes.to_vec();
                        steps.push(Step::Show { bytes, at });
                    }
                }
            }
            Operator::Draw => {
                let name = operation.arg(0).and_then(|o| string(o));
                steps.push(Step::Draw(name.unwrap_or_default()));
            }
            _ => {}
        }
        let kept: usize = steps[before..].iter().map(Step::kept).sum();
        if kept == 0 {
            continue;
        }
        if let Err(exhausted) = operations.budget_mut().charge_memory(kept) {
            steps.truncate(before);
            let at = operation.range().start;
            steps.push(Step::Past(Box::new((at, exhausted))));
            break;
        }
        *held = held.saturating_add(kept);
    }
    *budget = operations.into_budget();
    steps
}

/// What PDFium's content parser reads of `operand` as a string (`GetString`): a
/// string's bytes, a name's, its `#` escapes decoded, and `true` or `false` as
/// written; none of anything else, a number, an array or a dictionary.
fn string(operand: Operand<'_>) -> Option<Vec<u8>> {
    if operand.is_name() {
        return operand.name().map(|name| name.into_owned());
    }
    if operand.is_string() {
        return operand.object()?.as_bytes().map(<[u8]>::to_vec);
    }
    matches!(operand.bytes(), b"true" | b"false").then(|| operand.bytes().to_vec())
}

/// The font strings are shown in.
#[derive(Debug, Clone, Copy)]
enum Current {
    /// None picked yet, or one `gs` picked that PDFium doesn't load: PDFium shows
    /// nothing.
    None,
    Font(FontId),
    /// One that didn't read for the caller's reason, told when it was picked: what's
    /// shown in it isn't read.
    Unread,
}

/// What lexing a form's content needs of the resources it's drawn with.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum ResOf {
    /// The content given's, `res`.
    Given,
    /// A form's own, at its place among those read.
    Own(usize),
}

/// Content being walked: the content given's, or a form's each time it's drawn.
struct Frame<'o> {
    /// The form it's of; none for the content given.
    form: Option<ObjectId>,
    /// Whose resources it's drawn with: the content given's ([`GIVEN`]), or a form's
    /// own.
    owner: ObjectId,
    resources: Option<&'o Object>,
    res: ResOf,
    script: Rc<Vec<Step>>,
    /// The next step.
    next: usize,
    current: Current,
    /// What `q` saved.
    saved: Vec<Current>,
}

/// Why a form isn't drawn, and its object where it was found.
type Missed = (Option<ObjectId>, Error);

/// A form's content, decoded once a call, and the resources it has of its own.
struct FormRead<'o> {
    content: Concat<'static>,
    /// Its own `/Resources`, where it has a dictionary there, and what lexing needs of
    /// them: its own color spaces, or the content given's where they have none.
    own: Option<(&'o Object, ResOf)>,
}

/// One call of [`shown`].
struct Walk<'w, 'o, O> {
    objects: O,
    scope: FontScope<'w>,
    budget: &'w mut Budget,
    /// The content given's resources, and what lexing needs of them.
    given: (Option<&'o Object>, &'w ResCx),
    forms: HashMap<ObjectId, Result<Rc<FormRead<'o>>, Error>>,
    /// Each form's steps, by what lexing them needed.
    scripts: HashMap<(ObjectId, ResOf), Rc<Vec<Step>>>,
    /// The color spaces of the forms' own resources that have some.
    spaces: Vec<ResCx>,
    /// What the walk holds charged to the budget's memory, each form's content and
    /// each script's steps, given back as it returns.
    held: usize,
    shown: Shown,
}

impl<'o, O: Resolve<'o> + Streams + Copy> Walk<'_, 'o, O> {
    /// Where `frame` looks up a resource of `category`, as PDFium's
    /// `FindResourceHolder`: in its resources, but in a form whose own resources
    /// have no such dictionary, the content given's. Or why that doesn't read.
    fn holder(
        &self,
        frame: &Frame<'o>,
        category: &[u8],
    ) -> Result<(ObjectId, Option<&'o Object>), Error> {
        if frame.owner == GIVEN {
            return Ok((GIVEN, frame.resources));
        }
        let mut none = ();
        let reader = Reader::new(self.objects, Rules::Pdfium, &Caps::DEFAULT, &mut none);
        let has = (frame.resources)
            .and_then(|resources| reader.dict_of_value(resources))
            .and_then(|resources| reader.dict(resources, category))
            .is_some();
        if let Some(unreadable) = reader.failure() {
            return Err(unreadable.into());
        }
        Ok(match has {
            true => (frame.owner, frame.resources),
            false => (GIVEN, self.given.0),
        })
    }

    /// The font `Tf` picks by `name` in `frame`: what strings are then shown in.
    fn pick(&mut self, frame: &Frame<'o>, name: &[u8]) -> Current {
        self.font(frame, name, frame.current)
    }

    /// The font `gs` picks by the graphics state `name` sets in `frame`, as PDFium's
    /// `ProcessExtGS` picks one: none where it picks none, as it names no dictionary
    /// in the resources' `/ExtGState`, or it has no `/Font` that's an array.
    fn state(&mut self, frame: &Frame<'o>, name: &[u8]) -> Option<Current> {
        let font = self.holder(frame, b"ExtGState").and_then(|(_, resources)| {
            let mut none = ();
            let reader = Reader::new(self.objects, Rules::Pdfium, &Caps::DEFAULT, &mut none);
            let font = resources
                .and_then(|resources| reader.dict_of_value(resources))
                .and_then(|resources| reader.dict(resources, b"ExtGState"))
                .and_then(|states| reader.hop(states.get(name)?))
                .and_then(dict_of)
                .and_then(|state| reader.array_for(state, b"Font"))
                .map(|font| reader.byte_string_at(font, 0));
            match reader.failure() {
                Some(unreadable) => Err(Error::from(unreadable)),
                None => Ok(font),
            }
        });
        match font {
            Ok(font) => Some(self.font(frame, &font?, Current::None)),
            Err(error) => {
                let name = name.to_vec();
                self.shown.unread.push(Unread::State { name, error });
                Some(Current::Unread)
            }
        }
    }

    /// The font `name` is in `frame`, as PDFium's `FindFont` finds one, picked: the
    /// stock Helvetica where the resources have none by that name as a dictionary,
    /// and `unloaded` where it's one PDFium doesn't load.
    fn font(&mut self, frame: &Frame<'o>, name: &[u8], unloaded: Current) -> Current {
        let picked = self.holder(frame, b"Font").and_then(|(owner, resources)| {
            (self.scope).font(self.objects, owner, resources, name, self.budget)
        });
        match picked {
            Ok(Some(font)) if self.scope.get(font).loaded() => Current::Font(font),
            Ok(Some(_)) => unloaded,
            Ok(None) => Current::Font(self.scope.stock()),
            Err(error) => {
                let name = name.to_vec();
                self.shown.unread.push(Unread::Font { name, error });
                Current::Unread
            }
        }
    }

    /// The form `Do` draws by `name` in `caller`, `depth` forms deep counting the
    /// content given, as a frame to walk: none where it draws no form, or none that's
    /// read, which is told.
    fn draw(&mut self, caller: &Frame<'o>, name: &[u8], depth: usize) -> Option<Frame<'o>> {
        let found = self
            .holder(caller, b"XObject")
            .map_err(|error| (None, error))
            .and_then(|(_, resources)| self.form(resources, name));
        let (id, stream) = match found {
            Ok(found) => found?,
            Err((form, error)) => {
                let name = name.to_vec();
                self.shown.unread.push(Unread::Form { name, form, error });
                return None;
            }
        };
        if depth > FORM_DEPTH {
            self.shown.unread.push(Unread::Deep { form: id });
            return None;
        }
        // A unit of work each form drawn, charged once it's drawn.
        if self.budget.work_remaining() == 0 {
            self.shown.unread.push(Unread::Many { form: id });
            return None;
        }
        let read = match self.read(id, stream) {
            Ok(read) => read,
            Err(error) => {
                let (name, form) = (name.to_vec(), Some(id));
                self.shown.unread.push(Unread::Form { name, form, error });
                return None;
            }
        };
        let (owner, resources, res) = match read.own {
            Some((own, res)) => (id, Some(own), res),
            None => (caller.owner, caller.resources, caller.res),
        };
        let script = match self.scripts.get(&(id, res)) {
            Some(script) => Rc::clone(script),
            None => {
                let res_cx = match res {
                    ResOf::Given => self.given.1,
                    ResOf::Own(i) => &self.spaces[i],
                };
                let script = steps_of(&read.content, res_cx, self.budget, &mut self.held);
                let script = Rc::new(script);
                self.scripts.insert((id, res), Rc::clone(&script));
                script
            }
        };
        // A unit of work each form drawn, and a unit each step of it walked again:
        // past what's left, it isn't drawn.
        let walked = u64::try_from(script.len()).unwrap_or(u64::MAX);
        if self.budget.charge_work(walked.saturating_add(1)).is_err() {
            self.shown.unread.push(Unread::Many { form: id });
            return None;
        }
        for error in read.content.undecoded() {
            let (form, error) = (Some(id), error.clone());
            self.shown.unread.push(Unread::Undecoded { form, error });
        }
        Some(Frame {
            form: Some(id),
            owner,
            resources,
            res,
            script,
            next: 0,
            current: caller.current,
            saved: Vec::new(),
        })
    }

    /// The form `resources`' `/XObject` names `name`, as PDFium's
    /// `Handle_ExecuteXObject` finds it: a stream object whose `/Subtype` is `Form`.
    /// None for anything else, an image or a stream written in place, which has no
    /// number to ask its data by; or why it doesn't read, and its object where that
    /// was found.
    fn form(
        &self,
        resources: Option<&'o Object>,
        name: &[u8],
    ) -> Result<Option<(ObjectId, &'o Stream)>, Missed> {
        let mut none = ();
        let reader = Reader::new(self.objects, Rules::Pdfium, &Caps::DEFAULT, &mut none);
        let written = resources
            .and_then(|resources| reader.dict_of_value(resources))
            .and_then(|resources| reader.dict(resources, b"XObject"))
            .and_then(|xobjects| xobjects.get(name));
        let id = written.and_then(Object::as_reference);
        let form = written
            .and_then(|written| reader.stream_of(written))
            .filter(|(_, stream)| {
                reader.name(&stream.dict, b"Subtype").as_deref() == Some(b"Form")
            });
        match reader.failure() {
            Some(unreadable) => Err((id, unreadable.into())),
            None => Ok(form),
        }
    }

    /// Form `id`'s content and its own resources, read once a call: its content
    /// decoded within the budget's stream limit ([`Budget::stream_limit`]), a stream
    /// whose data doesn't decode for the file's own reason read as none and said
    /// ([`Join::push_or_empty`]), and its own color spaces counted, spending the
    /// budget.
    fn read(&mut self, id: ObjectId, stream: &'o Stream) -> Result<Rc<FormRead<'o>>, Error> {
        if let Some(read) = self.forms.get(&id) {
            return read.clone();
        }
        let read = self.read_anew(id, stream).map(Rc::new);
        self.forms.insert(id, read.clone());
        read
    }

    fn read_anew(&mut self, id: ObjectId, stream: &'o Stream) -> Result<FormRead<'o>, Error> {
        let mut none = ();
        let reader = Reader::new(self.objects, Rules::Pdfium, &Caps::DEFAULT, &mut none);
        let own = stream
            .dict
            .get(b"Resources")
            .filter(|own| reader.dict_of_value(own).is_some());
        let spaces = own.is_some_and(|own| {
            let own = reader.dict_of_value(own);
            own.and_then(|own| reader.dict(own, b"ColorSpace"))
                .is_some()
        });
        if let Some(unreadable) = reader.failure() {
            return Err(unreadable.into());
        }
        let mut join = Join::for_budget(self.budget);
        match join.push_or_empty(&self.objects, id, self.budget) {
            Ok(()) => {}
            Err(Pushed::Decode(unreadable)) => return Err(unreadable.into()),
            // What its decode wrote, where it failed, past the work.
            Err(Pushed::Budget(exhausted)) => return Err(Error::Budget(exhausted)),
            // Past the room, which is the budget's stream limit; and any other refusal,
            // which leaves the form unread as that does.
            Err(_) => {
                return Err(match Refused::past(self.budget, id, None) {
                    Refused::Budget(exhausted) => Error::Budget(exhausted),
                    Refused::Unreadable(past) => Error::Unreadable(past),
                });
            }
        }
        let content = join.finish();
        // Held while the walk lasts, charged once however often it's drawn.
        let len = content.bytes().len();
        self.budget.charge_memory(len)?;
        self.held = self.held.saturating_add(len);
        let own = match (own, spaces) {
            (Some(own), true) => {
                let res = ResCx::read(self.objects, Some(own), self.budget)?;
                self.spaces.push(res);
                Some((own, ResOf::Own(self.spaces.len() - 1)))
            }
            (Some(own), false) => Some((own, ResOf::Given)),
            (None, _) => None,
        };
        Ok(FormRead { content, own })
    }
}
