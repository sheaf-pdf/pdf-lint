//! The interactive form dictionary and the walk over its field tree.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;

use pdf_annots::Quadding;
use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, ObjectId, Resolve, Str, Value};

use crate::adopt;
#[cfg(feature = "text-layout")]
use crate::appearance::FieldFont;
use crate::error::Error;
use crate::fault::Fault;
use crate::field::{Field, FieldFlags, FieldType, FieldValue, Found, Widget, kind_of};
use crate::limits::Caps;
use crate::pages::{self, FormPage, Placed};
use crate::phases::phase;
use crate::read::{DictAt, EntryAt, Reader, locked_string};

/// A document's interactive form (`/AcroForm`, ISO 32000-2 §12.7.3) with its
/// field tree read.
///
/// Fields are held in one list, each before its kids ([`fields`](Self::fields));
/// a field names its parent and kids by their indexes there.
///
/// `Debug` prints counts and flags, never a field's name or value.
#[derive(Clone)]
pub struct Form<'o> {
    dict: Option<&'o Dict>,
    id: Option<ObjectId>,
    fields: Vec<Field<'o>>,
    roots: Vec<usize>,
    placed: Vec<Placed>,
    da: Option<Cow<'o, [u8]>>,
    quadding: Option<Quadding>,
    need_appearances: bool,
    sig_flags: u32,
    has_xfa: bool,
    resources: Option<DictAt<'o>>,
    fonts: Option<DictAt<'o>>,
}

