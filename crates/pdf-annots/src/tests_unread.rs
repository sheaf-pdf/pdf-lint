//! A page one of whose annotations doesn't read: the others are given, and
//! flattened, and that one is said.

use std::collections::BTreeMap;

use pdf_content_streams::Balance;
use pdf_objects::limits::{Bounds, Budget};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{ObjectStore, Overlay};
use pdf_objects::{Dict, Object, ObjectId, Why, dict};

use crate::tests::Store;
use crate::tests_apply::Unreads;
use crate::{
    Cap, Error, FlattenOpts, FlattenPlan, page_annots, page_annots_each, page_annots_with,
    plan_flatten, plan_flatten_filtered,
};

const BOTH: [Rules; 2] = [Rules::Iso, Rules::Pdfium];

/// Numbers, as an array.
fn numbers(of: [i64; 4]) -> Object {
    Object::from(of.map(Object::from).to_vec())
}

/// An annotation of `subtype` with `more`'s entries.
fn of(subtype: &str, more: Dict) -> Dict {
    let mut annot = dict! { "Subtype" => Object::name(subtype), "Rect" => numbers([0, 0, 20, 20]) };
    for (key, value) in more.iter() {
        annot.set(key, value.clone());
    }
    annot
}

/// The first action of a chain one longer than is read.
fn past_the_cap(store: &mut Store) -> ObjectId {
    let act = || dict! { "S" => Object::name("Named"), "N" => Object::name("NextPage") };
    let mut first = store.put(act());
    for _ in 0..pdf_semantics::ACTION_CHAIN {
        let mut before = act();
        before.set("Next", first);
        first = store.put(before);
    }
    first
}

/// An appearance's form.
fn form(store: &mut Store) -> ObjectId {
    let form = dict! { "Subtype" => Object::name("Form"), "BBox" => numbers([0, 0, 20, 20]) };
    store.put_stream(form, b"0 0 20 20 re f".to_vec())
}

/// `store`'s objects, those of `unread` not reading.
fn without<'m>(store: &'m Store, unread: &[(ObjectId, Why)]) -> Unreads<'m> {
    Unreads {
        objects: &store.objects,
        unread: BTreeMap::from_iter(unread.iter().copied()),
    }
}

fn refs(ids: &[ObjectId]) -> Vec<Object> {
    ids.iter().copied().map(Object::from).collect()
}

fn plan(objects: &Unreads<'_>, page: &Dict, rules: Rules) -> Result<FlattenPlan, Error> {
    let budget = &mut Budget::default();
    plan_flatten(
        objects,
        page,
        None,
        None,
        rules,
        FlattenOpts::DEFAULT,
        budget,
    )
}

/// The page's `/Annots` once `plan` is applied, none where there are none
/// left; and whether anything was written.
fn applied(
    objects: &Unreads<'_>,
    page: &Dict,
    plan: &FlattenPlan,
    rules: Rules,
) -> (Option<Vec<Object>>, bool) {
    let id = ObjectId::new(5_000, 0);
    let mut store = Overlay::new(objects, id.number);
    store.put(id, Object::from(page.clone()));
    plan.apply(&mut store, id, rules, Balance::default())
        .unwrap();
    let written = store.lookup(id).unwrap().unwrap().as_dict().unwrap();
    let annots = written.get(b"Annots").and_then(Object::as_array);
    (annots.map(<[Object]>::to_vec), store.puts().len() > 1)
}

