//! The applies: each plan written into a store, the page read by the triage,
//! and nothing put where one fails.

use std::collections::{BTreeMap, HashMap};
use std::ops::ControlFlow;

use pdf_content_streams::{Balance, Concat, Need, Res, ResCx, ResKind, ResourceNeeds, operations};
use pdf_gfx::{Matrix, Rect};
use pdf_objects::limits::{Budget, HOPS};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{ObjectStore, Overlay};
use pdf_objects::{Dict, Object, ObjectId, Resolve, Stream, Unreadable, Why, WithStreams, dict};

use crate::{AnnotColor, BuiltAnnot, Cap, Error, FlattenPlan, SynthesizedAp, TextIcon};

/// A resolver of a map's objects that says why for each it lists that doesn't read.
struct Unreads<'m> {
    objects: &'m BTreeMap<ObjectId, Object>,
    unread: BTreeMap<ObjectId, Why>,
}

impl<'m> Resolve<'m> for &Unreads<'m> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'m Object>, Unreadable> {
        match self.unread.get(&id) {
            Some(&why) => Err(Unreadable::new(id, why, format!("{id} R doesn't read"))),
            None => Ok(self.objects.get(&id)),
        }
    }
}

fn id(n: u32) -> ObjectId {
    ObjectId::new(n, 0)
}

fn r(n: u32) -> Object {
    Object::from(id(n))
}

/// Object `n` of `objects` and what it holds.
fn at(n: u32, object: impl Into<Object>) -> (ObjectId, Object) {
    (id(n), object.into())
}

/// A page of `entries` beside its `/Type`.
fn page_of(entries: Dict) -> Object {
    let mut page = dict! { "Type" => Object::name("Page") };
    for (key, value) in entries.iter() {
        page.set(key, value.clone());
    }
    Object::from(page)
}

/// A note, its appearance drawn with nothing it needs.
fn note() -> BuiltAnnot {
    let rect = Rect::new(10.0, 10.0, 34.0, 34.0);
    BuiltAnnot::text_note(rect, "a note", TextIcon::Note, AnnotColor::Gray(0.0))
}

/// A plan that draws `overlay` with `bindings` and keeps `kept`.
fn plan_of(overlay: &[u8], bindings: &[(&[u8], u32)], kept: Vec<Object>) -> FlattenPlan {
    FlattenPlan {
        overlay_content: overlay.to_vec(),
        xobject_bindings: (bindings.iter())
            .map(|&(name, n)| (name.to_vec(), id(n)))
            .collect(),
        kept_annots: kept,
        removed_ids: vec![id(90)],
        drawn_count: usize::from(!overlay.is_empty()),
        removed_count: 1,
    }
}

/// The dictionary at `n` of `store`.
fn dict_at<S: ObjectStore + ?Sized>(store: &S, n: u32) -> &Dict {
    store.lookup(id(n)).unwrap().unwrap().as_dict().unwrap()
}

