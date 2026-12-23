//! What's read of an annotation where files put it: an author and a state on
//! any subtype, and a reply's target by reference, by name and in place.

use pdf_objects::fault::Place;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, dict};

use crate::tests::Store;
use crate::{
    Annot, AnnotState, Fault, MarkedState, ReplyTarget, ReviewState, page_annots, page_annots_with,
    resolve_threads,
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

/// `/T` is an annotation's author on any subtype but a widget's, whose name
/// it is; `/StateModel` and `/State` are given as written on any, one without
/// the other too.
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
    let subtypes = ["Text", "Highlight", "Link", "Popup", "Screen", "Odd"];
    let forms = ["Widget", "XFAWidget"];
    let mut annots: Vec<Object> = (subtypes.iter().chain(&forms))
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
        for annot in &annots[..8] {
            let form = forms
                .iter()
                .any(|f| annot.subtype().as_bytes() == f.as_bytes());
            assert_eq!(annot.author(), (!form).then_some("Ada"), "{annot:?}");
            assert_eq!(annot.state(), Some(&accepted), "{annot:?}");
        }
        let states: Vec<_> = annots[8..].iter().map(Annot::state).collect();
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
