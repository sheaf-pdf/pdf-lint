//! A form's default resources (`/AcroForm /DR`, ISO 32000-2, 12.7.3), as a
//! writer adds to them: the name a font is put under, so that a default
//! appearance string finds it (12.7.4.3), and the font put there.

use std::borrow::Cow;
use std::collections::HashMap;

use pdf_annots::{AnnotMut, BuiltAnnot};
use pdf_content_streams::Res;
use pdf_gfx::DefaultAppearance;
use pdf_objects::limits::Budget;
use pdf_objects::store::{ObjectStore, Stored};
use pdf_objects::{Dict, Object, ObjectId, Triage, Unreadable, access, dict};

use crate::error::Error;

/// The name to put the font object `font` under in `fonts`, the font
/// dictionary of a form's default resources (`/AcroForm /DR /Font`), for a
/// default appearance string to name it by (ISO 32000-2, 12.7.4.3).
///
/// It's `wanted` where `fonts` has no entry by that name, or one that's
/// `null` (as an entry that isn't there reads, 7.3.7), or a reference to
/// `font` itself; else `wanted` with a number after it, the first from 1
/// whose name is free so (`Helv1` for `Helv`, `Helv2` where that's taken
/// too). With no font dictionary yet, it's `wanted`. A name a writer puts a
/// font under this way never takes another font's place, so a field or an
/// annotation whose `/DA` names that one still draws in it.
///
/// It reads `fonts` and changes nothing: the caller sets the entry, and
/// where the name isn't `wanted`, names it in the default appearance string
/// it writes. [`register`] does both for an annotation built in a font of
/// its own. The work is linear in `fonts`, the keys read once
/// however many names are tried: of the first `fonts.len() + 1` numbers one
/// is free.
///
/// ```
/// use pdf_forms::default_resources::font_name;
/// use pdf_forms::pdf_objects::{Object, ObjectId, dict};
///
/// let (helvetica, embedded) = (ObjectId::new(7, 0), ObjectId::new(12, 0));
/// let fonts = dict! { "Helv" => helvetica, "Helv1" => Object::reference(8) };
/// // `Helv` and `Helv1` are other fonts': the next number.
/// assert_eq!(font_name(Some(&fonts), b"Helv", embedded), &b"Helv2"[..]);
/// // A name free, or the font's own already, is kept.
/// assert_eq!(font_name(Some(&fonts), b"F1", embedded), &b"F1"[..]);
/// assert_eq!(font_name(Some(&fonts), b"Helv", helvetica), &b"Helv"[..]);
/// assert_eq!(font_name(None, b"Helv", embedded), &b"Helv"[..]);
/// ```
#[must_use]
pub fn font_name<'a>(fonts: Option<&Dict>, wanted: &'a [u8], font: ObjectId) -> Cow<'a, [u8]> {
    let free = |entry: Option<&Object>| {
        entry.is_none_or(|entry| entry.is_null() || entry.as_reference() == Some(font))
    };
    let Some(fonts) = fonts else {
        return Cow::Borrowed(wanted);
    };
    if free(fonts.get(wanted)) {
        return Cow::Borrowed(wanted);
    }
    // Each key once, by its last value, as a lookup reads it: one lookup a
    // name tried, and the loop ends within `fonts.len() + 1` of them.
    let taken: HashMap<&[u8], &Object> = fonts.iter().collect();
    let mut name = wanted.to_vec();
    let mut n: u64 = 0;
    loop {
        n += 1;
        name.truncate(wanted.len());
        name.extend_from_slice(n.to_string().as_bytes());
        if free(taken.get(&name[..]).copied()) {
            return Cow::Owned(name);
        }
    }
}