/// Each annotation that doesn't read is said in its place, with its slot, its
/// object and why, and the others are read as they are without it; the reads
/// that fail whole fail with the first of them. A password's and the byte
/// source's failures are the call's.
#[test]
fn an_annotation_that_doesnt_read_leaves_the_others() {
    let mut store = Store::default();
    let chain = past_the_cap(&mut store);
    let square = store.put(of("Square", dict! {}));
    let capped = store.put(of("Circle", dict! {}));
    let icon = store.put(Object::from(1));
    let widget = store.put(of("Widget", dict! { "MK" => dict! { "I" => icon } }));
    let long = Object::from(of("Link", dict! { "A" => chain }));
    let page = dict! {
        "Annots" => vec![
            Object::from(square),
            long,
            Object::from(capped),
            Object::from(widget),
            Object::from(of("Ink", dict! {})),
        ],
    };
    for rules in BOTH {
        for why in [
            Why::Capped,
            Why::Bounds,
            Why::Filter,
            Why::Limit,
            Why::Damaged,
        ] {
            let objects = without(&store, &[(capped, why), (icon, Why::Capped)]);
            let budget = &mut Budget::default();
            let read = page_annots_each(&objects, &page, None, rules, budget, &mut ()).unwrap();
            let slots: Vec<_> = (read.iter())
                .map(|read| match read {
                    Ok(annot) => (annot.index().unwrap(), annot.id(), None),
                    Err(one) => (one.index, one.id, Some(&one.error)),
                })
                .collect();
            let mut expected = vec![
                (0, Some(square), None),
                (1, None, Some(Error::Limit(Cap::ActionChain))),
                (2, Some(capped), None),
                (3, Some(widget), None),
                (4, None, None),
            ];
            // What the file broke is no annotation, told: nothing is said of
            // it here.
            if why == Why::Damaged {
                expected.remove(2);
            }
            assert_eq!(slots.len(), expected.len(), "{why:?}");
            for (slot, expected) in slots.iter().zip(&expected) {
                assert_eq!((slot.0, slot.1), (expected.0, expected.1), "{why:?}");
                let unreadable = |id, why| matches!(slot.2, Some(Error::Unreadable(u)) if u.id == id && u.why == why);
                match slot.0 {
                    1 => assert_eq!(slot.2, expected.2.as_ref()),
                    2 => assert!(unreadable(capped, why), "{slot:?}"),
                    3 => assert!(unreadable(icon, Why::Capped), "{slot:?}"),
                    _ => assert_eq!(slot.2, None),
                }
            }
            let budget = &mut Budget::default();
            let whole = page_annots(&objects, &page, None, rules, budget);
            assert_eq!(whole, Err(Error::Limit(Cap::ActionChain)));
        }
        for why in [Why::Locked, Why::Source] {
            for unread in [capped, icon] {
                let objects = without(&store, &[(unread, why)]);
                let budget = &mut Budget::default();
                let read = page_annots_each(&objects, &page, None, rules, budget, &mut ());
                assert!(matches!(read, Err(Error::Unreadable(u)) if u.why == why));
                let failed = plan(&objects, &page, rules);
                assert!(matches!(failed, Err(Error::Unreadable(u)) if u.why == why));
            }
        }
    }
}

/// With every annotation read, what's read one at a time is what's read
/// whole, and what's told is the same.
#[test]
fn a_page_that_reads_is_read_alike_both_ways() {
    let mut store = Store::default();
    let square = store.put(of("Square", dict! { "F" => Object::text("wrong") }));
    let page = dict! {
        "Annots" => vec![
            Object::from(square),
            Object::from(ObjectId::new(99, 0)),
            Object::from(3),
            Object::from(square),
            Object::from(of("Text", dict! {})),
        ],
    };
    for rules in BOTH {
        let (mut each_told, mut told) = (Vec::new(), Vec::new());
        let (objects, mut budgets) = (&store.objects, [(); 2].map(|()| Budget::default()));
        let [first, second] = &mut budgets;
        let each = page_annots_each(objects, &page, None, rules, first, &mut each_told);
        let whole = page_annots_with(objects, &page, None, rules, second, &mut told);
        let each: Result<Vec<_>, _> = each.unwrap().into_iter().collect();
        assert_eq!(each.unwrap(), whole.unwrap());
        assert_eq!(each_told, told);
        assert!(told.len() >= 4);
    }
}

/// An annotation that doesn't read spends the work its longest action chains
/// could have: many of them run the call's out, and don't cost it theirs for
/// nothing.
#[test]
fn annotations_that_dont_read_spend_the_calls_work() {
    let mut store = Store::default();
    let chain = past_the_cap(&mut store);
    let link = Object::from(of("Link", dict! { "A" => chain }));
    let page = dict! { "Annots" => vec![link; 10] };
    let read = |work: u64| {
        let mut budget = Bounds::DEFAULT.with_work(work).budget();
        page_annots_each(
            &store.objects,
            &page,
            None,
            Rules::Pdfium,
            &mut budget,
            &mut (),
        )
        .map(|read| read.len())
    };
    // Beside the chain's actions, the one past the cap among them.
    let each = 21 * pdf_semantics::ACTION_CHAIN as u64 + 1;
    assert_eq!(read(10 + 10 * each), Ok(10));
    assert!(matches!(read(9 + 10 * each), Err(Error::Budget(_))));
}

