//! What the fuzz target checks, which unit tests check too: the promises
//! the walks and the writers of trees make, the page tree's, a lookup of
//! what one page inherits', dates', XMP's
//! and the document information dictionary's, the scripts', and the writes
//! into a store's, on any input. It's compiled only for tests and under cargo-fuzz's
//! `--cfg fuzzing`.

use std::collections::BTreeMap;

use pdf_objects::access;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::parse::Parser;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{
    Dict, Object, ObjectId, Resolve, Str, Streams, Unreadable, Value, Why, WithStreams, chain,
    dict, resolve_fn, serialize,
};

use crate::action::{self, Action};
use crate::date::{Date, Quirk};
use crate::dest;
use crate::files;
use crate::info::{self, Dated, Info};
use crate::lim::{self, Lim, names, numbers, pages};
use crate::ocg;
use crate::pages::{Error, Inheritable, Origin, Page, Pages, PdfBox};
use crate::script::{self, Script, Trigger};
use crate::tree;
use crate::viewer;
use crate::xmp::{self, Claims, WriteError, XmpWhy, metadata_stream};
use crate::{Fault, FaultKind, HOPS, Lost, catalog};

/// How many values of an input are read as objects.
const OBJECTS: usize = 4096;

/// How many of them are each walked as a tree's root, as a run of the
/// target shouldn't take the square of its input.
const ROOTS: usize = 32;

/// How many failed starts an input may have, each a byte on from the last.
const STARTS: usize = 512;

/// Which kind of tree a walk reads an object as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A name tree.
    Names,
    /// A number tree.
    Numbers,
}

/// What a walk gave: its keys' bytes (a number's big-endian, with its sign
/// flipped, so that they sort as it does) and values, whether it was whole,
/// and what ended it, if anything did.
#[derive(Debug, Clone, PartialEq)]
pub struct Walked<'o> {
    /// Each key and value, in the order given.
    pub entries: Vec<(Vec<u8>, &'o Object)>,
    /// What [`Names::whole`](tree::Names::whole) said at the end.
    pub whole: bool,
    /// The object that ended it, and why.
    pub failed: Option<(ObjectId, Why)>,
}

/// A number's key, as [`Walked`] holds it.
fn number_key(key: i64) -> Vec<u8> {
    ((key as u64) ^ (1 << 63)).to_be_bytes().to_vec()
}

/// The number [`number_key`] made `key` of.
fn number_of(key: &[u8]) -> i64 {
    let bytes: [u8; 8] = key.try_into().expect("a number's key is eight bytes");
    (u64::from_be_bytes(bytes) ^ (1 << 63)) as i64
}

/// The tree at `root`, as `kind`, walked to its end through `sink`.
fn walked<'o, R: Resolve<'o>>(
    objects: R,
    root: &'o Object,
    kind: Kind,
    limits: &Lim,
    sink: &mut dyn Sink<Fault>,
) -> Walked<'o> {
    let mut entries = Vec::new();
    let mut failed = None;
    let whole = match kind {
        Kind::Names => {
            let mut walk = names(objects, root, limits, sink);
            for entry in walk.by_ref() {
                match entry {
                    Ok((key, value)) => entries.push((key.to_vec(), value)),
                    Err(unreadable) => failed = Some((unreadable.id, unreadable.why)),
                }
            }
            assert!(walk.next().is_none(), "it stays ended");
            walk.whole()
        }
        Kind::Numbers => {
            let mut walk = numbers(objects, root, limits, sink);
            for entry in walk.by_ref() {
                match entry {
                    Ok((key, value)) => entries.push((number_key(key), value)),
                    Err(unreadable) => failed = Some((unreadable.id, unreadable.why)),
                }
            }
            assert!(walk.next().is_none(), "it stays ended");
            walk.whole()
        }
    };
    Walked {
        entries,
        whole,
        failed,
    }
}

/// Panics unless `words`, a fault's or an error's message, are one line for a
/// person: no character Rust's `{:?}` escapes, as a quote escapes the file's
/// text, but `"`, `'` and `\`: no control or format character (a line break,
/// and a character that turns the text's direction, among them), no line or
/// paragraph separator and no space but U+0020, whatever bytes the file quoted
/// in them.
pub(crate) fn one_line(words: &str) {
    let stray = |c: char| !matches!(c, '"' | '\'' | '\\') && c.escape_debug().len() > 1;
    assert!(!words.contains(stray), "{words:?}");
}

/// Holds `fault` to its kind: one [`FaultKind::ALL`] lists, named as the
/// variant the fault's `Debug` begins with.
fn of_its_kind(fault: &Fault) {
    let kind = fault.kind();
    assert!(FaultKind::ALL.contains(&kind), "{fault:?}: {kind:?}");
    let (said, variant) = (format!("{fault:?}"), format!("{kind:?}"));
    assert!(said.starts_with(&variant), "{said}: {variant}");
}

/// Keeps what it's told, each fault's words one line ([`one_line`]) and
/// each of its kind ([`of_its_kind`]).
#[derive(Debug, Default)]
struct Kept(Vec<Fault>);

impl Sink<Fault> for Kept {
    fn fault(&mut self, _: Place, fault: Fault) {
        one_line(&fault.to_string());
        of_its_kind(&fault);
        self.0.push(fault);
    }
}

/// Keeps what it's told, and where, each fault's words one line
/// ([`one_line`]) and each of its kind ([`of_its_kind`]).
#[derive(Default)]
struct Heard(Vec<(Place, Fault)>);

impl Sink<Fault> for Heard {
    fn fault(&mut self, place: Place, fault: Fault) {
        one_line(&fault.to_string());
        of_its_kind(&fault);
        self.0.push((place, fault));
    }
}

/// Wants no faults, and fails if it's told one.
struct Unwanted;

impl Sink<Fault> for Unwanted {
    fn fault(&mut self, _: Place, fault: Fault) {
        panic!("{fault} told to a sink that wants none");
    }

    fn wants(&self) -> bool {
        false
    }
}

/// A recursive walk of a tree as the iterators are to walk it, to `depth`:
/// each node's own entries, then its kids, each reached by reference once.
/// Under no cap but depth, it's what they give.
struct Plain<'o, R> {
    objects: R,
    kind: Kind,
    depth: usize,
    seen: std::collections::HashSet<ObjectId>,
    out: Walked<'o>,
    /// How many nodes it read with neither `/Kids` nor entries, and with
    /// both, each null or a reference to nothing being none.
    shapes: [usize; 2],
}

/// What a reference on the way comes to, to [`Plain`].
enum Plainly<'o> {
    Is(&'o Object),
    Nothing,
    Stop,
    Failed,
}

impl<'o, R: Resolve<'o> + Copy> Plain<'o, R> {
    fn once(&mut self, value: &'o Object) -> Plainly<'o> {
        let mut at = value;
        let mut last = ObjectId::new(0, 0);
        for _ in 0..HOPS {
            let Value::Ref(id) = at.value() else {
                return match at.value() {
                    Value::Null => Plainly::Nothing,
                    _ => Plainly::Is(at),
                };
            };
            last = *id;
            if !self.seen.insert(*id) {
                return Plainly::Stop;
            }
            match self.objects.resolve(*id) {
                Ok(Some(object)) => at = object,
                Ok(None) => return Plainly::Nothing,
                Err(unreadable) if unreadable.why == Why::Damaged => {
                    self.out.whole = false;
                    return Plainly::Stop;
                }
                Err(unreadable) => {
                    self.failed(&unreadable);
                    return Plainly::Failed;
                }
            }
        }
        self.failed(&Unreadable::new(last, Why::Capped, ""));
        Plainly::Failed
    }

    fn failed(&mut self, unreadable: &Unreadable) {
        self.out.whole = false;
        self.out.failed = Some((unreadable.id, unreadable.why));
    }

    /// The array at `key` of `node`; none when it ended the walk.
    fn array(&mut self, node: &'o Dict, key: &[u8]) -> Option<&'o [Object]> {
        let Some(written) = node.get(key) else {
            return Some(&[]);
        };
        match self.once(written) {
            Plainly::Is(object) => match object.value() {
                Value::Array(items) => Some(items),
                _ => {
                    self.out.whole = false;
                    Some(&[])
                }
            },
            Plainly::Nothing | Plainly::Stop => Some(&[]),
            Plainly::Failed => None,
        }
    }

    /// The entries of `items`: false when the walk ended.
    fn entries(&mut self, items: &'o [Object]) -> bool {
        for pair in items.chunks(2) {
            let [key, value] = pair else {
                self.out.whole = false;
                break;
            };
            // An object the file damaged, or a loop, is none, as the walk
            // reads it.
            let read = match access::follow_non_null(self.objects, key) {
                Ok(read) => read.map(|read| read.object),
                Err(unreadable) => {
                    self.failed(&unreadable);
                    return false;
                }
            };
            let key = read.and_then(|read| match (self.kind, read.value()) {
                (Kind::Names, Value::String(string, _)) => string.as_bytes().map(<[u8]>::to_vec),
                (Kind::Numbers, Value::Integer(n)) => Some(number_key(*n)),
                _ => None,
            });
            match key {
                Some(key) => self.out.entries.push((key, value)),
                None => self.out.whole = false,
            }
        }
        true
    }

    /// The node `value` leads to, `depth` below the root: false when the
    /// walk ended.
    fn node(&mut self, value: &'o Object, depth: usize) -> bool {
        if depth > self.depth {
            self.out.whole = false;
            return true;
        }
        let node = match self.once(value) {
            Plainly::Is(node) => node,
            Plainly::Nothing => {
                self.out.whole &= depth == 0;
                return true;
            }
            Plainly::Stop => return true,
            Plainly::Failed => return false,
        };
        let Value::Dict(node) = node.value() else {
            self.out.whole = false;
            return true;
        };
        let key: &[u8] = match self.kind {
            Kind::Names => b"Names",
            Kind::Numbers => b"Nums",
        };
        // Held where it reads as something, doesn't read, or is lost on the
        // way, for the walk's own read of it to say so.
        let held = |key: &[u8]| {
            node.get(key).is_some_and(|o| {
                let mut quiet = ();
                let mut lost = Lost::new(&mut quiet);
                let read = access::follow_non_null_with(self.objects, o, None, &mut lost);
                !matches!(read, Ok(None)) || lost.lost
            })
        };
        match (held(b"Kids"), held(key)) {
            (false, false) => self.shapes[0] += 1,
            (true, true) => self.shapes[1] += 1,
            _ => {}
        }
        let Some(items) = self.array(node, key) else {
            return false;
        };
        if !self.entries(items) {
            return false;
        }
        let Some(kids) = self.array(node, b"Kids") else {
            return false;
        };
        kids.iter().all(|kid| self.node(kid, depth + 1))
    }
}

/// The tree at `root`, as `kind`, walked plainly to `depth`.
fn plainly<'o, R: Resolve<'o> + Copy>(
    objects: R,
    root: &'o Object,
    kind: Kind,
    depth: usize,
) -> Walked<'o> {
    shaped(objects, root, kind, depth).0
}

/// [`plainly`], and how many nodes it read with neither `/Kids` nor
/// entries, and with both.
fn shaped<'o, R: Resolve<'o> + Copy>(
    objects: R,
    root: &'o Object,
    kind: Kind,
    depth: usize,
) -> (Walked<'o>, [usize; 2]) {
    let mut plain = Plain {
        objects,
        kind,
        depth,
        seen: Default::default(),
        out: Walked {
            entries: Vec::new(),
            whole: true,
            failed: None,
        },
        shapes: [0, 0],
    };
    plain.node(root, 0);
    (plain.out, plain.shapes)
}

