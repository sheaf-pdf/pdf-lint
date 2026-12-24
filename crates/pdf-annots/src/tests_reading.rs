//! What's read of an annotation where files put it: an author and a state on
//! any subtype, and a reply's target by reference, by name and in place; and an
//! attachment's file and a widget's icon.

use pdf_objects::fault::Place;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, dict};

use crate::tests::Store;
use crate::{
    Annot, AnnotState, AttachmentIcon, Error, Fault, MarkedState, ReplyTarget, ReviewState,
    TypedAnnot, page_annots, page_annots_with, resolve_threads,
};

const BOTH: [Rules; 2] = [Rules::Iso, Rules::Pdfium];

/// An annotation of `subtype` with `more`'s entries.
fn of(subtype: &str, more: Dict) -> Dict {
    let rect = [0, 0, 20, 20].map(Object::from).to_vec();
    let mut annot = dict! { "Subtype" => Object::name(subtype), "Rect" => rect };
    for (key, value) in more.iter() {
        annot.set(key, value.clone());
    }
    annot
}

fn read<'o>(store: &'o Store, page: &'o Dict, rules: Rules) -> Vec<Annot<'o>> {
    page_annots(&store.objects, page, None, rules, &mut Budget::default()).unwrap()
}

/// `/T` is an annotation's author on any subtype but those it means something
/// else of, a widget's name and a movie's or a screen's title; `/StateModel`
/// and `/State` are given as written on any, one without the other too.
#[test]
fn an_author_and_a_state_are_read_on_any_subtype() {
    let store = Store::default();
    let said = || {
        dict! {
            "T" => Object::text("Ada"),
            "StateModel" => Object::text("Review"),
            "State" => Object::text("Accepted"),
        }
    };
    let subtypes = ["Text", "Highlight", "Link", "Popup", "Odd"];
    let others = ["Widget", "XFAWidget", "Movie", "Screen"];
    let mut annots: Vec<Object> = (subtypes.iter().chain(&others))
        .map(|subtype| Object::from(of(subtype, said())))
        .collect();
    for more in [
        dict! { "State" => Object::text("Completed") },
        dict! { "StateModel" => Object::text("Marked") },
        dict! {},
    ] {
        annots.push(Object::from(of("Square", more)));
    }
    let page = dict! { "Annots" => annots };
    for rules in BOTH {
        let annots = read(&store, &page, rules);
        let accepted = AnnotState {
            model: Some("Review".into()),
            state: Some("Accepted".into()),
        };
        for annot in &annots[..9] {
            let other = others
                .iter()
                .any(|f| annot.subtype().as_bytes() == f.as_bytes());
            assert_eq!(annot.author(), (!other).then_some("Ada"), "{annot:?}");
            assert_eq!(annot.state(), Some(&accepted), "{annot:?}");
        }
        let states: Vec<_> = annots[9..].iter().map(Annot::state).collect();
        let [alone, model, none] = states[..] else {
            panic!("three squares");
        };
        let alone = alone.unwrap();
        assert_eq!(
            (&alone.model, &alone.state),
            (&None, &Some("Completed".into()))
        );
        let model = model.unwrap();
        assert_eq!(
            (&model.model, &model.state),
            (&Some("Marked".into()), &None)
        );
        assert_eq!(none, None);
    }
}

/// A thread takes its state from a `/Text` annotation alone, the one subtype
/// the standard gives a state to: another that has one is a reply.
#[test]
fn a_thread_s_state_is_a_text_annotation_s_alone() {
    let mut store = Store::default();
    let root = store.put(of(
        "Highlight",
        dict! {
            "StateModel" => Object::text("Marked"),
            "State" => Object::text("Marked"),
        },
    ));
    let set = |state: &str| {
        dict! { "IRT" => root, "StateModel" => Object::text("Review"), "State" => Object::text(state) }
    };
    let note = store.put(of("Text", set("Accepted")));
    let square = store.put(of("Square", set("Rejected")));
    let page = dict! { "Annots" => [root, note, square].map(Object::from).to_vec() };
    for rules in BOTH {
        let threads = resolve_threads(&read(&store, &page, rules), &mut ());
        assert_eq!(threads.len(), 1);
        assert_eq!(threads[0].replies, [2]);
        assert_eq!(threads[0].review, ReviewState::Accepted);
        assert_eq!(threads[0].marked, MarkedState::Unmarked);
    }
}