impl<'o> Form<'o> {
    /// Reads the form a document's catalog names, without collecting
    /// non-fatal [`Fault`]s. `Ok(None)` when the catalog has no `/AcroForm`
    /// dictionary.
    ///
    /// The form has the fields `/Fields` reaches and no other: those it lists
    /// and their kids, and the `/Parent`s of one it lists below the top of the
    /// tree. By ISO 32000-2's rules such a parent's other kids are the form's
    /// too. By PDFium's they aren't, as PDFium as of chromium/8152 reads the
    /// parent for what the listed field inherits alone, and has another kid
    /// once a page that lists its widget is loaded: read the form with its
    /// document's pages for those ([`read_on`](Self::read_on)).
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unreadable`] on locked, I/O, or reader-cap failures, or
    /// [`Error::Budget`] when the fields and widgets of the tree, the items of
    /// its values, or what's kept of them are past what's left of `budget`: a
    /// unit of work each field, widget and item, and of memory what's kept of
    /// each, the text decoded for it with it (a string many fields or items
    /// reach by reference is kept once for each, and charged so). A field
    /// [`FIELD_DEPTH`](crate::FIELD_DEPTH) deep or deeper is left out, told
    /// as [`Fault::TooDeep`].
    pub fn read<R: Resolve<'o>>(
        objects: R,
        catalog: &'o Dict,
        rules: Rules,
        budget: &mut Budget,
    ) -> Result<Option<Self>, Error> {
        Self::read_with(objects, catalog, rules, budget, &mut ())
    }

    /// Reads the form a document's catalog names, reporting recoverable ISO
    /// 32000-2 departures to `sink`.
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Self::read`].
    pub fn read_with<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        catalog: &'o Dict,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error> {
        Self::read_under(objects, catalog, rules, &Caps::DEFAULT, budget, sink)
    }

    /// [`read_with`](Self::read_with), held to `caps`.
    pub(crate) fn read_under<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        catalog: &'o Dict,
        rules: Rules,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error> {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        match reader.dict_entry(catalog, None, "AcroForm")? {
            Some(form) => Ok(Some(read_form(&mut reader, Some(form), caps)?.whole())),
            None => Ok(None),
        }
    }

    /// Reads the form a document's catalog names with its `pages`, reporting
    /// recoverable departures to `sink` (`&mut ()` for none): the tree
    /// [`read`](Self::read) reads, and where each of its widgets is on the
    /// pages ([`placed`](Self::placed)), each page's `/Annots` read once. A
    /// widget annotation of a page that is no widget of the tree is told as
    /// [`Fault::WidgetInNoField`], and by ISO 32000-2's rules is in no field,
    /// as `/Fields` is what makes one (§12.7.3).
    ///
    /// By PDFium's rules such a widget is adopted
    /// ([`Widget::is_adopted`](crate::Widget::is_adopted)) where PDFium as of
    /// chromium/8152 makes it a field's: where it, or its `/Parent`, has an
    /// `/FT`, and its full name, a nameless one's its parent's, isn't empty.
    /// The first field of that name with a type, whether of the tree or
    /// adopted, takes it, whatever the widget's own entries say, but for a
    /// field whose kids are all fields; else it's a field of its own, under
    /// its `/Parent`s, or a nameless one its parent's widget, a parent the
    /// tree hasn't read with none of its other kids. The kids of one with
    /// `/Kids` are read with it: widgets of its field, or, where the first is
    /// a field, each a field and it itself none. With no `/AcroForm` they
    /// make a form with no dictionary ([`dict`](Self::dict)); with none
    /// adopted either, there's no form, as by ISO's rules.
    ///
    /// A page listed twice, or two that share an `/Annots` array, give their
    /// widgets' places at each; nothing else of a page is read. What's wrong
    /// in `/Annots` itself, and in its other annotations, is
    /// [`pdf_annots::page_annots_with`]'s to tell. But one that doesn't read,
    /// past a cap or behind a filter the reader doesn't take, say, is passed
    /// over and told here ([`Fault::AnnotUnread`]): the form is no worse for
    /// an annotation of a page's, a widget of its own among them, which is
    /// then on no page.
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Self::read`]; [`Error::Unreadable`] for a
    /// page's `/Annots`, or what it lists, behind a password
    /// ([`Why::Locked`](pdf_objects::Why::Locked)) or whose bytes the source
    /// didn't give ([`Why::Source`](pdf_objects::Why::Source)); and
    /// [`Error::Budget`] where the pages and the elements of each one's
    /// `/Annots`, a unit of work each, or what's kept of them, are past what's
    /// left of `budget`.
    pub fn read_on<R, P, S>(
        objects: R,
        catalog: &'o Dict,
        pages: P,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error>
    where
        R: Resolve<'o>,
        P: IntoIterator<Item = FormPage<'o>>,
        S: Sink<Fault> + ?Sized,
    {
        Self::read_on_under(objects, catalog, pages, rules, &Caps::DEFAULT, budget, sink)
    }

    /// [`read_on`](Self::read_on), held to `caps`.
    pub(crate) fn read_on_under<R, P, S>(
        objects: R,
        catalog: &'o Dict,
        pages: P,
        rules: Rules,
        caps: &Caps,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<Self>, Error>
    where
        R: Resolve<'o>,
        P: IntoIterator<Item = FormPage<'o>>,
        S: Sink<Fault> + ?Sized,
    {
        let mut reader = Reader {
            objects,
            rules,
            budget,
            sink,
        };
        let written = reader.dict_entry(catalog, None, "AcroForm")?;
        let mut read = read_form(&mut reader, written, caps)?;
        read.form.placed = pages::place(&mut reader, &mut read.walk, pages)?;
        // With no form dictionary, only a widget adopted makes a form.
        let form = read.whole();
        Ok(Some(form).filter(|form| written.is_some() || !form.fields.is_empty()))
    }

    /// Reads a form from its `/AcroForm` dictionary, `id` its object number
    /// when it is indirect, reporting recoverable departures to `sink` (`&mut
    /// ()` for none).
    ///
    /// # Errors
    ///
    /// Same error conditions as [`Self::read`].
    pub fn from_dict<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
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
        Ok(read_form(&mut reader, Some((dict, id)), &Caps::DEFAULT)?.whole())
    }

    /// The `/AcroForm` dictionary, or `None` for a form made of its pages'
    /// widgets alone, where the catalog names none
    /// ([`read_on`](Self::read_on)).
    #[must_use]
    pub const fn dict(&self) -> Option<&'o Dict> {
        self.dict
    }

    /// The `/AcroForm` dictionary's object number, or `None` when the catalog
    /// holds it directly or names none.
    #[must_use]
    pub const fn id(&self) -> Option<ObjectId> {
        self.id
    }

    /// Every field of the tree, each before its kids.
    #[must_use]
    pub fn fields(&self) -> &[Field<'o>] {
        &self.fields
    }

    /// The indexes in [`fields`](Self::fields) of the tops of the tree: the
    /// fields `/Fields` lists, in its order, then the top of each field made
    /// of a page's widget ([`read_on`](Self::read_on)).
    #[must_use]
    pub fn roots(&self) -> &[usize] {
        &self.roots
    }

    /// Where the form's widgets are on the pages it was read with
    /// ([`read_on`](Self::read_on)), page by page in the order they were
    /// given, and by slot in each; none for a form read with no pages. A
    /// widget a page lists twice, or two pages list, is here for each.
    #[must_use]
    pub fn placed(&self) -> &[Placed] {
        &self.placed
    }

    /// The fields a user sees, with their indexes in
    /// [`fields`](Self::fields): each that is terminal
    /// ([`Field::is_terminal`]) or has widgets, so that every widget of the
    /// tree is one of theirs. A field whose kids are fields is among them
    /// where a widget is its own ([`Field::widgets`]).
    pub fn terminals(&self) -> impl Iterator<Item = (usize, &Field<'o>)> {
        self.fields
            .iter()
            .enumerate()
            .filter(|(_, field)| field.is_terminal() || !field.widgets().is_empty())
    }

    /// The fully qualified name of the field at `index`: the partial names from
    /// the top of the tree down to it, joined by periods, a field with no
    /// partial name adding nothing. `None` when `index` is out of range.
    #[must_use]
    pub fn full_name(&self, index: usize) -> Option<String> {
        let mut parts = Vec::new();
        let mut at = Some(index);
        while let Some(i) = at {
            let field = self.fields.get(i)?;
            if let Some(name) = field.partial_name() {
                parts.push(name);
            }
            at = field.parent;
        }
        parts.reverse();
        Some(parts.join("."))
    }

    /// The index of the first field whose fully qualified name
    /// ([`full_name`](Self::full_name)) is `name`.
    ///
    /// It looks at each field in turn, matching `name` against the field's
    /// partial names from its own up, and builds no name: a caller with many
    /// names to find in a large form keeps a map of its own from
    /// [`full_name`](Self::full_name).
    #[must_use]
    pub fn find(&self, name: &str) -> Option<usize> {
        (0..self.fields.len()).find(|&i| self.is_named(i, name))
    }

    /// Whether the fully qualified name of the field at `index` is `name`:
    /// `name` is eaten from its end, a partial name and the period before it
    /// at a time, a field with no partial name eating nothing.
    fn is_named(&self, index: usize, name: &str) -> bool {
        let mut rest = name;
        // Whether a partial name has been eaten, so the next is followed by
        // a period.
        let mut joined = false;
        let mut at = Some(index);
        while let Some(field) = at.and_then(|i| self.fields.get(i)) {
            if let Some(part) = field.partial_name() {
                if joined {
                    match rest.strip_suffix('.') {
                        Some(before) => rest = before,
                        None => return false,
                    }
                }
                match rest.strip_suffix(part) {
                    Some(before) => rest = before,
                    None => return false,
                }
                joined = true;
            }
            at = field.parent;
        }
        rest.is_empty()
    }

    /// The bytes of the form's default appearance string (`/DA`), which a field
    /// with none of its own is drawn with.
    #[must_use]
    pub fn default_appearance(&self) -> Option<&[u8]> {
        self.da.as_deref()
    }

    /// The form's quadding (`/Q`), for a field with none of its own; left when
    /// none is written.
    #[must_use]
    pub fn quadding(&self) -> Quadding {
        self.quadding.unwrap_or_default()
    }

    /// Whether the form asks its reader to make the fields' appearances
    /// (`/NeedAppearances`).
    #[must_use]
    pub const fn need_appearances(&self) -> bool {
        self.need_appearances
    }

    /// The form's `/SigFlags`: bit 1 says signatures exist, bit 2 that the file
    /// is to be saved by appending only.
    #[must_use]
    pub const fn sig_flags(&self) -> u32 {
        self.sig_flags
    }

    /// Whether the form holds an XFA form too, by the rules the form was
    /// read under, as [`FormKind::read`] counts it by the same rules: by
    /// [`Rules::Pdfium`] an `/XFA` entry is written, whatever it holds; by
    /// [`Rules::Iso`] it is, or refers to, a stream or an array (ISO 32000-2
    /// §12.7.3, Table 224). [`FormKind::read`] says too whether the XFA is
    /// the whole form.
    ///
    /// [`FormKind::read`]: crate::FormKind::read
    #[must_use]
    pub const fn has_xfa(&self) -> bool {
        self.has_xfa
    }

    /// The form's default resources (`/DR`), with the dictionary's object
    /// number when it is indirect.
    #[must_use]
    pub const fn resources(&self) -> Option<(&'o Dict, Option<ObjectId>)> {
        self.resources
    }

    /// The names of the fonts in the default resources (`/DR /Font`), which a
    /// `/DA` string's font operator may name.
    pub fn font_names(&self) -> impl Iterator<Item = &'o [u8]> {
        self.fonts
            .into_iter()
            .flat_map(|(fonts, _)| fonts.iter().map(|(name, _)| name))
    }

    /// The font the default resources hold under `name`, with its object
    /// number when it is indirect, its references followed as `rules` reads
    /// them; `None` when there is none or it isn't a dictionary.
    ///
    /// # Errors
    ///
    /// Returns [`Error::Unreadable`] on locked, I/O, or reader-cap failures.
    pub fn font<R: Resolve<'o>>(
        &self,
        objects: R,
        name: &[u8],
        rules: Rules,
    ) -> Result<Option<(&'o Dict, Option<ObjectId>)>, Error> {
        let Some((fonts, within)) = self.fonts else {
            return Ok(None);
        };
        let Some(raw) = fonts.get(name) else {
            return Ok(None);
        };
        let mut reader = Reader {
            objects,
            rules,
            budget: &mut Budget::unlimited(),
            sink: &mut (),
        };
        let Some((object, id)) = reader.reached(raw, within)? else {
            return Ok(None);
        };
        let own = raw.as_reference().is_some().then_some(id).flatten();
        Ok(object.as_dict().map(|dict| (dict, own)))
    }

    /// The font a `/DA` string's font name `name` draws a field's text in: the
    /// default resources' font of that name, read through `fonts` under
    /// `rules`, or the standard 14 font the name falls back to where they have
    /// none ([`FieldFont::find`] over the form's `/DR /Font`), departures told
    /// to `sink`. The fields that draw in one font read it once, as `fonts`
    /// keeps it.
    ///
    /// # Errors
    ///
    /// As [`FieldFont::find`]: [`Error::Budget`] where what the font costs is
    /// past what's left of `budget`, [`Error::Unreadable`] on locked, I/O, or
    /// reader-cap failures.
    #[cfg(feature = "text-layout")]
    pub fn field_font<R, S>(
        &self,
        objects: R,
        name: &[u8],
        fonts: &pdf_fonts::Fonts,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<FieldFont, Error>
    where
        R: Resolve<'o> + pdf_objects::Streams + Copy,
        S: Sink<Fault> + ?Sized,
    {
        FieldFont::find(objects, self.fonts, name, fonts, rules, budget, sink)
    }
}