/// `built`'s font ([`BuiltAnnot::da_font`]) put in the default resources of
/// the form of the document whose catalog is object `catalog` of `store`
/// (`/AcroForm /DR /Font`, ISO 32000-2, 12.7.3), under the name `built`'s
/// `/DA` gives it, or the first free one after it ([`font_name`]), and `/DA`
/// written again where that moved: so a viewer that makes the annotation's
/// appearance again from `/DA` draws in the font its own was drawn in
/// (12.7.4.3). For a writer to call before it writes the annotation
/// ([`BuiltAnnot::apply`]), with the cache its appearances are written
/// through: the font is written once a store through `written`
/// (pdf-content-streams' [`Res::object_in`]), so the form and the appearance
/// name one object.
///
/// `/DA` is read within `budget`, and where `built` keeps no font nothing is
/// written. Where there's no `/DA`, or it names no font, there's nothing to
/// register: nothing is written and `da_font` is dropped. Where it doesn't
/// read, as content doesn't lex or passes a cap, or within `budget`, which
/// runs out so, nothing is written and `built` is left as it was, `da_font`
/// still set: running out degrades the call, as it does content's reading,
/// and isn't an error. Where it reads, `/DA` is written again with every
/// byte as it was but the name operand of its last `Tf`, so the operators a
/// reader of default appearances doesn't model and the numbers as written
/// are kept; where that can't be read within `budget`, or the name can't be
/// written alone, it's written anew from what was read of it. On success
/// `da_font` is taken.
///
/// Each of the form, its default resources and their font dictionary is
/// changed where it is: in the object a chain of references to it names
/// ([`HOPS`](pdf_objects::limits::HOPS) in a row at most), that object
/// changed and put back whole, so whatever else holds it sees the font
/// too; else in its entry, put back in the one above it, the catalog
/// last. One that's missing, no dictionary, one the file damaged, or a
/// loop of references is a new one where it was, a new form with no
/// fields. Nothing is changed where the font is there under the name
/// already. Everything is read before the first put.
///
/// ```
/// use std::collections::{BTreeMap, HashMap};
///
/// use pdf_forms::default_resources::register;
/// use pdf_forms::pdf_annots::{AnnotColor, BuiltAnnot, TextIcon};
/// use pdf_forms::pdf_annots::pdf_gfx::Rect;
/// use pdf_forms::pdf_annots::pdf_content_streams::Res;
/// use pdf_forms::pdf_objects::limits::Budget;
/// use pdf_forms::pdf_objects::store::{ObjectStore, Overlay};
/// use pdf_forms::pdf_objects::{Object, ObjectId, dict};
///
/// // A catalog whose form's default resources hold another font as /Helv.
/// let catalog = ObjectId::new(1, 0);
/// let file = BTreeMap::from([(
///     catalog,
///     Object::from(dict! {
///         "AcroForm" => dict! { "DR" => dict! { "Font" => dict! { "Helv" => Object::reference(9) } } },
///     }),
/// )]);
/// let mut store = Overlay::new(&file, 9);
/// let rect = Rect::new(0.0, 0.0, 20.0, 20.0);
/// let mut built = BuiltAnnot::text_note(rect, "note", TextIcon::Note, AnnotColor::Gray(0.0));
/// built.dict.set("DA", Object::text("/Helv 12 Tf 0 g"));
/// built.da_font = Some(Res::dict(dict! { "Type" => Object::name("Font") }).unwrap());
/// let mut written = HashMap::new();
/// register(&mut store, catalog, &mut built, &mut written, &mut Budget::default()).unwrap();
/// // The font is object 10, under the next free name, which /DA now gives.
/// assert_eq!(built.dict.get(b"DA").and_then(Object::as_bytes), Some(&b"/Helv1 12 Tf 0 g"[..]));
/// let catalog = store.lookup(catalog).unwrap().unwrap().as_dict().unwrap();
/// let form = catalog.get(b"AcroForm").and_then(Object::as_dict).unwrap();
/// let resources = form.get(b"DR").and_then(Object::as_dict).unwrap();
/// let fonts = resources.get(b"Font").and_then(Object::as_dict).unwrap();
/// assert_eq!(fonts.get(b"Helv1"), Some(&Object::from(ObjectId::new(10, 0))));
/// assert_eq!(built.da_font, None);
/// ```
///
/// # Errors
///
/// With nothing put and `built` as it was: [`Error::NoCatalog`] where object
/// `catalog` holds no dictionary, or one the file damaged; and
/// [`Error::Unreadable`] where it, or an object on the chain of the form, its
/// default resources or their font dictionary, doesn't read for the caller's
/// reason ([`Unreadable::triage`]): past a limit or a cap (a chain of more
/// than [`HOPS`](pdf_objects::limits::HOPS) references among them), behind a
/// password, through a filter not taken, or whose source didn't give its
/// bytes, which is never read as none.
pub fn register<S: ObjectStore + ?Sized>(
    store: &mut S,
    catalog: ObjectId,
    built: &mut BuiltAnnot,
    written: &mut HashMap<Res, ObjectId>,
    budget: &mut Budget,
) -> Result<(), Error> {
    let Some(font) = built.da_font.as_ref() else {
        return Ok(());
    };
    let Some(given) = built.dict.get(b"DA").and_then(Object::as_bytes) else {
        built.da_font = None;
        return Ok(());
    };
    // One that doesn't read, within the budget or at all, registers nothing,
    // and leaves `da_font` set to say so.
    let Some(mut da) = DefaultAppearance::parse(given, budget) else {
        return Ok(());
    };
    let Some(wanted) = da.font_name.clone() else {
        built.da_font = None;
        return Ok(());
    };

    // The catalog, then each of the form, its default resources and their
    // fonts, a copy, with the object it's held in where a reference names
    // one: all read before anything's put.
    let (mut root, form, resources, fonts) = {
        let root = match store.lookup(catalog) {
            Ok(root) => root,
            Err(unreadable) => match unreadable.triage() {
                Triage::Damaged(_) => None,
                Triage::Limit(unreadable) | Triage::Propagate(unreadable) => {
                    return Err(Error::Unreadable(unreadable));
                }
            },
        };
        let Some(dict) = root.and_then(Object::as_dict) else {
            return Err(Error::NoCatalog(catalog));
        };
        let stored = Stored::new(&*store);
        let form = held(stored, dict.get(b"AcroForm"))?;
        let resources = held(stored, form.dict.as_ref().and_then(|form| form.get(b"DR")))?;
        let fonts = held(
            stored,
            resources.dict.as_ref().and_then(|dr| dr.get(b"Font")),
        )?;
        (root.cloned(), form, resources, fonts)
    };

    let id = font.object_in(store, written);
    let mut font_dict = fonts.dict.unwrap_or_default();
    let name = font_name(Some(&font_dict), &wanted, id).into_owned();
    if font_dict.get(&name).and_then(Object::as_reference) != Some(id) {
        // The innermost held in an object of its own is changed there, which
        // nothing above it needs to know; each held in its entry is put in
        // the one above it.
        font_dict.set(name.clone(), id);
        if let Some((at, mut object)) = fonts.at {
            if let Some(held) = object.as_dict_mut() {
                held.set(name.clone(), id);
            }
            store.put(at, object);
        } else if let Some((at, mut object)) = resources.at {
            if let Some(held) = object.as_dict_mut() {
                held.set("Font", font_dict);
            }
            store.put(at, object);
        } else {
            let mut resources = resources.dict.unwrap_or_default();
            resources.set("Font", font_dict);
            if let Some((at, mut object)) = form.at {
                if let Some(held) = object.as_dict_mut() {
                    held.set("DR", resources);
                }
                store.put(at, object);
            } else if let Some(mut object) = root.take() {
                let mut form = form
                    .dict
                    .unwrap_or_else(|| dict! { "Fields" => Vec::<Object>::new() });
                form.set("DR", resources);
                if let Some(catalog_dict) = object.as_dict_mut() {
                    catalog_dict.set("AcroForm", form);
                }
                store.put(catalog, object);
            }
        }
    }
    if name != wanted {
        let renamed = (built.dict.get(b"DA").and_then(Object::as_bytes))
            .and_then(|written| renamed(written, &name, budget));
        match renamed {
            Some(renamed) => built.dict.set("DA", Object::bytes(renamed)),
            // What was read of it, written anew: for a name that can't be
            // written alone (one with a NUL byte), as a string that gave a
            // font's name has a `Tf` to rename.
            None => {
                da.font_name = Some(name);
                AnnotMut::new(&mut built.dict).set_default_appearance(&da);
            }
        }
    }
    built.da_font = None;
    Ok(())
}