/// An `/IRT` is kept as it's written: a reference unread, a string as the name
/// it gives, and a dictionary in place as its `/NM`, if it has one. All but
/// the reference are told, a value that names nothing among them.
#[test]
fn an_irt_is_a_reference_a_name_or_a_copy_in_place() {
    let mut store = Store::default();
    let id = store.put(of("Square", dict! {}));
    let copy = |more: Dict| Object::from(of("Square", more));
    let inline = |name: Option<&str>| ReplyTarget::Inline {
        name: name.map(String::from),
    };
    let each = [
        (Object::from(id), Some(ReplyTarget::Object(id)), false),
        // Nothing is read of what a reference names, so one to nothing is
        // given too.
        (
            Object::from(pdf_objects::ObjectId::new(99, 0)),
            Some(ReplyTarget::Object(pdf_objects::ObjectId::new(99, 0))),
            false,
        ),
        (
            Object::text("n1"),
            Some(ReplyTarget::Name("n1".into())),
            true,
        ),
        (
            copy(dict! { "NM" => Object::text("n1") }),
            Some(inline(Some("n1"))),
            true,
        ),
        (copy(dict! {}), Some(inline(None)), true),
        (Object::from(7), None, true),
        (Object::from(pdf_objects::Value::Null), None, false),
    ];
    for (irt, target, told) in each {
        let page = dict! { "Annots" => vec![Object::from(of("Line", dict! {
            "IRT" => irt,
            "L" => [0, 0, 9, 9].map(Object::from).to_vec(),
        }))] };
        for rules in BOTH {
            let mut faults = Vec::new();
            let mut budget = Budget::default();
            let annots =
                page_annots_with(&store.objects, &page, None, rules, &mut budget, &mut faults);
            let annots = annots.unwrap();
            assert_eq!(annots[0].markup().unwrap().in_reply_to, target);
            faults.retain(|(_, fault)| *fault != Fault::DirectAnnot);
            let wrong = (Place::new(None, None), Fault::WrongType { key: "IRT" });
            assert_eq!(faults, Vec::from_iter(told.then_some(wrong)));
        }
    }
}

/// A thread is followed through a name and a copy in place as through a
/// reference, to the page's first annotation of the name, one written in the
/// page's array itself among them; a name nobody has, or an empty one, leaves
/// its annotation a root, told; and a loop of names ends, told once each.
#[test]
fn threads_follow_names_and_a_loop_of_them_ends() {
    let mut store = Store::default();
    let named = |name: &str, irt: Option<Object>| {
        let mut more = dict! { "NM" => Object::text(name) };
        if let Some(irt) = irt {
            more.set("IRT", irt);
        }
        of("Square", more)
    };
    let by = |name: &str| Some(Object::text(name));
    let third = store.put(named("c", by("b")));
    let page = dict! {
        "Annots" => vec![
            Object::from(named("a", None)),
            Object::from(named("b", Some(Object::from(named("a", None))))),
            Object::from(third),
            Object::from(named("d", Some(Object::from(third)))),
            // The name again: the first of it is the one meant.
            Object::from(named("a", None)),
            Object::from(named("e", by("nobody"))),
            // An empty name is nobody's, though one is named so.
            Object::from(named("", None)),
            Object::from(named("", by(""))),
        ],
    };
    // Each is the next one's reply, and the last the first's; and one is its
    // own.
    let round = dict! {
        "Annots" => vec![
            Object::from(named("x", by("y"))),
            Object::from(named("y", Some(Object::from(named("z", None))))),
            Object::from(named("z", by("x"))),
            Object::from(named("w", by("w"))),
        ],
    };
    for rules in BOTH {
        let mut told = Vec::new();
        let threads = resolve_threads(&read(&store, &page, rules), &mut told);
        let roots: Vec<_> = threads
            .iter()
            .map(|t| (t.root_index, &t.replies[..]))
            .collect();
        assert_eq!(
            roots,
            [(0, &[1, 2, 3][..]), (4, &[]), (5, &[]), (6, &[]), (7, &[])]
        );
        let faults: Vec<_> = told.into_iter().map(|(_, fault)| fault).collect();
        assert_eq!(faults, [Fault::InvalidReplyChain, Fault::InvalidReplyChain]);

        let mut told = Vec::new();
        let threads = resolve_threads(&read(&store, &round, rules), &mut told);
        assert_eq!(threads.len(), 4);
        assert!(threads.iter().all(|t| t.replies.is_empty()));
        assert_eq!(told.len(), 4);
    }
}