impl fmt::Debug for Form<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Form")
            .field("id", &self.id)
            .field("fields", &self.fields.len())
            .field("roots", &self.roots.len())
            .field("placed", &self.placed.len())
            .field("need_appearances", &self.need_appearances)
            .field("sig_flags", &self.sig_flags)
            .finish_non_exhaustive()
    }
}

/// What a field hands down to its kids.
#[derive(Clone, Default)]
pub(crate) struct Inherited<'o> {
    field_type: Option<FieldType>,
    flags: Option<FieldFlags>,
    value: Option<Arc<FieldValue<'o>>>,
    default_value: Option<Arc<FieldValue<'o>>>,
    /// `/Opt` and `/I` as a field hands them down ([`Found::entry`]),
    /// undecoded, and `/TI`.
    options: Option<EntryAt<'o>>,
    selected: Option<EntryAt<'o>>,
    top_index: Option<u32>,
    da: Option<Cow<'o, [u8]>>,
    /// The form's `/DA` as PDFium's font map reads it ([`Field::form_da`]),
    /// handed down unchanged.
    #[cfg(feature = "text-layout")]
    form_da: Option<Cow<'o, [u8]>>,
    quadding: Option<Quadding>,
    max_len: Option<u32>,
    /// Whether a `/MaxLen` was held on the way down, a number or not, `null`
    /// included: a field below one takes none of its widgets' under PDFium's
    /// rules.
    pub(crate) max_len_held: bool,
}

/// What an entry of `/Fields` or `/Kids` turned out to be.
pub(crate) enum Node<'o> {
    Field(usize),
    Widget(Widget<'o>),
    Skipped,
}

/// The walk over a form's fields, and what it has read.
pub(crate) struct Walk<'o> {
    pub(crate) fields: Vec<Field<'o>>,
    pub(crate) roots: Vec<usize>,
    /// What the form hands the fields at the top of the tree.
    pub(crate) base: Inherited<'o>,
    /// What each field hands its kids, and how deep it is.
    pub(crate) handed: Vec<Inherited<'o>>,
    pub(crate) depths: Vec<usize>,
    pub(crate) by_id: HashMap<ObjectId, usize>,
    values: HashMap<(ObjectId, &'static str), Option<Arc<FieldValue<'o>>>>,
    pub(crate) seen: HashSet<ObjectId>,
    /// The `/Kids` arrays read to their ends, by [`array_key`], each with the
    /// places of its kids written in place: every other element was read
    /// then, so a field that has the array too reads those alone.
    kids_read: HashMap<usize, Arc<[usize]>>,
    count: usize,
    /// How deep a field is read ([`FIELD_DEPTH`](crate::FIELD_DEPTH)).
    pub(crate) depth: usize,
    /// Whether a page's widgets are being placed, so that a field read now is
    /// one `/Fields` doesn't reach ([`Field::is_adopted`]).
    pub(crate) adopting: bool,
}

impl<'o> Walk<'o> {
    /// Gives the field at `field` one more widget, found after its kids were
    /// read, `within` the object it's in where it has no number. Under
    /// PDFium's rules the field takes a `/MaxLen` from it as [`node`] has a
    /// field take its first widget's that has one.
    pub(crate) fn add_widget<R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        &mut self,
        reader: &mut Reader<'_, R, S>,
        field: usize,
        widget: Widget<'o>,
        within: Option<ObjectId>,
    ) -> Result<(), Error> {
        let has = |widget: &Widget<'_>| !widget.merged && widget.dict.get("MaxLen").is_some();
        let into = &mut self.fields[field];
        let first = has(&widget) && !into.widgets.iter().any(has);
        into.widgets.push(widget);
        if reader.rules == Rules::Pdfium && first && !self.handed[field].max_len_held {
            into.max_len = reader
                .int_entry(widget.dict, widget.id.or(within), "MaxLen")?
                .and_then(|n| u32::try_from(n).ok());
        }
        Ok(())
    }
}

/// What tells the array `entries` from every other of the file: where it's
/// held, which is one place however many entries name it. None for one of no
/// elements, which is nowhere.
pub(crate) fn array_key(entries: &[Object]) -> Option<usize> {
    (!entries.is_empty()).then_some(entries.as_ptr() as usize)
}

/// A form as it's read: its own entries, and the walk over its fields, which
/// are the form's once the walk is done.
struct Read<'o> {
    form: Form<'o>,
    walk: Walk<'o>,
}

impl<'o> Read<'o> {
    fn whole(self) -> Form<'o> {
        let mut form = self.form;
        (form.fields, form.roots) = (self.walk.fields, self.walk.roots);
        form
    }
}

/// The default resources (`/DR`) of the form `dict`, object `id`, and their
/// font dictionary (`/Font`), each with its own number when it is indirect.
fn default_resources<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    dict: &'o Dict,
    id: Option<ObjectId>,
) -> Result<(Option<DictAt<'o>>, Option<DictAt<'o>>), Error> {
    let resources = reader.dict_entry(dict, id, "DR")?;
    let fonts = match resources {
        Some((dr, dr_id)) => reader.dict_entry(dr, dr_id.or(id), "Font")?,
        None => None,
    };
    Ok((resources, fonts))
}