/// The promises of one walk of the tree at `root`, as `kind`:
///
/// - what's given is the same whatever the sink, and a sink that wants none
///   is told none;
/// - it's what a plain recursive walk gives, under the default caps and under
///   small depths, in the same order, as whole;
/// - where it's read to its end, a node with neither `/Kids` nor entries,
///   and one with both, are said as many times as the plain walk finds
///   them, null and a reference to nothing being none;
/// - less than whole, or failed, it's said: by a fault or by what failed it;
/// - under a small count of nodes, it's whole only if it's all of it, and
///   gives nothing the walk without one doesn't;
/// - the keys of a sink's walk are said out of order where they aren't in
///   order, and not where they are;
/// - and what it gave, written, reads back sorted, each key once, whole and
///   with no fault.
fn a_tree<'o, R: Resolve<'o> + Copy>(objects: R, root: &'o Object, kind: Kind) -> Walked<'o> {
    let mut kept = Kept::default();
    let full = walked(objects, root, kind, &Lim::DEFAULT, &mut kept);
    let quiet = walked(objects, root, kind, &Lim::DEFAULT, &mut ());
    assert_eq!(full, quiet, "the same through `()`");
    let unwanted = walked(objects, root, kind, &Lim::DEFAULT, &mut Unwanted);
    assert_eq!(full, unwanted, "the same through a sink that wants none");

    assert!(
        full.whole || full.failed.is_some() || !kept.0.is_empty(),
        "what isn't whole is said: {full:?}"
    );
    if full.failed.is_some() {
        assert!(!full.whole, "what failed isn't whole");
    }
    let ascending = (full.entries.windows(2)).all(|pair| pair[0].0 < pair[1].0);
    let out_of_order = kept.0.contains(&Fault::TreeKeyOrder);
    assert_eq!(!ascending, out_of_order, "{full:?}, {:?}", kept.0);

    if kept.0.contains(&Fault::TreeTooManyNodes) {
        return full;
    }
    let (plain, [neither, both]) = shaped(objects, root, kind, 32);
    assert_eq!(full, plain, "a plain walk's");
    if full.failed.is_none() {
        let told = |fault| kept.0.iter().filter(|&&said| said == fault).count();
        assert_eq!(told(Fault::TreeNoEntries), neither, "{:?}", kept.0);
        assert_eq!(told(Fault::TreeBothEntries), both, "{:?}", kept.0);
    }
    for depth in [0, 1, 2] {
        let mut limits = Lim::DEFAULT;
        limits.tree_depth = depth;
        let cut = walked(objects, root, kind, &limits, &mut ());
        assert_eq!(cut, plainly(objects, root, kind, depth), "at depth {depth}");
    }
    for nodes in [0, 1, 3] {
        let mut limits = Lim::DEFAULT;
        limits.tree_nodes = nodes;
        let cut = walked(objects, root, kind, &limits, &mut ());
        if full.failed.is_some() || cut.failed.is_some() {
            continue;
        }
        if cut.whole {
            assert_eq!(cut.entries, full.entries, "whole under {nodes} nodes");
        }
        let mut left = full.entries.clone();
        for entry in &cut.entries {
            let at = left.iter().position(|had| had == entry);
            left.swap_remove(at.expect("under a cap, nothing the whole walk doesn't give"));
        }
    }
    written_back(&full, kind);
    full
}

/// The promises of writing what a walk gave, each key once.
fn written_back(walk: &Walked, kind: Kind) {
    let mut entries: BTreeMap<&[u8], &Object> = BTreeMap::new();
    for (key, value) in &walk.entries {
        entries.entry(key).or_insert(value);
    }
    let owned = entries.iter().map(|(k, v)| (k.to_vec(), (*v).clone()));
    let tree = match kind {
        Kind::Names => tree::write_names(owned),
        Kind::Numbers => tree::write_numbers(owned.map(|(k, v)| (number_of(&k), v))),
    };
    let root = Object::from(tree.expect("each key once, no stream a value of a tree can be"));
    // A name tree's key given twice is refused, its words one line,
    // whatever bytes the key holds.
    if let (Kind::Names, Some((key, value))) = (kind, entries.iter().next()) {
        let twice = [
            (key.to_vec(), (*value).clone()),
            (key.to_vec(), Object::from(0)),
        ];
        let refused = tree::write_names(twice).unwrap_err();
        assert_eq!(
            refused,
            tree::WriteError::RepeatedName { key: key.to_vec() }
        );
        one_line(&refused.to_string());
    }
    let nothing = resolve_fn(|_: ObjectId| None);
    let mut kept = Kept::default();
    let back = walked(nothing, &root, kind, &Lim::DEFAULT, &mut kept);
    assert_eq!(kept.0, [], "written, it has no fault");
    assert!(back.whole, "written, it's whole");
    let expected: Vec<(&[u8], &Object)> = entries.into_iter().collect();
    let got: Vec<(&[u8], &Object)> = (back.entries.iter())
        .map(|(key, value)| (&key[..], *value))
        .collect();
    assert_eq!(got, expected, "written, it's what was given, sorted");

    // As bytes too, wherever the values can be written and read.
    let mut out = Vec::new();
    if serialize::write(&mut out, &root).is_ok()
        && let Ok(again) = Parser::at(&out, 0).value(&mut ())
    {
        let again = walked(nothing, &again, kind, &Lim::DEFAULT, &mut Kept::default());
        let keys = |walk: &Walked| -> Vec<Vec<u8>> {
            walk.entries.iter().map(|(key, _)| key.clone()).collect()
        };
        assert_eq!(keys(&again), keys(&back), "written and read, the same keys");
    }
}

/// The trees a file's catalog holds: those of its `/Names`, `/PageLabels`,
/// and its structure tree's `/ParentTree` and `/IDTree`, each with the kind
/// it is. An object that doesn't read has none.
fn roots<'o, R: Resolve<'o> + Copy>(objects: R, catalog: &'o Dict) -> Vec<(Kind, &'o Object)> {
    let dict = |value: &'o Object| {
        let read = access::follow_non_null(objects, value).ok().flatten()?;
        read.object.as_dict()
    };
    let entry = |dictionary: &'o Dict, key: &[u8]| dictionary.get(key);
    let mut roots = Vec::new();
    if let Some(trees) = entry(catalog, b"Names").and_then(dict) {
        roots.extend(trees.iter().map(|(_, root)| (Kind::Names, root)));
    }
    if let Some(root) = entry(catalog, b"PageLabels") {
        roots.push((Kind::Numbers, root));
    }
    if let Some(structure) = entry(catalog, b"StructTreeRoot").and_then(dict) {
        if let Some(root) = entry(structure, b"ParentTree") {
            roots.push((Kind::Numbers, root));
        }
        if let Some(root) = entry(structure, b"IDTree") {
            roots.push((Kind::Names, root));
        }
    }
    roots
}

/// What a walk of a page tree gave: the table, or what failed it as text, as an
/// [`Unreadable`]'s own words may differ from one resolver to another.
pub type Paged<'o> = Result<Pages<'o>, String>;

fn paged<'o, R: Resolve<'o> + Copy, S: Sink<Fault> + ?Sized>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
    limits: &Lim,
    sink: &mut S,
) -> Paged<'o> {
    pages(objects, catalog, rules, limits, sink).map_err(|error| {
        one_line(&pdf_objects::chain(&error).to_string());
        match error {
            Error::Unreadable(unreadable) => format!("{:?} {:?}", unreadable.id, unreadable.why),
            other => other.to_string(),
        }
    })
}

/// The promises of one walk of the page tree under `catalog`, by `rules`:
///
/// - what's given is the same whatever the sink, and a sink that wants none
///   is told none;
/// - by PDFium's rules, no fault but what doesn't read is told;
/// - it's within the caps, and under smaller caps it's the same or an error;
/// - each object listed again counts its repeats from 0, in order, and holds
///   what it held the first time;
/// - what's absent is what stands for it, and what's present names where it's
///   from: the page's own dictionary, or a node on its `/Parent` chain.
fn a_table<'o, R: Resolve<'o> + Copy>(
    objects: R,
    catalog: &'o Dict,
    rules: Rules,
) -> (Paged<'o>, Vec<Fault>) {
    let limits = Lim::DEFAULT;
    let mut kept = Kept::default();
    let full = paged(objects, catalog, rules, &limits, &mut kept);
    let quiet = paged(objects, catalog, rules, &limits, &mut ());
    assert_eq!(full, quiet, "the same through `()`");
    let unwanted = paged(objects, catalog, rules, &limits, &mut Unwanted);
    assert_eq!(full, unwanted, "the same through a sink that wants none");

    if rules == Rules::Pdfium {
        let only = |fault: &Fault| matches!(fault, Fault::Damaged { .. });
        assert!(kept.0.iter().all(only), "{:?}", kept.0);
    }
    if let Ok(table) = &full {
        let_it_hold(table, &limits, rules);
        let looped = kept.0.contains(&Fault::PageTreeParentLoop);
        looked_up_as_walked(objects, table, rules, &limits, looped);
    }
    for (depth, count) in [
        (1, usize::MAX),
        (2, usize::MAX),
        (usize::MAX, 1),
        (usize::MAX, 3),
    ] {
        let mut smaller = limits;
        if depth != usize::MAX {
            smaller.page_depth = depth;
        }
        if count != usize::MAX {
            smaller.pages = count;
        }
        if let Ok(cut) = paged(objects, catalog, rules, &smaller, &mut ()) {
            assert_eq!(
                Ok(cut),
                full,
                "under {depth}, {count}: all of it, or an error"
            );
        }
    }
    (full, kept.0)
}

/// Each attribute of each page of `table`, which a walk by `rules` under
/// `limits` gave, looked up from the page's dictionary alone
/// ([`pages::inherited`](crate::pages::inherited)), is what the walk gave the
/// page, and so again; but where the walk told a `/Parent` chain that loops
/// (`looped`), since what it gives a page there rests on which page it met
/// first. A lookup fails only as too deep, on a chain of every node the cap
/// allows whose top names something more: the walk, which came to that top
/// up a shorter chain first, never looked past it.
fn looked_up_as_walked<'o, R: Resolve<'o> + Copy>(
    objects: R,
    table: &Pages<'o>,
    rules: Rules,
    limits: &Lim,
    looped: bool,
) {
    for page in table {
        let Some(dict) = page.dict else {
            continue;
        };
        for attribute in Inheritable::ALL {
            let found = lim::inherited(objects, dict, attribute, rules, limits);
            assert_eq!(
                lim::inherited(objects, dict, attribute, rules, limits),
                found,
                "{attribute:?} of {:?}, again",
                page.id
            );
            match found {
                Ok(_) if looped => {}
                Ok(found) => assert_eq!(
                    found,
                    page.attribute(attribute),
                    "{attribute:?} of {:?}",
                    page.id
                ),
                Err(Error::TooDeep) => {}
                Err(error) => panic!("{attribute:?} of {:?}: {error:?}", page.id),
            }
        }
    }
}

/// The promises of a table that came to be.
fn let_it_hold(table: &Pages, limits: &Lim, rules: Rules) {
    assert!(table.len() <= limits.pages);
    assert!(table.len() <= table.counted(), "{}", table.counted());
    if rules == Rules::Iso {
        assert_eq!(table.len(), table.counted());
    } else {
        assert!(!table.is_empty(), "no pages is an error");
    }
    let mut listed: BTreeMap<ObjectId, &Page> = BTreeMap::new();
    let mut repeats: BTreeMap<ObjectId, u32> = BTreeMap::new();
    for page in table {
        assert!(page.parents().count() <= limits.page_depth);
        match page.id {
            Some(id) => {
                let repeat = repeats.entry(id).or_insert(0);
                assert_eq!(page.repeat, *repeat, "{id:?}");
                *repeat += 1;
                let first = listed.entry(id).or_insert(page);
                assert_eq!(first.dict, page.dict, "{id:?}");
                assert_eq!(first.media_box(), page.media_box(), "{id:?}");
            }
            None => assert_eq!(page.repeat, 0),
        }
        let media = page.media_box();
        if media.origin == Origin::Default {
            assert_eq!(media.value, PdfBox::LETTER);
        }
        let crop = page.crop_box();
        if crop.origin == Origin::Default {
            assert_eq!(crop.value, media.value);
        }
        let rotate = page.rotate();
        if rotate.origin == Origin::Default {
            assert_eq!(rotate.value, 0);
        }
        let unit = page.user_unit();
        match unit.origin {
            Origin::Default => assert_eq!(unit.value, 1.0),
            _ => assert!(unit.value > 0.0),
        }
        for (attribute, key) in [
            (Inheritable::Resources, &b"Resources"[..]),
            (Inheritable::MediaBox, b"MediaBox"),
            (Inheritable::CropBox, b"CropBox"),
            (Inheritable::Rotate, b"Rotate"),
        ] {
            let Some(found) = page.attribute(attribute) else {
                continue;
            };
            match found.origin {
                Origin::Own => {
                    let dict = page.dict.expect("what has its own has a dictionary");
                    assert!(std::ptr::eq(dict.get(key).expect("its own"), found.written));
                }
                Origin::Ancestor(Some(id)) => {
                    assert!(page.parents().any(|parent| parent == id), "{id:?}");
                }
                Origin::Ancestor(None) => {}
                Origin::Default => panic!("an attribute that's found isn't a default"),
            }
        }
        if page.dict.is_none() {
            assert_eq!(page.media_box().origin, Origin::Default);
            assert!(page.attribute(Inheritable::Resources).is_none());
        }
    }
}

