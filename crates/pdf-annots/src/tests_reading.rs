//! What's read of an annotation where files put it: an author and a state on
//! any subtype.

use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, Object, dict};

use crate::tests::Store;
use crate::{Annot, AnnotState, MarkedState, ReviewState, page_annots, resolve_threads};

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