/// The form `dict`'s `/DA`, object `id`, as PDFium's font map reads it under
/// [`Rules::Pdfium`] (`CPDF_BAFontMap::GetAnnotDefaultFont`, as of
/// chromium/8152): by `GetFieldAttrForDict` and `GetString`, so through the
/// one more reference `GetString` follows from one held, where
/// `CPDF_InteractiveForm::GetDefaultAppearance`, which the form's own
/// ([`Form::default_appearance`]) is read as, follows one. Read quietly, as
/// the form's `/DA` is told where it's read as its own. None under
/// [`Rules::Iso`], which reads one string for both.
#[cfg(feature = "text-layout")]
fn font_map_da<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &Reader<'_, R, S>,
    dict: &'o Dict,
    id: Option<ObjectId>,
) -> Result<Option<Cow<'o, [u8]>>, Error> {
    if reader.rules == Rules::Iso {
        return Ok(None);
    }
    let objects: &dyn Resolve<'o> = &reader.objects;
    let mut quiet = Reader {
        objects,
        rules: reader.rules,
        budget: &mut Budget::unlimited(),
        sink: &mut (),
    };
    match quiet.attribute(dict, id, "DA")? {
        Some(held) => quiet.bytes_of(held, "DA"),
        None => Ok(None),
    }
}

/// The font dictionary of the default resources of the form `catalog` names
/// (`/AcroForm /DR /Font`), as [`Form`] holds it, nothing else of the form
/// read.
#[cfg(feature = "text-layout")]
pub(crate) fn catalog_fonts<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    catalog: &'o Dict,
) -> Result<Option<DictAt<'o>>, Error> {
    match reader.dict_entry(catalog, None, "AcroForm")? {
        Some((dict, id)) => Ok(default_resources(reader, dict, id)?.1),
        None => Ok(None),
    }
}

/// Reads the form `written`, its dictionary and that's object number, and the
/// tree its `/Fields` gives; a form of no entries and no fields for none.
fn read_form<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    written: Option<DictAt<'o>>,
    caps: &Caps,
) -> Result<Read<'o>, Error> {
    let mut form = Form {
        dict: written.map(|(dict, _)| dict),
        id: written.and_then(|(_, id)| id),
        fields: Vec::new(),
        roots: Vec::new(),
        placed: Vec::new(),
        da: None,
        quadding: None,
        need_appearances: false,
        sig_flags: 0,
        has_xfa: false,
        resources: None,
        fonts: None,
    };
    let mut walk = Walk {
        fields: Vec::new(),
        roots: Vec::new(),
        base: Inherited::default(),
        handed: Vec::new(),
        depths: Vec::new(),
        by_id: HashMap::new(),
        values: HashMap::new(),
        seen: HashSet::new(),
        kids_read: HashMap::new(),
        count: 0,
        depth: caps.depth,
        adopting: false,
    };
    let Some((dict, id)) = written else {
        return Ok(Read { form, walk });
    };
    form.da = reader.bytes_entry(dict, id, "DA")?;
    #[cfg(feature = "text-layout")]
    let form_da = font_map_da(reader, dict, id)?;
    form.quadding =
        (reader.int_entry(dict, id, "Q")?).map(|n| Quadding::from_pdf_int(i64::from(n)));
    form.need_appearances = reader
        .bool_entry(dict, id, "NeedAppearances")?
        .unwrap_or(false);
    form.sig_flags = reader
        .int_entry(dict, id, "SigFlags")?
        .map_or(0, |n| n as u32);
    form.has_xfa = crate::kind::has_xfa(reader, dict, id)?;
    (form.resources, form.fonts) = default_resources(reader, dict, id)?;

    walk.base = Inherited {
        da: form.da.clone(),
        #[cfg(feature = "text-layout")]
        form_da,
        quadding: form.quadding,
        ..Inherited::default()
    };
    if let Some((entries, within)) = reader.array_entry(dict, id, "Fields")? {
        let inherited = walk.base.clone();
        let mut deferred = Vec::new();
        for raw in entries {
            if has_parent_dict(reader, raw, within)? {
                deferred.push(raw);
            } else if let Node::Field(index) = node(
                reader, &mut walk, raw, within, None, &inherited, 0, false, false,
            )? {
                walk.roots.push(index);
            }
        }
        if reader.rules == Rules::Pdfium {
            adopt::listed_kids(reader, &mut walk, &deferred, within)?;
        } else if !deferred.is_empty() {
            attach_deferred(reader, &mut walk, &deferred, within, &inherited)?;
        }
    }
    phase!(
        DEBUG,
        "form",
        fields = walk.fields.len(),
        entries = walk.count
    );
    Ok(Read { form, walk })
}

/// Whether `raw` in `/Fields` resolves to a dictionary whose `/Parent` also
/// resolves to a dictionary, so top-level roots in `/Fields` should walk first.
fn has_parent_dict<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &Reader<'_, R, S>,
    raw: &'o Object,
    within: Option<ObjectId>,
) -> Result<bool, Error> {
    let objects: &dyn Resolve<'o> = &reader.objects;
    let mut quiet = Reader {
        objects,
        rules: reader.rules,
        budget: &mut Budget::unlimited(),
        sink: &mut (),
    };
    let Some((obj, reached_id)) = quiet.reached(raw, within)? else {
        return Ok(false);
    };
    let Some(dict) = obj.as_dict() else {
        return Ok(false);
    };
    let entry_within = raw.as_reference().and(reached_id).or(within);
    Ok(quiet.dict_entry(dict, entry_within, "Parent")?.is_some())
}

/// Whether `raw` resolves to an unseen field kid dictionary (having `/T` or an
/// array `/Kids`).
fn is_field_kid<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &Reader<'_, R, S>,
    seen: &HashSet<ObjectId>,
    raw: &'o Object,
    within: Option<ObjectId>,
) -> Result<bool, Error> {
    let objects: &dyn Resolve<'o> = &reader.objects;
    let mut quiet = Reader {
        objects,
        rules: reader.rules,
        budget: &mut Budget::unlimited(),
        sink: &mut (),
    };
    let Some((obj, reached_id)) = quiet.reached(raw, within)? else {
        return Ok(false);
    };
    let id = raw.as_reference().and(reached_id);
    if id.is_some_and(|oid| seen.contains(&oid)) {
        return Ok(false);
    }
    let Some(dict) = obj.as_dict() else {
        return Ok(false);
    };
    Ok(dict.get("T").is_some() || quiet.array_entry(dict, id.or(within), "Kids")?.is_some())
}