/// The page tree under `catalog` by both rules, each held to its promises; and,
/// where ISO's told no fault, the same pages by each, as a well-formed tree is.
fn both_tables<'o, R: Resolve<'o> + Copy>(objects: R, catalog: &'o Dict) -> [Paged<'o>; 2] {
    let (iso, faults) = a_table(objects, catalog, Rules::Iso);
    let (pdfium, _) = a_table(objects, catalog, Rules::Pdfium);
    if let (Ok(by_iso), true) = (&iso, faults.is_empty()) {
        let Ok(by_pdfium) = &pdfium else {
            panic!("no fault by ISO's rules, and by PDFium's {pdfium:?}");
        };
        assert_eq!(by_iso.len(), by_pdfium.len());
        assert_eq!(by_iso.counted(), by_pdfium.counted());
        for (a, b) in by_iso.iter().zip(by_pdfium) {
            assert_eq!((a.id, a.repeat), (b.id, b.repeat));
            assert!(a.dict.zip(b.dict).is_some_and(|(a, b)| std::ptr::eq(a, b)));
            assert!(a.parents().eq(b.parents()));
        }
    }
    [iso, pdfium]
}

/// What a document information dictionary read as: its entries, or why it
/// failed.
pub type Informed = Result<Option<Info>, Why>;

/// The promises of `value` read as a document information dictionary
/// ([`info::read`]), by each rules:
///
/// - what's read is the same whatever the sink, and a sink that wants none
///   is told none;
/// - a date kept as its text is one that doesn't read, told at its key, and
///   a date told is one kept as its text; an entry told as no text string,
///   and a `/Trapped` told as no name of the three, are none;
/// - and a text string written in place, in a dictionary each rules read,
///   is there by both, though PDFium's decode it otherwise, follow one
///   reference where ISO's follow a chain, and take a name for text.
fn an_info<'o, R: Resolve<'o> + Copy>(objects: R, value: &'o Object) -> [Informed; 2] {
    let read = |rules| {
        let mut kept = Kept::default();
        let read = info::read(objects, value, rules, &mut kept);
        assert_eq!(info::read(objects, value, rules, &mut ()), read);
        assert_eq!(info::read(objects, value, rules, &mut Unwanted), read);
        if let Ok(Some(read)) = &read {
            for (key, dated) in [("CreationDate", &read.created), ("ModDate", &read.modified)] {
                let told = (kept.0.iter())
                    .any(|fault| matches!(fault, Fault::InfoDate { key: k, .. } if *k == key));
                let text = match dated {
                    Some(Dated::Text(text)) => Some(text),
                    _ => None,
                };
                assert_eq!(text.is_some(), told, "{key}");
                if let Some(text) = text {
                    assert!(Date::read(text).is_err(), "{key}");
                }
            }
            let texts = [
                ("Title", &read.title),
                ("Author", &read.author),
                ("Subject", &read.subject),
                ("Keywords", &read.keywords),
                ("Creator", &read.creator),
                ("Producer", &read.producer),
            ];
            for fault in &kept.0 {
                match fault {
                    Fault::InfoNotText { key } => {
                        let field = texts
                            .iter()
                            .find(|(k, _)| k == key)
                            .map(|(_, field)| field.is_none());
                        let date = match *key {
                            "CreationDate" => Some(read.created.is_none()),
                            "ModDate" => Some(read.modified.is_none()),
                            _ => None,
                        };
                        assert_eq!(field.or(date), Some(true), "{key}");
                    }
                    Fault::InfoTrapped => assert_eq!(read.trapped, None),
                    _ => {}
                }
            }
        }
        read.map_err(|unreadable| unreadable.why)
    };
    let [iso, pdfium] = [read(Rules::Iso), read(Rules::Pdfium)];
    let held = access::follow_non_null(objects, value).ok().flatten();
    if let (Ok(Some(by_iso)), Ok(Some(by_pdfium)), Some(dict)) =
        (&iso, &pdfium, held.and_then(|held| held.object.as_dict()))
    {
        let texts = |info: &Info| {
            [
                info.title.is_some(),
                info.author.is_some(),
                info.subject.is_some(),
                info.keywords.is_some(),
                info.creator.is_some(),
                info.producer.is_some(),
                info.created.is_some(),
                info.modified.is_some(),
            ]
        };
        let keys = [
            "Title",
            "Author",
            "Subject",
            "Keywords",
            "Creator",
            "Producer",
            "CreationDate",
            "ModDate",
        ];
        let (iso, pdfium) = (texts(by_iso), texts(by_pdfium));
        for (i, key) in keys.iter().enumerate() {
            let written = dict.get(key.as_bytes()).map(Object::value);
            if matches!(written, Some(Value::String(Str::Bytes(_), _))) {
                assert!(iso[i] && pdfium[i], "{key}");
            }
        }
    }
    [iso, pdfium]
}

/// What a file's catalog comes to: its trees, and its page tree by each rules.
#[derive(Debug, Clone, PartialEq)]
pub struct Over<'o> {
    /// Each tree's walk.
    pub trees: Vec<Walked<'o>>,
    /// Its pages, by ISO's rules and by PDFium's.
    pub pages: Option<[Paged<'o>; 2]>,
    /// Its metadata stream, or why it isn't known.
    pub metadata: Option<Result<Option<ObjectId>, Why>>,
    /// Its trailer's `/Info` read, by ISO's rules and by PDFium's, where it
    /// has one.
    pub info: Option<[Informed; 2]>,
}

