//! What a plan is told of a document: its bodies, inheritable attributes pushed
//! down, and for each what it refers to, what it is, and where it belongs.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use pdf_objects::access::{self, own_dict};
use pdf_objects::limits::Budget;
use pdf_objects::object::{Dict, Object, ObjectId, Value};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_semantics::pages::{Attribute, Inheritable, Origin, Pages, pages};
use pdf_semantics::{PAGE_DEPTH, tree};
use pdf_structure::write::{self, Body, Encryptor};
use pdf_structure::{Document, Source as _};

use super::{Error, FirstPage, Options, PageTree};
use crate::check;
use crate::limits::Caps;
use crate::plan::{self, Graph, Group, Kind, Page};

/// The keys that name a font file (9.9).
const FONT_FILES: [&[u8]; 3] = [b"FontFile", b"FontFile2", b"FontFile3"];

/// A document ready to plan: the objects to write and what a [`Graph`] says of
/// them, which is made again without what a plan takes out of its object
/// streams.
pub(crate) struct Prepared<'d> {
    catalog: ObjectId,
    /// Each object to write, by id.
    bodies: Vec<(ObjectId, Body<'d>)>,
    /// The pages by id, each its place, with what they say of themselves.
    pages: Vec<Page>,
    page_ids: HashSet<ObjectId>,
    first_page: u32,
    tree_nodes: Vec<ObjectId>,
    open: Vec<ObjectId>,
    groups: Vec<(Group, Vec<ObjectId>)>,
    outlines_first: bool,
    /// The outline's objects, whose links to each other aren't walked, as
    /// they're given to the plan in the order they go.
    outline: HashSet<ObjectId>,
    /// The name dictionary, of which only `/Dests` is walked, as it's given to
    /// the plan with the named destinations and the rest have groups of their
    /// own.
    names: Option<ObjectId>,
    /// What's placed after the rest of its section: font files and images
    /// ([`late`]).
    late: HashSet<ObjectId>,
    /// What's never in an object stream, as only the file tells: pages that are
    /// no page of the tree, a name dictionary's templates (7.5.7), and what an
    /// encryption dictionary refers to, left in the clear.
    kept_out: HashSet<ObjectId>,
    /// The encryption dictionary, where it's an object, by what the graph knows
    /// it as, and what its values refer to. It has no body: it's written from
    /// the encryptor.
    dictionary: Option<(ObjectId, Vec<ObjectId>)>,
    /// A direct `/Info` written as an object, under an encryption: what the
    /// graph knows it as, its body the trailer's dictionary.
    info: Option<ObjectId>,
}

impl<'d> Prepared<'d> {
    /// `doc` read and its page tree's attributes pushed down, as far as nothing
    /// refuses it, to be written under `encryptor`, the name trees read for
    /// where the first page and the files go spending `budget`'s work.
    pub(crate) fn of(
        doc: &'d Document,
        encryptor: Option<&Encryptor>,
        options: &Options<'_>,
        budget: &mut Budget,
    ) -> Result<Prepared<'d>, Error> {
        let trailer = doc.trailer().dict();
        // The object that's the catalog, through any references to it: a
        // section's /Root names it, and it's never packed (F.3.1).
        let root = trailer
            .get(b"Root")
            .filter(|root| root.as_reference().is_some());
        let found = root.and_then(|root| followed(doc, root));
        let catalog_id = found.and_then(|(id, _)| id).ok_or(Error::NoCatalog)?;
        let catalog = doc.get_dict(catalog_id).ok_or(Error::NoCatalog)?;
        // A tree of more pages than a plan takes is refused, and the name
        // trees are read within the call's work.
        let table = pages_agreed(doc, catalog, &options.caps)?;