/// A dictionary a writer changes where it is: a copy of it, and the object
/// it's in, whole, where a chain of references named one.
struct Held {
    at: Option<(ObjectId, Object)>,
    dict: Option<Dict>,
}

/// The dictionary `value` is, or that a chain of references from it names in
/// `store` ([`HOPS`](pdf_objects::limits::HOPS) in a row at most), as [`Held`]; for anything but a
/// dictionary, for none, for a loop of references or one that ends at an
/// object the file damaged, neither. Where the chain reaches an object that
/// doesn't read for the caller's reason, or runs past [`HOPS`](pdf_objects::limits::HOPS)
/// (`Why::Capped`), why ([`Unreadable::triage`]).
fn held<'s, S: ObjectStore + ?Sized>(
    store: Stored<'s, S>,
    value: Option<&'s Object>,
) -> Result<Held, Unreadable> {
    let reached = match value {
        Some(value) => access::follow(store, value)?,
        None => None,
    };
    Ok(
        match reached.and_then(|reached| Some((reached, reached.object.as_dict()?))) {
            Some((reached, dict)) => Held {
                at: reached.owner.map(|at| (at, reached.object.clone())),
                dict: Some(dict.clone()),
            },
            None => Held {
                at: None,
                dict: None,
            },
        },
    )
}

/// The default appearance string `da` with the font it names made `name`:
/// the name operand of its last `Tf` that has one, which is the font read
/// from it, replaced, and every other byte as it was, the operators a
/// reader of default appearances doesn't model and the numbers as written
/// among them, read within `budget`. `None` where `da` doesn't read as
/// content, within `budget` or at all, no `Tf` names a font, or `name` can't
/// be written as a name.
fn renamed(da: &[u8], name: &[u8], budget: &mut Budget) -> Option<Vec<u8>> {
    use pdf_content_streams::{Operator, ResCx, operations};

    let mut at = None;
    // The reading holds the budget while it reads, and gives back what's
    // left, however it ends.
    let none = ResCx::none();
    let mut steps = operations(da, &none, budget.take());
    let read = steps.by_ref().try_for_each(|step| {
        let step = step.ok()?;
        if step.operator() == Operator::Font
            && let Some(font) = step.arg(1).filter(|font| font.name().is_some())
        {
            at = Some(font.range());
        }
        Some(())
    });
    *budget = steps.into_budget();
    read?;
    let at = at?;
    let mut out = Vec::with_capacity(da.len() + name.len());
    out.extend_from_slice(da.get(..at.start)?);
    pdf_objects::serialize::name(&mut out, name).ok()?;
    out.extend_from_slice(da.get(at.end..)?);
    Some(out)
}