/// The promises of the writes into a store, each made into an overlay of
/// `objects` ([`Overlay::searching`]) and given the number `trailer`'s
/// `/Root` names, whatever's there: an embedded file
/// ([`files::NewEmbeddedFile::apply`], with a relationship, under the
/// default bounds and under two units of work), two pages
/// ([`pages::append`](crate::pages::append)), claims ([`xmp::claim`]),
/// metadata ([`xmp::set_metadata`]), an outline
/// ([`outlines::set`](crate::outlines::set)), page labels
/// ([`labels::set`](crate::labels::set)) and the catalog's view
/// ([`viewer::set`]):
///
/// - one that fails has put nothing, as each reads all it reads before its
///   first put;
/// - one that writes puts nothing at a number the file holds but the
///   catalog, or for pages the root its `/Pages` names, so a dictionary or
///   an array other objects name is never changed: the embedded file's
///   tree, in the catalog's `/Names`, and its `/AF`, are the catalog's own,
///   the file listed in each;
/// - the pages appended are the root's last kids, in the order given, each
///   its `/Parent` the root;
/// - and the embedded file's walk of the tree gives back the budget it was
///   given, its bounds as they were, however it ends.
///
/// The names of those that wrote.
pub fn writes<'o, R: Resolve<'o> + Copy>(objects: R, trailer: &'o Dict) -> Vec<&'static str> {
    use pdf_objects::limits::Bounds;
    use pdf_objects::store::{ObjectStore, Overlay};

    use crate::files::{AfRelationship, NewEmbeddedFile};
    use crate::labels::{self, LabelRange};
    use crate::outlines::{self, OutlineNode};
    use crate::viewer::CatalogView;

    type Write = fn(&mut dyn ObjectStore, ObjectId) -> Result<(), crate::Error>;

    let Some(catalog) = trailer.get(b"Root").and_then(Object::as_reference) else {
        return Vec::new();
    };
    let held = |id: &ObjectId| !matches!(objects.resolve(*id), Ok(None));
    let mut wrote = Vec::new();
    for (name, bounds) in [
        ("embedded file", Bounds::DEFAULT),
        ("embedded file, two units", Bounds::DEFAULT.with_work(2)),
    ] {
        let spec = NewEmbeddedFile::new("a.txt", 0).with_relationship(AfRelationship::Data);
        let mut budget = bounds.budget();
        let mut store = Overlay::searching(objects);
        let written = spec.apply(&mut store, catalog, b"a".to_vec(), &mut budget);
        let given = (budget.work_limit(), budget.memory_limit());
        assert_eq!(
            given,
            (bounds.work, bounds.memory),
            "{name}: the budget given back"
        );
        let Ok(filespec) = written else {
            assert!(
                store.puts().is_empty(),
                "{name}: one that fails puts nothing"
            );
            continue;
        };
        wrote.push(name);
        let puts = store.puts();
        let files: Vec<&ObjectId> = puts.keys().filter(|id| held(id)).collect();
        assert_eq!(
            files,
            [&catalog],
            "{name}: nothing of the file's but the catalog"
        );
        let Some(written) = puts.get(&catalog).and_then(Object::as_dict) else {
            panic!("{name}: the catalog is put a dictionary");
        };
        let listed = (written.get(b"Names").and_then(Object::as_dict))
            .and_then(|names| names.get(b"EmbeddedFiles")?.as_dict())
            .and_then(|tree| tree.get(b"Names")?.as_array());
        let Some(listed) = listed else {
            panic!("{name}: the tree is the catalog's own");
        };
        let named = Object::from(filespec);
        assert!(
            listed.chunks(2).any(|entry| entry.get(1) == Some(&named)),
            "{name}: the file is listed"
        );
        let af = written.get(b"AF").and_then(Object::as_array);
        assert_eq!(af.and_then(<[Object]>::last), Some(&named), "{name}: /AF");
    }
    let writes: [(&str, Write); 6] = [
        ("append", |store, catalog| {
            let page = || dict! { "Type" => Object::name("Page") };
            let pages = vec![(store.reserve(), page()), (store.reserve(), page())];
            crate::pages::append(store, catalog, pages)
        }),
        ("claim", |store, catalog| {
            let claims = Claims {
                pdfua_part: Some("1".into()),
                ..Claims::default()
            };
            xmp::claim(store, catalog, &claims).map(|_| ())
        }),
        ("metadata", |store, catalog| {
            xmp::set_metadata(store, catalog, &xmp::Metadata::default()).map(|_| ())
        }),
        ("outlines", |store, catalog| {
            let items = [OutlineNode::new("One").with_children([OutlineNode::new("Two")])];
            outlines::set(store, catalog, &items).map(|_| ())
        }),
        ("labels", |store, catalog| {
            labels::set(store, catalog, &[LabelRange::new(0, None)])
        }),
        ("view", |store, catalog| {
            let view = CatalogView {
                lang: Some("en".into()),
                ..CatalogView::default()
            };
            viewer::set(store, catalog, &view)
        }),
    ];
    for (name, write) in writes {
        let mut store = Overlay::searching(objects);
        if write(&mut store, catalog).is_err() {
            assert!(
                store.puts().is_empty(),
                "{name}: one that fails puts nothing"
            );
            continue;
        }
        wrote.push(name);
        let puts = store.puts();
        let (files, made): (Vec<ObjectId>, Vec<ObjectId>) = puts.keys().partition(|id| held(id));
        if name != "append" {
            assert_eq!(
                files,
                [catalog],
                "{name}: nothing of the file's but the catalog"
            );
            continue;
        }
        let [root] = files[..] else {
            panic!("{name}: nothing of the file's but the root: {files:?}");
        };
        let kids = (puts.get(&root).and_then(Object::as_dict))
            .and_then(|node| node.get(b"Kids")?.as_array());
        let Some(kids) = kids else {
            panic!("{name}: the root's /Kids are its own");
        };
        let added: Vec<Object> = made.iter().map(|&page| Object::from(page)).collect();
        assert!(
            kids.ends_with(&added),
            "{name}: the pages are the last kids"
        );
        for page in &made {
            let parent =
                (puts.get(page).and_then(Object::as_dict)).and_then(|page| page.get(b"Parent"));
            assert_eq!(
                parent,
                Some(&Object::from(root)),
                "{name}: {page}'s /Parent"
            );
        }
    }
    wrote
}

/// Every tree the catalog `trailer` leads to holds, walked and held to its
/// promises ([`a_tree`]), its page tree ([`both_tables`]), and its `/Info`
/// ([`an_info`]): what each gave, for a caller to set beside the same file
/// through another resolver; and each write into a store, held to its
/// promises ([`writes`]).
pub fn over<'o, R: Resolve<'o> + Copy>(objects: R, trailer: &'o Dict) -> Over<'o> {
    writes(objects, trailer);
    let info = trailer.get(b"Info").map(|info| an_info(objects, info));
    let Ok(Some(catalog)) = catalog(objects, trailer) else {
        return Over {
            trees: Vec::new(),
            pages: None,
            metadata: None,
            info,
        };
    };
    let roots = roots(objects, catalog);
    let trees = (roots.into_iter().take(ROOTS))
        .map(|(kind, root)| a_tree(objects, root, kind))
        .collect();
    let pages_pair = both_tables(objects, catalog);
    for (idx, rules) in [Rules::Iso, Rules::Pdfium].into_iter().enumerate() {
        let mut kept = Kept::default();
        let oa = action::open_action(objects, catalog, rules, &mut Budget::default(), &mut kept);
        assert_eq!(
            action::open_action(objects, catalog, rules, &mut Budget::default(), &mut ()),
            oa
        );
        assert_eq!(
            action::open_action(
                objects,
                catalog,
                rules,
                &mut Budget::default(),
                &mut Unwanted
            ),
            oa
        );
        let aa = action::read_additional(
            objects,
            catalog,
            None,
            rules,
            &mut Budget::default(),
            &mut kept,
        );
        assert_eq!(
            action::read_additional(
                objects,
                catalog,
                None,
                rules,
                &mut Budget::default(),
                &mut ()
            ),
            aa
        );
        if let Ok(table) = &pages_pair[idx] {
            let dt = lim::dest_table(
                objects,
                Some(catalog),
                table,
                rules,
                &Lim::DEFAULT,
                &mut kept,
            );
            assert_eq!(
                lim::dest_table(objects, Some(catalog), table, rules, &Lim::DEFAULT, &mut ()),
                dt
            );
            assert_eq!(
                lim::dest_table(
                    objects,
                    Some(catalog),
                    table,
                    rules,
                    &Lim::DEFAULT,
                    &mut Unwanted
                ),
                dt
            );
            if let (Ok(dt), Ok(Some(action::OpenAction::Actions(acts)))) = (&dt, &oa) {
                for act in acts {
                    if let Action::GoTo { dest: Some(d) } = act {
                        let _ = dt.resolve(d, rules, &mut ());
                    }
                }
            }
        }
        let mut okept = Kept::default();
        let ol = lim::read_outlines(objects, catalog, rules, &Lim::DEFAULT, &mut okept);
        assert_eq!(
            lim::read_outlines(objects, catalog, rules, &Lim::DEFAULT, &mut ()),
            ol
        );
        assert_eq!(
            lim::read_outlines(objects, catalog, rules, &Lim::DEFAULT, &mut Unwanted),
            ol
        );
        let mut small_ol = Lim::DEFAULT;
        small_ol.outline_depth = 2;
        small_ol.outline_items = 4;
        let _ = lim::read_outlines(objects, catalog, rules, &small_ol, &mut Kept::default());

        let mut lkept = Kept::default();
        let lb = lim::read_labels(objects, catalog, rules, &Lim::DEFAULT, &mut lkept);
        assert_eq!(
            lim::read_labels(objects, catalog, rules, &Lim::DEFAULT, &mut ()),
            lb
        );
        assert_eq!(
            lim::read_labels(objects, catalog, rules, &Lim::DEFAULT, &mut Unwanted),
            lb
        );
        if let Ok(Some(lbls)) = &lb {
            for idx in [0usize, 1, 2, 27, 500] {
                let _ = lbls.format(idx);
            }
        }

        let mut fkept = Kept::default();
        let ef = lim::embedded_files(objects, catalog, rules, &Lim::DEFAULT, &mut fkept);
        assert_eq!(
            lim::embedded_files(objects, catalog, rules, &Lim::DEFAULT, &mut ()),
            ef
        );
        assert_eq!(
            lim::embedded_files(objects, catalog, rules, &Lim::DEFAULT, &mut Unwanted),
            ef
        );
        let mut afkept = Kept::default();
        let af = files::associated_files(
            objects,
            catalog,
            None,
            rules,
            &mut Budget::default(),
            &mut afkept,
        );
        assert_eq!(
            files::associated_files(
                objects,
                catalog,
                None,
                rules,
                &mut Budget::default(),
                &mut ()
            ),
            af
        );
        assert_eq!(
            files::associated_files(
                objects,
                catalog,
                None,
                rules,
                &mut Budget::default(),
                &mut Unwanted
            ),
            af
        );

        let mut ockept = Kept::default();
        let ocp = ocg::read(objects, catalog, rules, &mut Budget::default(), &mut ockept);
        assert_eq!(
            ocg::read(objects, catalog, rules, &mut Budget::default(), &mut ()),
            ocp
        );
        assert_eq!(
            ocg::read(
                objects,
                catalog,
                rules,
                &mut Budget::default(),
                &mut Unwanted
            ),
            ocp
        );
        if let Ok(Some(props)) = &ocp {
            let state = props.default_state();
            for obj in &props.groups {
                let _ = state.is_ocg_on(obj.id);
            }
        }

        let mut vkept = Kept::default();
        let vw = viewer::read(objects, catalog, rules, &mut vkept);
        assert_eq!(viewer::read(objects, catalog, rules, &mut ()), vw);
        assert_eq!(viewer::read(objects, catalog, rules, &mut Unwanted), vw);
        if let Ok(view) = &vw {
            let mut round = Dict::new();
            viewer::apply_catalog(&mut round, view);
            if view.lang.as_deref().is_none_or(|s| !s.contains('\u{1B}')) {
                let empty: BTreeMap<ObjectId, Object> = BTreeMap::new();
                let reread = viewer::read(&empty, &round, Rules::Iso, &mut ()).unwrap();
                assert_eq!(&reread, view);
            }
        }
    }
    Over {
        trees,
        pages: Some(pages_pair),
        metadata: Some(metadata_stream(objects, catalog).map_err(|unreadable| unreadable.why)),
        info,
    }
}

/// How many scripts of a file have their text read, as each is a decode.
const SCRIPTS: usize = 64;

/// What [`scripts`] read: by each rules the document's scripts, each its
/// name, its object and its text or the words of why not, or the words of why
/// they don't read; and the same of the scripts each of its triggers runs.
pub type Scripts = Vec<Result<Vec<Scripted>, String>>;

/// A script as [`scripts`] read it: its name, or its trigger's key, the
/// object it's in, and its text, none where it's gone without, or the words of
/// why it isn't read.
pub type Scripted = (Vec<u8>, Option<ObjectId>, Result<Option<String>, String>);

/// The scripts of the catalog `trailer` leads to, by each rules: its document's
/// ([`script::document`]), and those of its own `/A` and `/AA` and of its
/// `/AcroForm`'s first fields ([`script::triggered`]), the same whatever hears
/// their faults, in number the JavaScript actions
/// [`action::read_chain`] and [`action::read_additional`] say have one; each
/// one's text ([`Script::text`]) within `bounds`, its length charged and no
/// more; and under a budget of less work, the error, or the same scripts.
pub fn scripts<'o, R: Resolve<'o> + Streams + Copy>(
    objects: R,
    trailer: &'o Dict,
    bounds: &Bounds,
) -> Scripts {
    let Ok(Some(catalog)) = catalog(objects, trailer) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for rules in [Rules::Iso, Rules::Pdfium] {
        let mut kept = Kept::default();
        let mut budget = bounds.budget();
        let found = script::document(objects, catalog, rules, &mut budget, &mut kept);
        for wants in [true, false] {
            let mut budget = bounds.budget();
            let again = match wants {
                true => script::document(objects, catalog, rules, &mut budget, &mut ()),
                false => script::document(objects, catalog, rules, &mut budget, &mut Unwanted),
            };
            assert_eq!(again, found);
        }
        for work in [0, 1, 3] {
            let mut budget = bounds.with_work(work).budget();
            let less = script::document(objects, catalog, rules, &mut budget, &mut ());
            assert!(
                less == found
                    || matches!(
                        less,
                        Err(script::Error::Budget(_) | script::Error::Unreadable(_))
                    ),
                "a list cut short is never given for the whole"
            );
        }
        out.push(match found {
            Ok(found) => Ok((found.iter().take(SCRIPTS))
                .map(|own| {
                    let text = a_text(objects, own.script, rules, bounds);
                    (own.name.to_vec(), own.script.id(), text)
                })
                .collect()),
            Err(error) => Err(chain(&error).to_string()),
        });

        let form = access::dict_for_with(objects, catalog, None, b"AcroForm", rules, &mut ());
        let fields = form.ok().flatten().and_then(|(form, within)| {
            access::array_for_with(objects, form, within, b"Fields", rules, &mut ()).ok()?
        });
        let fields = fields.map(|(fields, ..)| fields);
        let fields = (fields.into_iter().flatten().take(ROOTS))
            .filter_map(|field| access::follow_non_null(objects, field).ok()?)
            .filter_map(|field| Some((field.object.as_dict()?, field.owner)));
        for (holder, within) in [(catalog, None)].into_iter().chain(fields) {
            out.extend(TRIGGERS.map(|trigger| {
                let mut kept = Kept::default();
                let run = script::triggered(
                    objects,
                    holder,
                    within,
                    trigger,
                    rules,
                    &mut bounds.budget(),
                    &mut kept,
                );
                let again = script::triggered(
                    objects,
                    holder,
                    within,
                    trigger,
                    rules,
                    &mut bounds.budget(),
                    &mut (),
                );
                assert_eq!(again, run);
                let again = script::triggered(
                    objects,
                    holder,
                    within,
                    trigger,
                    rules,
                    &mut bounds.budget(),
                    &mut Unwanted,
                );
                assert_eq!(again, run);
                let actions = match trigger {
                    Trigger::Activate => (holder.get(b"A"))
                        .map(|a| {
                            action::read_chain(
                                objects,
                                a,
                                within,
                                rules,
                                &mut bounds.budget(),
                                &mut (),
                            )
                        })
                        .transpose(),
                    _ => action::read_additional(
                        objects,
                        holder,
                        within,
                        rules,
                        &mut bounds.budget(),
                        &mut (),
                    )
                    .map(|aa| aa.map(|aa| aa.calculate)),
                };
                if let (Ok(run), Ok(actions)) = (&run, actions) {
                    let scripts =
                        |action: &Action| matches!(action, Action::JavaScript { has_script: true });
                    let said = actions.iter().flatten().filter(|a| scripts(a)).count();
                    assert_eq!(run.len(), said, "{trigger:?}");
                }
                run.map_err(|error| chain(&error).to_string()).map(|run| {
                    let key = trigger.key().as_bytes();
                    (run.into_iter().take(SCRIPTS))
                        .map(|script| {
                            let text = a_text(objects, script, rules, bounds);
                            (key.to_vec(), script.id(), text)
                        })
                        .collect()
                })
            }));
        }
    }
    out
}

/// Whose a script is, its name or its trigger's key, and the object it's in.
pub type Placed<'a> = (&'a [u8], Option<ObjectId>);

/// Where `scripts` are, and whose, without their text: what a reading and the
/// document it makes both give, as a document alone holds no stream's data.
#[must_use]
pub fn places(scripts: &Scripts) -> Vec<Result<Vec<Placed<'_>>, &str>> {
    (scripts.iter())
        .map(|read| match read {
            Ok(read) => Ok(read
                .iter()
                .map(|(name, id, _)| (name.as_slice(), *id))
                .collect()),
            Err(words) => Err(words.as_str()),
        })
        .collect()
}

/// The triggers [`scripts`] asks each holder of: its own action, and one of its
/// additional actions, a field's calculation.
const TRIGGERS: [Trigger; 2] = [Trigger::Activate, Trigger::Calculate];

