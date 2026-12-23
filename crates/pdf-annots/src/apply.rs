//! Each plan this crate makes, written into an object store (pdf-objects'
//! [`ObjectStore`]): an appearance as a Form XObject of its own
//! ([`SynthesizedAp::apply`]), a built annotation with its appearances, on a
//! page ([`BuiltAnnot::apply`]), and a page's flattening
//! ([`FlattenPlan::apply`]).
//!
//! A page is given by the number of the object that is its dictionary, never
//! a reference to it. That object is read whole, changed there, and put back
//! whole, so a dictionary that's a stream's keeps its data. What's read of the
//! store is read by the read triage ([`Unreadable::triage`]): an object the
//! file damaged is none, untold, as an apply takes no sink, and is written
//! over; one that doesn't read for the caller's reason is
//! [`Error::Unreadable`], never taken for none. Everything is read before the
//! first put, so an apply that fails has changed nothing. Nothing is
//! compressed: a store that compresses what's put does so itself.
//!
//! What each content draws with is written once a store, through a
//! `HashMap<Res, ObjectId>` the caller keeps beside it (pdf-content-streams'
//! [`Res::object_in`] says the cache's rule), every resource of objects an
//! object of its own.

use std::borrow::Cow;
use std::collections::HashMap;

use pdf_content_streams::{Balance, Res, Reserved};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{self, ObjectStore, Stored};
use pdf_objects::{Dict, Object, ObjectId, Stream, Unreadable, access};
use pdf_semantics::pages::{self, Inheritable};

use crate::build::{AnnotMut, BuiltAnnot};
use crate::error::Error;
use crate::flatten::{FlattenPlan, isolating, overlay};
use crate::synth::SynthesizedAp;

impl SynthesizedAp {
    /// Writes the appearance into `store` as a Form XObject of its own and
    /// gives its number: what its content draws with
    /// ([`needs`](Self::needs)) written first, each resource once through
    /// `written` and every one of objects an object of its own, a
    /// self-contained one among them, then bound in a `/Resources` of the
    /// form's own (pdf-content-streams' [`ResourceNeeds::bound`]); then the
    /// form, as [`to_stream`](Self::to_stream) writes it but for that
    /// `/Resources`. With no needs, the form is [`to_stream`](Self::to_stream)'s,
    /// [`resources`](Self::resources) and all.
    ///
    /// It reads nothing, so it can't fail. The content is put as it's held,
    /// uncompressed, moved into the store, not copied: so the appearance is
    /// taken whole, where [`FlattenPlan::apply`] borrows its plan, which its
    /// caller gives back.
    ///
    /// [`ResourceNeeds::bound`]: pdf_content_streams::ResourceNeeds::bound
    ///
    /// ```
    /// use std::collections::{BTreeMap, HashMap};
    ///
    /// use pdf_annots::pdf_gfx::Rect;
    /// use pdf_annots::pdf_objects::store::{ObjectStore, Overlay};
    /// use pdf_annots::pdf_objects::{Object, ObjectId};
    /// use pdf_annots::{DefaultAppearance, PaintStyle, Quadding, synth_free_text};
    ///
    /// let da = DefaultAppearance::new(b"Helv".to_vec(), 12.0, None);
    /// let style = PaintStyle::default();
    /// let rect = Rect::new(72.0, 700.0, 272.0, 730.0);
    /// let ap = synth_free_text(rect, "Note", Some(&da), Quadding::Left, &style).unwrap();
    ///
    /// let file = BTreeMap::new();
    /// let mut store = Overlay::new(&file, 0);
    /// let mut written = HashMap::new();
    /// let form = ap.apply(&mut store, &mut written);
    /// // Helvetica first, an object of its own, then the form that names it.
    /// assert_eq!(form, ObjectId::new(2, 0));
    /// let form = store.lookup(form).unwrap().unwrap().as_stream().unwrap();
    /// let resources = form.dict.get(b"Resources").unwrap().as_dict().unwrap();
    /// let fonts = resources.get(b"Font").unwrap().as_dict().unwrap();
    /// assert!(fonts.iter().all(|(_, font)| font.as_reference() == Some(ObjectId::new(1, 0))));
    /// assert_eq!(written.len(), 1);
    /// ```
    pub fn apply<S: ObjectStore + ?Sized>(
        mut self,
        store: &mut S,
        written: &mut HashMap<Res, ObjectId>,
    ) -> ObjectId {
        // As `to_stream` writes it, its `/Resources` then bound in their
        // place, or after it where `resources` was empty, as a writer that
        // binds them into `to_stream`'s form does.
        let resources = std::mem::take(&mut self.resources);
        let dict = self.form_dict(resources);
        let mut form = Stream::new(dict, self.content);
        if !self.needs.0.is_empty() {
            form.dict.set("Resources", self.needs.bound(store, written));
        }
        store.add(Object::from(form))
    }
}