        let left = write::encryption_objects(doc, encryptor);
        let values: Vec<ObjectId> = encryptor.map_or_else(Vec::new, |encryptor| {
            let values = encryptor.dictionary().entries().iter();
            values
                .flat_map(|entry| entry.value().references())
                .collect()
        });
        let reached = reached(doc, &values);
        let mut bodies: Vec<(ObjectId, Body<'d>)> = write::bodies(doc)
            .filter(|(id, body)| {
                reached.contains(id) && !left.contains(id) && !no_body(doc, body.object(), &left)
            })
            .collect();
        let dictionary = match encryptor {
            Some(encryptor) if !encryptor.direct() => {
                let id = dictionary_id(encryptor, doc, &bodies)?;
                Some((id, values.clone()))
            }
            _ => None,
        };
        // The dictionary is an object of the graph's by its number alone,
        // written from the encryptor, so a page or a catalog that has no body
        // is refused here: the plan would take the dictionary for it.
        if body_of(&bodies, catalog_id).is_none() {
            return Err(plan::Error::NoCatalog(catalog_id).into());
        }
        let bodiless = |id: &ObjectId| body_of(&bodies, *id).is_none();
        if let Some(id) = table.iter().filter_map(|page| page.id).find(bodiless) {
            return Err(plan::Error::NoPage(id).into());
        }
        // A trailer isn't encrypted (7.6.2), so a direct /Info, whose strings
        // it would hold in the clear, is written as an object, as a whole file
        // of the writer's writes it: past every number an object has and every
        // reference names, and the dictionary's, so that none comes to name it.
        // Past the rest, it keeps the bodies in order.
        let info = match (encryptor, trailer.get(b"Info")) {
            (Some(_), Some(info)) if direct_info(info) => {
                let named = dictionary.iter().map(|(id, _)| *id);
                let past = past_every(doc, &bodies, named.chain(values.iter().copied()))?;
                bodies.push((past, Body::New(Cow::Owned(info.clone()))));
                Some(past)
            }
            _ => None,
        };
        // What the dictionary refers to stays in the clear, and an object
        // stream is encrypted (7.6.2).
        let in_the_clear = encryptor.map_or_else(Vec::new, |encryptor| {
            let ids = bodies.iter().map(|(id, _)| *id);
            ids.filter(|&id| encryptor.dictionary_object(id)).collect()
        });

        let page_ids: HashSet<ObjectId> = table.iter().filter_map(|page| page.id).collect();
        pushed_down(&mut bodies, &table)?;
        let mut tree_nodes = nodes_taken_off(doc, catalog, &table, &page_ids, &mut bodies)?;
        kids_agree(doc, catalog, &table)?;
        // A page or a node the tree doesn't list is still no object of the page
        // that names it (F.3.7), and a page isn't packed (F.3.1).
        let strays = strays(doc, &bodies, &page_ids);
        strays_pushed_down(doc, &strays, &tree_nodes, &mut bodies);
        let listed: HashSet<ObjectId> = tree_nodes.iter().copied().collect();
        tree_nodes.extend(strays.iter().copied().filter(|id| !listed.contains(id)));

        let pages_said: Vec<Page> = table
            .iter()
            .map(|page| {
                let id = page.id.expect("a page without a number is refused");
                let held = body_of(&bodies, id).map(Body::object);
                page_said(doc, id, held.and_then(own_dict))
            })
            .collect();

        let mut prepared = Prepared {
            catalog: catalog_id,
            bodies,
            pages: pages_said,
            page_ids,
            first_page: first_page(doc, catalog, &table, options.first_page, budget),
            tree_nodes,
            open: Vec::new(),
            groups: Vec::new(),
            outlines_first: false,
            outline: HashSet::new(),
            names: None,
            late: HashSet::new(),
            kept_out: strays.into_iter().chain(in_the_clear).collect(),
            dictionary,
            info,
        };
        prepared.document_level(doc, catalog, budget);
        // The trailer's /Encrypt and all its values (F.3.5).
        let named = prepared.dictionary.iter().map(|(id, _)| *id);
        let written = values.iter().copied();
        let written = written.filter(|&id| body_of(&prepared.bodies, id).is_some());
        let encryption: Vec<ObjectId> = named.chain(written).collect();
        prepared.open.extend(encryption);
        prepared.late = late(doc, &prepared.bodies);
        Ok(prepared)
    }

    /// Part 4 and part 9's groups, and the document parts' nodes (F.3.5,
    /// F.3.10), the name trees read as far as `budget`'s work goes.
    fn document_level(&mut self, doc: &'d Document, catalog: &'d Dict, budget: &mut Budget) {
        for key in [
            &b"ViewerPreferences"[..],
            b"PageMode",
            b"OpenAction",
            b"AcroForm",
        ] {
            self.open
                .extend(catalog.get(key).and_then(Object::as_reference));
        }
        // The threads and each thread's dictionary; beads are their pages', and
        // what a thread's /I names is a group's.
        let mut thread_info = Vec::new();
        if let Some(threads) = catalog.get(b"Threads") {
            self.open.extend(threads.as_reference());
            for thread in array_of(doc, threads) {
                self.open.extend(thread.as_reference());
                let dict = followed(doc, thread).and_then(|(_, o)| own_dict(o));
                if let Some(info) = dict.and_then(|d| d.get(b"I")) {
                    thread_info.extend(roots(info));
                }
            }
            self.groups.push((Group::ThreadInfo, thread_info));
        }
        document_parts(doc, catalog, &mut self.tree_nodes);

        if let Some(outlines) = catalog.get(b"Outlines") {
            let order = outline_order(doc, outlines);
            self.outline = order.iter().copied().collect();
            self.groups.push((Group::Outlines, order));
        }
        let mode = access::name_for_with(doc, catalog, None, b"PageMode", Rules::Iso, &mut ());
        self.outlines_first = mode.ok().flatten() == Some(&b"UseOutlines"[..]);

        let names = catalog.get(b"Names");
        let name_dict = names.and_then(|names| followed(doc, names));
        let name_dict = name_dict.and_then(|(_, names)| own_dict(names));
        let of_names = |key: &[u8]| name_dict.and_then(|names| names.get(key));
        let name_tree = of_names(b"Dests");
        if catalog.has(b"Dests") || name_tree.is_some() {
            let mut dests: Vec<ObjectId> =
                catalog.get(b"Dests").into_iter().flat_map(roots).collect();
            if name_tree.is_some() {
                self.names = names.and_then(Object::as_reference);
                dests.extend(self.names);
            }
            dests.extend(name_tree.into_iter().flat_map(roots));
            self.groups.push((Group::Dests, dests));
        }
        if let Some(info) = doc.trailer().dict().get(b"Info") {
            let roots = self.info.map_or_else(|| roots(info), |id| vec![id]);
            self.groups.push((Group::Info, roots));
        }
        let form = catalog
            .get(b"AcroForm")
            .and_then(|form| followed(doc, form));
        if let Some(form) = form.and_then(|(_, form)| own_dict(form)) {
            let fields = form.get(b"Fields").into_iter().flat_map(roots).collect();
            self.groups.push((Group::Form, fields));
        }
        if let Some(structure) = catalog.get(b"StructTreeRoot") {
            self.groups.push((Group::Structure, roots(structure)));
        }
        if let Some(renditions) = of_names(b"Renditions") {
            self.groups.push((Group::Renditions, roots(renditions)));
        }
        if let Some(files) = of_names(b"EmbeddedFiles") {
            let mut walk = tree::names(doc, files, budget.take(), ());
            let files = (walk.by_ref())
                .filter_map(Result::ok)
                .flat_map(|(_, file)| roots(file))
                .collect();
            *budget = walk.into_budget();
            self.groups.push((Group::EmbeddedFile, files));
        }
        // A page by another name is still a page object (7.5.7).
        for key in [&b"Pages"[..], b"Templates"] {
            if let Some(templates) = of_names(key) {
                let mut walk = tree::names(doc, templates, budget.take(), ());
                let named = (walk.by_ref())
                    .filter_map(Result::ok)
                    .flat_map(|(_, page)| roots(page));
                self.kept_out.extend(named);
                *budget = walk.into_budget();
            }
        }
    }