/// Pass 2 over `/Fields` entries whose `/Parent` resolves to a dictionary, by
/// ISO's rules (by PDFium's, [`adopt::listed_kids`]): skips entries already
/// reached via Pass 1 `/Kids`, and otherwise climbs `/Parent` (up to the walk's
/// depth, cycle-safe) so ancestors are loaded, with their kids, and inherited
/// from before attaching unreferenced children or widgets.
fn attach_deferred<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    deferred: &[&'o Object],
    within: Option<ObjectId>,
    form_inherited: &Inherited<'o>,
) -> Result<(), Error> {
    // Pre-scan which parent `ObjectId`s have at least one field kid among
    // `deferred`, so mixed nameless widgets + field kids under a `/Kids`-less
    // parent become terminal fields regardless of their order in `/Fields`.
    let mut mixed_parents = HashSet::new();
    {
        let objects: &dyn Resolve<'o> = &reader.objects;
        let mut quiet = Reader {
            objects,
            rules: reader.rules,
            budget: &mut Budget::unlimited(),
            sink: &mut (),
        };
        for &raw in deferred {
            if let Some((obj, reached_id)) = quiet.reached(raw, within)?
                && let Some(dict) = obj.as_dict()
            {
                let entry_within = raw.as_reference().and(reached_id).or(within);
                if (dict.get("T").is_some()
                    || quiet.array_entry(dict, entry_within, "Kids")?.is_some())
                    && let Some(p_raw) = dict.get("Parent")
                    && p_raw.as_reference().is_some()
                    && let Some((p_obj, Some(p_id))) = quiet.reached(p_raw, entry_within)?
                    && p_obj.as_dict().is_some()
                {
                    mixed_parents.insert(p_id);
                }
            }
        }
    }

    for &raw in deferred {
        let entry_info = {
            let objects: &dyn Resolve<'o> = &reader.objects;
            let mut quiet = Reader {
                objects,
                rules: reader.rules,
                budget: &mut Budget::unlimited(),
                sink: &mut (),
            };
            quiet.reached(raw, within)?
        };
        let Some((entry_obj, reached_id)) = entry_info else {
            continue;
        };
        let entry_id = raw.as_reference().and(reached_id);
        if entry_id.is_some_and(|oid| walk.seen.contains(&oid)) {
            continue;
        }
        let Some(entry_dict) = entry_obj.as_dict() else {
            continue;
        };

        // Climb `/Parent` references up to the walk's depth.
        let mut ancestors: Vec<(&'o Object, ObjectId, Option<ObjectId>)> = Vec::new();
        let mut anchor: Option<(usize, ObjectId)> = None;
        {
            let objects: &dyn Resolve<'o> = &reader.objects;
            let mut quiet = Reader {
                objects,
                rules: reader.rules,
                budget: &mut Budget::unlimited(),
                sink: &mut (),
            };
            let mut climbed = HashSet::new();
            if let Some(oid) = entry_id {
                climbed.insert(oid);
            }
            let mut cur_dict = entry_dict;
            let mut cur_within = entry_id.or(within);
            while ancestors.len() + 1 < walk.depth {
                let Some(p_raw) = cur_dict.get("Parent") else {
                    break;
                };
                if p_raw.as_reference().is_none() {
                    break;
                }
                let Some((p_obj, Some(p_id))) = quiet.reached(p_raw, cur_within)? else {
                    break;
                };
                let Some(p_dict) = p_obj.as_dict() else {
                    break;
                };
                if let Some(&existing_idx) = walk.by_id.get(&p_id) {
                    anchor = Some((existing_idx, p_id));
                    break;
                }
                if walk.seen.contains(&p_id) || !climbed.insert(p_id) {
                    break;
                }
                ancestors.push((p_raw, p_id, cur_within));
                cur_dict = p_dict;
                cur_within = Some(p_id);
            }
        }

        let mut cur_parent = anchor.map(|(idx, pid)| (idx, Some(pid)));
        for (p_raw, p_id, raw_within) in ancestors.into_iter().rev() {
            if let Some(&idx) = walk.by_id.get(&p_id) {
                cur_parent = Some((idx, Some(p_id)));
                continue;
            }
            if walk.seen.contains(&p_id) {
                cur_parent = None;
                break;
            }
            let (inh, depth) = match cur_parent {
                Some((p_idx, _)) => (walk.handed[p_idx].clone(), walk.depths[p_idx] + 1),
                None => (form_inherited.clone(), 0),
            };
            match node(
                reader, &mut *walk, p_raw, raw_within, cur_parent, &inh, depth, false, true,
            )? {
                Node::Field(idx) => {
                    if let Some((p_idx, _)) = cur_parent {
                        walk.fields[p_idx].kids.push(idx);
                    } else {
                        walk.roots.push(idx);
                    }
                    cur_parent = Some((idx, Some(p_id)));
                }
                _ => {
                    cur_parent = None;
                    break;
                }
            }
        }

        if entry_id.is_some_and(|oid| walk.seen.contains(&oid)) {
            if let Some((p_idx, p_id)) = cur_parent
                && walk.fields[p_idx].is_terminal()
                && walk.fields[p_idx].field_type.is_none()
            {
                reader.say(p_id, None, Fault::MissingFieldType);
            }
            continue;
        }

        match cur_parent {
            Some((p_idx, p_id)) => {
                let inh = walk.handed[p_idx].clone();
                let depth = walk.depths[p_idx] + 1;
                let as_field = !walk.fields[p_idx].kids.is_empty()
                    || p_id.is_some_and(|pid| mixed_parents.contains(&pid));
                match node(
                    reader,
                    &mut *walk,
                    raw,
                    within,
                    Some((p_idx, p_id)),
                    &inh,
                    depth,
                    as_field,
                    false,
                )? {
                    Node::Field(kid) => walk.fields[p_idx].kids.push(kid),
                    Node::Widget(mut widget) => {
                        widget.index = walk.fields[p_idx].widgets.len();
                        walk.add_widget(reader, p_idx, widget, p_id)?;
                    }
                    Node::Skipped => {}
                }
                if walk.fields[p_idx].is_terminal() && walk.fields[p_idx].field_type.is_none() {
                    reader.say(p_id, None, Fault::MissingFieldType);
                }
            }
            None => {
                if let Node::Field(idx) = node(
                    reader,
                    &mut *walk,
                    raw,
                    within,
                    None,
                    form_inherited,
                    0,
                    false,
                    false,
                )? {
                    walk.roots.push(idx);
                }
            }
        }
    }
    Ok(())
}

/// Reads one entry of `/Fields` or of a field's `/Kids`, and the tree under
/// it. `parent` is the field whose `/Kids` holds the entry, with its number.
#[expect(clippy::too_many_arguments)]
pub(crate) fn node<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    raw: &'o Object,
    within: Option<ObjectId>,
    parent: Option<(usize, Option<ObjectId>)>,
    inherited: &Inherited<'o>,
    depth: usize,
    as_field: bool,
    pending_kid: bool,
) -> Result<Node<'o>, Error> {
    let Some((object, reached_id)) = reader.reached(raw, within)? else {
        return Ok(Node::Skipped);
    };
    let id = if raw.as_reference().is_some() {
        reached_id
    } else {
        reader.say(within, raw.at(), Fault::DirectField);
        None
    };
    let Some(dict) = object.as_dict() else {
        reader.say(id.or(within), object.at(), Fault::FieldNotDict);
        return Ok(Node::Skipped);
    };
    if let Some(id) = id
        && !walk.seen.insert(id)
    {
        reader.say(within, raw.at(), Fault::FieldLoop(id));
        return Ok(Node::Skipped);
    }
    // A unit of work each field and widget reached, and of memory what's
    // kept of it, a field's size the larger.
    walk.count += 1;
    reader.budget.charge_work(1)?;
    reader.budget.charge_memory(size_of::<Field<'_>>())?;
    if let Some((_, Some(parent_id))) = parent
        && reader.sink.wants()
        && dict.get("Parent").and_then(Object::as_reference) != Some(parent_id)
    {
        reader.say(id.or(within), None, Fault::ParentMismatch);
    }

    let kids = reader.array_entry(dict, id.or(within), "Kids")?;
    // A kid with no name and no kids of its own is one of its parent's
    // widgets, not a field, unless its sibling in `/Kids` is a field
    // (`as_field`, by ISO's rules).
    if !as_field && parent.is_some() && kids.is_none() && dict.get("T").is_none() {
        return Ok(Node::Widget(Widget {
            dict,
            id,
            merged: false,
            has_kids: false,
            placed: false,
            adopted: false,
            // Its place among its field's widgets, known where it's kept.
            index: 0,
        }));
    }
    if depth >= walk.depth {
        reader.say(id.or(within), None, Fault::TooDeep);
        return Ok(Node::Skipped);
    }
    // An array another field has too was read for that one, and each kid it
    // names is read once: only those written in place are read again, so many
    // fields with one array cost what they hold, not that many times it.
    let key = kids.and_then(|(entries, _)| array_key(entries));
    let again = key.and_then(|key| walk.kids_read.get(&key).cloned());
    let kids = kids.map(|(entries, kids_within)| {
        let count = again.as_ref().map_or(entries.len(), |places| places.len());
        let place = {
            let again = again.clone();
            move |nth: usize| again.as_ref().map_or(nth, |places| places[nth])
        };
        let kids = (0..count).map(move |nth| (place(nth), &entries[place(nth)]));
        (entries, kids, kids_within)
    });
    if let Some((entries, kids, _)) = &kids {
        // Each is looked at here, whatever it's found to be.
        reader.budget.charge_work(kids.len() as u64)?;
        if kids.len() < entries.len() {
            reader.say(id.or(within), None, Fault::KidsShared);
        }
    }
    // Whether a kid is a field, which makes the field no terminal one and,
    // by ISO's rules, each nameless kid a field too. By PDFium's a nameless
    // kid is a widget of the field whatever its siblings are
    // (`CPDF_InteractiveForm::AddTerminalField`, as of chromium/8152).
    let mut mixed = false;
    if let Some((_, kids, kids_within)) = &kids
        && depth + 1 < walk.depth
    {
        for (_, raw) in kids.clone() {
            if is_field_kid(reader, &walk.seen, raw, *kids_within)? {
                mixed = true;
                break;
            }
        }
    }

    let at = id.or(within);
    // A terminal field's `/T` written as a reference is read as PDFium's
    // form loader copies it in place, under its rules.
    let pdfium = reader.rules == Rules::Pdfium;
    let above = parent.map(|(index, _)| index);
    let index = own_field(
        reader,
        walk,
        (dict, id),
        within,
        above,
        inherited,
        depth,
        pdfium && !mixed,
    )?;
    let handed = walk.handed[index].clone();
    let mut field_type = handed.field_type;

    match kids {
        Some((entries, kids, kids_within)) => {
            // Whether the first kid is a widget.
            let mut leads = false;
            for (place, raw) in kids {
                match node(
                    reader,
                    walk,
                    raw,
                    kids_within,
                    Some((index, id)),
                    &handed,
                    depth + 1,
                    mixed && !pdfium,
                    false,
                )? {
                    Node::Field(kid) => walk.fields[index].kids.push(kid),
                    Node::Widget(mut widget) => {
                        leads |= place == 0;
                        widget.index = walk.fields[index].widgets.len();
                        walk.fields[index].widgets.push(widget);
                    }
                    Node::Skipped => {}
                }
            }
            if let Some(key) = key.filter(|_| again.is_none()) {
                let direct = |&place: &usize| entries[place].as_dict().is_some();
                let places = (0..entries.len()).filter(direct).collect();
                walk.kids_read.insert(key, places);
            }
            // By PDFium's rules a field with no `/FT` entry of its own takes
            // the type of its first widget that has one: a field whose first
            // kid is a widget is read as a terminal one at once, by the type
            // it inherits where there is one, and any other only as its
            // widget is, by its own entry alone.
            if pdfium && dict.get("FT").is_none() && (!leads || field_type.is_none()) {
                type_from_widget(reader, &mut walk.fields[index], at)?;
                field_type = walk.fields[index].field_type;
            }
            // A field that is a widget too, though it has a `/Kids` array:
            // one more of its widgets, after its kids', so none of theirs
            // moves.
            if dict.get("Subtype").and_then(Object::as_name) == Some(b"Widget") {
                let field = &mut walk.fields[index];
                field.widgets.push(Widget {
                    dict,
                    id,
                    merged: true,
                    has_kids: true,
                    placed: false,
                    adopted: false,
                    index: field.widgets.len(),
                });
            }
        }
        None => {
            if parent.is_none() && walk.fields[index].name.is_none() {
                reader.say(at, None, Fault::MissingName);
            }
            // A field that is its own widget: one dictionary holds both (or a
            // nameless widget kid promoted to a terminal field alongside field
            // siblings).
            if !pending_kid
                && (as_field
                    || dict.get("Subtype").and_then(Object::as_name) == Some(b"Widget")
                    || dict.get("Rect").is_some())
            {
                walk.fields[index].widgets.push(Widget {
                    dict,
                    id,
                    merged: true,
                    has_kids: false,
                    placed: false,
                    adopted: false,
                    index: 0,
                });
            }
        }
    }
    // Under PDFium's rules a field with no `/MaxLen` of its own or an
    // ancestor's takes the first of its widgets' own, as PDFium as of
    // chromium/8152 reads a field's (`core/fpdfdoc/cpdf_formfield.cpp`,
    // `GetMaxLen`): the first widget whose dictionary has the key, whatever
    // it holds, and none where that's no number of 0 or more. An entry that
    // holds `null` is one, as PDFium's dictionaries keep it, so the widgets
    // aren't read below it; one that reaches no object isn't. ISO 32000-2
    // gives the entry to fields alone (§12.7.5.3). A field that is its own
    // widget has one dictionary, whose entry was read above: it isn't read
    // again, which would tell what is wrong with it a second time.
    if pdfium && !handed.max_len_held {
        let first = (walk.fields[index].widgets.iter())
            .find(|widget| !widget.merged && widget.dict.get("MaxLen").is_some())
            .map(|widget| (widget.dict, widget.id.or(at)));
        if let Some((widget, within)) = first {
            walk.fields[index].max_len = reader
                .int_entry(widget, within, "MaxLen")?
                .and_then(|n| u32::try_from(n).ok());
        }
    }
    let field = &walk.fields[index];
    let shown = field.is_terminal() || field.widgets.iter().any(|widget| !widget.merged);
    if !pending_kid && shown && field_type.is_none() {
        reader.say(at, None, Fault::MissingFieldType);
    }
    Ok(Node::Field(index))
}