impl BuiltAnnot {
    /// Writes the annotation into `store` on the page whose dictionary is
    /// object `page`, and gives its number: its `/RO` overlay first, then its
    /// `/AP /N` appearance, each as [`SynthesizedAp::apply`] writes one (what
    /// they draw with written once through `written`, the two sharing it), a
    /// redaction's overlay bound as `/AP /R` beside `/N`, so a viewer shows
    /// what applying the mark leaves while the pointer is over it; then the
    /// annotation; then the page, its `/Annots` the array it had, followed
    /// through a chain of references ([`HOPS`](pdf_objects::limits::HOPS) in
    /// a row at most) and copied in, so an array other pages share is never
    /// changed, with the annotation's number after its own. An `/Annots`
    /// that's no array, or names none, or is one the file damaged, or a loop
    /// of references, is replaced by one of the annotation alone.
    ///
    /// [`da_font`](Self::da_font) isn't registered: a page reaches no
    /// catalog, so `/DA` is written as given and the form's default
    /// resources are left as they are. pdf-forms' `default_resources::register`
    /// puts the font in `/AcroForm /DR /Font` and names it in `/DA`, called
    /// before this.
    ///
    /// ```
    /// use std::collections::{BTreeMap, HashMap};
    ///
    /// use pdf_annots::pdf_gfx::Rect;
    /// use pdf_annots::pdf_objects::store::{ObjectStore, Overlay};
    /// use pdf_annots::pdf_objects::{Object, ObjectId, dict};
    /// use pdf_annots::{AnnotColor, BuiltAnnot, TextIcon};
    ///
    /// let page = ObjectId::new(1, 0);
    /// let file = BTreeMap::from([(page, Object::from(dict! { "Type" => Object::name("Page") }))]);
    /// let mut store = Overlay::new(&file, 1);
    /// let note = BuiltAnnot::text_note(
    ///     Rect::new(72.0, 700.0, 96.0, 724.0),
    ///     "Check this",
    ///     TextIcon::Comment,
    ///     AnnotColor::Rgb([1.0, 0.9, 0.2]),
    /// );
    /// let id = note.apply(&mut store, page, &mut HashMap::new()).unwrap();
    /// let annots = store.lookup(page).unwrap().unwrap().as_dict().unwrap().get(b"Annots");
    /// assert_eq!(annots, Some(&Object::from(vec![Object::from(id)])));
    /// // The file itself is as it was.
    /// assert!(!file[&page].as_dict().unwrap().has(b"Annots"));
    /// ```
    ///
    /// # Errors
    ///
    /// With nothing put: [`Error::NoPage`] where object `page` holds no
    /// dictionary, or one the file damaged; [`Error::Unreadable`] where it, or
    /// an object on its `/Annots`' chain, doesn't read for the caller's
    /// reason ([`Unreadable::triage`]): past a limit or a cap (a chain of more
    /// than [`HOPS`](pdf_objects::limits::HOPS) references among them), behind
    /// a password, through a filter not taken, or whose source didn't give its
    /// bytes, which is never read as none. The annotation is given up either
    /// way, as its appearances are moved into the store whole, not copied, as
    /// [`FlattenPlan::apply`] copies what it puts of a plan its caller gives
    /// back: a caller that would try again (with the file unlocked, say)
    /// applies a clone.
    pub fn apply<S: ObjectStore + ?Sized>(
        mut self,
        store: &mut S,
        page: ObjectId,
        written: &mut HashMap<Res, ObjectId>,
    ) -> Result<ObjectId, Error> {
        let (mut object, mut annots) = {
            let (object, dict) = page_dict(&*store, page)?;
            let annots = match dict.get(b"Annots") {
                Some(value) => access::follow(Stored::new(&*store), value)?
                    .and_then(|reached| reached.object.as_array())
                    .map(<[Object]>::to_vec),
                None => None,
            };
            (object.clone(), annots.unwrap_or_default())
        };
        let mut overlay = None;
        if let Some(ro) = self.redact_overlay.take() {
            let id = ro.apply(store, written);
            AnnotMut::new(&mut self.dict).set_redact_overlay(id);
            overlay = Some(id);
        }
        if let Some(ap) = self.normal_ap.take() {
            let id = ap.apply(store, written);
            let mut annot = AnnotMut::new(&mut self.dict);
            annot.set_normal_appearance(id);
            if let Some(overlay) = overlay {
                annot.set_rollover_appearance(overlay);
            }
        }
        let annot = store.add(Object::from(self.dict));
        annots.push(Object::from(annot));
        if let Some(dict) = object.as_dict_mut() {
            dict.set("Annots", annots);
        }
        store.put(page, object);
        Ok(annot)
    }
}