/// An attachment's `/FS` is read whole, its embedded stream by its number and
/// not decoded: the specification's own object named, and none where it's
/// written in the annotation. One that's a name alone, and none at all, are
/// what they are; what isn't one is told.
#[test]
fn an_attachment_gives_its_file_specification() {
    let mut store = Store::default();
    // Data no filter reads: nothing is decoded.
    let file = store.put_stream(
        dict! { "Subtype" => Object::name("text/plain"), "Filter" => Object::name("Odd") },
        b"data".to_vec(),
    );
    let spec = dict! {
        "Type" => Object::name("Filespec"),
        "UF" => Object::text("notes.txt"),
        "F" => Object::text("NOTES.TXT"),
        "Desc" => Object::text("Field notes"),
        "EF" => dict! { "UF" => file },
    };
    let numbered = store.put(spec.clone());
    let attached = |fs: Object| {
        of(
            "FileAttachment",
            dict! { "FS" => fs, "Name" => Object::name("Tag") },
        )
    };
    let own = store.put(attached(Object::from(spec)));
    let page = dict! {
        "Annots" => vec![
            Object::from(attached(Object::from(numbered))),
            Object::from(own),
            Object::from(attached(Object::text("alone.txt"))),
            Object::from(attached(Object::from(7))),
            Object::from(of("FileAttachment", dict! {})),
        ],
    };
    for rules in BOTH {
        let mut told = Vec::new();
        let mut budget = Budget::default();
        let annots = page_annots_with(&store.objects, &page, None, rules, &mut budget, &mut told);
        let annots = annots.unwrap();
        let specs: Vec<_> = (annots.iter())
            .map(|annot| match annot.typed() {
                TypedAnnot::FileAttachment(attached) => attached,
                other => panic!("{other:?}"),
            })
            .collect();
        for (attached, id) in specs[..2].iter().zip([Some(numbered), None]) {
            assert_eq!(attached.icon, AttachmentIcon::Tag);
            let spec = attached.spec.as_ref().unwrap();
            assert_eq!(spec.id, id);
            assert_eq!(spec.name, "notes.txt");
            assert_eq!(spec.file.as_deref(), Some("NOTES.TXT"));
            assert_eq!(spec.description.as_deref(), Some("Field notes"));
            let embedded = spec.embedded.as_ref().unwrap();
            assert_eq!(embedded.stream_id, file);
            assert_eq!(embedded.subtype.as_deref(), Some("text/plain"));
        }
        let alone = specs[2].spec.as_ref().unwrap();
        assert_eq!((alone.id, &*alone.name), (None, "alone.txt"));
        assert_eq!((&specs[3].spec, &specs[4].spec), (&None, &None));
        told.retain(|(_, fault)| *fault != Fault::DirectAnnot);
        let told: Vec<_> = told.into_iter().map(|(_, fault)| fault).collect();
        let invalid = Fault::Semantics(pdf_semantics::Fault::FileSpecInvalid);
        assert_eq!(told, [invalid, Fault::WrongType { key: "FS" }]);
    }
}

/// An attachment's `/FS` through two references is read by ISO's rules, and by
/// PDFium's is none, told once, as it follows one.
#[test]
fn an_attachment_s_file_is_reached_as_the_rules_reach_it() {
    let mut store = Store::default();
    let spec = store.put(dict! { "UF" => Object::text("y.txt") });
    let between = store.put(Object::from(spec));
    let own = store.put(of("FileAttachment", dict! { "FS" => between }));
    let page = dict! { "Annots" => vec![Object::from(own)] };
    for (rules, reads) in [(Rules::Iso, true), (Rules::Pdfium, false)] {
        let mut told = Vec::new();
        let mut budget = Budget::default();
        let annots = page_annots_with(&store.objects, &page, None, rules, &mut budget, &mut told);
        let annots = annots.unwrap();
        let TypedAnnot::FileAttachment(attached) = annots[0].typed() else {
            panic!("an attachment");
        };
        let read = attached.spec.as_ref().map(|spec| (&*spec.name, spec.id));
        assert_eq!(read, reads.then_some(("y.txt", Some(spec))), "{rules:?}");
        let faults: Vec<_> = told.into_iter().map(|(_, fault)| fault).collect();
        let wrong = Fault::WrongType { key: "FS" };
        assert_eq!(faults, if reads { vec![] } else { vec![wrong] });
    }
}