/// An appearance is written reading nothing: each resource it needs an object of its own, a
/// self-contained one among them, one already written bound where it is, and one met twice
/// written once; then the form, as `to_stream` writes it but for its `/Resources`.
#[test]
fn an_appearance_is_written_reading_nothing() {
    let gs = Res::dict(dict! { "CA" => 0.5 }).unwrap();
    let font = Res::of(vec![
        Object::from(dict! { "Type" => Object::name("Font"), "Encoding" => r(1) }),
        Object::from(dict! { "Type" => Object::name("Encoding") }),
    ])
    .unwrap();
    let need = |kind, name: &[u8], res: &Res| Need {
        kind,
        name: name.to_vec(),
        res: res.clone(),
    };
    let needs = ResourceNeeds(vec![
        need(ResKind::ExtGState, b"G", &gs),
        need(ResKind::Font, b"F", &font),
        need(ResKind::Font, b"F2", &font),
        need(ResKind::XObject, b"X", &Res::written(id(3))),
    ]);
    let bbox = Rect::new(0.0, 0.0, 20.0, 10.0);
    let matrix = Matrix::new(2.0, 0.0, 0.0, 2.0, 5.0, 5.0);
    let ap = SynthesizedAp::new(bbox, matrix, b"/G gs".to_vec(), needs);
    // The self-contained one is in place in `resources`, the rest left out.
    assert_eq!(
        ap.resources,
        dict! { "ExtGState" => dict! { "G" => dict! { "CA" => 0.5 } }, "XObject" => dict! { "X" => r(3) } }
    );

    // Every object of the file is one that doesn't read: nothing is read.
    let file = BTreeMap::from([at(3, dict! {})]);
    let unreads = Unreads {
        objects: &file,
        unread: (1..=20).map(|n| (id(n), Why::Locked)).collect(),
    };
    let mut store = Overlay::new(&unreads, 3);
    let mut written = HashMap::new();
    let form = ap.clone().apply(&mut store, &mut written);
    assert_eq!(form, id(7));
    let puts = store.into_puts();
    assert_eq!(
        puts.keys().copied().collect::<Vec<_>>(),
        [4, 5, 6, 7].map(id)
    );
    assert_eq!(puts[&id(4)], Object::from(dict! { "CA" => 0.5 }));
    assert_eq!(
        puts[&id(5)].as_dict().unwrap().get(b"Encoding"),
        Some(&r(6))
    );
    let form = puts[&form].as_stream().unwrap();
    let mut shape = ap.to_stream();
    shape.dict.set(
        "Resources",
        dict! {
            "ExtGState" => dict! { "G" => r(4) },
            "Font" => dict! { "F" => r(5), "F2" => r(5) },
            "XObject" => dict! { "X" => r(3) },
        },
    );
    assert_eq!(form, &shape);
    assert_eq!(written.len(), 2);

    // With nothing it needs, it's `to_stream`'s form.
    let bare = SynthesizedAp::new(
        bbox,
        Matrix::IDENTITY,
        b"0 g".to_vec(),
        ResourceNeeds::default(),
    );
    let mut store = Overlay::new(&unreads, 3);
    let form = bare.clone().apply(&mut store, &mut HashMap::new());
    assert_eq!(store.puts().len(), 1);
    assert_eq!(store.puts()[&form].as_stream(), Some(&bare.to_stream()));
}

/// A built annotation is put on its page after those the page had: an `/Annots` given by
/// reference is copied in, the array other pages share left as it was, and the page put back
/// whole at its number, a stream's data and all.
#[test]
fn a_built_annotation_is_put_after_those_its_page_had() {
    let file = BTreeMap::from([
        at(1, page_of(dict! { "Annots" => r(2), "Rotate" => 90 })),
        at(2, r(3)),
        at(3, vec![r(9)]),
    ]);
    let mut store = Overlay::new(&file, 9);
    let annot = note()
        .apply(&mut store, id(1), &mut HashMap::new())
        .unwrap();
    assert_eq!(annot, id(11));
    let page = dict_at(&store, 1);
    assert_eq!(page.get(b"Annots"), Some(&Object::from(vec![r(9), r(11)])));
    assert_eq!(page.get(b"Rotate"), Some(&Object::from(90)));
    // The form, the annotation and the page: the shared array untouched.
    let puts = store.into_puts();
    assert_eq!(
        puts.keys().copied().collect::<Vec<_>>(),
        [1, 10, 11].map(id)
    );

    // A page that's a stream's dictionary keeps its data.
    let file = BTreeMap::from([at(
        1,
        Stream::new(dict! { "Type" => Object::name("Page") }, b"data".to_vec()),
    )]);
    let mut store = Overlay::new(&file, 1);
    note()
        .apply(&mut store, id(1), &mut HashMap::new())
        .unwrap();
    let stream = store.lookup(id(1)).unwrap().unwrap().as_stream().unwrap();
    assert_eq!(stream.dict.get(b"Annots"), Some(&Object::from(vec![r(3)])));
    assert_eq!(stream.data, file[&id(1)].as_stream().unwrap().data);

    // An `/Annots` that's no array, a reference to none, one the file damaged, or a loop of
    // references, is replaced by one of the annotation alone.
    let mut chain: Vec<_> = (2..2 + HOPS as u32).map(|n| at(n, r(n + 1))).collect();
    chain.push(at(2 + HOPS as u32, vec![r(9)]));
    for (annots, damaged) in [
        (Object::from(5), false),
        (r(50), false),
        (r(4), true),
        (r(60), false),
    ] {
        let mut objects = BTreeMap::from([
            at(1, page_of(dict! { "Annots" => annots.clone() })),
            at(4, vec![r(9)]),
            at(60, r(61)),
            at(61, r(60)),
        ]);
        objects.extend(chain.iter().cloned());
        let unreads = Unreads {
            objects: &objects,
            unread: damaged
                .then_some((id(4), Why::Damaged))
                .into_iter()
                .collect(),
        };
        let mut store = Overlay::new(&unreads, 100);
        let annot = note()
            .apply(&mut store, id(1), &mut HashMap::new())
            .unwrap();
        let page = dict_at(&store, 1);
        assert_eq!(
            page.get(b"Annots"),
            Some(&Object::from(vec![Object::from(annot)])),
            "{annots:?}"
        );
    }

    // A chain of more references than HOPS, which ISO 32000-2 allows and the cap doesn't read,
    // fails the write (`Why::Capped`) with nothing put: an `/Annots` there is never written over.
    let mut objects = BTreeMap::from([at(1, page_of(dict! { "Annots" => r(2) }))]);
    objects.extend(chain.iter().cloned());
    let mut store = Overlay::new(&objects, 100);
    let error = note().apply(&mut store, id(1), &mut HashMap::new());
    assert!(
        matches!(&error, Err(Error::Unreadable(u)) if u.why == Why::Capped),
        "{error:?}"
    );
    assert!(store.puts().is_empty());
}