impl FlattenPlan {
    /// Writes the flattening onto the page whose dictionary is object `page`
    /// in `store`, the page the plan was made of, as it stands now, which may
    /// have changed since: each appearance's binding put in the page's
    /// `/Resources /XObject`, the page's content wrapped in `q`s and `Q`s with
    /// the overlay drawn after it, and what the plan flattens taken out of
    /// `/Annots`. A plan that changes nothing writes nothing.
    ///
    /// `content` is the count of the page's `q`s and `Q`s as its content
    /// stands (pdf-content-streams' [`balance`](fn@pdf_content_streams::balance)
    /// of its streams joined), which a store, decoding nothing, can't take:
    /// it says how many `q`s and `Q`s isolate the overlay from what the page
    /// leaves set ([`Balance::isolation`]). For content that balances, or a
    /// plan that draws nothing, it's [`Balance::default`].
    ///
    /// The plan is borrowed, as its caller may give it back (pdfs'
    /// `flatten_page` does, for what it says of the page), and the overlay
    /// put of it copied. An appearance's and an annotation's applies take
    /// theirs whole, as what they put is moved into the store.
    ///
    /// - `/Resources` is the page's own, made from the one it has or
    ///   inherits up its `/Parent`s, as the page tree's walk by `rules` gives
    ///   it the page (pdf-semantics' [`pages::inherited`]), and its `/XObject`
    ///   from the one that has: each copied in, through a chain of references
    ///   ([`HOPS`](pdf_objects::limits::HOPS) in a row at most), so a
    ///   dictionary other pages share is never changed, and a new one where
    ///   there's none, or none that's a dictionary, or one the file damaged,
    ///   or a loop of references. It's read and written only where there are
    ///   bindings. Where a name of [`xobject_bindings`](Self::xobject_bindings)
    ///   names another object there now, that binding is left, and the plan's
    ///   forms are drawn anew, under names clear of those there: what's
    ///   written is then the overlay the plan made with its names changed,
    ///   not [`overlay_content`](Self::overlay_content), nor what a caller
    ///   has changed in it.
    /// - `/Contents` is made an array: a stream of `q`s, one for content that
    ///   balances and as many at most as
    ///   [`combine_with_page`](Self::combine_with_page) says, the content it
    ///   had as written (the elements of the array it is or names, each as
    ///   written, or the stream it is or names, a reference staying one;
    ///   nothing is decoded), and a stream of the `Q`s and the overlay. Where
    ///   it had none, or none that's a stream or an array, or one the file
    ///   damaged, it's the overlay's stream alone. Each new stream is an
    ///   object of its own, put in that order, uncompressed.
    /// - `/Annots` is the array it is or names now, copied in through a chain
    ///   of references as the others are, less what the plan doesn't keep: an
    ///   annotation added since stays, and one taken out since stays out.
    ///   - A reference is taken out by its number, whatever the object there
    ///     is now; but one that named no annotation for the plan, only while
    ///     it names none still.
    ///   - A dictionary written in the array itself is taken out by its value
    ///     and, for one read from a file, where it was read: so one changed
    ///     since stays, as does one made anew that only looks like it.
    ///   - Each goes as many times as the plan read it. An annotation the plan
    ///     keeps that's listed again, which ISO's rules read once, is listed
    ///     once where the array holds both mentions where it did, and left as
    ///     it's listed otherwise.
    ///
    ///   With none left there's no `/Annots`, and one that isn't an array now
    ///   is left as it is.
    ///
    /// # Errors
    ///
    /// With nothing put: [`Error::NoPage`] where object `page` holds no
    /// dictionary, or one the file damaged; [`Error::Unreadable`] where it,
    /// an object on the chain of its `/Resources`, its `/XObject`, its
    /// `/Contents` or its `/Annots`, one a reference in `/Annots` that named
    /// no annotation names, or a node up its `/Parent`s, doesn't read for the
    /// caller's reason ([`Unreadable::triage`]), or one of those chains runs
    /// past [`HOPS`](pdf_objects::limits::HOPS) references (`Why::Capped`),
    /// which is never read as none; and where its `/Parent`s fail the walk,
    /// [`Error::Limit`] with [`Cap::PageDepth`](crate::Cap::PageDepth) for a
    /// chain deeper than pdf-semantics' `PAGE_DEPTH`, and
    /// [`Error::Semantics`] for one that loops by PDFium's rules.
    pub fn apply<S: ObjectStore + ?Sized>(
        &self,
        store: &mut S,
        page: ObjectId,
        rules: Rules,
        content: Balance,
    ) -> Result<(), Error> {
        let (mut object, resources, contents, annots, anew) = {
            let (object, dict) = page_dict(&*store, page)?;
            if !self.changed() {
                return Ok(());
            }
            let stored = Stored::new(&*store);
            // The overlay and its names, where the plan's are another's now.
            let mut anew = None;
            let resources = match self.xobject_bindings.is_empty() {
                true => None,
                false => {
                    let inherited = pages::inherited(stored, dict, Inheritable::Resources, rules)?;
                    let written = inherited.map(|found| found.written);
                    let mut resources = store::copied(&*store, written)?.into_dict();
                    let xobjects = store::copied(&*store, resources.get(b"XObject"))?;
                    let mut xobjects = xobjects.into_dict();
                    let anothers = |(name, form): &(Vec<u8>, ObjectId)| {
                        let bound = xobjects.get(name);
                        bound.is_some_and(|bound| bound.as_reference() != Some(*form))
                    };
                    if !self.draws.is_empty() && self.xobject_bindings.iter().any(anothers) {
                        anew = Some(overlay(
                            &self.draws,
                            self.artifact,
                            &Reserved::read(stored, written),
                        ));
                    }
                    let bindings = anew.as_ref().map(|(_, bindings)| bindings);
                    for (name, form) in bindings.unwrap_or(&self.xobject_bindings) {
                        xobjects.set(name, *form);
                    }
                    resources.set("XObject", xobjects);
                    Some(resources)
                }
            };
            let contents = match self.overlay_content.is_empty() {
                true => None,
                false => Some(as_written(stored, dict.get(b"Contents"))?),
            };
            let annots = match dict.get(b"Annots") {
                Some(value) => access::follow(stored, value)?
                    .and_then(|reached| reached.object.as_array())
                    .map(|listed| self.remaining(stored, listed, rules))
                    .transpose()?,
                None => None,
            };
            (object.clone(), resources, contents, annots, anew)
        };
        let overlay = anew.map_or(Cow::Borrowed(&self.overlay_content), |(content, _)| {
            Cow::Owned(content)
        });
        let contents = contents.map(|existing| {
            let mut stream =
                |data: Vec<u8>| store.add(Object::from(Stream::new(Dict::new(), data)));
            if existing.is_empty() {
                return Object::from(stream(overlay.into_owned()));
            }
            let (open, close) = isolating(content);
            let push = stream(open);
            let mut pop = Vec::with_capacity(1 + close.len() + overlay.len());
            pop.push(b'\n');
            pop.extend_from_slice(&close);
            pop.extend_from_slice(&overlay);
            let pop = stream(pop);
            let mut array = Vec::with_capacity(existing.len() + 2);
            array.push(Object::from(push));
            array.extend(existing);
            array.push(Object::from(pop));
            Object::from(array)
        });
        if let Some(dict) = object.as_dict_mut() {
            if let Some(resources) = resources {
                dict.set("Resources", resources);
            }
            if let Some(contents) = contents {
                dict.set("Contents", contents);
            }
            match annots {
                Some(annots) if annots.is_empty() => {
                    dict.remove(b"Annots");
                }
                Some(annots) => dict.set("Annots", annots),
                None => {}
            }
        }
        store.put(page, object);
        Ok(())
    }
}