/// The text of `script`, within `bounds`: the same whatever hears its fault,
/// told where and only where it's gone without; its length charged and no more.
fn a_text<R: Streams + Copy>(
    objects: R,
    script: Script<'_>,
    rules: Rules,
    bounds: &Bounds,
) -> Result<Option<String>, String> {
    let mut kept = Kept::default();
    let mut budget = bounds.budget();
    let text = script.text(objects, rules, &mut budget, &mut kept);
    let length = text.iter().flatten().map(String::len).sum::<usize>();
    assert_eq!(budget.memory_used(), length);
    // Each byte of a script's gives at most three of text.
    assert!(length <= bounds.stream_bytes.saturating_mul(3));
    assert_eq!(kept.0.len(), usize::from(text == Ok(None)));
    let again = script.text(objects, rules, &mut bounds.budget(), &mut Unwanted);
    assert_eq!(again, text);
    text.map_err(|error| chain(&error).to_string())
}

/// `data` as a series of values, the `n`th of them object `n`, read by
/// pdf-objects' parser; a value that doesn't read is passed a byte at a time.
fn values(data: &[u8]) -> BTreeMap<ObjectId, Object> {
    let mut objects = BTreeMap::new();
    let (mut at, mut failed) = (0, 0);
    let mut next = 1;
    while at < data.len() && objects.len() < OBJECTS && failed < STARTS {
        let mut parser = Parser::at(data, at);
        match parser.value(&mut ()) {
            Ok(value) => {
                objects.insert(ObjectId::new(next, 0), value);
                next += 1;
                at = parser.offset();
            }
            Err(_) => {
                failed += 1;
                at += 1;
            }
        }
    }
    objects
}

/// The fuzz target's body for the walks: `data` as objects ([`values`]), the
/// first of them the trailer, over which [`over`] walks what its catalog
/// holds and reads its `/Info`; and the first of them, whatever they are, each
/// walked as a root of each kind of tree ([`a_tree`]), read as a document
/// information dictionary ([`an_info`]), and each dictionary as a catalog
/// ([`both_tables`]); and its first bytes as a page tree written
/// ([`tree_written`]).
pub fn walks(data: &[u8]) {
    let objects = values(data);
    let resolve = &objects;
    if let Some(trailer) = objects.get(&ObjectId::new(1, 0)).and_then(Object::as_dict) {
        over(resolve, trailer);
        // Any stream's data is the input's first bytes.
        let streams = |_: ObjectId, _: usize| Ok(data[..data.len().min(64)].to_vec());
        let bounds = Bounds::DEFAULT.with_stream_bytes(32);
        scripts(WithStreams::new(resolve, streams), trailer, &bounds);
    }
    for root in objects.values().take(ROOTS) {
        a_tree(resolve, root, Kind::Names);
        a_tree(resolve, root, Kind::Numbers);
        let _ = an_info(resolve, root);
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut kept = Kept::default();
            let d = dest::read(resolve, root, None, true, rules, &mut kept);
            assert_eq!(dest::read(resolve, root, None, true, rules, &mut ()), d);
            assert_eq!(
                dest::read(resolve, root, None, true, rules, &mut Unwanted),
                d
            );
            let mut akept = Kept::default();
            let ch = lim::read_chain(resolve, root, None, rules, &Lim::DEFAULT, &mut akept);
            assert_eq!(
                lim::read_chain(resolve, root, None, rules, &Lim::DEFAULT, &mut ()),
                ch
            );
            assert_eq!(
                lim::read_chain(resolve, root, None, rules, &Lim::DEFAULT, &mut Unwanted),
                ch
            );
            let mut fkept = Kept::default();
            let sp = files::read_spec(resolve, root, None, rules, &mut fkept);
            assert_eq!(files::read_spec(resolve, root, None, rules, &mut ()), sp);
            assert_eq!(
                files::read_spec(resolve, root, None, rules, &mut Unwanted),
                sp
            );
        }
        if let Some(catalog) = root.as_dict() {
            let _ = both_tables(resolve, catalog);
        }
    }
    tree_written(data);
}

/// `data`'s first bytes as a page tree to write ([`pages::write`](crate::pages::write)):
/// as many pages as its first byte says, numbered from its fourth, under
/// nodes of as many kids as its second, 255 for one node over them all;
/// its third byte's bits choosing what's refused, a page given again or of
/// number 0, caps of its fifth and sixth bytes, or an id for its seventh's
/// node that's 0, a page's or the node's before it. Refused for the first of
/// what it's refused for, in the order its doc gives, no id asked for but
/// the one refused; or written, every page at one depth, no node of more than
/// the fanout, read back by both rules under the same caps with no fault,
/// every page once and in order, each its `/Parent` chain up to the root.
fn tree_written(data: &[u8]) {
    use crate::lim::write;
    use crate::pages::{WriteError, Written};

    let byte = |at: usize| data.get(at).copied().unwrap_or(0);
    let fanout = match byte(1) {
        u8::MAX => usize::MAX,
        fanout => usize::from(fanout),
    };
    let how = byte(2);
    let first = u32::from(byte(3));
    let mut pages: Vec<ObjectId> = (first..first + u32::from(byte(0)))
        .map(|n| ObjectId::new(n, 0))
        .collect();
    let at = usize::from(byte(4)) % pages.len().max(1);
    if how & 1 != 0 && pages.len() > 1 {
        let last = pages.len() - 1;
        pages[last] = ObjectId::new(pages[at.min(last - 1)].number, u16::from(byte(4)));
    }
    if how & 2 != 0 && !pages.is_empty() {
        pages[at] = ObjectId::new(0, 0);
    }
    let mut limits = Lim::DEFAULT;
    if how & 4 != 0 {
        limits.pages = usize::from(byte(5));
    }
    if how & 8 != 0 {
        limits.page_depth = usize::from(byte(5) % 8);
    }
    // Past every page's number, which is under 512.
    let node_ids = |k: usize| ObjectId::new(1000 + k as u32, 0);
    let bad = usize::from(byte(6));
    let answer = match how >> 4 & 3 {
        1 => Some(ObjectId::new(0, u16::from(byte(4)))),
        2 => pages.get(at).filter(|page| page.number != 0).copied(),
        3 => bad.checked_sub(1).map(node_ids),
        _ => None,
    };
    let mut asked = 0;
    let ids = || {
        asked += 1;
        match answer {
            Some(answer) if asked - 1 == bad => answer,
            _ => node_ids(asked - 1),
        }
    };
    let written = write(&pages, fanout, &limits, ids);

    // What's refused before an id is asked for, in the order the doc gives.
    let refused_first = |error: WriteError| assert_eq!((&written, asked), (&Err(error), 0));
    if pages.is_empty() {
        return refused_first(WriteError::NoPages);
    }
    if fanout < 2 {
        return refused_first(WriteError::Fanout { fanout });
    }
    if pages.len() > limits.pages {
        return refused_first(WriteError::TooManyPages { cap: limits.pages });
    }
    let reaches = |h: u32| {
        fanout
            .checked_pow(h)
            .is_none_or(|reach| reach >= pages.len())
    };
    let height = (1..).find(|&h| reaches(h)).expect("a height") as usize;
    if height > limits.page_depth {
        let cap = limits.page_depth;
        return refused_first(WriteError::TooDeep { cap });
    }
    let mut numbers = std::collections::HashSet::new();
    let page_fault = pages.iter().find_map(|&page| match page.number {
        0 => Some(WriteError::Zero),
        n if !numbers.insert(n) => Some(WriteError::Repeated { id: page }),
        _ => None,
    });
    if let Some(error) = page_fault {
        return refused_first(error);
    }
    // Then the nodes under the root, counted under a cap that takes them.
    let mut roomy = limits;
    roomy.pages = usize::MAX;
    let mut next = 1000;
    let counted = write(&pages, fanout, &roomy, || {
        next += 1;
        ObjectId::new(next - 1, 0)
    });
    let nodes = counted
        .expect("written under a cap that takes it")
        .nodes
        .len();
    if nodes - 1 > limits.pages {
        assert_eq!(fanout, 2, "only nodes of 2 are more than their pages");
        return refused_first(WriteError::TooManyPages { cap: limits.pages });
    }
    // Then each id as it's given.
    if let Some(answer) = answer.filter(|_| bad < nodes) {
        let error = match answer.number {
            0 => WriteError::Zero,
            _ => WriteError::Taken { id: answer },
        };
        assert_eq!((written, asked), (Err(error), bad + 1));
        return;
    }
    let written: Written = written.expect("nothing to refuse");
    assert_eq!(asked, nodes);
    tree_read_back(&written, &pages, fanout, height, &limits);
}

/// A page tree [`tree_written`] wrote over `pages`, `height` levels of nodes
/// of at most `fanout` kids each, held to its shape and read back by both
/// rules under `limits`.
fn tree_read_back(
    written: &crate::pages::Written,
    listed: &[ObjectId],
    fanout: usize,
    height: usize,
    limits: &Lim,
) {
    let mut objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let mut up = BTreeMap::new();
    for (id, node) in &written.nodes {
        assert!(node.has_type(b"Pages"));
        let kids = node
            .get(b"Kids")
            .and_then(Object::as_array)
            .expect("its kids");
        assert!(!kids.is_empty() && kids.len() <= fanout, "{}", kids.len());
        for kid in kids {
            up.insert(kid.as_reference().expect("a kid by reference"), *id);
        }
        assert!(objects.insert(*id, Object::from(node.clone())).is_none());
    }
    assert_eq!(up.get(&written.root), None, "the root under none");
    assert_eq!(written.nodes[0].1.get(b"Parent"), None);
    for (id, node) in &written.nodes[1..] {
        let parent = node.get(b"Parent").and_then(Object::as_reference);
        assert_eq!(parent.as_ref(), up.get(id), "a node's /Parent its lister");
    }
    let mut chains = Vec::with_capacity(listed.len());
    for (&page, &parent) in listed.iter().zip(&written.parents) {
        assert_eq!(up.get(&page), Some(&parent), "a page's /Parent its lister");
        // At most one more than the nodes are many, so a loop of them ends.
        let chain: Vec<ObjectId> =
            std::iter::successors(Some(parent), |node| up.get(node).copied())
                .take(written.nodes.len() + 1)
                .collect();
        assert_eq!(chain.len(), height, "every page at one depth");
        chains.push(chain);
        let media = vec![
            Object::from(0),
            Object::from(0),
            Object::from(page.number),
            Object::from(200),
        ];
        let dict =
            dict! { "Type" => Object::name("Page"), "Parent" => parent, "MediaBox" => media };
        assert!(objects.insert(page, Object::from(dict)).is_none());
    }
    let resolve = &objects;
    let catalog = dict! { "Pages" => written.root };
    for rules in [Rules::Iso, Rules::Pdfium] {
        let mut kept = Kept::default();
        let table = pages(resolve, &catalog, rules, limits, &mut kept);
        assert_eq!(table, pages(resolve, &catalog, rules, limits, &mut ()));
        let table = table.unwrap_or_else(|error| panic!("{rules:?}: {error}"));
        assert_eq!(kept.0, [], "{rules:?}");
        assert_eq!(table.counted(), listed.len());
        assert_eq!(table.len(), listed.len());
        for ((page, &id), chain) in table.iter().zip(listed).zip(&chains) {
            assert_eq!((page.id, page.repeat), (Some(id), 0));
            assert!(page.parents().eq(chain.iter().copied()));
        }
    }
}

/// The fuzz target's body for dates: `data` as text read as a date, which
/// written reads back as the same fields and the same text, with no quirk
/// but a day its month hasn't; and, with the clock, its first bytes as a
/// count of seconds, which reads back as the same date.
pub fn dates(data: &[u8]) {
    let text = String::from_utf8_lossy(data);
    if let Ok(date) = Date::read(&text) {
        let written = date.write();
        let back = Date::read(&written).expect("a date written reads");
        assert_eq!(back.write(), written, "{text}");
        let fields = |date: &Date| {
            (
                date.year(),
                [
                    date.month(),
                    date.day(),
                    date.hour(),
                    date.minute(),
                    date.second(),
                ],
                date.offset(),
            )
        };
        assert_eq!(fields(&back), fields(&date), "{text}");
        let impossible = date.quirks().contains(&Quirk::ImpossibleDay);
        let said: &[Quirk] = if impossible {
            &[Quirk::ImpossibleDay]
        } else {
            &[]
        };
        assert_eq!(back.quirks(), said, "{text}");
    }
    #[cfg(feature = "clock")]
    if let Some(first) = data.first_chunk::<8>()
        && let Some(date) = Date::from_unix(i64::from_le_bytes(*first))
    {
        let written = date.write();
        assert_eq!(Date::read(&written), Ok(date), "{written}");
    }
}