/// The page a built annotation goes on is read by the triage: none, another kind of object, a
/// reference to the page, or one the file damaged is no page; one that doesn't read for the
/// caller's reason, or whose `/Annots` doesn't, fails the write. Either way nothing is put.
#[test]
fn a_built_annotation_s_page_is_read_by_the_triage() {
    let file = BTreeMap::from([
        at(1, page_of(dict! {})),
        at(2, r(1)),
        at(3, 7),
        at(4, page_of(dict! {})),
        at(5, page_of(dict! {})),
        at(6, page_of(dict! { "Annots" => r(7) })),
        at(7, vec![r(9)]),
    ]);
    let unreads = Unreads {
        objects: &file,
        unread: BTreeMap::from([
            (id(4), Why::Damaged),
            (id(5), Why::Locked),
            (id(7), Why::Limit),
        ]),
    };
    for (target, why) in [
        (2, None),
        (3, None),
        (4, None),
        (8, None),
        (5, Some(Why::Locked)),
        (6, Some(Why::Limit)),
    ] {
        let mut store = Overlay::new(&unreads, 10);
        let err = note()
            .apply(&mut store, id(target), &mut HashMap::new())
            .unwrap_err();
        match why {
            None => assert_eq!(err, Error::NoPage(id(target))),
            Some(why) => {
                let Error::Unreadable(unreadable) = &err else {
                    panic!("{err:?}")
                };
                assert_eq!(unreadable.why, why);
            }
        }
        assert!(store.puts().is_empty(), "{target}");
    }
}