/// Loads the field `dict` under `parent`, or at the top of the tree, by what
/// it itself holds alone: its `/Kids` aren't read, and it's no widget yet.
/// `copied` is [`own_field`]'s. It costs what a field the walk reaches costs.
pub(crate) fn enter<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    (dict, id): DictAt<'o>,
    within: Option<ObjectId>,
    parent: Option<usize>,
    copied: bool,
) -> Result<usize, Error> {
    walk.count += 1;
    reader.budget.charge_work(1)?;
    reader.budget.charge_memory(size_of::<Field<'_>>())?;
    walk.seen.extend(id);
    let (inherited, depth) = match parent {
        Some(above) => (walk.handed[above].clone(), walk.depths[above] + 1),
        None => (walk.base.clone(), 0),
    };
    let index = own_field(
        reader,
        walk,
        (dict, id),
        within,
        parent,
        &inherited,
        depth,
        copied,
    )?;
    match parent {
        Some(above) => walk.fields[above].kids.push(index),
        None => walk.roots.push(index),
    }
    Ok(index)
}

/// Reads what the field `dict` itself holds, over what it inherits, as one
/// more of the walk's fields, with no kids and no widgets yet, and gives its
/// index. `copied` says that a `/T` written as a reference is read as
/// PDFium's form loader copies a terminal field's in place.
#[expect(clippy::too_many_arguments)]
fn own_field<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    walk: &mut Walk<'o>,
    (dict, id): DictAt<'o>,
    within: Option<ObjectId>,
    parent: Option<usize>,
    inherited: &Inherited<'o>,
    depth: usize,
    copied: bool,
) -> Result<usize, Error> {
    let at = id.or(within);
    let copied = copied && dict.get("T").and_then(Object::as_reference).is_some();
    let name = if copied {
        reader.copied_text(dict, at, "T")?
    } else {
        reader.text_entry(dict, at, "T")?
    };
    // Each attribute a field inherits is its own where it holds one
    // (`Reader::attribute`): by PDFium's rules one held stops the
    // inheritance whatever it holds; by ISO's, one of the wrong type is
    // told and the parent's taken.
    let pdfium = reader.rules == Rules::Pdfium;
    let field_type = match reader.attribute(dict, at, "FT")? {
        Some(held) => match reader.name_of(held, "FT")? {
            Some(ft) => known_type(reader, at, ft),
            None if pdfium => None,
            None => inherited.field_type,
        },
        None => inherited.field_type,
    };
    let flags = match reader.attribute(dict, at, "Ff")? {
        Some(held) => (reader.flags_of(held, "Ff")?)
            .map(FieldFlags::from_bits)
            .or(inherited.flags),
        None => inherited.flags,
    };
    let value = own_value(reader, &mut walk.values, dict, at, "V", &inherited.value)?;
    let default_value = own_value(
        reader,
        &mut walk.values,
        dict,
        at,
        "DV",
        &inherited.default_value,
    )?;
    // A choice field's options and selected indices, or a button field's
    // export values, found here and decoded when they're asked for
    // (`Field::options`, `Field::selected`); and the top index, a number.
    let options = own_entry(reader, dict, at, "Opt", inherited.options);
    let selected = own_entry(reader, dict, at, "I", inherited.selected);
    let top_index = match reader.attribute(dict, at, "TI")? {
        Some(held) => (reader.int_of(held, "TI")?)
            .map(|n| u32::try_from(n).unwrap_or(0))
            .or(inherited.top_index),
        None => inherited.top_index,
    };
    let da = match reader.attribute(dict, at, "DA")? {
        Some(held) => match reader.bytes_of(held, "DA")? {
            Some(da) => Some(da),
            None if pdfium => None,
            None => inherited.da.clone(),
        },
        None => inherited.da.clone(),
    };
    let quadding = match reader.attribute(dict, at, "Q")? {
        Some(held) => (reader.int_of(held, "Q")?)
            .map(|n| Quadding::from_pdf_int(i64::from(n)))
            .or(inherited.quadding),
        None => inherited.quadding,
    };
    let held_max_len = match reader.attribute(dict, at, "MaxLen")? {
        Some(held) => Some(reader.int_of(held, "MaxLen")?),
        None => None,
    };
    let max_len_held = held_max_len.is_some() || inherited.max_len_held;
    let max_len = match held_max_len {
        Some(n) if pdfium => n.and_then(|n| u32::try_from(n).ok()),
        _ => (held_max_len.flatten())
            .and_then(|n| u32::try_from(n).ok())
            .or(inherited.max_len),
    };

    let index = walk.fields.len();
    if let Some(oid) = id {
        walk.by_id.insert(oid, index);
    }
    let handed = Inherited {
        field_type,
        flags,
        value: value.clone(),
        default_value: default_value.clone(),
        options: options.entry,
        selected: selected.entry,
        top_index,
        da: da.clone(),
        #[cfg(feature = "text-layout")]
        form_da: inherited.form_da.clone(),
        quadding,
        max_len,
        max_len_held,
    };
    walk.handed.push(handed);
    walk.depths.push(depth);
    walk.fields.push(Field {
        dict,
        id,
        parent,
        kids: Vec::new(),
        widgets: Vec::new(),
        adopted: walk.adopting,
        name,
        field_type,
        kind: field_type.map(|ft| kind_of(ft, flags.unwrap_or_default(), reader.rules)),
        flags: flags.unwrap_or_default(),
        value,
        default_value,
        da,
        #[cfg(feature = "text-layout")]
        form_da: inherited.form_da.clone(),
        quadding,
        max_len,
        options,
        selected,
        top_index,
    });
    Ok(index)
}