/// A page is flattened with the annotations that don't read left on it, each
/// with its pop-up, by the pop-up's `/Parent` or its own `/Popup`, and
/// listed; `select` is asked about none of them, and the plan written takes
/// out what it says alone.
#[test]
fn a_flattening_keeps_what_doesnt_read_and_its_pop_up() {
    let mut store = Store::default();
    let chain = past_the_cap(&mut store);
    let form = form(&mut store);
    let ap = || dict! { "N" => form };
    let square = store.put(of("Square", dict! { "AP" => ap() }));
    let named = store.put(of("Popup", dict! {}));
    let more = dict! { "A" => chain, "AP" => ap(), "Popup" => named };
    let widget = store.put(of("Widget", more));
    let capped = store.put(of("Circle", dict! { "AP" => ap() }));
    let of_widget = store.put(of("Popup", dict! { "Parent" => widget }));
    let of_capped = store.put(of("Popup", dict! { "Parent" => capped }));
    let of_square = store.put(of("Popup", dict! { "Parent" => square }));
    let dangling = ObjectId::new(4_000, 0);
    let listed = [
        of_widget, square, widget, dangling, named, of_capped, capped, of_square,
    ];
    let page = dict! { "Annots" => refs(&listed) };
    let objects = without(&store, &[(capped, Why::Capped)]);
    for rules in BOTH {
        let mut asked = Vec::new();
        let plan = plan_flatten_filtered(
            &objects,
            &page,
            None,
            None,
            rules,
            FlattenOpts::DEFAULT,
            |annot| {
                asked.extend(annot.id());
                true
            },
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(asked, [square, of_square]);
        assert_eq!(plan.removed_ids, [square, of_square]);
        assert_eq!((plan.drawn_count, plan.removed_count), (1, 2));
        let kept = refs(&[of_widget, widget, named, of_capped, capped]);
        assert_eq!(plan.kept_annots, kept);
        let unread: Vec<_> = plan.unread.iter().map(|one| (one.index, one.id)).collect();
        assert_eq!(unread, [(2, Some(widget)), (6, Some(capped))]);
        assert_eq!(plan.unread[0].error, Error::Limit(Cap::ActionChain));
        assert!(format!("{plan:?}").contains("unread: 2"));
        assert_eq!(applied(&objects, &page, &plan, rules), (Some(kept), true));
    }
}

/// A page with no annotation but those that don't read says so still, and
/// nothing is written of it.
#[test]
fn a_page_of_nothing_that_reads_lists_what_it_keeps() {
    let mut store = Store::default();
    let chain = past_the_cap(&mut store);
    let link = store.put(of("Link", dict! { "A" => chain }));
    let popup = store.put(of("Popup", dict! { "Parent" => link }));
    for listed in [&[link][..], &[link, popup]] {
        let page = dict! { "Annots" => refs(listed) };
        for rules in BOTH {
            let objects = without(&store, &[]);
            let plan = plan(&objects, &page, rules).unwrap();
            assert_eq!(plan.unread.len(), 1);
            assert_eq!(plan.unread[0].id, Some(link));
            assert_eq!(plan.kept_annots, refs(listed));
            assert!(!plan.changed());
            let there = Some(refs(listed));
            assert_eq!(applied(&objects, &page, &plan, rules), (there, false));
        }
    }
}

/// An annotation whose appearance's box doesn't read is kept as one that
/// doesn't read itself is, its pop-up too, though that's listed first and was
/// to go; the others are drawn. A redaction mark's, where marks are drawn, is
/// no other. A password's failure there is the call's.
#[test]
fn an_appearance_that_doesnt_read_keeps_its_annotation() {
    let mut store = Store::default();
    let good = form(&mut store);
    let bbox = store.put(numbers([0, 0, 20, 20]));
    let form = dict! { "Subtype" => Object::name("Form"), "BBox" => bbox };
    let bad = store.put_stream(form, b"0 0 20 20 re f".to_vec());
    for subtype in ["Stamp", "Redact"] {
        let objects = store.objects.clone();
        let mut store = Store::default();
        store.objects = objects;
        let mut put = |n: u32, annot: Dict| {
            let id = ObjectId::new(n, 0);
            store.objects.insert(id, Object::from(annot));
            id
        };
        let (stamp, popup) = (ObjectId::new(20, 0), ObjectId::new(21, 0));
        put(
            20,
            of(
                subtype,
                dict! { "AP" => dict! { "N" => bad }, "Popup" => popup },
            ),
        );
        put(21, of("Popup", dict! {}));
        let square = put(22, of("Square", dict! { "AP" => dict! { "N" => good } }));
        let page = dict! { "Annots" => refs(&[popup, stamp, square]) };
        let opts = FlattenOpts::DEFAULT.with_redactions(true);
        for rules in BOTH {
            let planned = |why| {
                let objects = without(&store, &[(bbox, why)]);
                let budget = &mut Budget::default();
                plan_flatten(&objects, &page, None, None, rules, opts, budget)
            };
            let plan = planned(Why::Capped).unwrap();
            assert_eq!(plan.kept_annots, refs(&[popup, stamp]));
            assert_eq!(plan.removed_ids, [square]);
            assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
            assert_eq!(plan.xobject_bindings.len(), 1);
            let [one] = &plan.unread[..] else {
                panic!("one that doesn't read");
            };
            assert_eq!((one.index, one.id), (1, Some(stamp)));
            assert!(matches!(&one.error, Error::Unreadable(u) if u.id == bbox));
            let objects = without(&store, &[(bbox, Why::Capped)]);
            let kept = Some(refs(&[popup, stamp]));
            assert_eq!(applied(&objects, &page, &plan, rules), (kept, true));
            let failed = planned(Why::Locked);
            assert!(matches!(failed, Err(Error::Unreadable(u)) if u.why == Why::Locked));
        }
    }
}

/// What doesn't read is listed in the page's order, whether it was the
/// annotation or its appearance that didn't.
#[test]
fn what_doesnt_read_is_listed_in_the_pages_order() {
    let mut store = Store::default();
    let chain = past_the_cap(&mut store);
    let bbox = store.put(numbers([0, 0, 20, 20]));
    let form = dict! { "Subtype" => Object::name("Form"), "BBox" => bbox };
    let bad = store.put_stream(form, b"0 0 20 20 re f".to_vec());
    let stamp = || Object::from(of("Stamp", dict! { "AP" => dict! { "N" => bad } }));
    let link = Object::from(of("Link", dict! { "A" => chain }));
    let page = dict! { "Annots" => vec![stamp(), link, stamp()] };
    for rules in BOTH {
        let plan = plan(&without(&store, &[(bbox, Why::Capped)]), &page, rules).unwrap();
        let slots: Vec<_> = plan.unread.iter().map(|one| one.index).collect();
        assert_eq!(slots, [0, 1, 2]);
        assert_eq!(plan.kept_annots.len(), 3);
    }
}

/// One listed twice is kept as one that reads is: by ISO's rules its second
/// mention goes, and by PDFium's both are annotations, and both listed.
#[test]
fn an_annotation_that_doesnt_read_listed_twice_is_kept_once_by_iso() {
    let mut store = Store::default();
    let chain = past_the_cap(&mut store);
    let square = store.put(of("Square", dict! {}));
    let link = store.put(of("Link", dict! { "A" => chain }));
    let page = dict! { "Annots" => refs(&[link, square, link]) };
    let objects = without(&store, &[]);
    for (rules, kept) in [(Rules::Iso, &[link][..]), (Rules::Pdfium, &[link, link])] {
        let plan = plan(&objects, &page, rules).unwrap();
        assert_eq!(plan.unread.len(), kept.len());
        assert_eq!(plan.kept_annots, refs(kept));
        let there = applied(&objects, &page, &plan, rules);
        assert_eq!(there.0, Some(refs(kept)));
    }
    // One whose object is what doesn't read isn't known to be one annotation:
    // each mention is kept.
    let objects = without(&store, &[(link, Why::Capped)]);
    for rules in BOTH {
        let plan = plan(&objects, &page, rules).unwrap();
        assert_eq!(plan.unread.len(), 2);
        assert_eq!(plan.kept_annots, refs(&[link, link]));
    }
}