    /// Each object to write, by id.
    #[cfg(any(test, fuzzing))]
    pub(crate) fn bodies(&self) -> &[(ObjectId, Body<'d>)] {
        &self.bodies
    }

    /// The body of object `id`.
    pub(super) fn body(&self, id: ObjectId) -> Option<&Body<'d>> {
        body_of(&self.bodies, id)
    }

    /// What the graph knows the encryption dictionary as, where it's an object.
    pub(super) fn dictionary(&self) -> Option<ObjectId> {
        self.dictionary.as_ref().map(|(id, _)| *id)
    }

    /// What the graph knows a direct `/Info` written as an object as, where
    /// it's one: the trailer names it at its number.
    pub(super) fn info(&self) -> Option<ObjectId> {
        self.info
    }

    /// The graph of it, listed by `kind`, what may be packed in object streams
    /// where `pack` says, but `alone`.
    pub(crate) fn graph(&self, kind: Kind, pack: bool, alone: &HashSet<ObjectId>) -> Graph {
        let mut graph = Graph::new(self.catalog, kind);
        let mut refs = Vec::new();
        for (id, body) in &self.bodies {
            let object = body.object();
            refs.clear();
            self.references(*id, object, &mut refs);
            let packable = pack
                && !alone.contains(id)
                && !self.kept_out.contains(id)
                && write::packable(ObjectId::new(id.number, 0), object);
            let late = self.late.contains(id);
            (graph.object(*id, refs.iter().copied()))
                .packable(packable)
                .late(late);
        }
        if let Some((id, values)) = &self.dictionary {
            graph.object(*id, values.iter().copied());
        }
        self.pages.iter().for_each(|page| graph.page(page.clone()));
        graph.first_page(self.first_page);
        self.tree_nodes.iter().for_each(|id| graph.tree_node(*id));
        self.open.iter().for_each(|id| graph.open(*id));
        for (group, roots) in &self.groups {
            graph.group(*group, roots.iter().copied());
        }
        graph.outlines_first(self.outlines_first);
        graph
    }

    /// What a walk goes into from object `id`, in the order it does.
    fn references(&self, id: ObjectId, object: &Object, refs: &mut Vec<ObjectId>) {
        if self.page_ids.contains(&id)
            && let Some(dict) = own_dict(object)
        {
            page_references(dict, refs);
            return;
        }
        if self.outline.contains(&id)
            && let Some(dict) = own_dict(object)
        {
            let links: [&[u8]; 5] = [b"First", b"Last", b"Next", b"Prev", b"Parent"];
            let others = dict.entries().iter().filter(|e| !links.contains(&e.key()));
            refs.extend(others.flat_map(|entry| entry.value().references()));
            return;
        }
        if self.names == Some(id)
            && let Some(dests) = own_dict(object).and_then(|names| names.get(b"Dests"))
        {
            refs.extend(dests.references());
            return;
        }
        if let Value::Stream(stream) = object.value() {
            let held = stream.dict.entries().iter();
            let entries = held.filter(|entry| entry.key() != b"Length");
            refs.extend(entries.flat_map(|entry| entry.value().references()));
            return;
        }
        refs.extend(object.references());
    }
}