/// A flattening binds each appearance in a `/Resources` of the page's own: copied from the one
/// it inherits up its `/Parent`s, its `/XObject` from the one that has, each through a chain of
/// references, so what other pages share is left as it was.
#[test]
fn a_flattening_binds_in_resources_of_the_page_s_own() {
    let file = BTreeMap::from([
        at(
            1,
            page_of(dict! { "Parent" => r(2), "Annots" => vec![r(8), r(9)] }),
        ),
        at(
            2,
            dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(1)], "Resources" => r(3) },
        ),
        at(3, r(4)),
        at(4, dict! { "XObject" => r(5), "Font" => r(6) }),
        at(5, dict! { "Fm0" => r(7) }),
    ]);
    let mut store = Overlay::new(&file, 9);
    let plan = plan_of(b"/Fm1 Do", &[(b"Fm1", 8)], vec![r(9)]);
    plan.apply(&mut store, id(1), Rules::Iso, Balance::default())
        .unwrap();
    let page = dict_at(&store, 1);
    assert_eq!(
        page.get(b"Resources"),
        Some(&Object::from(
            dict! { "XObject" => dict! { "Fm0" => r(7), "Fm1" => r(8) }, "Font" => r(6) }
        ))
    );
    assert_eq!(page.get(b"Annots"), Some(&Object::from(vec![r(9)])));
    // The page and the overlay's stream alone are put: nothing it inherits.
    let puts = store.into_puts();
    assert_eq!(puts.keys().copied().collect::<Vec<_>>(), [1, 10].map(id));
    assert_eq!(
        puts[&id(1)].as_dict().unwrap().get(b"Contents"),
        Some(&r(10))
    );

    // With no bindings, `/Resources` is neither read nor written; with every annotation
    // removed, `/Annots` is gone.
    let unreads = Unreads {
        objects: &file,
        unread: BTreeMap::from([(id(2), Why::Locked)]),
    };
    let mut store = Overlay::new(&unreads, 9);
    plan_of(b"0 g", &[], vec![])
        .apply(&mut store, id(1), Rules::Iso, Balance::default())
        .unwrap();
    let page = dict_at(&store, 1);
    assert!(!page.has(b"Resources") && !page.has(b"Annots"));

    // A `/Resources` or `/XObject` that's no dictionary, or one the file damaged, is a new one.
    let cases = [
        (Object::from(5), r(5)),
        (r(3), r(5)),
        (r(4), Object::from(1)),
        (r(4), r(5)),
    ];
    for (resources, xobjects) in cases {
        let objects = BTreeMap::from([
            at(1, page_of(dict! { "Resources" => resources.clone() })),
            at(4, dict! { "XObject" => xobjects.clone() }),
            at(5, dict! { "Fm0" => r(7) }),
        ]);
        let unreads = Unreads {
            objects: &objects,
            unread: BTreeMap::from([(id(3), Why::Damaged), (id(5), Why::Damaged)]),
        };
        let mut store = Overlay::new(&unreads, 9);
        plan_of(b"/Fm1 Do", &[(b"Fm1", 8)], vec![])
            .apply(&mut store, id(1), Rules::Iso, Balance::default())
            .unwrap();
        let resources = dict_at(&store, 1)
            .get(b"Resources")
            .and_then(Object::as_dict)
            .unwrap();
        assert_eq!(
            resources.get(b"XObject"),
            Some(&Object::from(dict! { "Fm1" => r(8) })),
            "{resources:?}"
        );
    }
}

/// A flattening wraps the page's content as written in `q` and `Q`, the overlay drawn after it,
/// each new stream an object of its own put in that order: the elements of an array it is or
/// names, or the stream it is or names, a reference staying one. With none to wrap, the overlay
/// alone.
#[test]
fn a_flattening_wraps_the_content_as_written() {
    let content = Stream::new(Dict::new(), b"0 g".to_vec());
    let direct = Object::from(content.clone());
    let cases: [(Object, Option<Vec<Object>>); 8] = [
        (r(2), Some(vec![r(2)])),
        (direct.clone(), Some(vec![direct])),
        (vec![r(2), r(5)].into(), Some(vec![r(2), r(5)])),
        (r(3), Some(vec![r(2), r(50)])),
        (r(4), None),
        (Object::from(7), None),
        (r(6), None),
        (r(50), None),
    ];
    for (contents, wrapped) in cases {
        let objects = BTreeMap::from([
            at(1, page_of(dict! { "Contents" => contents.clone() })),
            at(2, content.clone()),
            at(3, vec![r(2), r(50)]),
            at(4, dict! {}),
            at(6, content.clone()),
        ]);
        let unreads = Unreads {
            objects: &objects,
            unread: BTreeMap::from([(id(6), Why::Damaged)]),
        };
        let mut store = Overlay::new(&unreads, 9);
        plan_of(b"/Fm1 Do", &[], vec![])
            .apply(&mut store, id(1), Rules::Iso, Balance::default())
            .unwrap();
        let page = dict_at(&store, 1).clone();
        let puts = store.into_puts();
        let stream = |n: u32| {
            puts[&id(n)]
                .as_stream()
                .unwrap()
                .data
                .bytes()
                .unwrap()
                .to_vec()
        };
        match wrapped {
            Some(wrapped) => {
                let mut array = vec![r(10)];
                array.extend(wrapped);
                array.push(r(11));
                assert_eq!(
                    page.get(b"Contents"),
                    Some(&Object::from(array)),
                    "{contents:?}"
                );
                assert_eq!(stream(10), b"q\n".to_vec());
                assert_eq!(stream(11), b"\nQ\n/Fm1 Do".to_vec());
                assert_eq!(puts.len(), 3);
            }
            None => {
                assert_eq!(page.get(b"Contents"), Some(&r(10)), "{contents:?}");
                assert_eq!(stream(10), b"/Fm1 Do".to_vec());
                assert_eq!(puts.len(), 2);
            }
        }
    }

    // With no overlay, `/Contents` is neither read nor written.
    let objects = BTreeMap::from([at(
        1,
        page_of(dict! { "Contents" => r(2), "Annots" => vec![r(9)] }),
    )]);
    let unreads = Unreads {
        objects: &objects,
        unread: BTreeMap::from([(id(2), Why::Locked)]),
    };
    let mut store = Overlay::new(&unreads, 9);
    plan_of(b"", &[], vec![])
        .apply(&mut store, id(1), Rules::Iso, Balance::default())
        .unwrap();
    assert_eq!(store.puts().len(), 1);
    assert_eq!(dict_at(&store, 1).get(b"Contents"), Some(&r(2)));
}