/// Object `page` of `store` and the dictionary it holds (its own, or its
/// stream's), read by the triage (pdf-objects' [`store::dict_at`]):
/// [`Error::NoPage`] where there's none, it's another kind of object, or the
/// file damaged it, and [`Error::Unreadable`] where it doesn't read for the
/// caller's reason.
fn page_dict<S: ObjectStore + ?Sized>(
    store: &S,
    page: ObjectId,
) -> Result<(&Object, &Dict), Error> {
    store::dict_at(store, page)?.ok_or(Error::NoPage(page))
}

/// A page's content as written, `contents` its `/Contents`: the elements of
/// the array it is, or that a chain of references from it names in `store`
/// ([`HOPS`](pdf_objects::limits::HOPS) in a row at most), each as written; it alone where it is or
/// names a stream, a reference staying one; and none for anything else, a
/// loop of references or one that ends at an object the file damaged among
/// them. Where the chain reaches an object that doesn't read for the caller's
/// reason, or runs past [`HOPS`](pdf_objects::limits::HOPS) (`Why::Capped`), why
/// ([`Unreadable::triage`]). Nothing is decoded.
fn as_written<'s, S: ObjectStore + ?Sized>(
    store: Stored<'s, S>,
    contents: Option<&'s Object>,
) -> Result<Vec<Object>, Unreadable> {
    let Some(contents) = contents else {
        return Ok(Vec::new());
    };
    let Some(reached) = access::follow(store, contents)? else {
        return Ok(Vec::new());
    };
    Ok(match reached.object.as_array() {
        Some(elements) => elements.to_vec(),
        None if reached.object.as_stream().is_some() => vec![contents.clone()],
        None => Vec::new(),
    })
}