/// Each value of `claims`.
fn claim_values(claims: &Claims) -> [&Option<String>; 6] {
    [
        &claims.pdfa_part,
        &claims.pdfa_conformance,
        &claims.pdfa_rev,
        &claims.pdfua_part,
        &claims.pdfua_rev,
        &claims.pdfvt_version,
    ]
}

/// `data` as an XMP packet:
///
/// - read the same whatever the sink;
/// - an error names a place in the packet and holds what was read;
/// - each value trimmed of ASCII's white space;
/// - [`conformance`](Claims::conformance) what the values say, where it reads;
/// - under smaller caps, each value it reads is what it reads under the
///   default ones, as it reads the same up to where it stops;
/// - read the same, what's told and where among it, with each empty element
///   given as a start tag and an end tag, as the two forms are read alike;
/// - a mixed value told at an element's bytes;
/// - its text, as a claim's beside an element, never taken, told as mixed
///   where it's more than white space;
/// - read as a file's packet, through a resolver and its streams' data
///   ([`xmp::read_from`]), what it reads given its bytes, the same told;
///   past a cap it's asked for under, nothing read, whatever gave it;
/// - and what it claims, and claims made of its text, written
///   ([`xmp::write`]): refused where a value wouldn't read back as it is,
///   for that, the first such; else read back as they are, nothing told.
pub fn xmp(data: &[u8]) {
    const PACKET: ObjectId = ObjectId::new(9, 0);

    struct Told(usize);
    impl Sink<Fault> for Told {
        fn fault(&mut self, place: Place, _: Fault) {
            assert_eq!(place.object, Some(PACKET));
            assert_eq!(place.at(), None, "a place in the packet, not the file");
            let at = place.decoded().expect("a place in the packet");
            assert_eq!(at.stream(), Some(PACKET));
            assert!(at.start() <= at.end());
            self.0 = self.0.max(at.end());
        }
    }

    let limits = Lim::DEFAULT;
    let mut told = Told(0);
    let read = lim::read_xmp(data, Some(PACKET), &limits, &mut told);
    assert_eq!(lim::read_xmp(data, None, &limits, &mut ()), read);
    assert!(told.0 <= data.len());
    let (mut heard, mut expanded) = (Heard::default(), Heard::default());
    let read_again = lim::read_xmp(data, Some(PACKET), &limits, &mut heard);
    let (caps, bytes) = (limits.caps(), limits.xmp_bytes);
    let open_close = xmp::read_as(data, Some(PACKET), &caps, bytes, &mut expanded, true);
    assert_eq!(
        open_close, read_again,
        "an empty element read as open and closed"
    );
    assert_eq!(
        expanded.0, heard.0,
        "the same told, an empty element open and closed"
    );
    let mixed_at = (heard.0.iter()).filter(|(_, fault)| *fault == Fault::XmpMixed);
    for (place, _) in mixed_at {
        let at = place.decoded().expect("a place in the packet");
        let bytes = &data[at.range()];
        assert!(bytes.starts_with(b"<") && bytes.ends_with(b">"), "{at:?}");
    }
    mixed(data);
    from_streams(data, &read_again, &heard.0);
    let claims = match &read {
        Ok(claims) => claims,
        Err(error) => {
            assert!(error.at <= data.len(), "{error}");
            assert!(error.to_string().contains(&format!("{}", error.at)));
            one_line(&pdf_objects::chain(error).to_string());
            &error.read
        }
    };
    for value in claim_values(claims).into_iter().flatten() {
        assert_eq!(value.trim_ascii(), value);
    }
    written(claims);
    written(&claims_of_text(data));
    let said = claims.conformance();
    if let Err(refused) = &said {
        one_line(&refused.to_string());
    }
    if let Ok(said) = said {
        assert_eq!(said.pdfa.is_some(), claims.pdfa_part.is_some());
        assert_eq!(said.pdfua.is_some(), claims.pdfua_part.is_some());
        if let Some(pdfa) = said.pdfa {
            assert!(pdfa.to_string().starts_with("PDF/A-"));
            assert!(pdfa.level.is_none_or(|level| level.is_ascii_uppercase()));
        }
        if let Some(pdfua) = said.pdfua {
            assert!(pdfua.to_string().starts_with("PDF/UA-"));
        }
    }
    let mut small = limits;
    (small.xmp_bytes, small.xmp_depth, small.xmp_bindings) = (data.len() / 2, 4, 2);
    let mut smaller = [limits; 4];
    smaller[0].xmp_bytes = small.xmp_bytes;
    smaller[1].xmp_depth = small.xmp_depth;
    smaller[2].xmp_bindings = small.xmp_bindings;
    smaller[3] = small;
    for limits in smaller {
        let under = lim::read_xmp(data, None, &limits, &mut ());
        let under = under.unwrap_or_else(|error| error.read);
        for (under, all) in claim_values(&under).into_iter().zip(claim_values(claims)) {
            assert!(under.is_none() || under == all, "{under:?} {all:?}");
        }
    }

    let mut meta_heard = Heard::default();
    let meta_res = lim::read_metadata(data, Some(PACKET), &limits, &mut meta_heard);
    if let Err(error) = &meta_res {
        one_line(&pdf_objects::chain(error).to_string());
    }
    assert_eq!(lim::read_metadata(data, None, &limits, &mut ()), meta_res);
    assert_eq!(
        lim::read_metadata(data, None, &limits, &mut Unwanted),
        meta_res
    );
    if let (Ok(c), Ok(m)) = (&read, &meta_res) {
        assert_eq!(&m.claims, c);
        if let Ok(serialized) = xmp::write_metadata(m) {
            let back = lim::read_metadata(serialized.as_bytes(), None, &limits, &mut ()).unwrap();
            assert_eq!(&back, m);
        }
    }
}

/// `data` as the data of a file's metadata stream, 9 0, read through a
/// resolver and a function as one ([`WithStreams`]): what [`xmp::read`]
/// gave, `read`, and told, `heard`, of it as that stream's; under a cap of
/// its length, the same; under one it's past, nothing read and nothing
/// told, by a function that keeps to the cap and by one that gives it all;
/// the function's own failure said as it says it; and none where the
/// catalog's `/Metadata` leads to no stream, nothing asked of the function.
fn from_streams(data: &[u8], read: &Result<Claims, xmp::Error>, heard: &[(Place, Fault)]) {
    const PACKET: ObjectId = ObjectId::new(9, 0);
    let stream = Object::stream(dict! {
        "Type" => Object::name("Metadata"),
        "Subtype" => Object::name("XML"),
    });
    let objects = resolve_fn(|id: ObjectId| (id == PACKET).then_some(&stream));
    let catalogs = [
        dict! { "Metadata" => Object::reference(9) },
        dict! { "Metadata" => Object::reference(8) },
        dict! {},
    ];
    let all = |_: ObjectId, _: usize| Ok(data.to_vec());
    let within = |id: ObjectId, limit: usize| match data.len() > limit {
        true => Err(Unreadable::new(id, Why::Limit, "past the limit")),
        false => Ok(data.to_vec()),
    };
    let through =
        |given: &dyn Fn(ObjectId, usize) -> Result<Vec<u8>, Unreadable>, catalog, limits: &Lim| {
            let with = WithStreams::new(objects, |id: ObjectId, limit: usize| {
                assert_eq!(id, PACKET, "only the stream it leads to is asked for");
                assert_eq!(limit, limits.xmp_bytes, "asked for under the cap");
                given(id, limit)
            });
            let mut told = Heard::default();
            let read = lim::read_xmp_from(with, catalog, limits, &mut told);
            assert_eq!(lim::read_xmp_from(with, catalog, limits, &mut ()), read);
            (read, told.0)
        };
    let mut at_cap = Lim::DEFAULT;
    at_cap.xmp_bytes = data.len();
    let too_long = xmp::Error {
        read: Claims::default(),
        at: 0,
        why: XmpWhy::TooLong,
    };
    for given in [&all as &dyn Fn(_, _) -> _, &within] {
        for limits in [Lim::DEFAULT, at_cap] {
            let (from, told) = through(given, &catalogs[0], &limits);
            assert_eq!(from, read.clone().map(Some));
            assert_eq!(told, heard);
        }
        if let Some(less) = data.len().checked_sub(1) {
            let mut past = Lim::DEFAULT;
            past.xmp_bytes = less;
            let (from, told) = through(given, &catalogs[0], &past);
            assert_eq!(from, Err(too_long.clone()));
            assert_eq!(told, []);
        }
        for catalog in &catalogs[1..] {
            let (from, told) = through(&|_, _| panic!("asked"), catalog, &Lim::DEFAULT);
            assert_eq!((from, told), (Ok(None), Vec::new()));
        }
    }
    let unread = Unreadable::new(PACKET, Why::Damaged, String::from_utf8_lossy(data));
    let (from, told) = through(&|_, _| Err(unread.clone()), &catalogs[0], &Lim::DEFAULT);
    let failed = from.expect_err("its data doesn't read");
    assert_eq!((failed.at, &failed.read), (0, &Claims::default()));
    assert_eq!(failed.why, XmpWhy::Unreadable(unread));
    assert_eq!(told, []);
}

/// Each claim's name, as [`xmp::write`] writes it, in [`claim_values`]'
/// order.
const CLAIMS: [&str; 6] = [
    "pdfaid:part",
    "pdfaid:conformance",
    "pdfaid:rev",
    "pdfuaid:part",
    "pdfuaid:rev",
    "pdfvtid:GTS_PDFVTVersion",
];

/// Whether XML 1.0 can hold `c`: its `Char` production.
fn xml_holds(c: char) -> bool {
    matches!(u32::from(c), 0x9 | 0xA | 0xD | 0x20..=0xD7FF | 0xE000..=0xFFFD | 0x1_0000..)
}

/// `claims` written: read back as they are, with nothing told; or refused
/// for the first value, in their order, that has ASCII's white space round
/// it or a character XML can't hold, at that character, the values before
/// it each written as they'd read back.
fn written(claims: &Claims) {
    let values = claim_values(claims);
    let spaced = |value: &str| value.trim_ascii() != value;
    let bad = |value: &str| value.char_indices().find(|&(_, c)| !xml_holds(c));
    let first = (values.iter().enumerate())
        .filter_map(|(at, value)| Some((at, value.as_deref()?)))
        .find(|&(_, value)| spaced(value) || bad(value).is_some());
    match (xmp::write(claims), first) {
        (Ok(packet), None) => {
            let mut kept = Kept::default();
            let back = lim::read_xmp(packet.as_bytes(), None, &Lim::DEFAULT, &mut kept);
            assert_eq!(back.as_ref(), Ok(claims), "{packet}");
            assert_eq!(kept.0, [], "{packet}");
        }
        (Err(WriteError::Spaced { claim }), Some((at, value))) => {
            assert_eq!(claim, CLAIMS[at]);
            assert!(spaced(value), "{value:?}");
        }
        (
            Err(WriteError::Character {
                claim,
                at,
                character,
            }),
            Some((which, value)),
        ) => {
            assert_eq!(claim, CLAIMS[which]);
            assert!(!spaced(value), "{value:?}");
            assert_eq!(bad(value), Some((at, character)), "{value:?}");
        }
        (written, first) => panic!("{claims:?}: {written:?}, where {first:?} is refused"),
    }
}

/// Claims made of `data` as text: its pieces between `|`s, each a claim's
/// value in turn, the first six, as they are, white space and all.
fn claims_of_text(data: &[u8]) -> Claims {
    let text = String::from_utf8_lossy(data);
    let mut pieces = text.split('|').map(str::to_string);
    let mut claims = Claims::default();
    for value in [
        &mut claims.pdfa_part,
        &mut claims.pdfa_conformance,
        &mut claims.pdfa_rev,
        &mut claims.pdfua_part,
        &mut claims.pdfua_rev,
        &mut claims.pdfvt_version,
    ] {
        *value = pieces.next();
    }
    claims
}