/// A count of `net` `q`s less `Q`s, `min_prefix` the lowest it goes.
fn count_of(net: i32, min_prefix: i32) -> Balance {
    let mut count = Balance::default();
    (count.net, count.min_prefix) = (net, min_prefix);
    count
}

/// Where a plan's overlay is drawn after `content`, combined by the content's own count and as
/// written on a page of it: the matrix each path the overlay draws is placed by, `None` where
/// pdf-gfx refuses it.
fn drawn_over(content: &[u8]) -> [Option<Matrix>; 2] {
    let counted = |content: &[u8]| {
        let mut count = Balance::default();
        for op in operations(content, &ResCx::none(), Budget::default()) {
            count.take(&op.unwrap());
        }
        count
    };
    let placed = |content: &[u8]| {
        let mut last = None;
        let file = BTreeMap::new();
        pdf_gfx::interpret(
            WithStreams::new(&file, |id: ObjectId, _| {
                Err(Unreadable::new(id, Why::Damaged, "no stream"))
            }),
            &Concat::new(&[content]),
            None,
            &pdf_fonts::Fonts::default(),
            pdf_gfx::Opts::default(),
            &mut Budget::default(),
            |event| {
                if let pdf_gfx::Kind::Path(_) = event.kind {
                    last = Some(event.state.ctm);
                }
                ControlFlow::Continue(())
            },
        )
        .ok()?;
        last
    };
    let plan = plan_of(b"0 0 1 1 re f", &[], vec![]);
    let combined = plan.combine_with_page(content, counted(content));

    let file = BTreeMap::from([
        at(1, page_of(dict! { "Contents" => r(2) })),
        at(2, Stream::new(Dict::new(), content.to_vec())),
    ]);
    let mut store = Overlay::new(&file, 2);
    plan.apply(&mut store, id(1), Rules::Iso, counted(content))
        .unwrap();
    let streams = dict_at(&store, 1).get(b"Contents").unwrap();
    let written: Vec<_> = (streams.as_array().unwrap().iter())
        .map(|stream| {
            let stream = store.lookup(stream.as_reference().unwrap()).unwrap();
            stream.unwrap().as_stream().unwrap().data.bytes().unwrap()
        })
        .collect();
    let written = written.join(&b' ');
    // The two hold the same `q`s, `Q`s and content.
    assert_eq!(counted(&written), counted(&combined));
    [placed(&combined), placed(&written)]
}

/// An overlay is drawn where its annotations are whatever the page's content saves and
/// restores: `Q`s that restore what it didn't save, `q`s left open, and both, combined or
/// applied. Past 128 `Q`s that restore nothing, 128 `q`s and every `Q` are written.
#[test]
fn an_overlay_is_isolated_from_content_out_of_balance() {
    let mut deep = b"Q ".repeat(100);
    deep.extend_from_slice(b"2 0 0 2 0 0 cm q q q 1 0 0 rg");
    for content in [
        &b"2 0 0 2 0 0 cm"[..],
        b"Q 2 0 0 2 0 0 cm",
        b"q 2 0 0 2 0 0 cm q",
        b"q Q Q Q 2 0 0 2 0 0 cm q q 3 0 0 3 0 0 cm",
        &deep,
    ] {
        assert_eq!(drawn_over(content), [Some(Matrix::IDENTITY); 2]);
    }

    // 200 `Q`s, then three `q`s left open: 201 `q`s would isolate it, and 128 are written; the
    // `Q`s after are those of the 201, so none of the three is left open.
    let plan = plan_of(b"0 g", &[], vec![]);
    let mut past = b"Q ".repeat(200);
    past.extend_from_slice(b"q q q");
    let combined = plan.combine_with_page(&past, count_of(-197, -200));
    let mut expected = b"q\n".repeat(128);
    expected.extend_from_slice(&past);
    expected.push(b'\n');
    expected.extend(b"Q\n".repeat(4));
    expected.extend_from_slice(b"0 g");
    assert_eq!(combined, expected);
    // Nothing set after them reaches the overlay but what's set at the depth they end at.
    past.extend_from_slice(b" 2 0 0 2 0 0 cm");
    assert_eq!(drawn_over(&past), [Some(Matrix::IDENTITY); 2]);
}