/// The type the `/FT` name `ft`, read within `at`, gives; one it gives none
/// for is told.
fn known_type<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    at: Option<ObjectId>,
    ft: &[u8],
) -> Option<FieldType> {
    let field_type = FieldType::from_name(ft);
    if field_type.is_none() {
        reader.say(at, None, Fault::WrongType { key: "FT" });
    }
    field_type
}

/// Gives `field`, read within `at`, the type of the first of its widgets
/// whose dictionary has an `/FT`, and that widget's `/Ff`, where it has one,
/// over the field's own, as PDFium as of chromium/8152 copies both into the
/// field's dictionary (`core/fpdfdoc/cpdf_interactiveform.cpp`,
/// `AddTerminalField`). What the field handed its kids stays as it was:
/// PDFium's copy reaches the kids with no type of their own too, as it edits
/// the file's dictionary while it reads it.
fn type_from_widget<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    field: &mut Field<'o>,
    at: Option<ObjectId>,
) -> Result<(), Error> {
    let typed = (field.widgets.iter()).find(|widget| widget.dict.get("FT").is_some());
    match typed {
        Some(&Widget { dict, id, .. }) => type_from(reader, field, dict, id.or(at)),
        None => Ok(()),
    }
}

/// Gives `field` the type the widget `dict`, read within `at`, has, and its
/// `/Ff` where it has one ([`type_from_widget`]).
pub(crate) fn type_from<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    field: &mut Field<'o>,
    dict: &'o Dict,
    at: Option<ObjectId>,
) -> Result<(), Error> {
    // Both are read before either is given, so one that doesn't read leaves
    // the field as it was.
    let field_type = match reader.attribute(dict, at, "FT")? {
        Some(held) => {
            let named = reader.name_of(held, "FT")?;
            Some(named.and_then(|ft| known_type(reader, at, ft)))
        }
        None => None,
    };
    let flags = match reader.attribute(dict, at, "Ff")? {
        Some(held) => reader.flags_of(held, "Ff")?,
        None => None,
    };
    field.field_type = field_type.unwrap_or(field.field_type);
    field.flags = flags.map_or(field.flags, FieldFlags::from_bits);
    field.kind = (field.field_type).map(|ft| kind_of(ft, field.flags, reader.rules));
    Ok(())
}