/// The text a file specification keeps is charged to the call's memory: many
/// attachments that share a long one run it out.
#[test]
fn an_attachment_s_text_is_charged() {
    let mut store = Store::default();
    let spec = store.put(dict! {
        "UF" => Object::text(&"u".repeat(1_000)),
        "F" => Object::text(&"f".repeat(1_000)),
        "Desc" => Object::text(&"d".repeat(1_000)),
    });
    let page =
        dict! { "Annots" => vec![Object::from(of("FileAttachment", dict! { "FS" => spec }))] };
    let read = |memory: usize| {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        page_annots(&store.objects, &page, None, Rules::Iso, &mut budget).map(|annots| annots.len())
    };
    // The name is `/UF`'s again.
    let least = 4_000 + size_of::<Annot<'_>>();
    assert_eq!(read(least), Ok(1));
    assert!(matches!(read(least - 1), Err(Error::Budget(_))));
}

/// An `/AA` that many annotations name, each of its entries one chain, is
/// charged for each annotation by the actions walked and kept.
#[test]
fn an_additional_actions_chain_is_charged_for_each_annotation() {
    let mut store = Store::default();
    let act = || dict! { "S" => Object::name("Named"), "N" => Object::name("NextPage") };
    let mut chain = store.put(act());
    for _ in 1..pdf_semantics::ACTION_CHAIN {
        let mut before = act();
        before.set("Next", chain);
        chain = store.put(before);
    }
    let aa = store.put(dict! { "E" => chain, "X" => chain, "D" => chain });
    let page = dict! {
        "Annots" => vec![Object::from(of("Widget", dict! { "AA" => aa })); 10],
    };
    let actions = 30 * pdf_semantics::ACTION_CHAIN;
    for rules in BOTH {
        let read = |bounds: Bounds| {
            let mut budget = bounds.budget();
            page_annots(&store.objects, &page, None, rules, &mut budget)?;
            Ok((budget.work_used(), budget.memory_used()))
        };
        let (work, memory) = read(Bounds::DEFAULT).unwrap();
        assert!(work >= actions as u64);
        assert!(memory >= actions * size_of::<pdf_semantics::action::Action>());
        for less in [
            Bounds::DEFAULT.with_work(work - 1),
            Bounds::DEFAULT.with_memory(memory - 1),
        ] {
            assert!(matches!(read(less), Err(Error::Budget(_))), "{rules:?}");
        }
    }
}

/// A widget's `/MK /I` is the number of the stream it names, through as many
/// references as the rules follow, and none, told, where it's no stream.
#[test]
fn a_widget_s_icon_is_the_stream_it_names() {
    let mut store = Store::default();
    let stream = store.put_stream(dict! {}, b"q Q".to_vec());
    let through = store.put(Object::from(stream));
    let number = store.put(Object::from(7));
    for (icon, iso, pdfium) in [
        (stream, Some(stream), Some(stream)),
        (through, Some(stream), None),
        (number, None, None),
    ] {
        let mk = dict! { "MK" => dict! { "I" => icon } };
        let page = dict! { "Annots" => vec![Object::from(of("Widget", mk))] };
        for (rules, expected) in [(Rules::Iso, iso), (Rules::Pdfium, pdfium)] {
            let mut told = Vec::new();
            let mut budget = Budget::default();
            let annots =
                page_annots_with(&store.objects, &page, None, rules, &mut budget, &mut told);
            let annots = annots.unwrap();
            let TypedAnnot::Widget(widget) = annots[0].typed() else {
                panic!("a widget");
            };
            assert_eq!(widget.appearance_chars.as_ref().unwrap().icon, expected);
            let wrong = told
                .iter()
                .any(|(_, fault)| *fault == Fault::WrongType { key: "I" });
            assert_eq!(wrong, expected.is_none(), "{rules:?}");
        }
    }
}