/// `data` as text, its `<` and `&` taken out, beside an element in a claim's
/// element, ahead of the claim's value: the value after it is the one that
/// counts, and the text is told as mixed once where it's more than white
/// space. Text in the element in it is no part of it.
fn mixed(data: &[u8]) {
    let text: String = (String::from_utf8_lossy(data).chars())
        .filter(|c| !matches!(c, '<' | '&'))
        .collect();
    let white = text.trim_ascii().is_empty();
    for inside in [
        format!("{text}<e/>"),
        format!("<e/>{text}"),
        format!("<e>{text}</e>{text}"),
        format!("<e>{text}</e>"),
    ] {
        let xml = format!(
            "<d xmlns:a=\"http://www.aiim.org/pdfa/ns/id/\">\
             <a:part>{inside}</a:part><a:part>9</a:part></d>"
        );
        let mut kept = Kept::default();
        let claims = lim::read_xmp(xml.as_bytes(), None, &Lim::DEFAULT, &mut kept);
        let claims = claims.expect("text and elements read");
        assert_eq!(claims.pdfa_part.as_deref(), Some("9"), "{xml}");
        let told: &[Fault] = match white || inside == format!("<e>{text}</e>") {
            true => &[],
            false => &[Fault::XmpMixed],
        };
        assert_eq!(kept.0, told, "{xml}");
    }
}

/// What the fuzzer begins from: objects as [`walks`] reads them, the first
/// the trailer, in each of a tree's shapes and a page tree's; dates; XMP
/// packets; a count of seconds; and page trees to write, each refusal's.
/// The seeds written for the target are each of these as a file too.
#[must_use]
pub fn fixtures() -> Vec<Vec<u8>> {
    let trees = [
        // A catalog with each tree a reader looks for.
        "<< /Root 2 0 R >> \
         << /Names 3 0 R /PageLabels 6 0 R /StructTreeRoot << /ParentTree 7 0 R /IDTree 8 0 R >> >> \
         << /Dests 4 0 R /JavaScript 5 0 R >> \
         << /Kids [9 0 R 10 0 R] >> \
         << /Names [(a) 11 0 R] >> \
         << /Nums [0 << /S /D >> 3 << /S /r /St 5 /P (Tab ) >>] >> \
         << /Kids [12 0 R] >> \
         << /Names [(id) 11 0 R] >> \
         << /Limits [(a) (b)] /Names [(a) 11 0 R (b) [11 0 R /Fit]] >> \
         << /Limits [(c) (d)] /Kids [13 0 R] >> \
         << /S /JavaScript /JS (app.alert\\(1\\)) >> \
         << /Limits [0 5] /Nums [0 [11 0 R] 5 11 0 R] >> \
         << /Limits [(c) (d)] /Names [(c) 1 (d) 2] >>",
        // A loop, a node listed twice, a chain, a key by reference.
        "<< /Root << /Names << /Dests 2 0 R >> >> >> \
         << /Names [3 0 R 0] /Kids [2 0 R 4 0 R 4 0 R 5 0 R] >> \
         (k) \
         << /Limits [(k) (k)] /Names 6 0 R >> \
         7 0 R \
         [(k) 1] \
         4 0 R",
        // What's wrong with a tree, a shape each.
        "<< /Root << /PageLabels 2 0 R /Names << /A 3 0 R /B 4 0 R /C 5 0 R /D 6 0 R >> >> >> \
         << /Limits [5 1] /Nums [5 0 1 0 (a) 0 null 0 1.5 0 3] /Kids [7 8 0 R null << >>] >> \
         << /Names (a) /Kids 5 >> \
         << /Kids [<< /Limits [(a) (a)] /Kids [<< /Names [(b) 0] >>] >>] >> \
         << /Names [(b) 0 (a) 0 (a) 0 (c)] >> \
         null \
         5",
        // A node's /Kids and entries by references to nothing and to null.
        "<< /Root << /Names << /A 2 0 R /B 3 0 R /C 4 0 R >> >> >> \
         << /Kids 9 0 R >> \
         << /Names [(a) 0] /Kids 5 0 R >> \
         << /Kids [6 0 R] >> \
         null \
         << /Limits [(a) (a)] /Names 5 0 R >>",
        // Past the depth a tree is read to, by a chain of its own.
        "<< /Root << /PageLabels 2 0 R >> >> << /Kids [3 0 R] >> << /Kids [4 0 R] >> \
         << /Kids [5 0 R] >> << /Limits [0 1] /Nums [0 0 1 1] >>",
        // A catalog's embedded files, a tree of two leaves under a root by
        // reference, and its `/AF` by reference, for an embedded file's write.
        "<< /Root 2 0 R >> \
         << /Type /Catalog /Names << /EmbeddedFiles 3 0 R >> /AF 6 0 R /Pages 7 0 R >> \
         << /Kids [4 0 R 5 0 R] >> \
         << /Limits [(a) (b)] /Names [(a) 8 0 R (b) 8 0 R] >> \
         << /Limits [(c) (d)] /Names [(c) 8 0 R (d) 8 0 R] >> \
         [8 0 R] \
         << /Type /Pages /Kids [] /Count 0 >> \
         << /Type /Filespec /F (a) >>",
        // The document's scripts, a name twice, one no action and one looped to
        // itself, and a field's and the catalog's own chains.
        "<< /Root 2 0 R >> \
         << /Names << /JavaScript 3 0 R >> /A 6 0 R /AA << /C 7 0 R >> /AcroForm << /Fields [8 0 R] >> >> \
         << /Kids [4 0 R 5 0 R 3 0 R] >> \
         << /Limits [(!ADBE::0100) (a)] /Names [(!ADBE::0100) 6 0 R (a) 6 0 R (a) 7 0 R] >> \
         << /Limits [(b) (d)] /Names [(b) (none) (c) << /S /JavaScript >> (d) << /S /JavaScript /JS 9 0 R >>] >> \
         << /S /JavaScript /JS (app.alert\\(1\\)) /Next [7 0 R 6 0 R] >> \
         << /S /JavaScript /JS <FEFF0061> /Next << /S /JavaScript /JS 5 /Next 10 0 R >> >> \
         << /FT /Tx /T (f) /A 7 0 R /AA << /C << /S /JavaScript /JS 9 0 R >> /K 6 0 R >> >> \
         <EFBBBF61> \
         << /S /URI /URI (u) /Next << /S /JavaScript /JS (past a script asked for in vain of more than its bytes) >> >>",
        // A root whose `/Count` can't count a page more.
        "<< /Root 2 0 R >> << /Pages 3 0 R >> \
         << /Type /Pages /Kids [] /Count 9223372036854775807 >>",
        // A page tree that's well formed, what it inherits at every level.
        "<< /Root 2 0 R >> << /Type /Catalog /Pages 3 0 R >> \
         << /Type /Pages /Kids [4 0 R 5 0 R] /Count 3 /MediaBox [0 0 612 792] /Resources 8 0 R >> \
         << /Type /Pages /Parent 3 0 R /Kids [6 0 R 7 0 R] /Count 2 /Rotate 90 /CropBox [0 0 9 9] >> \
         << /Type /Page /Parent 3 0 R /UserUnit 2 >> \
         << /Type /Page /Parent 4 0 R >> \
         << /Type /Page /Parent 4 0 R /MediaBox [1 2 3 4] /Rotate 180 >> \
         << >>",
        // No root /Count, a node's trusted, kids of every kind, direct, by a
        // chain, listed twice, of another /Type.
        "<< /Root 2 0 R >> << /Pages 3 0 R >> \
         << /Kids [4 0 R 4 0 R << /Type /Page >> << /Kids [5 0 R] >> 6 0 R null 7 7 0 R 8 0 R 5 0 R] >> \
         << /Parent 3 0 R /Kids [5 0 R] /Count 1 >> \
         << /Type /Page /Parent 3 0 R >> \
         5 0 R \
         (a) \
         << /Type /Foo >>",
        // A cycle, a /Parent loop, a /Parent in place and by a chain, null over
        // what's inherited, a /Count past the tree.
        "<< /Root 2 0 R >> << /Pages 3 0 R >> \
         << /Type /Pages /Kids [4 0 R 5 0 R 3 0 R] /Count 5 /Rotate 90 >> \
         << /Type /Page /Parent 5 0 R /Rotate null >> \
         << /Type /Pages /Parent 4 0 R /Kids [6 0 R 7 0 R] >> \
         << /Type /Page /Parent << /Parent 8 0 R >> /CropBox 9 0 R >> \
         << /Type /Pages /Kids [] >> \
         3 0 R \
         null",
        // A node's /Count and its own /Parent, which only a sink that wants
        // faults reads, each a loop of references.
        "<< /Root 2 0 R >> << /Pages 3 0 R >> \
         << /Type /Pages /Kids [4 0 R 6 0 R] /Count 5 0 R >> \
         << /Type /Page /Parent 3 0 R /MediaBox [0 0 1 1] >> \
         5 0 R \
         << /Type /Pages /Parent 5 0 R /Kids [7 0 R] /Count 1 >> \
         << /Type /Page /MediaBox [0 0 1 1] >>",
        // A document information dictionary: each entry, by reference and in
        // place, of its type and not, a date that doesn't read, and text
        // strings in each encoding.
        "<< /Root 2 0 R /Info 3 0 R >> << /Type /Catalog >> \
         << /Title (A title) /Author <FEFF00410042> /Subject <EFBBBF41> /Keywords <FFFE4100> \
         /Creator 4 0 R /Producer 5 /CreationDate (D:20261112093000Z) /ModDate 6 0 R \
         /Trapped /True >> \
         (By reference) \
         (not a date) \
         7 0 R",
        "<< /Info << /CreationDate 5 /ModDate (D:2026) /Trapped true /Title /Name >> >>",
        // Dates.
        "D:20261024153000-08'00'",
        "D:20261024153000Z00'00'",
        "D:20260230",
        "D:202610+05'30",
        "D:2026102415300012x",
        // XMP: attributes and elements, in each namespace, under other
        // prefixes, and what's read past.
        r#"<?xpacket begin="" id="W5M0MpCehiHzreSzNTczkc9d"?><x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="3" pdfaid:conformance="B" pdfaid:rev="2012"/></rdf:RDF></x:xmpmeta><?xpacket end="w"?>"#,
        r#"<d xmlns:a="http://www.aiim.org/pdfa/ns/id/" xmlns:u="http://www.aiim.org/pdfua/ns/id/" xmlns:v="http://www.npes.org/pdfvt/ns/id/"><a:part>2</a:part><a:conformance> b </a:conformance><u:part>&#49;</u:part><u:rev><![CDATA[2014]]></u:rev><v:GTS_PDFVTVersion>PDF/VT-2</v:GTS_PDFVTVersion></d>"#,
        r#"<!DOCTYPE d [<!ENTITY a "3">]><d a=1 b xmlns:a="http://www.aiim.org/pdfa/ns/id/" a:part="&a;" a:rev="1" a:rev="2"><a:part>&a;</a:part><a:part>3</a:part><!-- <a:part>2</a:part> --></e><a:conformance>A</a:conformance></d>"#,
        r#"<a xmlns="http://www.aiim.org/pdfa/ns/id/" xmlns:q="u"><part>9<b/></part><q:part q:part=""><c><d><e><f><g/></f></e></d></c></q:part>"#,
        // XMP: an empty claim, claims holding elements beside text and
        // white space, and one in another.
        r#"<d xmlns:a="http://www.aiim.org/pdfa/ns/id/"><a:part/><a:conformance>B<e/></a:conformance><a:rev> <e>1</e> </a:rev><a:conformance><a:part>3</a:part></a:conformance><a:conformance>&#65;</a:conformance></d>"#,
        // XMP written: claims of the text between `|`s, what's escaped, and
        // what's refused.
        "3|B|2012|1|2014|PDF/VT-2",
        "a&b<c>d|\r\n|&#13;||]]>|\u{a0}\u{fffd}",
        " 3|b\u{1}|\u{fffe}",
        // Outlines, page labels, embedded/associated files, optional content, and viewer prefs.
        "<< /Root 2 0 R >> \
         << /Type /Catalog /Pages 3 0 R /Outlines 5 0 R /PageLabels << /Nums [0 << /S /r >> 2 << /S /D /P (Ch-) /St 1 >>] >> \
            /Names << /EmbeddedFiles << /Names [(doc.xml) 8 0 R] >> >> /AF [8 0 R] \
            /OCProperties << /OCGs [10 0 R] /D << /BaseState /ON /OFF [10 0 R] /Order [[(Layers) 10 0 R]] >> >> \
            /Lang (en-US) /PageLayout /TwoPageLeft /PageMode /UseOutlines \
            /ViewerPreferences << /DisplayDocTitle true /Direction /R2L /PrintScaling /None /Duplex /Simplex /PrintPageRange [1 2] /NumCopies 2 >> >> \
         << /Type /Pages /Kids [4 0 R 4 0 R 4 0 R] /Count 3 /MediaBox [0 0 200 200] >> \
         << /Type /Page /Parent 3 0 R >> \
         << /Type /Outlines /First 6 0 R /Last 6 0 R /Count 2 >> \
         << /Title (Part I) /Parent 5 0 R /First 7 0 R /Last 7 0 R /Count 1 /Dest [4 0 R /Fit] /C [0 0.5 1] /F 2 >> \
         << /Title (Chapter 1) /Parent 6 0 R /A << /S /URI /URI (https://example.org) >> >> \
         << /Type /Filespec /F (doc.xml) /UF (doc.xml) /Desc (Data) /AFRelationship /Data /EF << /F 9 0 R >> >> \
         << /Type /EmbeddedFile /Subtype /text#2Fxml /Params << /Size 4 /ModDate (D:20261115120000Z) >> >> \
         << /Type /OCG /Name (Draft) /Intent /View >>",
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#"><rdf:Description rdf:about="" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:xmp="http://ns.adobe.com/xap/1.0/" xmlns:pdf="http://ns.adobe.com/pdf/1.3/" xmlns:pdfaid="http://www.aiim.org/pdfa/ns/id/" pdfaid:part="2" pdfaid:conformance="B"><dc:title><rdf:Alt><rdf:li xml:lang="x-default">Report</rdf:li></rdf:Alt></dc:title><dc:creator><rdf:Seq><rdf:li>Alice</rdf:li></rdf:Seq></dc:creator><xmp:CreateDate>2026-11-15T12:00:00Z</xmp:CreateDate><pdf:Producer>pdf-semantics</pdf:Producer></rdf:Description></rdf:RDF></x:xmpmeta>"#,
    ];
    let mut seeds: Vec<Vec<u8>> = trees.map(|seed| seed.as_bytes().to_vec()).to_vec();
    seeds.push(1_792_800_000i64.to_le_bytes().to_vec());
    // Page trees to write (`tree_written`): how many pages, the fanout, what's
    // refused, the first page's number, and what that takes. Written: 33
    // under 32, 64 under 3, 200 under one node; refused: none, a fanout of
    // 1, a page again, a page 0, nodes past the cap, a tree past the depth,
    // a node's id 0, a page's, the node's before it.
    for tree in [
        [33, 32, 0, 1, 0, 0, 0],
        [64, 3, 0, 1, 0, 0, 0],
        [200, 255, 0, 1, 0, 0, 0],
        [0, 32, 0, 1, 0, 0, 0],
        [9, 1, 0, 1, 0, 0, 0],
        [9, 2, 1, 1, 3, 0, 0],
        [9, 2, 2, 1, 4, 0, 0],
        [9, 2, 4, 1, 0, 9, 0],
        [5, 2, 8, 1, 0, 2, 0],
        [64, 3, 0x10, 1, 0, 0, 17],
        [64, 3, 0x20, 1, 5, 0, 39],
        [64, 3, 0x30, 1, 0, 0, 20],
    ] {
        seeds.push(tree.to_vec());
    }
    seeds
}