/// What the graph knows `encryptor`'s dictionary as: the number it has in the
/// file it was read from, and no object's here; or, for a new file's, one past
/// every number an object has or a reference names, so that none comes to name
/// it.
fn dictionary_id(
    encryptor: &Encryptor,
    doc: &Document,
    bodies: &[(ObjectId, Body<'_>)],
) -> Result<ObjectId, Error> {
    if let Some(at) = encryptor.at() {
        return match body_of(bodies, at) {
            Some(_) => Err(Error::Write(write::Error::EncryptAt(at.number))),
            None => Ok(at),
        };
    }
    past_every(doc, bodies, std::iter::empty())
}

/// Whether a trailer's `/Info` is held in the trailer itself, not as an
/// object: any value but a reference or null.
fn direct_info(info: &Object) -> bool {
    !matches!(info.value(), Value::Ref(_) | Value::Null)
}

/// One past every number an object of `bodies` has or a reference of it or of
/// `doc`'s trailer names, and every one of `more`, at generation 0.
fn past_every(
    doc: &Document,
    bodies: &[(ObjectId, Body<'_>)],
    more: impl Iterator<Item = ObjectId>,
) -> Result<ObjectId, Error> {
    let trailer =
        (doc.trailer().dict().entries().iter()).flat_map(|entry| entry.value().references());
    let named = bodies.iter().flat_map(|(id, body)| {
        let references = body.object().references();
        std::iter::once(*id).chain(references)
    });
    let last = named.chain(trailer).chain(more);
    let last = last.map(|id| id.number).max().unwrap_or(0);
    match last.checked_add(1) {
        Some(past) => Ok(ObjectId {
            number: past,
            generation: 0,
        }),
        None => Err(Error::Write(write::Error::Number(last))),
    }
}

/// What the trailer's entries and `values`, an encryption dictionary's, reach,
/// as [`Document::reachable`] finds it: but for a stream's `/Length`, which the
/// writer writes direct, so an object only that names is one nothing in the
/// file names.
fn reached(doc: &Document, values: &[ObjectId]) -> HashSet<ObjectId> {
    let trailer = write::trailer_entries(doc.trailer().dict(), &());
    let mut stack: Vec<ObjectId> = (trailer.entries().iter())
        .flat_map(|entry| entry.value().references())
        .chain(values.iter().copied())
        .collect();
    let mut seen: HashSet<ObjectId> = stack.iter().copied().collect();
    let mut see = |id: ObjectId, stack: &mut Vec<ObjectId>| {
        if seen.insert(id) {
            stack.push(id);
        }
    };
    while let Some(id) = stack.pop() {
        let Ok(object) = doc.get(id) else {
            continue;
        };
        match object.value() {
            Value::Stream(stream) => {
                let held = stream.dict.entries().iter();
                let entries = held.filter(|entry| entry.key() != b"Length");
                for id in entries.flat_map(|entry| entry.value().references()) {
                    see(id, &mut stack);
                }
            }
            _ => object.references().for_each(|id| see(id, &mut stack)),
        }
    }
    seen
}

/// Whether `object` has no body to write, a reference to it being written
/// `null`: a null, what a file leaves out, what's among `left`, and a reference
/// whose chain ends at one of those, at no object, or back where it's been,
/// each of which a reference to reads as a reference to none (7.3.10).
fn no_body(doc: &Document, object: &Object, left: &HashSet<ObjectId>) -> bool {
    if object.is_null() || write::left_out(object) {
        return true;
    }
    let mut seen = HashSet::new();
    let mut at = object;
    while let Some(id) = at.as_reference() {
        if !seen.insert(id) || left.contains(&id) {
            return true;
        }
        match doc.get(id) {
            Ok(next) if !next.is_null() && !write::left_out(next) => at = next,
            _ => return true,
        }
    }
    false
}

/// The body of object `id`, of `bodies` by id.
fn body_of<'b, 'd>(bodies: &'b [(ObjectId, Body<'d>)], id: ObjectId) -> Option<&'b Body<'d>> {
    let at = bodies.binary_search_by_key(&id, |(id, _)| *id).ok()?;
    Some(&bodies[at].1)
}

/// What `value` names, through its chain of references, as ISO 32000-2 reads
/// one (7.3.10; `access`' following, through [`HOPS`](pdf_objects::limits::HOPS)), and the last
/// reference on the way, none where `value` isn't one: none for a reference
/// to nothing, to `null` or to an object that doesn't read, for a loop and
/// for a chain past the cap, of which the graph places nothing more than the
/// references it walks.
fn followed<'d>(doc: &'d Document, value: &'d Object) -> Option<(Option<ObjectId>, &'d Object)> {
    // Quiet, and none for every reason, on purpose: the graph places what
    // it reaches, and the check judges the file's structure apart.
    let reached = access::follow_non_null(doc, value).ok().flatten()?;
    Some((reached.owner, reached.object))
}

/// The dictionary, or the stream's, that object `id` holds, through its chain
/// of references ([`followed`]).
fn dict_at(doc: &Document, id: ObjectId) -> Option<&Dict> {
    let held = doc.get(id).ok()?;
    followed(doc, held).and_then(|(_, object)| own_dict(object))
}

/// Whether `dict`'s `/Type` is the name `kind`, read through its chain of
/// references as ISO 32000-2 has it (7.3.10), as the graph's page tree is
/// read.
fn typed(doc: &Document, dict: &Dict, kind: &[u8]) -> bool {
    let read = access::name_for_with(doc, dict, None, b"Type", Rules::Iso, &mut ());
    read.ok().flatten() == Some(kind)
}

/// `object`'s dictionary, or its stream's, to change.
fn dict_of_mut(object: &mut Object) -> Option<&mut Dict> {
    match object.value_mut() {
        Value::Dict(dict) => Some(dict),
        Value::Stream(stream) => Some(&mut stream.dict),
        _ => None,
    }
}

/// What `value` names as what a walk starts from: itself where it's a
/// reference, and what it refers to where it's written in place.
fn roots(value: &Object) -> Vec<ObjectId> {
    match value.as_reference() {
        Some(id) => vec![id],
        None => value.references().collect(),
    }
}

/// The elements of `value`, an array or a reference to one.
fn array_of<'d>(doc: &'d Document, value: &'d Object) -> &'d [Object] {
    (followed(doc, value))
        .and_then(|(_, array)| array.as_array())
        .unwrap_or_default()
}

/// Whether `object` is an image XObject, as its dictionary's `/Subtype` says,
/// read through its chain of references (7.3.10).
fn image(doc: &Document, object: &Object) -> bool {
    let Value::Stream(stream) = object.value() else {
        return false;
    };
    let subtype = access::name_for_with(doc, &stream.dict, None, b"Subtype", Rules::Iso, &mut ());
    subtype.ok().flatten() == Some(&b"Image"[..])
}

/// The objects that say they're a page or a node of the tree and aren't among
/// the pages.
fn strays(
    doc: &Document,
    bodies: &[(ObjectId, Body<'_>)],
    pages: &HashSet<ObjectId>,
) -> Vec<ObjectId> {
    let tree = |dict: &Dict| typed(doc, dict, b"Page") || typed(doc, dict, b"Pages");
    (bodies.iter())
        .filter(|(id, body)| !pages.contains(id) && own_dict(body.object()).is_some_and(tree))
        .map(|(id, _)| *id)
        .collect()
}

/// Each of `strays` that says it's a page, given in a body written anew what it
/// inherits from one of `nodes`, which lose it: an annotation's `/P`, say, can
/// still name it, and nothing else would be left to give it what it had. What
/// it inherits from anything else it still does.
fn strays_pushed_down(
    doc: &Document,
    strays: &[ObjectId],
    nodes: &[ObjectId],
    bodies: &mut [(ObjectId, Body<'_>)],
) {
    let nodes: HashSet<ObjectId> = nodes.iter().copied().collect();
    let reads = |value: &Object| {
        let read = followed(doc, value);
        read.is_some_and(|(_, value)| !value.is_null())
    };
    // One a page's /Parent makes a node is taken off with the rest.
    for id in strays.iter().filter(|id| !nodes.contains(id)) {
        let Ok(at) = bodies.binary_search_by_key(id, |(id, _)| *id) else {
            continue;
        };
        let object = bodies[at].1.object();
        let Some(dict) = own_dict(object).filter(|dict| typed(doc, dict, b"Page")) else {
            continue;
        };
        let mut pushed = Vec::new();
        for key in Inheritable::ALL.map(Inheritable::key) {
            if dict.get(key.as_bytes()).is_some_and(reads) {
                continue;
            }
            let mut parent = dict.get(b"Parent");
            // As far up as a page tree goes, pdf-semantics' `PAGE_DEPTH`.
            for _ in 0..PAGE_DEPTH {
                let read = parent.and_then(|parent| followed(doc, parent));
                let Some((holder, up)) = read else { break };
                let Some(up) = own_dict(up) else { break };
                if let Some(written) = up.get(key.as_bytes()).filter(|written| reads(written)) {
                    if holder.is_some_and(|holder| nodes.contains(&holder)) {
                        pushed.push((key, written.clone()));
                    }
                    break;
                }
                parent = up.get(b"Parent");
            }
        }
        if !pushed.is_empty() {
            let mut object = object.clone();
            if let Some(dict) = dict_of_mut(&mut object) {
                for (key, written) in pushed {
                    dict.set(key, written);
                }
            }
            bodies[at].1 = Body::New(Cow::Owned(object));
        }
    }
}

/// What's placed after the rest of its section: each image ([`image`]), and
/// each font file named by a font descriptor, which is an object of its own
/// (and a body here), or written in place in its font: the object its chain
/// of references ends at (7.3.10).
fn late(doc: &Document, bodies: &[(ObjectId, Body<'_>)]) -> HashSet<ObjectId> {
    let mut late = HashSet::new();
    for (id, body) in bodies {
        let object = body.object();
        if image(doc, object) {
            late.insert(*id);
        }
        let Value::Dict(dict) = object.value() else {
            continue;
        };
        let inner = dict.get(b"FontDescriptor").and_then(Object::as_dict);
        for holder in std::iter::once(dict).chain(inner) {
            for key in FONT_FILES {
                let file = holder.get(key).and_then(|file| followed(doc, file));
                late.extend(file.and_then(|(file, _)| file));
            }
        }
    }
    late
}

/// The tree's pages, by ISO's rules, where PDFium's read the same: each a page
/// of its own, numbered, whose inheritable attributes both read alike.
fn pages_agreed<'d>(doc: &'d Document, catalog: &'d Dict, caps: &Caps) -> Result<Pages<'d>, Error> {
    let iso = pages(doc, catalog, Rules::Iso, &mut ()).map_err(Error::Pages)?;
    if iso.len() > caps.pages {
        return Err(Error::Pages(pdf_semantics::pages::Error::TooManyPages));
    }
    let pdfium = pages(doc, catalog, Rules::Pdfium, &mut ()).map_err(Error::Pages)?;
    let refused = |why| Err(Error::PageTree(why));
    let mut seen = HashSet::with_capacity(iso.len());
    for (page, (a, b)) in (0..).zip(iso.iter().zip(&pdfium)) {
        if a.id != b.id {
            return refused(PageTree::Rules { page });
        }
        if a.dict.is_none() || b.dict.is_none() {
            return refused(PageTree::NoPage { page });
        }
        let Some(id) = a.id else {
            return refused(PageTree::Direct { page });
        };
        if !seen.insert(id) {
            return refused(PageTree::Repeated { page });
        }
        for attribute in Inheritable::ALL {
            if !alike(a.attribute(attribute), b.attribute(attribute)) {
                return refused(PageTree::Attribute {
                    page,
                    attribute: named(attribute),
                });
            }
        }
    }
    if iso.len() != pdfium.len() {
        let page = iso.len().min(pdfium.len()) as u64;
        return refused(PageTree::Rules { page });
    }
    Ok(iso)
}

/// The check's name for an inheritable attribute, as a refusal gives it.
fn named(attribute: Inheritable) -> check::Attribute {
    match attribute {
        Inheritable::Resources => check::Attribute::Resources,
        Inheritable::MediaBox => check::Attribute::MediaBox,
        Inheritable::CropBox => check::Attribute::CropBox,
        Inheritable::Rotate => check::Attribute::Rotate,
    }
}

/// Each page's inheritable attributes read going down `/Kids` from the root, as
/// some readers take them, held to what its `/Parent`s give it, as `table` has
/// them: where a page's `/Parent` isn't the node that lists it, the two can
/// differ, and pushing one value down would change the other reader's page.
fn kids_agree(doc: &Document, catalog: &Dict, table: &Pages<'_>) -> Result<(), Error> {
    let places: HashMap<ObjectId, usize> = (table.iter().enumerate())
        .filter_map(|(place, page)| Some((page.id?, place)))
        .collect();
    let mut seen = HashSet::new();
    let none: [Option<&Object>; 4] = [None; 4];
    let mut stack: Vec<(&Object, [Option<&Object>; 4])> = catalog
        .get(b"Pages")
        .map(|root| (root, none))
        .into_iter()
        .collect();
    while let Some((kid, above)) = stack.pop() {
        let Some((id, object)) = followed(doc, kid) else {
            continue;
        };
        let Some(dict) = own_dict(object) else {
            continue;
        };
        if id.is_some_and(|id| !seen.insert(id)) {
            continue;
        }
        let mut held = above;
        for (slot, attribute) in held.iter_mut().zip(Inheritable::ALL) {
            let value = dict
                .get(attribute.key().as_bytes())
                .and_then(|value| followed(doc, value));
            if let Some((_, value)) = value.filter(|(_, value)| !value.is_null()) {
                *slot = Some(value);
            }
        }
        match id.and_then(|id| places.get(&id)) {
            Some(&page) => {
                for (&down, attribute) in held.iter().zip(Inheritable::ALL) {
                    let up = table.get(page).and_then(|page| page.attribute(attribute));
                    let up = up.map(|up| up.value).filter(|up| !up.is_null());
                    let alike = match (down, up) {
                        (None, None) => true,
                        (Some(a), Some(b)) => same_value(a, b),
                        _ => false,
                    };
                    if !alike {
                        let (page, attribute) = (page as u64, named(attribute));
                        return Err(Error::PageTree(PageTree::Kids { page, attribute }));
                    }
                }
            }
            None => {
                let kids = dict.get(b"Kids").map(|kids| array_of(doc, kids));
                stack.extend(kids.unwrap_or_default().iter().rev().map(|kid| (kid, held)));
            }
        }
    }
    Ok(())
}

/// Whether two values are the same wherever each was written.
fn same_value(a: &Object, b: &Object) -> bool {
    if std::ptr::eq(a, b) {
        return true;
    }
    let (mut a, mut b) = (a.clone(), b.clone());
    a.unplace();
    b.unplace();
    a == b
}

/// Whether the two rules read an attribute alike. A null is none to a page by
/// either, PDFium's stopping its climb at it where ISO's goes on.
fn alike(a: Option<Attribute<'_>>, b: Option<Attribute<'_>>) -> bool {
    let there = |attribute: &Attribute<'_>| !attribute.value.is_null();
    match (a.filter(there), b.filter(there)) {
        (None, None) => true,
        (Some(a), Some(b)) => std::ptr::eq(a.value, b.value) || a.value == b.value,
        _ => false,
    }
}

/// Each page lacking an attribute it inherits given it as written, in a body
/// written anew: the rest stay as read, to be copied.
fn pushed_down(bodies: &mut [(ObjectId, Body<'_>)], table: &Pages<'_>) -> Result<(), Error> {
    for listed in table {
        let Some(id) = listed.id else { continue };
        let Ok(at) = bodies.binary_search_by_key(&id, |(id, _)| *id) else {
            continue;
        };
        let mut pushed: Option<Object> = None;
        for attribute in Inheritable::ALL {
            let key = attribute.key();
            let Some(inherited) = listed.attribute(attribute) else {
                continue;
            };
            match inherited.origin {
                Origin::Ancestor(Some(_)) => {}
                Origin::Ancestor(None) => {
                    let attribute = named(attribute);
                    return Err(Error::PageTree(PageTree::DirectNode { attribute }));
                }
                _ => continue,
            }
            let object = pushed.get_or_insert_with(|| bodies[at].1.object().clone());
            if let Some(dict) = dict_of_mut(object) {
                dict.set(key, inherited.written.clone());
            }
        }
        if let Some(object) = pushed {
            bodies[at].1 = Body::New(Cow::Owned(object));
        }
    }
    Ok(())
}

/// Every node of the page tree, from its root by `/Kids` and from each page by
/// `/Parent`, each that holds an inheritable attribute given a body without it.
fn nodes_taken_off(
    doc: &Document,
    catalog: &Dict,
    table: &Pages<'_>,
    page_ids: &HashSet<ObjectId>,
    bodies: &mut [(ObjectId, Body<'_>)],
) -> Result<Vec<ObjectId>, Error> {
    let mut nodes = Vec::new();
    let mut seen = HashSet::new();
    let mut stack: Vec<&Object> = catalog.get(b"Pages").into_iter().collect();
    while let Some(node) = stack.pop() {
        let Some((id, object)) = followed(doc, node) else {
            continue;
        };
        let Some(dict) = own_dict(object) else {
            continue;
        };
        if !dict.has(b"Kids") {
            continue;
        }
        match id {
            Some(id) => {
                if !seen.insert(id) {
                    continue;
                }
                if !page_ids.contains(&id) {
                    nodes.push(id);
                }
            }
            None => {
                let mut held = Inheritable::ALL.into_iter();
                if let Some(held) = held.find(|held| dict.has(held.key().as_bytes())) {
                    let attribute = named(held);
                    return Err(Error::PageTree(PageTree::DirectNode { attribute }));
                }
            }
        }
        let kids = dict.get(b"Kids").map(|kids| array_of(doc, kids));
        stack.extend(kids.unwrap_or_default().iter().rev());
    }
    // What a page says is its parent is a node only if it holds kids, or says
    // so: a broken file's /Parent can name its /Resources.
    let node = |id: ObjectId| {
        dict_at(doc, id).is_some_and(|dict| dict.has(b"Kids") || typed(doc, dict, b"Pages"))
    };
    // A node met by /Kids can still have one above it that only its /Parent
    // names.
    let mut climbed = HashSet::new();
    for page in table {
        for id in page.parents() {
            if !climbed.insert(id) {
                break;
            }
            if seen.insert(id) && !page_ids.contains(&id) && node(id) {
                nodes.push(id);
            }
        }
    }
    for id in &nodes {
        let Ok(at) = bodies.binary_search_by_key(id, |(id, _)| *id) else {
            continue;
        };
        let object = bodies[at].1.object();
        let holds = own_dict(object).is_some_and(|dict| {
            Inheritable::ALL
                .iter()
                .any(|a| dict.has(a.key().as_bytes()))
        });
        if holds {
            let mut object = object.clone();
            if let Some(dict) = dict_of_mut(&mut object) {
                for attribute in Inheritable::ALL {
                    dict.remove(attribute.key().as_bytes());
                }
            }
            bodies[at].1 = Body::New(Cow::Owned(object));
        }
    }
    Ok(nodes)
}

/// What a page says of itself: its content streams and its thumbnail. It's told
/// from the page's dictionary, its content streams the ones its `/Contents`
/// names as a reader of the page takes them by ISO 32000-2's rules, as the
/// graph's page tree is read ([`pdf_content_streams::contents`]): a stream, or
/// each element of an array that's one, through its chain of references
/// (7.3.10). What `/Contents` names that's no stream is placed with the page as
/// anything else it refers to is ([`page_references`]), and isn't its content.
fn page_said(doc: &Document, id: ObjectId, dict: Option<&Dict>) -> Page {
    let mut page = Page::new(id);
    let Some(dict) = dict else {
        return page;
    };
    page.thumb = dict.get(b"Thumb").and_then(Object::as_reference);
    if let Some(contents) = dict.get(b"Contents") {
        // An element that doesn't read, whatever the reason, is passed over,
        // and so is a `/Contents` that doesn't: this lists what the file to
        // write holds of the page, and an object that doesn't read has no
        // body in it (`write::bodies`), so there's nothing of it to place.
        let listed = pdf_content_streams::contents(doc, contents, Rules::Iso);
        page.contents = listed
            .filter_map(|element| element.ok().flatten())
            .collect();
    }
    page
}

/// What a page refers to, in the order F.3.7 recommends: annotations, beads,
/// resources, what else it names, its content; not its parent, nor its
/// thumbnail, which F.3.10 has in part 9.
fn page_references(dict: &Dict, refs: &mut Vec<ObjectId>) {
    let mut of = |key: &[u8]| {
        if let Some(value) = dict.get(key) {
            refs.extend(value.references());
        }
    };
    of(b"Annots");
    of(b"B");
    of(b"Resources");
    let placed: [&[u8]; 5] = [b"Annots", b"B", b"Resources", b"Contents", b"Parent"];
    for entry in dict.entries() {
        if !placed.contains(&entry.key()) && entry.key() != b"Thumb" {
            refs.extend(entry.value().references());
        }
    }
    if let Some(contents) = dict.get(b"Contents") {
        refs.extend(contents.references());
    }
}

/// The place of the page that opens first: `first`'s, or where `/OpenAction`
/// opens, if that's a page of the tree, or 0. A name tree is read as far as
/// `budget`'s work goes.
fn first_page(
    doc: &Document,
    catalog: &Dict,
    table: &Pages<'_>,
    first: FirstPage,
    budget: &mut Budget,
) -> u32 {
    let action = match first {
        FirstPage::Index(index) => return index,
        FirstPage::OpenAction => catalog.get(b"OpenAction"),
    };
    let Some(page) = action.and_then(|action| opens_at(doc, catalog, action, budget)) else {
        return 0;
    };
    let place = table.iter().position(|listed| listed.id == Some(page));
    place.map_or(0, |place| place as u32)
}

/// The page object an `/OpenAction` opens at: a destination, or a `/GoTo`
/// action's.
fn opens_at(
    doc: &Document,
    catalog: &Dict,
    action: &Object,
    budget: &mut Budget,
) -> Option<ObjectId> {
    let (_, action) = followed(doc, action)?;
    let destination = match own_dict(action) {
        Some(dict) => {
            let kind = access::name_for_with(doc, dict, None, b"S", Rules::Iso, &mut ());
            let goes = kind.ok().flatten() == Some(&b"GoTo"[..]);
            goes.then(|| dict.get(b"D")).flatten()?
        }
        None => action,
    };
    destination_page(doc, catalog, destination, budget)
}

/// The page object a destination names: an array's first element, by way of a
/// name (the catalog's `/Dests`) or a string (the name dictionary's `/Dests`,
/// read as far as `budget`'s work goes) where it's named (12.3.2).
fn destination_page(
    doc: &Document,
    catalog: &Dict,
    destination: &Object,
    budget: &mut Budget,
) -> Option<ObjectId> {
    let (_, destination) = followed(doc, destination)?;
    let target = match destination.value() {
        Value::Array(array) => return array.first()?.as_reference(),
        Value::Name(name) => {
            let dests = catalog.get(b"Dests")?;
            let dests = own_dict(followed(doc, dests)?.1)?;
            dests.get(name)?
        }
        Value::String(text, _) => {
            let wanted = text.as_bytes()?;
            let names = catalog.get(b"Names")?;
            let names = own_dict(followed(doc, names)?.1)?;
            let mut walk = tree::names(doc, names.get(b"Dests")?, budget.take(), ());
            let found = (walk.by_ref())
                .filter_map(Result::ok)
                .find(|(key, _)| *key == wanted);
            *budget = walk.into_budget();
            found?.1
        }
        _ => return None,
    };
    let (_, target) = followed(doc, target)?;
    let array = match own_dict(target) {
        // A named destination may be a dictionary holding it (12.3.2.4).
        Some(dict) => followed(doc, dict.get(b"D")?)?.1,
        None => target,
    };
    array.as_array()?.first()?.as_reference()
}

/// The document parts' nodes (14.12): the `/DPartRoot` dictionary and each node
/// under it, so a page's `/DPart` stops there (F.3.7).
fn document_parts(doc: &Document, catalog: &Dict, nodes: &mut Vec<ObjectId>) {
    let Some(root) = catalog.get(b"DPartRoot") else {
        return;
    };
    let mut seen = HashSet::new();
    nodes.extend(root.as_reference());
    let root = followed(doc, root).and_then(|(_, root)| own_dict(root));
    let mut stack: Vec<&Object> = root
        .and_then(|root| root.get(b"DPartRootNode"))
        .into_iter()
        .collect();
    while let Some(node) = stack.pop() {
        if let Some(id) = node.as_reference() {
            if !seen.insert(id) {
                continue;
            }
            nodes.push(id);
        }
        let dict = followed(doc, node).and_then(|(_, node)| own_dict(node));
        if let Some(parts) = dict.and_then(|dict| dict.get(b"DParts")) {
            for run in array_of(doc, parts) {
                stack.extend(array_of(doc, run).iter().rev());
            }
        }
    }
}

/// The outline's objects in the order F.3.10 has them: as a viewer shows it,
/// then what's under a closed item, each in the order it would show if all were
/// open. What only a broken file's `/Last` or `/Prev` reaches comes after
/// what's beside it.
fn outline_order(doc: &Document, outlines: &Object) -> Vec<ObjectId> {
    let (mut shown, mut hidden) = (Vec::new(), Vec::new());
    let mut seen = HashSet::new();
    let root = outlines.as_reference();
    let link = |dict: &Dict, key: &[u8]| dict.get(key).and_then(Object::as_reference);
    let mut stack: Vec<(ObjectId, bool)> = Vec::new();
    stack.extend(root.map(|id| (id, false)));
    if root.is_none() {
        // Written in place, its items are the outline's objects.
        let items = own_dict(outlines).and_then(|dict| link(dict, b"First"));
        stack.extend(items.map(|id| (id, false)));
    }
    while let Some((id, under_closed)) = stack.pop() {
        if !seen.insert(id) {
            continue;
        }
        let Some(dict) = dict_at(doc, id) else {
            continue;
        };
        match under_closed {
            true => hidden.push(id),
            false => shown.push(id),
        }
        let count = access::i64_for_with(doc, dict, Some(id), b"Count", Rules::Iso, &mut ());
        let count = count.ok().flatten();
        let closed = Some(id) != root && count.is_some_and(|count| count < 0);
        for key in [&b"Prev"[..], b"Last", b"Next"] {
            stack.extend(link(dict, key).map(|id| (id, under_closed)));
        }
        stack.extend(link(dict, b"First").map(|id| (id, under_closed || closed)));
    }
    shown.append(&mut hidden);
    shown
}

#[cfg(test)]
mod tests {
    use pdf_objects::version::Version;
    use pdf_objects::{Resolve, Stream, Why, dict};
    use pdf_structure::Unread;

    use super::*;

    /// A page's content streams are the streams its `/Contents` names, as a
    /// reader of the page takes them by ISO 32000-2's rules: a stream, or the
    /// elements of an array that are streams, in order, each through its chain
    /// of references (7.3.10). What's no stream isn't listed: a dictionary, a
    /// reference to nothing, a loop of references. Nor is an element that
    /// doesn't read, whatever the reason, and the streams around it still are.
    #[test]
    fn a_pages_content_streams_are_the_streams_its_contents_names() {
        let id = |number| ObjectId::new(number, 0);
        let stream = || Object::from(Stream::new(dict! {}, b"q Q".to_vec()));
        let mut doc = Document::new(Version::new(1, 7), dict! {});
        doc.set(id(4), stream());
        doc.set(id(5), stream());
        doc.set(id(6), dict! { "A" => 1 });
        doc.set(id(7), Object::reference(4));
        doc.set(id(13), Object::reference(14));
        doc.set(id(14), Object::reference(13));
        let elements = [4, 6, 5, 99, 7, 13].map(Object::reference).to_vec();
        doc.set(id(8), elements.clone());
        let elsewhere = Unread::Elsewhere {
            offset: 9,
            found: id(1),
            expected: id(9),
        };
        doc.set_unread(id(9), elsewhere);
        doc.set_unread(id(10), Unread::ContainerCapped { stream: 12 });
        // One the file damaged, and one the reader's bounds cut off.
        let why = |number| (&doc).resolve(id(number)).unwrap_err().why;
        assert_eq!((why(9), why(10)), (Why::Damaged, Why::Bounds));

        let said = |contents: Object| {
            let page = dict! { "Contents" => contents, "Thumb" => Object::reference(11) };
            let said = page_said(&doc, id(3), Some(&page));
            assert_eq!(said.thumb, Some(id(11)));
            said.contents
        };
        assert_eq!(said(Object::reference(4)), [id(4)]);
        assert_eq!(said(Object::reference(7)), [id(4)]);
        assert_eq!(said(Object::from(elements)), [id(4), id(5), id(4)]);
        assert_eq!(said(Object::reference(8)), [id(4), id(5), id(4)]);
        for none in [6, 13, 99, 9, 10] {
            assert_eq!(said(Object::reference(none)), [], "{none}");
        }
        assert_eq!(said(Object::null()), []);
        assert_eq!(said(Object::from(vec![Object::null(), stream()])), []);
        let around = [4, 9, 5, 10, 4].map(Object::reference).to_vec();
        assert_eq!(said(Object::from(around)), [id(4), id(5), id(4)]);
        assert!(page_said(&doc, id(3), None).contents.is_empty());
        assert!(page_said(&doc, id(3), Some(&dict! {})).contents.is_empty());
    }
}