/// A field's `/V` or `/DV`: its own where the field holds one
/// (`Reader::attribute`), typed (cached by `(ObjectId, key)` when indirect so
/// shared array values across many fields decode and report faults once);
/// `inherited` where it has none: by ISO's rules where the entry reaches
/// nothing (`null`, a reference to no object or to `null`, a damaged
/// object), as an entry that is null is one that's absent (ISO 32000-2,
/// §7.3.9); by PDFium's where it's absent or a reference to no object, a
/// `null` held being the field's own and no value. None for a value of no
/// kind a field holds, which is the field's own, wrong, and told.
fn own_value<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    values: &mut HashMap<(ObjectId, &'static str), Option<Arc<FieldValue<'o>>>>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    inherited: &Option<Arc<FieldValue<'o>>>,
) -> Result<Option<Arc<FieldValue<'o>>>, Error> {
    let Some(raw) = dict.get(key) else {
        return Ok(inherited.clone());
    };
    let Some(held) = reader.attribute(dict, within, key)? else {
        return Ok(inherited.clone());
    };
    // By PDFium's rules a `null` held is the field's own, and no value.
    if held.object.is_null() {
        return Ok(None);
    }
    let (object, id) = (held.object, held.owner);
    if let Some(oid) = raw.as_reference().and(id) {
        if let Some(cached) = values.get(&(oid, key)) {
            return Ok(cached.clone());
        }
        let decoded = field_value(reader, raw, object, id, key)?.map(Arc::new);
        values.insert((oid, key), decoded.clone());
        return Ok(decoded);
    }
    Ok(field_value(reader, raw, object, id, key)?.map(Arc::new))
}

/// Types a `/V` or `/DV` that `raw` reaches as `object`, read within `id`:
/// `None` for a value of no kind a field holds.
fn field_value<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &mut Reader<'_, R, S>,
    raw: &'o Object,
    object: &'o Object,
    id: Option<ObjectId>,
    key: &'static str,
) -> Result<Option<FieldValue<'o>>, Error> {
    // The object's own number, where a reference reached it.
    let own = || raw.as_reference().and(id);
    Ok(Some(match object.value() {
        Value::String(Str::Bytes(bytes), _) => FieldValue::Text(reader.decoded(bytes)?),
        Value::String(Str::Encrypted(_), _) => return Err(locked_string(id, key)),
        Value::Name(_) => FieldValue::State(object.as_name().unwrap_or_default()),
        Value::Array(items) => {
            reader.budget.charge_work(items.len() as u64)?;
            reader
                .budget
                .charge_memory(items.len().saturating_mul(size_of::<String>()))?;
            let mut texts = Vec::with_capacity(items.len());
            for item in items {
                let Some((item, item_id)) = reader.reached(item, id)? else {
                    continue;
                };
                match item.value() {
                    Value::String(Str::Bytes(bytes), _) => texts.push(reader.decoded(bytes)?),
                    Value::String(Str::Encrypted(_), _) => {
                        return Err(locked_string(item_id, key));
                    }
                    _ => reader.say(item_id, item.at(), Fault::WrongType { key }),
                }
            }
            FieldValue::Items(texts)
        }
        Value::Dict(dict) => FieldValue::Dict(dict, own()),
        Value::Stream(_) => FieldValue::Stream(own()),
        _ => {
            reader.say(id, object.at(), Fault::WrongType { key });
            return Ok(None);
        }
    }))
}

/// A field's `/Opt` or `/I`, kept undecoded ([`Found`]): the object its own
/// entry reaches, with the object it was read within; `inherited` where it
/// has none or the entry reaches nothing, as [`own_value`] reads `/V`. ISO
/// 32000-2 marks a button field's `/Opt` inheritable (Table 230) and says
/// nothing of the kind for a choice field's `/Opt` and `/I` (Table 234);
/// both are read inherited, under either rules, as PDFium as of
/// chromium/8152 reads them.
///
/// The entry is followed telling nothing and failing for nothing, so a form
/// reads as it would without it: an entry that reaches no object is kept
/// to be followed again when it's asked for, which tells a damaged object
/// or a loop, and one that can't be read is kept, and handed down, to fail
/// then.
fn own_entry<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
    reader: &Reader<'_, R, S>,
    dict: &'o Dict,
    within: Option<ObjectId>,
    key: &'static str,
    inherited: Option<EntryAt<'o>>,
) -> Found<'o> {
    let Some(raw) = dict.get(key) else {
        return Found {
            own: None,
            entry: inherited,
        };
    };
    let objects: &dyn Resolve<'o> = &reader.objects;
    let mut quiet = Reader {
        objects,
        rules: reader.rules,
        budget: &mut Budget::unlimited(),
        sink: &mut (),
    };
    match quiet.reached(raw, within) {
        Ok(Some(reached)) => Found {
            own: None,
            entry: Some(reached),
        },
        Ok(None) => Found {
            own: Some((raw, within)),
            entry: inherited,
        },
        Err(_) => Found {
            own: None,
            entry: Some((raw, within)),
        },
    }
}