#[cfg(test)]
mod tests {
    use pdf_fixtures::fixture::{self, Body, Xref};
    use pdf_objects::dict;
    use pdf_structure::read::{Options, Reading};

    use super::*;

    /// A mutation of `seed`, from `random`, as a fuzzer might make it.
    fn mutated(seed: &[u8], random: &mut impl FnMut() -> usize) -> Vec<u8> {
        const PIECES: [&[u8]; 36] = [
            b"[",
            b"]",
            b"<<",
            b">>",
            b"/Kids",
            b"/Names",
            b"/Nums",
            b"/Limits",
            b"1 0 R",
            b"2 0 R",
            b"3 0 R",
            b"null",
            b"(a)",
            b"7",
            b" ",
            b"%",
            b"/Parent",
            b"/Count",
            b"/Type",
            b"/Page",
            b"/Pages",
            b"/MediaBox",
            b"/Rotate",
            b"<",
            b"/>",
            b"</a:part>",
            b"xmlns:a=\"http://www.aiim.org/pdfa/ns/id/\"",
            b"a:part=\"3\"",
            b"&#51;",
            b"&a;",
            b"/Info",
            b"/Trapped",
            b"(D:2026)",
            b"/JS",
            b"/JavaScript",
            b"/Next",
        ];
        let mut data = seed.to_vec();
        for _ in 0..1 + random() % 4 {
            let at = random() % (data.len() + 1);
            let end = match random() % 3 {
                0 => at,
                _ => data.len().min(at + 1 + random() % 8),
            };
            let piece: &[u8] = match random() % 3 {
                1 => &[],
                _ => PIECES[random() % PIECES.len()],
            };
            data.splice(at..end, piece.iter().copied());
        }
        data
    }

    fn generator(mut state: u64) -> impl FnMut() -> usize {
        move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state as usize
        }
    }

    #[test]
    fn mutated_seeds_keep_every_promise() {
        let mut random = generator(0x5EED);
        for seed in fixtures() {
            walks(&seed);
            dates(&seed);
            xmp(&seed);
            for _ in 0..15 {
                let data = mutated(&seed, &mut random);
                walks(&data);
                dates(&data);
                xmp(&data);
            }
        }
    }

    /// The seeds' objects reach each write into a store where it writes, so
    /// the fuzz body holds what each puts, and not only that one that fails
    /// puts nothing.
    #[test]
    fn the_seeds_reach_every_write() {
        let mut wrote = std::collections::BTreeSet::new();
        for seed in fixtures() {
            let objects = values(&seed);
            if let Some(trailer) = objects.get(&ObjectId::new(1, 0)).and_then(Object::as_dict) {
                wrote.extend(writes(&objects, trailer));
            }
        }
        let every = [
            "append",
            "claim",
            "embedded file",
            "embedded file, two units",
            "labels",
            "metadata",
            "outlines",
            "view",
        ];
        assert_eq!(wrote, every.into(), "the writes the seeds reach");
    }

    #[test]
    fn random_bytes_keep_every_promise() {
        let mut random = generator(0xB17E5);
        for _ in 0..250 {
            let data: Vec<u8> = (0..random() % 64).map(|_| random() as u8).collect();
            walks(&data);
            dates(&data);
            xmp(&data);
        }
    }

    /// A seed's objects, the first its trailer, as a file, its `/Root` and
    /// `/Info` kept; a seed that's no such thing as it is.
    fn file_of(seed: &[u8]) -> Vec<u8> {
        let objects = values(seed);
        let Some(trailer) = objects.get(&ObjectId::new(1, 0)).and_then(Object::as_dict) else {
            return seed.to_vec();
        };
        let bodies: Vec<(u32, fixture::Body)> = (objects.iter())
            .skip(1)
            .map(|(id, object)| (id.number, fixture::Body::Object(object.clone())))
            .collect();
        let root = trailer.get(b"Root").cloned().unwrap_or_else(Object::null);
        let mut written = dict! { "Root" => root };
        if let Some(info) = trailer.get(b"Info") {
            written.set("Info", info.clone());
        }
        fixture::file("1.7", &bodies, written, Xref::Table)
    }

    /// A file whose scripts are streams: a document's, and a field's, one of
    /// them of data that doesn't decode.
    fn script_file() -> Vec<u8> {
        let action =
            |js: u32| dict! { "S" => Object::name("JavaScript"), "JS" => Object::reference(js) };
        let names = vec![
            Object::text("a"),
            Object::from(action(4)),
            Object::text("b"),
            Object::from(action(5)),
        ];
        let field = dict! { "A" => action(4), "AA" => dict! { "C" => action(5) } };
        let objects = [
            (
                1,
                Body::from(dict! {
                    "Names" => dict! { "JavaScript" => Object::reference(2) },
                    "AcroForm" => dict! { "Fields" => vec![Object::reference(3)] },
                }),
            ),
            (2, Body::from(dict! { "Names" => names })),
            (3, Body::from(field)),
            (4, Body::stream(dict! {}, b"\xFE\xFF\0a\0b")),
            (
                5,
                Body::stream(
                    dict! { "Filter" => Object::name("FlateDecode") },
                    b"no zlib",
                ),
            ),
        ];
        fixture::file(
            "1.7",
            &objects,
            dict! { "Root" => Object::reference(1) },
            Xref::Table,
        )
    }

    /// Every seed as a file.
    fn seeds() -> Vec<Vec<u8>> {
        let mut files: Vec<_> = fixtures().iter().map(|seed| file_of(seed)).collect();
        files.push(script_file());
        files
    }

    /// What the target does with `data` as a file, under the default options
    /// where it has caps of its own: [`over`] through a reading and through the
    /// document it makes, the same; and how many entries and pages it gave, and
    /// whether it read an `/Info`.
    fn a_file(data: &[u8]) -> (usize, usize) {
        let Ok(reading) = Reading::open(data, &Options::DEFAULT) else {
            return (0, 0);
        };
        let read = over(&reading, reading.trailer().dict());
        let document = reading
            .to_document()
            .expect("bytes in memory make a document");
        assert_eq!(over(&document, document.trailer().dict()), read);
        let bounds = Bounds::DEFAULT;
        let run = scripts(&reading, reading.trailer().dict(), &bounds);
        let alone = scripts(&document, document.trailer().dict(), &bounds);
        assert_eq!(places(&alone), places(&run));
        let entries: usize = read.trees.iter().map(|walk| walk.entries.len()).sum();
        let pages = read.pages.iter().flatten().flatten().map(Pages::len);
        let info = read
            .info
            .iter()
            .filter(|[iso, _]| matches!(iso, Ok(Some(_))));
        (entries + pages.sum::<usize>(), info.count())
    }

    #[test]
    fn files_read_alike_through_a_reading_and_its_document() {
        let (mut entries, mut infos) = (0, 0);
        let mut random = generator(0xF11E5);
        for file in seeds() {
            let (read, info) = a_file(&file);
            (entries, infos) = (entries + read, infos + info);
            for _ in 0..50 {
                a_file(&mutated(&file, &mut random));
            }
        }
        assert!(
            entries > 10,
            "the seeds' files hold trees and pages: {entries}"
        );
        assert!(infos >= 2, "the seeds' files hold an /Info: {infos}");
    }

    /// The seeds' files reach a script's text in a string and in a stream, by
    /// each way there is to one, and a stream gone without.
    #[test]
    fn the_seeds_reach_every_script() {
        let (mut named, mut run, mut lost) = (0, 0, 0);
        for file in seeds() {
            let Ok(reading) = Reading::open(&file[..], &Options::DEFAULT) else {
                continue;
            };
            let read = scripts(&reading, reading.trailer().dict(), &Bounds::DEFAULT);
            for (key, _, text) in read.into_iter().flatten().flatten() {
                match text.unwrap() {
                    None => lost += 1,
                    Some(_) if key == b"A" || key == b"C" => run += 1,
                    Some(_) => named += 1,
                }
            }
        }
        assert!(named > 4 && run > 4 && lost > 0, "{named} {run} {lost}");
    }

    /// `PDF_SEMANTICS_FUZZ_SEEDS` names a folder: writes the seeds there, each
    /// also as a file, for the fuzzer to begin from (`just fuzz semantics`).
    #[test]
    #[ignore = "needs PDF_SEMANTICS_FUZZ_SEEDS, a folder to write the seeds to"]
    fn the_seeds_are_written() {
        let dir = std::env::var_os("PDF_SEMANTICS_FUZZ_SEEDS")
            .expect("PDF_SEMANTICS_FUZZ_SEEDS names a folder");
        let dir = std::path::Path::new(&dir);
        std::fs::create_dir_all(dir).unwrap();
        for (i, seed) in fixtures().into_iter().enumerate() {
            std::fs::write(dir.join(format!("file-{i}")), file_of(&seed)).unwrap();
            std::fs::write(dir.join(format!("objects-{i}")), seed).unwrap();
        }
        std::fs::write(dir.join("scripts"), script_file()).unwrap();
    }
}