/// What a flattening reads is read by the triage: a `/Resources`, an `/XObject`, a `/Contents`
/// or a node up the `/Parent`s that doesn't read for the caller's reason fails the write, and
/// so does the page itself; a page that isn't one is no page, a plan that changes nothing
/// though it be. Nothing is put.
#[test]
fn a_locked_resources_fails_the_flattening_and_changes_nothing() {
    let file = BTreeMap::from([
        at(
            1,
            page_of(dict! { "Resources" => r(2), "Contents" => r(9) }),
        ),
        at(2, dict! { "XObject" => r(3) }),
        at(3, dict! {}),
        at(4, page_of(dict! { "Parent" => r(5), "Contents" => r(9) })),
        at(
            5,
            dict! { "Type" => Object::name("Pages"), "Kids" => vec![r(4)] },
        ),
        at(6, page_of(dict! { "Contents" => r(9) })),
        at(9, Stream::new(Dict::new(), b"0 g".to_vec())),
    ]);
    let cases = [
        (1, 2, Why::Locked),
        (1, 3, Why::Source),
        (1, 9, Why::Bounds),
        (4, 5, Why::Locked),
        (6, 6, Why::Filter),
    ];
    for (target, unread, why) in cases {
        let unreads = Unreads {
            objects: &file,
            unread: BTreeMap::from([(id(unread), why)]),
        };
        let mut store = Overlay::new(&unreads, 9);
        let plan = plan_of(b"/Fm1 Do", &[(b"Fm1", 8)], vec![]);
        let err = plan
            .apply(&mut store, id(target), Rules::Iso, Balance::default())
            .unwrap_err();
        let Error::Unreadable(unreadable) = &err else {
            panic!("{err:?}")
        };
        assert_eq!((unreadable.id, unreadable.why), (id(unread), why));
        assert!(store.puts().is_empty(), "{target} {unread}");
    }

    // A plan that changes nothing writes nothing, but its target is a page all the same.
    let mut store = Overlay::new(&file, 9);
    FlattenPlan::default()
        .apply(&mut store, id(1), Rules::Iso, Balance::default())
        .unwrap();
    assert!(store.puts().is_empty());
    let err = FlattenPlan::default()
        .apply(&mut store, id(7), Rules::Iso, Balance::default())
        .unwrap_err();
    assert_eq!(err, Error::NoPage(id(7)));
}

/// A `/Parent` chain the page tree's walk fails on fails the flattening: one deeper than
/// pdf-semantics' `PAGE_DEPTH` is the cap, and one that loops, by PDFium's rules, is
/// pdf-semantics' error.
#[test]
fn a_parent_chain_the_walk_fails_on_fails_the_flattening() {
    let depth = pdf_semantics::PAGE_DEPTH as u32 + 1;
    let mut file: BTreeMap<_, _> = (2..2 + depth)
        .map(|n| {
            at(
                n,
                dict! { "Type" => Object::name("Pages"), "Parent" => r(n + 1) },
            )
        })
        .collect();
    file.insert(id(1), page_of(dict! { "Parent" => r(2) }));
    let mut store = Overlay::searching(&file);
    let plan = || plan_of(b"/Fm1 Do", &[(b"Fm1", 8)], vec![]);
    let err = plan()
        .apply(&mut store, id(1), Rules::Iso, Balance::default())
        .unwrap_err();
    assert_eq!(err, Error::Limit(Cap::PageDepth));
    assert!(store.puts().is_empty());

    let file = BTreeMap::from([
        at(1, page_of(dict! { "Parent" => r(2) })),
        at(
            2,
            dict! { "Type" => Object::name("Pages"), "Parent" => r(2) },
        ),
    ]);
    let mut store = Overlay::new(&file, 2);
    let err = plan()
        .apply(&mut store, id(1), Rules::Pdfium, Balance::default())
        .unwrap_err();
    assert!(matches!(err, Error::Semantics(_)), "{err:?}");
    assert!(store.puts().is_empty());
}
