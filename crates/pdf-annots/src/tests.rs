//! Unit, invariant, resource-cap, and hygiene tests for `pdf-annots`.

use std::collections::{BTreeMap, HashMap};

use pdf_content_streams::Color;
use pdf_gfx::{Matrix, Point, Rect};
use pdf_objects::limits::{Bounds, Budget, BudgetExhausted};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::store::{ObjectStore, Overlay, Stored};
use pdf_objects::{Dict, Form, Object, ObjectId, Resolve, Str, Stream, Value, Why, dict};
use pdf_semantics::pages;

use crate::{
    Action, AdditionalActions, Annot, AnnotColor, AnnotFlags, AnnotMut, AnnotSubtype, AnnotThread,
    AppearanceChars, AppearanceEntry, AppearanceMode, Appearances, AttachmentIcon, Border,
    BorderStyle, BuiltAnnot, Cap, CaretAnnot, CaretSymbol, DefaultAppearance, Dest, DestFit,
    DestNameKind, DestTable, Error, ExplicitDest, Fault, FileAttachmentAnnot, FlattenOpts,
    FlattenPlan, FlattenTarget, FreeTextAnnot, FreeTextIntent, HighlightMode, InkAnnot, LineAnnot,
    LineEnding, LineIntent, LinkAnnot, MarkedState, MarkupInfo, NamedAction, OpenAction,
    PageTarget, PaintStyle, PolyAnnot, PolyIntent, PolyKind, PopupAnnot, QuadPoints, Quadding,
    REPLY_DEPTH, RedactAnnot, RedactMark, ReplyKind, ResolvedDest, ReviewState, ShapeAnnot,
    ShapeKind, StampAnnot, StampName, SynthesizedAp, TabOrder, TextAnnot, TextIcon,
    TextMarkupAnnot, TextMarkupKind, TypedAnnot, WidgetAnnot, fuzz, page_annots, page_annots_with,
    page_tabs, placement_matrix, plan_flatten, plan_flatten_filtered, push_page_annot,
    resolve_dest, resolve_threads, stream_placement_matrix, synth_annot, synth_free_text,
    synth_redact,
};

#[derive(Default)]
pub(crate) struct Store {
    pub(crate) objects: BTreeMap<ObjectId, Object>,
    next: u32,
}

impl Store {
    pub(crate) fn put(&mut self, obj: impl Into<Object>) -> ObjectId {
        self.next += 1;
        let id = ObjectId::new(self.next, 0);
        self.objects.insert(id, obj.into());
        id
    }

    pub(crate) fn put_stream(&mut self, dict: Dict, bytes: Vec<u8>) -> ObjectId {
        self.put(Object::from(Stream::new(dict, bytes)))
    }
}

/// A stream of `dict` and `bytes`, as an object.
pub(crate) fn stream_object(dict: Dict, bytes: Vec<u8>) -> Object {
    Object::from(Stream::new(dict, bytes))
}

/// Annotation `annot` put on the `/Annots` of the page whose dictionary is
/// object `page` of `store`, as a caller that adds one of its own does.
pub(crate) fn pushed<S: ObjectStore + ?Sized>(store: &mut S, page: ObjectId, annot: ObjectId) {
    let mut object = store.lookup(page).unwrap().unwrap().clone();
    assert!(push_page_annot(object.as_dict_mut().unwrap(), annot));
    store.put(page, object);
}

/// That object `form` of `objects`, an appearance [`SynthesizedAp::apply`]
/// wrote, is `ap`'s [`SynthesizedAp::to_stream`] but for its `/Resources`,
/// where each resource it needs is bound by reference: to the object it
/// names where it's one already written, else to an object of its own, which
/// holds it whole where it's one object that names no other.
pub(crate) fn written_as_objects<'o>(
    objects: impl Resolve<'o>,
    form: ObjectId,
    ap: &SynthesizedAp,
) {
    use pdf_content_streams::ResBody;

    let form = objects.resolve(form).unwrap().unwrap().as_stream().unwrap();
    let mut dict = form.dict.clone();
    let resources = dict.remove(b"Resources");
    let mut shape = ap.to_stream();
    shape.dict.remove(b"Resources");
    assert_eq!((&dict, &form.data), (&shape.dict, &shape.data));
    assert_eq!(resources.is_some(), !ap.needs.0.is_empty());
    for need in &ap.needs.0 {
        let category = (resources.as_ref().and_then(Object::as_dict))
            .and_then(|resources| resources.get(need.kind.key())?.as_dict())
            .unwrap();
        let bound = category.get(&need.name).and_then(Object::as_reference);
        let bound = bound.unwrap();
        match need.res.body() {
            ResBody::Written(id) => assert_eq!(bound, *id),
            ResBody::Objects(of) => {
                let put = objects.resolve(bound).unwrap().unwrap();
                if let [one] = &of[..]
                    && one.references().next().is_none()
                {
                    assert_eq!(put, one);
                }
            }
            other => panic!("{other:?}"),
        }
    }
}

#[test]
fn public_types_are_send_and_sync() {
    fn check<T: Send + Sync>() {}
    check::<Cap>();
    check::<Error>();
    check::<Fault>();
    check::<AnnotFlags>();
    check::<AnnotColor>();
    check::<BorderStyle>();
    check::<Border>();
    check::<PaintStyle>();
    check::<LineEnding>();
    check::<Quadding>();
    check::<AppearanceChars>();
    check::<DefaultAppearance>();
    check::<AppearanceMode>();
    check::<AppearanceEntry>();
    check::<Appearances>();
    check::<PageTarget>();
    check::<DestFit>();
    check::<ExplicitDest>();
    check::<DestNameKind>();
    check::<Dest>();
    check::<ResolvedDest>();
    check::<DestTable>();
    check::<NamedAction>();
    check::<Action>();
    check::<AdditionalActions>();
    check::<AnnotSubtype>();
    check::<TextIcon>();
    check::<TextAnnot>();
    check::<crate::AnnotState>();
    check::<crate::UnreadAnnot>();
    check::<HighlightMode>();
    check::<LinkAnnot>();
    check::<FreeTextIntent>();
    check::<FreeTextAnnot>();
    check::<TextMarkupKind>();
    check::<TextMarkupAnnot>();
    check::<LineIntent>();
    check::<LineAnnot>();
    check::<ShapeKind>();
    check::<ShapeAnnot>();
    check::<PolyKind>();
    check::<PolyIntent>();
    check::<PolyAnnot>();
    check::<InkAnnot>();
    check::<StampName>();
    check::<StampAnnot>();
    check::<CaretSymbol>();
    check::<CaretAnnot>();
    check::<PopupAnnot>();
    check::<AttachmentIcon>();
    check::<FileAttachmentAnnot>();
    check::<RedactAnnot>();
    check::<WidgetAnnot>();
    check::<TypedAnnot>();
    check::<ReplyKind>();
    check::<crate::ReplyTarget>();
    check::<MarkedState>();
    check::<ReviewState>();
    check::<AnnotThread>();
    check::<TabOrder>();
    check::<MarkupInfo>();
    check::<QuadPoints>();
    check::<Annot<'static>>();
    check::<OpenAction>();
    check::<SynthesizedAp>();
    check::<BuiltAnnot>();
    check::<FlattenTarget>();
    check::<FlattenOpts>();
    check::<FlattenPlan>();
}

#[test]
fn fuzz_seeds_pass_all_invariants() {
    for seed in fuzz::SEEDS {
        fuzz::check(seed);
    }
}

/// A line's and a polygon's or polyline's `/IT` is read by name, reached
/// through a reference too, a name no table has kept as written, and an
/// absent one is none.
#[test]
fn a_line_s_and_a_poly_s_intent_is_read() {
    let mut store = Store::default();
    let it = store.put(Object::name("PolyLineDimension"));
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(100),
            Object::from(100),
        ]
    };
    let l = || {
        vec![
            Object::from(10),
            Object::from(20),
            Object::from(80),
            Object::from(90),
        ]
    };
    let v = || {
        vec![
            Object::from(10),
            Object::from(10),
            Object::from(50),
            Object::from(90),
            Object::from(90),
            Object::from(10),
        ]
    };
    let line = |intent: Option<Object>| {
        let mut d = dict! { "Subtype" => Object::name("Line"), "Rect" => rect(), "L" => l() };
        if let Some(intent) = intent {
            d.set("IT", intent);
        }
        d
    };
    let poly = |subtype: &str, intent: Option<Object>| {
        let mut d =
            dict! { "Subtype" => Object::name(subtype), "Rect" => rect(), "Vertices" => v() };
        if let Some(intent) = intent {
            d.set("IT", intent);
        }
        d
    };
    let lines = [
        (
            line(Some(Object::name("LineArrow"))),
            Some(LineIntent::Arrow),
        ),
        (
            line(Some(Object::name("LineDimension"))),
            Some(LineIntent::Dimension),
        ),
        (
            line(Some(Object::name("LineCallout"))),
            Some(LineIntent::Other(Box::from(&b"LineCallout"[..]))),
        ),
        (line(None), None),
    ];
    for (dict, want) in &lines {
        let annot = Annot::from_dict(
            &store.objects,
            dict,
            None,
            Rules::Pdfium,
            &mut Budget::default(),
        )
        .unwrap();
        let TypedAnnot::Line(view) = annot.typed() else {
            panic!("expected Line");
        };
        assert_eq!(view.intent, *want);
        if let Some(intent) = &view.intent {
            assert_eq!(LineIntent::from_name(intent.as_bytes()), *intent);
        }
    }
    let polys = [
        (
            poly("Polygon", Some(Object::name("PolygonCloud"))),
            Some(PolyIntent::Cloud),
        ),
        (
            poly("Polygon", Some(Object::name("PolygonDimension"))),
            Some(PolyIntent::PolygonDimension),
        ),
        (
            poly("PolyLine", Some(Object::from(it))),
            Some(PolyIntent::LineDimension),
        ),
        (poly("PolyLine", None), None),
    ];
    for (dict, want) in &polys {
        let annot = Annot::from_dict(
            &store.objects,
            dict,
            None,
            Rules::Pdfium,
            &mut Budget::default(),
        )
        .unwrap();
        let TypedAnnot::Poly(view) = annot.typed() else {
            panic!("expected Poly");
        };
        assert_eq!(view.intent, *want);
        assert_eq!(view.vertices.len(), 3);
        if let Some(intent) = &view.intent {
            assert_eq!(PolyIntent::from_name(intent.as_bytes()), *intent);
        }
    }
    // An intent name no table has is told by its length alone.
    let other = format!("{:?}", LineIntent::Other(Box::from(&b"Secret"[..])));
    assert!(!other.contains("Secret"), "{other}");
    let other = format!("{:?}", PolyIntent::Other(Box::from(&b"Secret"[..])));
    assert!(!other.contains("Secret"), "{other}");
}

#[test]
fn subtypes_borders_da_and_encrypted_string_locked_error() {
    let mut store = Store::default();
    let ft = store.put(dict! {
        "Subtype" => Object::name("FreeText"),
        "Rect" => vec![Object::from(100), Object::from(200), Object::from(50), Object::from(120)],
        "DA" => Object::text("/Helv 14 Tf 0.25 0.5 0.75 rg"),
        "Q" => 2,
        "IT" => Object::name("FreeTextCallout"),
        "CL" => vec![
            Object::from(30), Object::from(110),
            Object::from(45), Object::from(140),
            Object::from(50), Object::from(140),
        ],
        "LE" => Object::name("ClosedArrow"),
        "BS" => dict! {
            "W" => 2.5,
            "S" => Object::name("D"),
            "D" => vec![Object::from(6), Object::from(3)],
        },
        "BE" => dict! {
            "S" => Object::name("C"),
            "I" => 1.5,
        },
    });
    let line = store.put(dict! {
        "Subtype" => Object::name("Line"),
        "Rect" => vec![Object::from(0), Object::from(0), Object::from(100), Object::from(100)],
        "L" => vec![Object::from(10), Object::from(20), Object::from(80), Object::from(90)],
        "LE" => vec![Object::name("Circle"), Object::name("OpenArrow")],
        "IC" => vec![Object::from(1.0), Object::from(0.0), Object::from(0.0)],
        "Cap" => true,
        "Border" => vec![Object::from(2), Object::from(4), Object::from(1.5)],
    });
    let page = dict! {
        "Tabs" => Object::name("S"),
        "Annots" => vec![Object::from(ft), Object::from(line)],
    };

    assert_eq!(
        page_tabs(&store.objects, &page, None, Rules::Iso, &mut ()).unwrap(),
        Some(TabOrder::Structure)
    );
    let annots = page_annots(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(annots.len(), 2);
    assert_eq!(annots[0].rect(), Rect::new(50.0, 120.0, 100.0, 200.0));
    assert_eq!(annots[0].raw_rect(), [100.0, 200.0, 50.0, 120.0]);
    assert_eq!(annots[0].border().width, 2.5);
    assert_eq!(annots[0].border().style, BorderStyle::Dashed);
    assert_eq!(annots[0].border().dash, vec![6.0, 3.0]);
    assert_eq!(annots[0].border().cloudy_intensity, Some(1.5));

    let TypedAnnot::FreeText(ft_view) = annots[0].typed() else {
        panic!("expected FreeText");
    };
    let da = ft_view.da.as_ref().unwrap();
    assert_eq!(da.font_name.as_deref(), Some(&b"Helv"[..]));
    assert_eq!(da.font_size, Some(14.0));
    assert_eq!(da.color, Some(Color::Rgb([0.25, 0.5, 0.75])));
    let reparsed = DefaultAppearance::parse(&da.to_bytes(), &mut Budget::default()).unwrap();
    assert_eq!(reparsed, *da);
    assert_eq!(ft_view.quadding, Quadding::Right);
    assert_eq!(ft_view.intent, FreeTextIntent::Callout);
    assert_eq!(ft_view.callout_line.len(), 3);
    assert_eq!(ft_view.line_ending, LineEnding::ClosedArrow);

    let TypedAnnot::Line(line_view) = annots[1].typed() else {
        panic!("expected Line");
    };
    assert_eq!(
        line_view.endpoints,
        Some((Point::new(10.0, 20.0), Point::new(80.0, 90.0)))
    );
    assert_eq!(
        line_view.endings,
        (LineEnding::Circle, LineEnding::OpenArrow)
    );
    assert!(line_view.caption);
    assert_eq!(annots[1].legacy_border(), Some([2.0, 4.0, 1.5]));
    assert_eq!(line_view.intent, None);

    // Encrypted string without password must fail with `Why::Locked`.
    let mut locked_dict = dict! {
        "Subtype" => Object::name("Text"),
        "Rect" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
    };
    locked_dict.set(
        "Contents",
        Object::from(Value::String(
            Str::Encrypted(vec![1, 2, 3].into()),
            Some(Form::Literal),
        )),
    );
    let err = Annot::from_dict(
        &store.objects,
        &locked_dict,
        Some(ObjectId::new(99, 0)),
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Unreadable(u) if u.why == Why::Locked));
}

/// An annotation's appearances are read alone: what the whole annotation
/// gives for the same dictionary, and still there when its action chain is
/// past the cap that refuses the annotation whole.
#[test]
fn appearances_are_read_alone_past_a_cap_on_the_rest() {
    let mut store = Store::default();
    let form = |store: &mut Store| {
        store.put_stream(
            dict! {
                "Subtype" => Object::name("Form"),
                "BBox" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
            },
            b"0 0 10 10 re f".to_vec(),
        )
    };
    let (off, yes) = (form(&mut store), form(&mut store));
    let ap = store.put(dict! { "N" => dict! { "Off" => off, "Yes" => yes } });
    let widget = |action: Option<ObjectId>| {
        let mut d = dict! {
            "Subtype" => Object::name("Widget"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
            "AS" => Object::name("Yes"),
            "AP" => ap,
        };
        if let Some(action) = action {
            d.set("A", action);
        }
        d
    };

    let plain = widget(None);
    let whole = Annot::from_dict(
        &store.objects,
        &plain,
        None,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap();
    let alone = Appearances::read(&store.objects, &plain, None, Rules::Pdfium)
        .unwrap()
        .expect("an /AP");
    assert_eq!(Some(&alone), whole.appearances());
    assert_eq!(alone.stream(AppearanceMode::Normal, true, false), Some(yes));

    // A chain of actions one past the cap, each the next's `/Next`.
    let mut next = None;
    for _ in 0..=pdf_semantics::ACTION_CHAIN {
        let mut action = dict! { "S" => Object::name("Named"), "N" => Object::name("NextPage") };
        if let Some(next) = next {
            action.set("Next", next);
        }
        next = Some(store.put(action));
    }
    let chained = widget(next);
    let err = Annot::from_dict(
        &store.objects,
        &chained,
        None,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap_err();
    assert_eq!(err, Error::Limit(Cap::ActionChain));
    let read = Appearances::read(&store.objects, &chained, None, Rules::Pdfium).unwrap();
    assert_eq!(read, Some(alone));

    // Neither `/AP` nor `/AS`: none.
    let bare = dict! { "Subtype" => Object::name("Square") };
    let read = Appearances::read(&store.objects, &bare, None, Rules::Pdfium).unwrap();
    assert_eq!(read, None);
}

#[test]
fn appearance_states_and_section_12_5_5_placement_matrix() {
    let mut store = Store::default();
    let off_id = store.put_stream(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
        },
        b"0 g 0 0 10 10 re S".to_vec(),
    );
    let yes_id = store.put_stream(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(20), Object::from(10)],
            "Matrix" => vec![
                Object::from(2), Object::from(0),
                Object::from(0), Object::from(2),
                Object::from(10), Object::from(20),
            ],
        },
        b"0 g 0 0 20 10 re f".to_vec(),
    );
    let widget = dict! {
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(100), Object::from(200), Object::from(180), Object::from(240)],
        "AS" => Object::name("Yes"),
        "AP" => dict! {
            "N" => dict! {
                "Off" => off_id,
                "Yes" => yes_id,
            },
        },
    };
    let annot = Annot::from_dict(
        &store.objects,
        &widget,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    let ap = annot.appearances().unwrap();
    assert_eq!(ap.stream(AppearanceMode::Normal, true, false), Some(yes_id));
    // Rollover falls back to Normal when `fallback_to_normal = true`.
    assert_eq!(
        ap.stream(AppearanceMode::Rollover, true, true),
        Some(yes_id)
    );

    // Transformed BBox: `[0,0,20,10]` under `scale(2,2) + translate(10,20)` = `[10, 20, 50, 40]` (40x20).
    // Placed onto `annot_rect = [100, 200, 180, 240]` (80x40) -> `sx = 2, sy = 2`:
    // `tx = 100 - 10*2 = 80`, `ty = 200 - 20*2 = 160`!
    let (_, form_mat, place) =
        stream_placement_matrix(&store.objects, yes_id, annot.rect(), Rules::Iso)
            .unwrap()
            .unwrap();
    assert_eq!(
        place,
        Matrix {
            a: 2.0,
            b: 0.0,
            c: 0.0,
            d: 2.0,
            e: 80.0,
            f: 160.0,
        }
    );
    let combined = form_mat.then(place);
    assert_eq!(
        combined.apply_rect(Rect::new(0.0, 0.0, 20.0, 10.0)),
        annot.rect()
    );
    assert_eq!(
        placement_matrix(
            Rect::new(5.0, 5.0, 5.0, 10.0),
            Matrix::IDENTITY,
            annot.rect()
        ),
        None
    );
}

#[test]
fn dest_iso_vs_pdfium_action_cycle_and_reply_threads() {
    let mut store = Store::default();
    let p1 = ObjectId::new(10, 0);
    let p2 = ObjectId::new(11, 0);
    let pages_id = ObjectId::new(9, 0);
    store.objects.insert(
        pages_id,
        Object::from(dict! {
            "Type" => Object::name("Pages"),
            "Kids" => vec![Object::from(p1), Object::from(p2)],
            "Count" => 2,
            "MediaBox" => vec![Object::from(0), Object::from(0), Object::from(200), Object::from(200)],
        }),
    );
    store.objects.insert(
        p1,
        Object::from(dict! { "Type" => Object::name("Page"), "Parent" => pages_id }),
    );
    store.objects.insert(
        p2,
        Object::from(dict! { "Type" => Object::name("Page"), "Parent" => pages_id }),
    );

    let catalog = dict! {
        "Type" => Object::name("Catalog"),
        "Pages" => pages_id,
        "Names" => dict! {
            "Dests" => dict! {
                "Names" => vec![
                    Object::text("in_tree"),
                    Object::from(dict! { "D" => vec![Object::from(p2), Object::name("Fit")] }),
                ],
            },
        },
        "Dests" => dict! {
            "in_dict" => vec![Object::from(p1), Object::name("XYZ"), Object::from(12), Object::from(34), Object::null()],
        },
    };

    let table = pages::pages(&store.objects, &catalog, Rules::Pdfium, &mut ()).unwrap();

    // Cross-boundary `/Name` in `/Names/Dests`: rejected under `Rules::Iso`, accepted under `Rules::Pdfium` with fault.
    let cross_dest = Dest::Named {
        name: b"in_tree".to_vec(),
        kind: DestNameKind::Name,
    };
    assert_eq!(
        resolve_dest(
            &store.objects,
            Some(&catalog),
            &table,
            &cross_dest,
            Rules::Iso,
            &mut Budget::default(),
            &mut ()
        )
        .unwrap(),
        None
    );
    let mut dfaults = Vec::new();
    let pdfium_res = resolve_dest(
        &store.objects,
        Some(&catalog),
        &table,
        &cross_dest,
        Rules::Pdfium,
        &mut Budget::default(),
        &mut dfaults,
    )
    .unwrap()
    .unwrap();
    assert_eq!(pdfium_res.page_index, 1);
    assert_eq!(pdfium_res.fit, DestFit::Fit);
    assert!(
        dfaults
            .iter()
            .any(|(_, f)| *f == pdf_semantics::Fault::DestCrossResolved)
    );

    // Cyclic `/Next` action chain terminates cleanly with `Fault::Semantics(ActionInvalid)`.
    let act1 = ObjectId::new(20, 0);
    let act2 = ObjectId::new(21, 0);
    store.objects.insert(
        act1,
        Object::from(dict! {
            "S" => Object::name("URI"),
            "URI" => Object::text("https://a.example"),
            "Next" => act2,
        }),
    );
    store.objects.insert(
        act2,
        Object::from(dict! {
            "S" => Object::name("Named"),
            "N" => Object::name("NextPage"),
            "Next" => act1,
        }),
    );
    let link_dict = dict! {
        "Subtype" => Object::name("Link"),
        "Rect" => vec![Object::from(0), Object::from(0), Object::from(20), Object::from(20)],
        "A" => act1,
    };
    let mut afaults = Vec::new();
    let link_annot = Annot::from_dict_with(
        &store.objects,
        &link_dict,
        None,
        Rules::Pdfium,
        &mut Budget::default(),
        &mut afaults,
    )
    .unwrap();
    let TypedAnnot::Link(lnk) = link_annot.typed() else {
        panic!("expected Link");
    };
    assert_eq!(lnk.actions.len(), 2);
    assert!(
        afaults
            .iter()
            .any(|(_, f)| *f == Fault::Semantics(pdf_semantics::Fault::ActionInvalid))
    );

    // Reply threads + review state updates + popup exclusion.
    let root_id = store.put(dict! {
        "Subtype" => Object::name("Highlight"),
        "Rect" => vec![Object::from(10), Object::from(10), Object::from(50), Object::from(20)],
        "QuadPoints" => vec![
            Object::from(10), Object::from(20), Object::from(50), Object::from(20),
            Object::from(10), Object::from(10), Object::from(50), Object::from(10),
        ],
    });
    let reply_id = store.put(dict! {
        "Subtype" => Object::name("Text"),
        "Rect" => vec![Object::from(10), Object::from(10), Object::from(30), Object::from(30)],
        "IRT" => root_id,
        "Contents" => Object::text("Looks good"),
    });
    let state_id = store.put(dict! {
        "Subtype" => Object::name("Text"),
        "Rect" => vec![Object::from(10), Object::from(10), Object::from(30), Object::from(30)],
        "IRT" => root_id,
        "StateModel" => Object::text("Review"),
        "State" => Object::text("Completed"),
    });
    let group_id = store.put(dict! {
        "Subtype" => Object::name("Line"),
        "Rect" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
        "L" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
        "IRT" => root_id,
        "RT" => Object::name("Group"),
    });
    let popup_id = store.put(dict! {
        "Subtype" => Object::name("Popup"),
        "Rect" => vec![Object::from(60), Object::from(10), Object::from(160), Object::from(90)],
        "Parent" => root_id,
        "Open" => true,
    });
    let page_dict = dict! {
        "Annots" => vec![
            Object::from(root_id),
            Object::from(reply_id),
            Object::from(state_id),
            Object::from(group_id),
            Object::from(popup_id),
        ],
    };
    let page_list = page_annots(
        &store.objects,
        &page_dict,
        None,
        Rules::Pdfium,
        &mut Budget::default(),
    )
    .unwrap();
    let threads = resolve_threads(&page_list, &mut ());
    assert_eq!(threads.len(), 1);
    assert_eq!(threads[0].root_index, 0);
    assert_eq!(threads[0].replies, vec![1]);
    assert_eq!(threads[0].group_members, vec![3]);
    assert_eq!(threads[0].review, ReviewState::Completed);

    // Z-order QuadPoints uncrosses cleanly into a non-self-intersecting Quad,
    // and QuadPoints::from_quad / from_rect round-trip both axis-aligned and rotated quads.
    let zq = QuadPoints([10.0, 40.0, 50.0, 40.0, 10.0, 20.0, 50.0, 20.0]);
    assert_eq!(zq.bounds(), Rect::new(10.0, 20.0, 50.0, 40.0));
    let uq = zq.to_quad();
    assert_eq!(
        uq.0,
        [
            Point::new(10.0, 20.0),
            Point::new(50.0, 20.0),
            Point::new(50.0, 40.0),
            Point::new(10.0, 40.0),
        ]
    );
    assert_eq!(QuadPoints::from(uq), zq);
    assert_eq!(QuadPoints::from(Rect::new(10.0, 20.0, 50.0, 40.0)), zq);

    let rotated = pdf_gfx::Quad([
        Point::new(10.0, 10.0),
        Point::new(30.0, 20.0),
        Point::new(25.0, 30.0),
        Point::new(5.0, 20.0),
    ]);
    assert_eq!(QuadPoints::from_quad(rotated).to_quad(), rotated);

    // AnnotColor <-> pdf_content_streams::Color round-trip.
    for c in [
        pdf_content_streams::Color::Gray(0.4),
        pdf_content_streams::Color::rgb8([20, 40, 80]),
        pdf_content_streams::Color::Cmyk([0.1, 0.2, 0.3, 0.4]),
    ] {
        assert_eq!(AnnotColor::from(c).to_content_color(), Some(c));
    }
}

#[test]
fn builders_appearance_synthesis_and_page_flattening_roundtrip() {
    use pdf_objects::WithStreams;

    // The page, in a file of its own: what's built is applied over it.
    let page = ObjectId::new(1, 0);
    let file = BTreeMap::from([(
        page,
        Object::from(dict! {
            "Type" => Object::name("Page"),
            "Resources" => dict! {
                "XObject" => dict! {
                    "Fm0" => ObjectId::new(999, 0),
                },
            },
        }),
    )]);
    let mut store = Overlay::new(&file, 1);
    let mut written = HashMap::new();

    let border = Border::default();
    let da = DefaultAppearance::new(b"Helv".to_vec(), 11.0, Some(Color::Rgb([0.1, 0.2, 0.8])));

    let built_items = [
        BuiltAnnot::link_dest(
            Rect::new(10.0, 10.0, 60.0, 25.0),
            &Dest::fit(ObjectId::new(3, 0)),
        ),
        BuiltAnnot::link_uri(
            Rect::new(10.0, 30.0, 60.0, 45.0),
            b"https://example.org".to_vec(),
        ),
        BuiltAnnot::text_markup(
            TextMarkupKind::Highlight,
            &[QuadPoints([20.0, 70.0, 80.0, 70.0, 20.0, 56.0, 80.0, 56.0])],
            AnnotColor::Rgb([1.0, 0.95, 0.2]),
            0.6,
        ),
        BuiltAnnot::text_markup(
            TextMarkupKind::Squiggly,
            &[QuadPoints([20.0, 54.0, 80.0, 54.0, 20.0, 42.0, 80.0, 42.0])],
            AnnotColor::Rgb([0.9, 0.1, 0.1]),
            1.0,
        ),
        BuiltAnnot::shape(
            ShapeKind::Circle,
            Rect::new(100.0, 100.0, 160.0, 140.0),
            &PaintStyle::new(
                Some(AnnotColor::Rgb([0.0, 0.5, 0.0])),
                Some(AnnotColor::Rgb([0.8, 1.0, 0.8])),
            )
            .with_opacity(0.9),
        ),
        BuiltAnnot::line(
            Point::new(50.0, 200.0),
            Point::new(120.0, 230.0),
            (LineEnding::Circle, LineEnding::OpenArrow),
            &PaintStyle::new(
                Some(AnnotColor::Rgb([0.1, 0.1, 0.1])),
                Some(AnnotColor::Rgb([1.0, 0.0, 0.0])),
            ),
        ),
        BuiltAnnot::poly(
            PolyKind::Polygon,
            &[
                Point::new(200.0, 200.0),
                Point::new(240.0, 200.0),
                Point::new(220.0, 240.0),
            ],
            (LineEnding::None, LineEnding::None),
            &PaintStyle::new(Some(AnnotColor::Gray(0.2)), Some(AnnotColor::Gray(0.8))),
        ),
        BuiltAnnot::ink(
            &[vec![
                Point::new(300.0, 300.0),
                Point::new(310.0, 315.0),
                Point::new(325.0, 305.0),
            ]],
            AnnotColor::Rgb([0.0, 0.0, 0.8]),
            &border,
            1.0,
        ),
        BuiltAnnot::stamp(
            Rect::new(72.0, 500.0, 220.0, 548.0),
            StampName::Approved,
            None,
            AnnotColor::Rgb([0.1, 0.6, 0.2]),
            1.0,
        ),
        BuiltAnnot::text_note(
            Rect::new(300.0, 500.0, 324.0, 524.0),
            "Review note",
            TextIcon::Note,
            AnnotColor::Rgb([1.0, 0.9, 0.3]),
        ),
        BuiltAnnot::free_text(
            Rect::new(72.0, 600.0, 240.0, 650.0),
            "Hello PDF Annotations",
            &da,
            Quadding::Center,
            &PaintStyle::new(
                Some(AnnotColor::Gray(0.3)),
                Some(AnnotColor::Rgb([1.0, 1.0, 0.95])),
            ),
        ),
        BuiltAnnot::redact(
            Rect::new(72.0, 680.0, 200.0, 700.0),
            &[],
            AnnotColor::Gray(0.0),
            Some("REDACTED"),
            false,
            Some(&da),
            Quadding::Center,
        ),
    ];

    // The `/Redact` is the last built item. Each is put on the page's
    // `/Annots` after those before it.
    let mut redact_id = None;
    for b in built_items {
        let aid = b.apply(&mut store, page, &mut written).unwrap();
        redact_id = Some(aid);
    }
    let redact_id = redact_id.unwrap();

    // Add a screen-only annotation (`F = 0`, no PRINT flag) with `/AP /N` and a `/Widget`.
    let screen_only_ap = store.add(stream_object(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
        },
        b"0 g 0 0 10 10 re f".to_vec(),
    ));
    let screen_only_id = store.add(Object::from(dict! {
        "Subtype" => Object::name("Square"),
        "Rect" => vec![Object::from(400), Object::from(400), Object::from(410), Object::from(410)],
        "F" => 0,
        "AP" => dict! { "N" => screen_only_ap },
    }));
    pushed(&mut store, page, screen_only_id);

    let widget_ap = store.add(stream_object(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(40), Object::from(16)],
        },
        b"0.5 g 0 0 40 16 re f".to_vec(),
    ));
    let widget_id = store.add(Object::from(dict! {
        "Subtype" => Object::name("Widget"),
        "Rect" => vec![Object::from(400), Object::from(450), Object::from(440), Object::from(466)],
        "F" => AnnotFlags::PRINT.bits() as i64,
        "AP" => dict! { "N" => widget_ap },
    }));
    pushed(&mut store, page, widget_id);
    // The file is as it was: the page is changed in the store alone.
    assert!(!file[&page].as_dict().unwrap().has(b"Annots"));

    let objects = Stored::new(&store);
    let page_dict = objects.resolve(page).unwrap().unwrap().as_dict().unwrap();
    let mut read_faults = Vec::new();
    let parsed = page_annots_with(
        objects,
        page_dict,
        None,
        Rules::Iso,
        &mut Budget::default(),
        &mut read_faults,
    )
    .unwrap();
    assert_eq!(read_faults, Vec::new());
    assert_eq!(parsed.len(), 14);
    assert!(synth_annot(&parsed[2]).is_some());

    // Flatten for Display excluding widgets: `Fm0` is already in `/Resources/XObject`, so none of
    // the new XObject bindings may collide with `Fm0`!
    let disp_opts = FlattenOpts::DEFAULT.with_widgets(false);
    let disp_plan = plan_flatten(
        objects,
        page_dict,
        None,
        page_dict.get(b"Resources"),
        Rules::Iso,
        disp_opts,
        &mut Budget::default(),
    )
    .unwrap();
    assert!(disp_plan.changed());
    // 9 visual markups + 1 screen-only square = 10 drawn; 2 links have no `/AP` so removed without
    // drawing; the `/Redact` mark (kept unless `with_redactions(true)`) and the widget stay.
    assert_eq!(disp_plan.drawn_count, 10);
    assert_eq!(disp_plan.removed_count, 12);
    assert_eq!(
        disp_plan.kept_annots,
        vec![Object::from(redact_id), Object::from(widget_id)]
    );
    assert!(!disp_plan.removed_ids.contains(&redact_id));

    // With redactions asked for, the mark is drawn and removed as it was before the option.
    let with_marks = plan_flatten(
        objects,
        page_dict,
        None,
        page_dict.get(b"Resources"),
        Rules::Iso,
        disp_opts.with_redactions(true),
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(with_marks.drawn_count, 11);
    assert_eq!(with_marks.removed_count, 13);
    assert_eq!(with_marks.kept_annots, vec![Object::from(widget_id)]);
    assert!(with_marks.removed_ids.contains(&redact_id));
    assert!(
        disp_plan
            .xobject_bindings
            .iter()
            .all(|(name, _)| name.as_slice() != b"Fm0")
    );

    // Flatten for Print (including widgets): `screen_only_id` is NOT drawn in `Print` mode!
    let print_opts = FlattenOpts::for_target(FlattenTarget::Print);
    let print_plan = plan_flatten(
        objects,
        page_dict,
        None,
        page_dict.get(b"Resources"),
        Rules::Iso,
        print_opts,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(print_plan.drawn_count, 10); // 9 printable markups + 1 printable widget; screen_only skipped!
    assert_eq!(print_plan.kept_annots, vec![Object::from(redact_id)]);

    // `plan_flatten_filtered`: keep everything except the `/Stamp`.
    let filtered = plan_flatten_filtered(
        objects,
        page_dict,
        None,
        page_dict.get(b"Resources"),
        Rules::Iso,
        FlattenOpts::default(),
        |a| *a.subtype() == AnnotSubtype::Stamp,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(filtered.drawn_count, 1);
    assert_eq!(filtered.kept_annots.len(), 13); // the `/Redact` among them, as before

    // Verify `combine_with_page` + `pdf_gfx::interpret` executes every synthesized `/AP /N` stream
    // cleanly without error even when the original page stream leaves an unclosed `10 0 0 10 0 0 cm`!
    let mut xo_dict = Dict::new();
    for (name, id) in &disp_plan.xobject_bindings {
        xo_dict.set(name.clone(), *id);
    }
    let res_obj = Object::from(dict! { "XObject" => xo_dict });
    let balanced = pdf_content_streams::Balance::default();
    let combined = disp_plan.combine_with_page(b"10 0 0 10 0 0 cm", balanced);

    let streams = WithStreams::new(objects, |id: ObjectId, _limit: usize| {
        let s = (objects.resolve(id).ok().flatten())
            .and_then(Object::as_stream)
            .ok_or_else(|| pdf_objects::Unreadable::new(id, Why::Damaged, "missing"))?;
        match &s.data {
            pdf_objects::Data::Bytes(bytes) => Ok(bytes.clone()),
            _ => Err(pdf_objects::Unreadable::new(id, Why::Damaged, "unplaced")),
        }
    });
    let slices = [&combined[..]];
    let concat = pdf_content_streams::Concat::new(&slices);
    let mut events = 0usize;
    pdf_gfx::interpret(
        streams,
        &concat,
        Some(&res_obj),
        &pdf_fonts::Fonts::default(),
        pdf_gfx::Opts::default(),
        &mut pdf_objects::limits::Budget::default(),
        |_| {
            events += 1;
            std::ops::ControlFlow::Continue(())
        },
    )
    .unwrap();
    assert!(
        events > 10,
        "expected rendered path/text events, got {events}"
    );
}

#[test]
fn default_appearance_is_pdf_gfxs_type() {
    use std::any::TypeId;

    assert_eq!(
        TypeId::of::<crate::DefaultAppearance>(),
        TypeId::of::<pdf_gfx::DefaultAppearance>()
    );
    // One value passes for both names, with no conversion.
    let da: pdf_gfx::DefaultAppearance =
        crate::DefaultAppearance::new("Helv", 12.0, AnnotColor::Gray(0.0).to_content_color());
    let same: &crate::DefaultAppearance = &da;
    assert_eq!(same.to_bytes(), b"/Helv 12 Tf 0 g");
    // A transparent annotation color is no `/DA` color.
    assert_eq!(AnnotColor::Transparent.to_content_color(), None);
}

const BORDER_STYLES: [BorderStyle; 5] = [
    BorderStyle::Solid,
    BorderStyle::Dashed,
    BorderStyle::Beveled,
    BorderStyle::Inset,
    BorderStyle::Underline,
];

/// A red border of `width` in `style` over a light gray interior.
fn bordered(width: f32, style: BorderStyle) -> PaintStyle {
    PaintStyle::new(
        Some(AnnotColor::Rgb([1.0, 0.0, 0.0])),
        Some(AnnotColor::Gray(0.8)),
    )
    .with_border(Border {
        width,
        style,
        ..Border::default()
    })
}

fn content_text(ap: &SynthesizedAp) -> String {
    String::from_utf8(ap.content.clone()).unwrap()
}

/// What `pdf_gfx::Canvas::box_border` writes for `style`'s border around
/// `rect`.
fn border_text(rect: Rect, style: &PaintStyle) -> String {
    let mut canvas = pdf_gfx::Canvas::new();
    canvas.box_border(
        rect,
        &style.border.to_box_border(),
        style.stroke.and_then(AnnotColor::to_content_color).unwrap(),
        style.fill.and_then(AnnotColor::to_content_color),
    );
    String::from_utf8(canvas.finish(&pdf_content_streams::Reserved::default()).0).unwrap()
}

/// Interprets a synthesized appearance over its own resources, holding that
/// it reads without a fault, that its `q` and `Q` balance, and that every
/// painted path lies inside its `/BBox` (a stroke's half width added). Returns
/// the painted paths' count and the glyphs'.
fn read_back(ap: &SynthesizedAp) -> (usize, usize) {
    use std::ops::ControlFlow;

    use pdf_content_streams::Paint;
    use pdf_gfx::{Kind, Seg};

    let words = || ap.content.split(u8::is_ascii_whitespace);
    assert_eq!(
        words().filter(|w| w == b"q").count(),
        words().filter(|w| w == b"Q").count(),
        "q and Q balance"
    );
    let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let streams = pdf_objects::WithStreams::new(&objects, |id: ObjectId, _limit: usize| {
        Err(pdf_objects::Unreadable::new(id, Why::Damaged, "missing"))
    });
    let resources = Object::from(ap.resources.clone());
    let slices = [&ap.content[..]];
    let mut faults = Vec::new();
    let mut painted = 0usize;
    let summary = pdf_gfx::interpret_with(
        streams,
        &pdf_content_streams::Concat::new(&slices),
        Some(&resources),
        &pdf_fonts::Fonts::default(),
        pdf_gfx::Opts::default(),
        &mut pdf_objects::limits::Budget::default(),
        &mut faults,
        |ev| {
            if let Kind::Path(path) = &ev.kind
                && !matches!(path.paint, Paint::None)
            {
                painted += 1;
                let half = if matches!(path.paint, Paint::Stroke) {
                    ev.state.line_width / 2.0
                } else {
                    0.0
                };
                // A single level segment is an underline: butt caps, so its
                // width reaches up and down only.
                let side = if matches!(path.segments, [Seg::Move(a), Seg::Line(b)] if a.y == b.y) {
                    0.0
                } else {
                    half
                };
                for p in path.segments.iter().flat_map(Seg::points) {
                    assert!(
                        p.x - side >= ap.bbox.x0 - 1e-3
                            && p.x + side <= ap.bbox.x1 + 1e-3
                            && p.y - half >= ap.bbox.y0 - 1e-3
                            && p.y + half <= ap.bbox.y1 + 1e-3,
                        "{p:?} with a half width of {half} is outside {:?}",
                        ap.bbox
                    );
                }
            }
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    assert!(faults.is_empty(), "no fault (an extra Q among them)");
    (painted, summary.glyphs)
}

#[test]
fn free_text_and_square_borders_are_drawn_in_each_of_the_five_styles() {
    use pdf_gfx::{BoxBorder, BoxBorderStyle};

    // A border style is its drawing style, and a border carries its width
    // and dash array to the canvas.
    for (read, drawn) in [
        (BorderStyle::Solid, BoxBorderStyle::Solid),
        (BorderStyle::Dashed, BoxBorderStyle::Dashed),
        (BorderStyle::Beveled, BoxBorderStyle::Beveled),
        (BorderStyle::Inset, BoxBorderStyle::Inset),
        (BorderStyle::Underline, BoxBorderStyle::Underline),
    ] {
        assert_eq!(BoxBorderStyle::from(read), drawn);
        let border = Border {
            width: 1.5,
            style: read,
            dash: vec![4.0, 2.0],
            ..Border::default()
        };
        assert_eq!(
            border.to_box_border(),
            BoxBorder::new(1.5, drawn).with_dash(&[4.0, 2.0])
        );
    }

    let rect = Rect::new(100.0, 200.0, 200.0, 250.0);
    let bbox = Rect::new(0.0, 0.0, 100.0, 50.0);
    for style in BORDER_STYLES {
        let paint = bordered(2.0, style);
        // Painted paths of the border alone: its frame or line, and a
        // bevel's two bands.
        let border_paths = match style {
            BorderStyle::Beveled | BorderStyle::Inset => 3,
            _ => 1,
        };

        // FreeText: the background over the whole box, then the canvas's
        // border around it (the background its bevel's hint), then the text.
        let ft = crate::synth_free_text(rect, "Hi", None, Quadding::Left, &paint).unwrap();
        let text = content_text(&ft);
        let border = border_text(bbox, &paint);
        assert!(!border.is_empty());
        assert!(
            text.starts_with(&format!("q\n0.8 g\n0 0 100 50 re\nf\n{border}")),
            "{style:?}: {text}"
        );
        assert_eq!(read_back(&ft), (1 + border_paths, 2), "{style:?}");

        // Square: the interior over the box less `/RD`, then the border
        // inside that; a solid or dashed frame and the interior are one
        // path along the frame's center line, filled and stroked together.
        let sq = crate::synth_shape(ShapeKind::Square, rect, &paint, Some([1.0, 2.0, 3.0, 4.0]))
            .unwrap();
        let inner = Rect::new(1.0, 2.0, 97.0, 46.0);
        match style {
            BorderStyle::Solid | BorderStyle::Dashed => {
                let dash = if style == BorderStyle::Dashed {
                    "[3] 0 d\n"
                } else {
                    ""
                };
                assert_eq!(
                    content_text(&sq),
                    format!("q\n1 0 0 RG\n2 w\n{dash}0.8 g\n2 3 94 42 re\nB\nQ\n"),
                    "{style:?}"
                );
                assert_eq!(read_back(&sq), (1, 0), "{style:?}");
            }
            _ => {
                assert_eq!(
                    content_text(&sq),
                    format!(
                        "q\n0.8 g\n1 2 96 44 re\nf\n{}Q\n",
                        border_text(inner, &paint)
                    ),
                    "{style:?}"
                );
                assert_eq!(read_back(&sq), (1 + border_paths, 0), "{style:?}");
            }
        }

        // With no interior color the border stands alone, a bevel's shade
        // the hintless gray.
        let mut hollow = paint.clone();
        hollow.fill = None;
        let sq = crate::synth_shape(ShapeKind::Square, rect, &hollow, None).unwrap();
        assert_eq!(
            content_text(&sq),
            format!("q\n{}Q\n", border_text(bbox, &hollow)),
            "{style:?}"
        );
        // With no border color, or no width, the interior alone.
        let mut plain = paint.clone();
        plain.stroke = None;
        let sq = crate::synth_shape(ShapeKind::Square, rect, &plain, None).unwrap();
        assert_eq!(content_text(&sq), "q\n0.8 g\n0 0 100 50 re\nf\nQ\n");
        let sq = crate::synth_shape(ShapeKind::Square, rect, &bordered(0.0, style), None).unwrap();
        assert_eq!(content_text(&sq), "q\n0.8 g\n0 0 100 50 re\nf\nQ\n");
        // With neither, nothing.
        let mut neither = hollow.clone();
        neither.stroke = None;
        let sq = crate::synth_shape(ShapeKind::Square, rect, &neither, None).unwrap();
        assert_eq!(content_text(&sq), "");
    }

    // The styles' own operators, once each, on a square of width 1.
    let square = |style| {
        content_text(
            &crate::synth_shape(ShapeKind::Square, rect, &bordered(1.0, style), None).unwrap(),
        )
    };
    let fill = "q\n0.8 g\n0 0 100 50 re\nf\n";
    let frame = "q\n1 0 0 RG\n1 w\n[] 0 d\n0.5 0.5 99 49 re\nS\n";
    assert_eq!(
        square(BorderStyle::Solid),
        "q\n1 0 0 RG\n1 w\n0.8 g\n0.5 0.5 99 49 re\nB\nQ\n"
    );
    assert_eq!(
        square(BorderStyle::Dashed),
        "q\n1 0 0 RG\n1 w\n[3] 0 d\n0.8 g\n0.5 0.5 99 49 re\nB\nQ\n"
    );
    assert_eq!(
        square(BorderStyle::Underline),
        format!("{fill}q\n1 0 0 RG\n1 w\n[] 0 d\n0 0.5 m\n100 0.5 l\nS\nQ\nQ\n")
    );
    let bands = |light: &str, dark: &str| {
        format!(
            "{fill}{frame}{light}\n1 1 m\n1 49 l\n99 49 l\n98 48 l\n2 48 l\n2 2 l\nh\nf\n\
             {dark}\n1 1 m\n99 1 l\n99 49 l\n98 48 l\n98 2 l\n2 2 l\nh\nf\nQ\nQ\n"
        )
    };
    // Beveled: the interior color (0.8 gray) at half its brightness below
    // and to the right.
    assert_eq!(square(BorderStyle::Beveled), bands("1 g", "0.4 g"));
    assert_eq!(square(BorderStyle::Inset), bands("0.5 g", "0.75 g"));

    // A dashed border's own array is drawn as given.
    let mut dashed = bordered(1.0, BorderStyle::Dashed);
    dashed.border.dash = vec![4.0, 2.0];
    let sq = crate::synth_shape(ShapeKind::Square, rect, &dashed, None).unwrap();
    assert!(content_text(&sq).contains("1 w\n[4 2] 0 d\n0.8 g\n0.5 0.5 99 49 re\nB\n"));
    let ft = crate::synth_free_text(rect, "Hi", None, Quadding::Left, &dashed).unwrap();
    assert!(content_text(&ft).contains("1 w\n[4 2] 0 d\n0.5 0.5 99 49 re\nS\n"));

    // Under an opacity a solid frame and the interior are one path painted
    // once, as a circle's are, so the border's band shows the border's color
    // alone and not that color over the interior's.
    let translucent = bordered(20.0, BorderStyle::Solid).with_opacity(0.5);
    let sq = crate::synth_shape(ShapeKind::Square, rect, &translucent, None).unwrap();
    let text = content_text(&sq);
    assert!(
        text.starts_with("q\n/")
            && text.ends_with(" gs\n1 0 0 RG\n20 w\n0.8 g\n10 10 80 30 re\nB\nQ\n"),
        "{text}"
    );
    assert_eq!(read_back(&sq), (1, 0));
    let circle = crate::synth_shape(ShapeKind::Circle, rect, &translucent, None).unwrap();
    let circle = content_text(&circle);
    assert!(circle.ends_with("\nB\nQ\n"), "{circle}");
    assert_eq!(
        text.split_once(" gs\n")
            .unwrap()
            .1
            .split_once("0.8 g\n")
            .unwrap()
            .0,
        circle
            .split_once(" gs\n")
            .unwrap()
            .1
            .split_once("0.8 g\n")
            .unwrap()
            .0,
        "one stroke setup for both"
    );
    // The styles that are more than a frame are drawn over the filled box,
    // in the same graphics state.
    let sq = crate::synth_shape(
        ShapeKind::Square,
        rect,
        &bordered(1.0, BorderStyle::Underline).with_opacity(0.5),
        None,
    )
    .unwrap();
    let text = content_text(&sq);
    assert!(
        text.starts_with("q\n/") && text.contains(" gs\n0.8 g\n0 0 100 50 re\nf\nq\n1 0 0 RG\n")
    );
    assert_eq!(read_back(&sq), (2, 0));
    // A box too small for its frame keeps its interior.
    let sq = crate::synth_shape(
        ShapeKind::Square,
        Rect::new(0.0, 0.0, 4.0, 4.0),
        &bordered(6.0, BorderStyle::Solid),
        None,
    )
    .unwrap();
    assert_eq!(content_text(&sq), "q\n0.8 g\n0 0 4 4 re\nf\nQ\n");
}

#[test]
fn free_text_text_clears_its_border_and_stays_put_for_a_solid_one() {
    let rect = Rect::new(100.0, 200.0, 200.0, 250.0);
    let free_text = |style: &PaintStyle| {
        content_text(&crate::synth_free_text(rect, "Hi", None, Quadding::Left, style).unwrap())
    };
    // The box the text is laid out and clipped in.
    let text_box = |style: &PaintStyle| {
        let text = free_text(style);
        let clip = text.find(" re\nW\nn\n").expect("the text's clip");
        let start = text[..clip].rfind('\n').unwrap() + 1;
        text[start..clip].to_owned()
    };

    // A solid, dashed or underline border: its width and 2 more, as before
    // the other styles were drawn; a width of 0 or below: 2.
    for style in [
        BorderStyle::Solid,
        BorderStyle::Dashed,
        BorderStyle::Underline,
    ] {
        assert_eq!(text_box(&bordered(1.0, style)), "3 3 94 44", "{style:?}");
        assert_eq!(
            text_box(&bordered(3.5, style)),
            "5.5 5.5 89 39",
            "{style:?}"
        );
    }
    for style in BORDER_STYLES {
        for width in [0.0, -1.0, f32::NAN] {
            assert_eq!(text_box(&bordered(width, style)), "2 2 96 46", "{style:?}");
            assert!(!free_text(&bordered(width, style)).contains("RG"));
        }
    }
    // A bevel takes twice its width (the frame, then the band), and the text
    // clears both.
    for style in [BorderStyle::Beveled, BorderStyle::Inset] {
        assert_eq!(text_box(&bordered(1.0, style)), "4 4 92 42", "{style:?}");
        assert_eq!(text_box(&bordered(3.0, style)), "8 8 84 34", "{style:?}");
    }
    // The padding counts the border whether or not a color draws it.
    let mut uncolored = bordered(3.0, BorderStyle::Solid);
    uncolored.stroke = None;
    assert_eq!(text_box(&uncolored), "5 5 90 40");
    assert!(!free_text(&uncolored).contains("RG"));

    // A solid border's whole stream, at widths 1, 0 and -1: what it was when
    // the border was `border_rect`'s under a color set outside its `q`, but
    // for where that color stands.
    #[cfg(feature = "text-layout")]
    let (text_1, text_0) = (
        "0 g\nq\n3 3 94 44 re\nW\nn\nBT\n/ShWMNLLO 12 Tf\n1 0 0 1 3 38.384 Tm\n(Hi) Tj\nET\nQ\nQ\n",
        "0 g\nq\n2 2 96 46 re\nW\nn\nBT\n/ShWMNLLO 12 Tf\n1 0 0 1 2 39.384 Tm\n(Hi) Tj\nET\nQ\nQ\n",
    );
    #[cfg(not(feature = "text-layout"))]
    let (text_1, text_0) = (
        "q\n3 3 94 44 re\nW\nn\n0 g\nBT\n/ShWMNLLO 12 Tf\n1 0 0 1 3 35 Tm\n(Hi) Tj\nET\nQ\nQ\n",
        "q\n2 2 96 46 re\nW\nn\n0 g\nBT\n/ShWMNLLO 12 Tf\n1 0 0 1 2 36 Tm\n(Hi) Tj\nET\nQ\nQ\n",
    );
    let background = "q\n0.8 g\n0 0 100 50 re\nf\n";
    let now = free_text(&bordered(1.0, BorderStyle::Solid));
    assert_eq!(
        now,
        format!("{background}q\n1 0 0 RG\n1 w\n[] 0 d\n0.5 0.5 99 49 re\nS\nQ\n{text_1}")
    );
    assert_eq!(
        now.replacen("q\n1 0 0 RG\n1 w\n[] 0 d\n", "1 0 0 RG\nq\n1 w\n", 1),
        format!("{background}1 0 0 RG\nq\n1 w\n0.5 0.5 99 49 re\nS\nQ\n{text_1}")
    );
    for width in [0.0, -1.0] {
        assert_eq!(
            free_text(&bordered(width, BorderStyle::Solid)),
            format!("{background}{text_0}"),
            "{width}"
        );
    }
}

#[test]
fn rounded_and_cloudy_squares_and_circles_keep_their_one_stroked_path() {
    use crate::{cloud_outline, cloud_step};

    let rect = Rect::new(100.0, 200.0, 200.0, 250.0);
    let drawn = |kind, style: &PaintStyle, rd| {
        let ap = crate::synth_shape(kind, rect, style, rd).unwrap();
        assert_eq!(read_back(&ap), (1, 0));
        content_text(&ap)
    };
    let shape = |kind, style: &PaintStyle| drawn(kind, style, None);
    // A cloud's scallops reach out past its line: `/RD` leaves them room.
    let cloud_rd = Some([10.0; 4]);
    let rounded = |style| {
        let mut paint = bordered(2.0, style);
        paint.border.horizontal_radius = 5.0;
        paint.border.vertical_radius = 5.0;
        paint
    };
    let cloudy = |style| {
        let mut paint = bordered(2.0, style);
        paint.border.cloudy_intensity = Some(1.0);
        paint
    };

    // One path along the border's center line, filled and stroked.
    let circle = shape(ShapeKind::Circle, &bordered(2.0, BorderStyle::Solid));
    assert_eq!(
        circle,
        "q\n1 0 0 RG\n2 w\n0.8 g\n99 25 m\n99 38.2548 77.062 49 50 49 c\n\
         22.938 49 1 38.2548 1 25 c\n1 11.7452 22.938 1 50 1 c\n\
         77.062 1 99 11.7452 99 25 c\nh\nB\nQ\n"
    );
    let round = shape(ShapeKind::Square, &rounded(BorderStyle::Solid));
    assert!(
        round.starts_with("q\n1 0 0 RG\n2 w\n0.8 g\n6 1 m\n94 1 l\n96.7614 1 99 3.2386 99 6 c\n"),
        "{round}"
    );
    assert!(round.ends_with("h\nB\nQ\n"));
    // A cloudy one's line cut into scallops, from its top left: a curve
    // each, one path.
    let cloud = drawn(ShapeKind::Square, &cloudy(BorderStyle::Solid), cloud_rd);
    let outline = [
        Point::new(11.0, 39.0),
        Point::new(89.0, 39.0),
        Point::new(89.0, 11.0),
        Point::new(11.0, 11.0),
    ];
    let scallops = cloud_outline(&outline, cloud_step(2.0, 1.0)).len();
    assert_eq!(scallops, 14);
    assert!(
        cloud.starts_with("q\n1 0 0 RG\n2 w\n0.8 g\n11 39 m\n"),
        "{cloud}"
    );
    assert_eq!(cloud.matches(" c\n").count(), scallops, "{cloud}");
    assert!(cloud.ends_with(" 11 39 c\nh\nB\nQ\n"), "{cloud}");

    // The bevels and the underline are a plain rectangle's: here they come
    // out solid.
    for style in [
        BorderStyle::Beveled,
        BorderStyle::Inset,
        BorderStyle::Underline,
    ] {
        assert_eq!(
            shape(ShapeKind::Circle, &bordered(2.0, style)),
            circle,
            "{style:?}"
        );
        assert_eq!(
            shape(ShapeKind::Square, &rounded(style)),
            round,
            "{style:?}"
        );
        assert_eq!(
            drawn(ShapeKind::Square, &cloudy(style), cloud_rd),
            cloud,
            "{style:?}"
        );
    }
    // A dashed one is the same path under its dash array.
    let dash = "q\n1 0 0 RG\n2 w\n[3] 0 d\n0.8 g\n";
    let solid = "q\n1 0 0 RG\n2 w\n0.8 g\n";
    assert_eq!(
        shape(ShapeKind::Circle, &bordered(2.0, BorderStyle::Dashed)),
        circle.replacen(solid, dash, 1)
    );
    assert_eq!(
        shape(ShapeKind::Square, &rounded(BorderStyle::Dashed)),
        round.replacen(solid, dash, 1)
    );
    assert_eq!(
        drawn(ShapeKind::Square, &cloudy(BorderStyle::Dashed), cloud_rd),
        cloud.replacen(solid, dash, 1)
    );
}

#[test]
fn a_dashed_border_built_with_no_array_is_dashed_by_threes() {
    let rect = Rect::new(100.0, 200.0, 200.0, 250.0);
    let border = |dash: &[f32]| Border {
        width: 2.0,
        style: BorderStyle::Dashed,
        dash: dash.to_vec(),
        ..Border::default()
    };
    let black =
        |dash: &[f32]| PaintStyle::new(Some(AnnotColor::Gray(0.0)), None).with_border(border(dash));
    let pts = [
        Point::new(110.0, 210.0),
        Point::new(190.0, 240.0),
        Point::new(150.0, 245.0),
    ];
    let line = |style: &PaintStyle| {
        content_text(
            &crate::synth_line(
                rect,
                pts[0],
                pts[1],
                (LineEnding::None, LineEnding::None),
                style,
            )
            .unwrap(),
        )
    };

    // A line: Table 168's default array where the border has none (a border
    // read from a file already has it; one built by hand need not).
    assert_eq!(
        line(&black(&[])),
        "q\n0 G\n0 g\n2 w\n[3] 0 d\n2 w\n10 10 m\n90 40 l\nS\n[] 0 d\nQ\n"
    );
    assert_eq!(line(&black(&[])), line(&black(&[3.0])));
    assert!(line(&black(&[5.0, 1.0])).contains("2 w\n[5 1] 0 d\n2 w\n"));
    // A solid border sets no dash for its line.
    let solid = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
    assert!(!line(&solid).contains("[3]"));

    // And everywhere else a border's path is stroked.
    for kind in [PolyKind::Polygon, PolyKind::PolyLine] {
        let poly = |style: &PaintStyle| {
            content_text(
                &crate::synth_poly(
                    kind,
                    rect,
                    &pts,
                    (LineEnding::None, LineEnding::None),
                    style,
                )
                .unwrap(),
            )
        };
        assert!(poly(&black(&[])).contains("[3] 0 d\n"), "{kind:?}");
        assert_eq!(poly(&black(&[])), poly(&black(&[3.0])), "{kind:?}");
    }
    let ink = |border: &Border| {
        content_text(
            &crate::synth_ink(rect, &[pts.to_vec()], AnnotColor::Gray(0.0), border, 1.0).unwrap(),
        )
    };
    assert!(ink(&border(&[])).contains("[3] 0 d\n"));
    assert_eq!(ink(&border(&[])), ink(&border(&[3.0])));
    let circle = |style: &PaintStyle| {
        content_text(&crate::synth_shape(ShapeKind::Circle, rect, style, None).unwrap())
    };
    assert!(circle(&black(&[])).contains("2 w\n[3] 0 d\n"));
    assert_eq!(circle(&black(&[])), circle(&black(&[3.0])));
}

/// A 10 by 10 form that fills its box, for an `/AP /N`.
fn filled_form(store: &mut Store) -> ObjectId {
    store.put_stream(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
        },
        b"0 g 0 0 10 10 re f".to_vec(),
    )
}

/// An annotation of `subtype` with an `/AP /N`, printed and shown.
fn flat_annot(store: &mut Store, subtype: &str, x: i64) -> ObjectId {
    let ap = filled_form(store);
    store.put(dict! {
        "Subtype" => Object::name(subtype),
        "Rect" => vec![Object::from(x), Object::from(0), Object::from(x + 10), Object::from(10)],
        "F" => AnnotFlags::PRINT.bits() as i64,
        "AP" => dict! { "N" => ap },
    })
}

/// A store's objects, but `.1` doesn't read, for the reason `.2`.
struct Failing<'s>(&'s BTreeMap<ObjectId, Object>, ObjectId, Why);
impl<'s> pdf_objects::Resolve<'s> for &Failing<'s> {
    fn resolve(&self, id: ObjectId) -> Result<Option<&'s Object>, pdf_objects::Unreadable> {
        if id == self.1 {
            return Err(pdf_objects::Unreadable::new(id, self.2, "an object"));
        }
        Ok(self.0.get(&id))
    }
}

/// An appearance whose form's `/Resources` doesn't read, for any reason, is
/// flattened as one whose do: its placement reads its box and matrix alone,
/// and the flattening draws it by reference, reading nothing more of it.
/// One whose box has no area isn't drawn, and the annotation still goes.
#[test]
fn an_appearance_whose_resources_dont_read_is_flattened() {
    let mut store = Store::default();
    let resources = store.put(dict! {});
    let annot = |store: &mut Store, bbox: [i64; 4]| {
        let ap = store.put_stream(
            dict! {
                "Subtype" => Object::name("Form"),
                "BBox" => bbox.iter().map(|&n| Object::from(n)).collect::<Vec<_>>(),
                "Resources" => Object::from(resources),
            },
            b"0 g 0 0 10 10 re f".to_vec(),
        );
        store.put(dict! {
            "Subtype" => Object::name("Square"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
            "F" => AnnotFlags::PRINT.bits() as i64,
            "AP" => dict! { "N" => ap },
        })
    };
    let whole = annot(&mut store, [0, 0, 10, 10]);
    let empty = annot(&mut store, [0, 0, 0, 0]);
    for (annot, drawn) in [(whole, 1), (empty, 0)] {
        let mut page = dict! { "Type" => Object::name("Page") };
        assert!(push_page_annot(&mut page, annot));
        for rules in [Rules::Pdfium, Rules::Iso] {
            for why in [
                Why::Damaged,
                Why::Limit,
                Why::Bounds,
                Why::Capped,
                Why::Locked,
                Why::Source,
                Why::Filter,
                Why::Detached,
            ] {
                let failing = Failing(&store.objects, resources, why);
                let plan = plan_flatten(
                    &failing,
                    &page,
                    None,
                    None,
                    rules,
                    FlattenOpts::DEFAULT,
                    &mut Budget::default(),
                )
                .unwrap_or_else(|e| panic!("{why:?} by {rules:?}: {e:?}"));
                assert_eq!((plan.drawn_count, plan.removed_count), (drawn, 1));
                assert_eq!(plan.xobject_bindings.len(), drawn);
                assert!(plan.kept_annots.is_empty());
            }
        }
    }
}

#[test]
fn flattening_keeps_redaction_marks_unless_asked() {
    let mut store = Store::default();
    let redact = flat_annot(&mut store, "Redact", 0);
    let square = flat_annot(&mut store, "Square", 20);
    let widget = flat_annot(&mut store, "Widget", 40);
    let second = flat_annot(&mut store, "Redact", 60);
    let lower = flat_annot(&mut store, "redact", 80);
    let mut page = dict! { "Type" => Object::name("Page") };
    for id in [redact, square, widget] {
        assert!(push_page_annot(&mut page, id));
    }
    let plan = |page: &Dict, opts: FlattenOpts| {
        plan_flatten(
            &store.objects,
            page,
            None,
            None,
            Rules::Iso,
            opts,
            &mut Budget::default(),
        )
        .unwrap()
    };
    let ids = |ids: &[ObjectId]| ids.iter().map(|&id| Object::from(id)).collect::<Vec<_>>();

    // The default keeps redaction marks and takes widgets.
    let default = FlattenOpts::default();
    assert_eq!(default, FlattenOpts::DEFAULT);
    assert!(!default.include_redactions);
    assert!(default.include_widgets);
    assert!(
        !FlattenOpts::for_target(FlattenTarget::Print).include_redactions,
        "for_target starts from the default"
    );
    let on = FlattenOpts::DEFAULT.with_redactions(true);
    assert!(on.include_redactions);
    assert_eq!(on.with_redactions(false), FlattenOpts::DEFAULT);

    // The two flags' four settings: (widgets, redactions) -> drawn, removed, kept.
    type Case<'a> = (bool, bool, usize, &'a [ObjectId], &'a [ObjectId]);
    let cases: [Case<'_>; 4] = [
        (true, false, 2, &[square, widget], &[redact]),
        (false, false, 1, &[square], &[redact, widget]),
        (true, true, 3, &[redact, square, widget], &[]),
        (false, true, 2, &[redact, square], &[widget]),
    ];
    for (widgets, redactions, drawn, removed, kept) in cases {
        for target in [FlattenTarget::Display, FlattenTarget::Print] {
            let opts = FlattenOpts::for_target(target)
                .with_widgets(widgets)
                .with_redactions(redactions);
            let p = plan(&page, opts);
            let what = format!("widgets {widgets} redactions {redactions} {target:?}");
            assert_eq!(p.drawn_count, drawn, "{what}");
            assert_eq!(p.removed_count, removed.len(), "{what}");
            assert_eq!(p.removed_ids, removed, "{what}");
            assert_eq!(p.kept_annots, ids(kept), "{what}");
            assert_eq!(p.xobject_bindings.len(), drawn, "{what}");
            assert!(p.changed(), "{what}");
        }
    }
    // What the mark would draw is in the overlay only when it's asked for.
    let redact_ap = store.objects[&redact]
        .as_dict()
        .and_then(|d| d.get(b"AP"))
        .and_then(Object::as_dict)
        .and_then(|ap| ap.get(b"N"))
        .and_then(Object::as_reference)
        .unwrap();
    let draws_mark =
        |p: &crate::FlattenPlan| p.xobject_bindings.iter().any(|(_, id)| *id == redact_ap);
    assert!(!draws_mark(&plan(&page, FlattenOpts::DEFAULT)));
    assert!(draws_mark(&plan(&page, on)));

    // A `select` that asks for the mark alone gets nothing by default, and is never asked
    // about it; with the option set it is asked, and gets it.
    for (opts, asked_redact, drawn) in [(FlattenOpts::DEFAULT, false, 0), (on, true, 1)] {
        let mut asked = Vec::new();
        let p = plan_flatten_filtered(
            &store.objects,
            &page,
            None,
            None,
            Rules::Iso,
            opts,
            |a| {
                asked.push(a.subtype().clone());
                *a.subtype() == AnnotSubtype::Redact
            },
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!(asked.contains(&AnnotSubtype::Redact), asked_redact);
        assert_eq!(asked.len(), if asked_redact { 3 } else { 2 });
        assert_eq!(p.drawn_count, drawn);
        assert_eq!(p.removed_count, drawn);
        assert_eq!(p.changed(), asked_redact);
        if asked_redact {
            assert_eq!(p.removed_ids, [redact]);
            assert_eq!(p.kept_annots, ids(&[square, widget]));
        } else {
            assert!(p.removed_ids.is_empty());
            assert_eq!(p.kept_annots, ids(&[redact, square, widget]));
        }
    }
    // A `select` that refuses the mark keeps it under the option too.
    let p = plan_flatten_filtered(
        &store.objects,
        &page,
        None,
        None,
        Rules::Iso,
        on,
        |a| *a.subtype() != AnnotSubtype::Redact,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!((p.drawn_count, p.removed_count), (2, 2));
    assert_eq!(p.kept_annots, ids(&[redact]));

    // A page of redaction marks alone: nothing changes, every mark is kept, in order.
    let mut marks = dict! { "Type" => Object::name("Page") };
    for id in [redact, second] {
        assert!(push_page_annot(&mut marks, id));
    }
    let p = plan_flatten(
        &store.objects,
        &marks,
        None,
        None,
        Rules::Iso,
        FlattenOpts::DEFAULT,
        &mut Budget::default(),
    )
    .unwrap();
    assert!(!p.changed());
    assert_eq!((p.drawn_count, p.removed_count), (0, 0));
    assert!(p.overlay_content.is_empty());
    assert!(p.xobject_bindings.is_empty());
    assert!(p.removed_ids.is_empty());
    assert_eq!(p.kept_annots, ids(&[redact, second]));
    let balanced = pdf_content_streams::Balance::default();
    assert_eq!(
        p.combine_with_page(b"0 0 1 1 re f", balanced),
        b"0 0 1 1 re f"
    );
    let p = plan_flatten(
        &store.objects,
        &marks,
        None,
        None,
        Rules::Iso,
        on,
        &mut Budget::default(),
    )
    .unwrap();
    assert!(p.changed());
    assert_eq!((p.drawn_count, p.removed_count), (2, 2));
    assert!(p.kept_annots.is_empty());

    // Only the subtype `/Redact` is a mark: another spelling is flattened like any annotation.
    let mut other = dict! { "Type" => Object::name("Page") };
    assert!(push_page_annot(&mut other, lower));
    let p = plan(&other, FlattenOpts::DEFAULT);
    assert_eq!((p.drawn_count, p.removed_count), (1, 1));
}

#[test]
fn flattening_keeps_a_kept_redaction_marks_popup() {
    let mut store = Store::default();
    let popup_of = |store: &mut Store, parent: Option<ObjectId>| {
        let mut d = dict! {
            "Subtype" => Object::name("Popup"),
            "Rect" => vec![Object::from(0), Object::from(20), Object::from(10), Object::from(30)],
        };
        if let Some(parent) = parent {
            d.set("Parent", parent);
        }
        store.put(d)
    };
    let name_popup = |store: &mut Store, annot: ObjectId, popup: ObjectId| {
        let d = store.objects.get_mut(&annot).unwrap();
        d.as_dict_mut().unwrap().set("Popup", popup);
    };
    // A mark and its pop-up tied both ways, a pop-up only the mark names, a pop-up that
    // only names its mark, and a square with a pop-up of its own.
    let both = flat_annot(&mut store, "Redact", 0);
    let both_popup = popup_of(&mut store, Some(both));
    name_popup(&mut store, both, both_popup);
    let named = flat_annot(&mut store, "Redact", 20);
    let named_popup = popup_of(&mut store, None);
    name_popup(&mut store, named, named_popup);
    let parent = flat_annot(&mut store, "Redact", 40);
    let parent_popup = popup_of(&mut store, Some(parent));
    let square = flat_annot(&mut store, "Square", 60);
    let square_popup = popup_of(&mut store, Some(square));
    name_popup(&mut store, square, square_popup);

    let ids = |ids: &[ObjectId]| ids.iter().map(|&id| Object::from(id)).collect::<Vec<_>>();
    let marks_and_popups = [both, both_popup, named, named_popup, parent_popup, parent];
    let mut marks = dict! { "Type" => Object::name("Page") };
    for id in marks_and_popups {
        assert!(push_page_annot(&mut marks, id));
    }
    // Marks and their pop-ups alone: nothing changes, and `select` is asked about none.
    let mut asked = 0;
    let p = plan_flatten_filtered(
        &store.objects,
        &marks,
        None,
        None,
        Rules::Iso,
        FlattenOpts::DEFAULT,
        |_| {
            asked += 1;
            true
        },
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(asked, 0);
    assert!(!p.changed());
    assert_eq!((p.drawn_count, p.removed_count), (0, 0));
    assert!(p.removed_ids.is_empty());
    assert_eq!(p.kept_annots, ids(&marks_and_popups));

    // With the marks asked for, their pop-ups go with them.
    let on = FlattenOpts::DEFAULT.with_redactions(true);
    let p = plan_flatten(
        &store.objects,
        &marks,
        None,
        None,
        Rules::Iso,
        on,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!((p.drawn_count, p.removed_count), (3, 6));
    assert_eq!(p.removed_ids, marks_and_popups);
    assert!(p.kept_annots.is_empty());

    // Another annotation's pop-up is still removed with it.
    let mut page = dict! { "Type" => Object::name("Page") };
    for id in [both, both_popup, square, square_popup] {
        assert!(push_page_annot(&mut page, id));
    }
    let p = plan_flatten(
        &store.objects,
        &page,
        None,
        None,
        Rules::Iso,
        FlattenOpts::DEFAULT,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!((p.drawn_count, p.removed_count), (1, 2));
    assert_eq!(p.removed_ids, [square, square_popup]);
    assert_eq!(p.kept_annots, ids(&[both, both_popup]));
}

/// The name of the one resource `ap` has under `category`.
fn only_resource(ap: &SynthesizedAp, category: &str) -> String {
    let dict = ap
        .resources
        .get(category.as_bytes())
        .unwrap()
        .as_dict()
        .unwrap();
    assert_eq!(dict.len(), 1);
    let (name, _) = dict.iter().next().unwrap();
    String::from_utf8(name.to_vec()).unwrap()
}

/// A mark over `[100 500 300 540]`: a rectangle in Z order along the box's
/// top and left edges, and a turned quadrilateral in perimeter order.
const MARK_RECT: Rect = Rect::new(100.0, 500.0, 300.0, 540.0);
const MARK_QUADS: [QuadPoints; 2] = [
    QuadPoints([100.0, 540.0, 200.0, 540.0, 100.0, 520.0, 200.0, 520.0]),
    QuadPoints([210.0, 502.0, 290.0, 506.0, 285.0, 526.0, 205.0, 521.0]),
];
const TURNED_PATH: &str = "110 2 m\n190 6 l\n185 26 l\n105 21 l\nh\n";

#[test]
fn a_redaction_with_no_quad_covers_its_whole_box_as_before() {
    let da = DefaultAppearance::new(b"Helv".to_vec(), 10.0, Some(Color::Gray(1.0)));
    let mark = RedactMark::new()
        .with_interior_color(AnnotColor::Rgb([0.0, 0.0, 0.0]))
        .with_overlay_text("REDACTED")
        .with_default_appearance(&da);
    let (ap, ro) = synth_redact(MARK_RECT, &mark).unwrap();
    let gs = only_resource(&ap, "ExtGState");
    assert_eq!(
        content_text(&ap),
        format!(
            "q\n/{gs} gs\n0.85 0.1 0.1 rg\n0 0 200 40 re\nf\nQ\n\
             q\n0.85 0.1 0.1 RG\nq\n1 w\n0.5 0.5 199 39 re\nS\nQ\nQ\n"
        )
    );
    let font = only_resource(&ro, "Font");
    let text = if cfg!(feature = "text-layout") {
        format!(
            "1 g\nq\n2 1 196 38 re\nW\nn\nBT\n/{font} 10 Tf\n1 0 0 1 2 31.82 Tm\n\
             (REDACTED) Tj\nET\nQ\n"
        )
    } else {
        format!(
            "q\n2 1 196 38 re\nW\nn\n1 g\nBT\n/{font} 10 Tf\n1 0 0 1 2 29 Tm\n\
             (REDACTED) Tj\nET\nQ\n"
        )
    };
    assert_eq!(
        content_text(&ro),
        format!("q\n0 0 0 rg\n0 0 200 40 re\nf\n{text}Q\n")
    );
    assert_eq!(read_back(&ap), (2, 0));
    assert_eq!(read_back(&ro), (1, 8));

    // The builder that takes the values one by one draws the same two.
    let built = BuiltAnnot::redact(
        MARK_RECT,
        &[],
        AnnotColor::Rgb([0.0, 0.0, 0.0]),
        Some("REDACTED"),
        false,
        Some(&da),
        Quadding::Left,
    );
    assert_eq!(built.normal_ap.as_ref(), Some(&ap));
    assert_eq!(built.redact_overlay.as_ref(), Some(&ro));
    assert_eq!(built, BuiltAnnot::redact_mark(MARK_RECT, &mark));

    // A quadrilateral that can't be drawn is passed over: alone, the whole
    // box is drawn; beside another, the other alone.
    let nan = QuadPoints([100.0, 540.0, f32::NAN, 540.0, 100.0, 520.0, 200.0, 520.0]);
    let inf = QuadPoints([
        100.0,
        540.0,
        200.0,
        f32::INFINITY,
        100.0,
        520.0,
        200.0,
        520.0,
    ]);
    let unusable = [nan, inf];
    assert_eq!(
        synth_redact(MARK_RECT, &mark.with_quads(&unusable)),
        Some((ap.clone(), ro.clone()))
    );
    let mixed = [nan, MARK_QUADS[0], inf];
    assert_eq!(
        synth_redact(MARK_RECT, &mark.with_quads(&mixed)),
        synth_redact(MARK_RECT, &mark.with_quads(&MARK_QUADS[..1]))
    );
    assert_ne!(
        synth_redact(MARK_RECT, &mark.with_quads(&mixed)),
        Some((ap, ro))
    );
    // One whose move into the form's space overflows is passed over too.
    let far = Rect::new(-3.0e38, 0.0, 0.0, 10.0);
    let overflowing = [QuadPoints([
        3.0e38, 10.0, 3.0e38, 0.0, 2.0e38, 0.0, 2.0e38, 10.0,
    ])];
    assert_eq!(
        synth_redact(far, &RedactMark::new().with_quads(&overflowing)),
        synth_redact(far, &RedactMark::new())
    );

    // No box, no appearance.
    assert_eq!(synth_redact(Rect::new(10.0, 10.0, 10.0, 40.0), &mark), None);
    assert_eq!(synth_redact(Rect::new(10.0, 10.0, 40.0, 10.0), &mark), None);
}

#[test]
fn a_redaction_is_drawn_over_each_of_its_quads() {
    let da = DefaultAppearance::new(b"Helv".to_vec(), 10.0, Some(Color::Gray(1.0)));
    let mark = RedactMark::new()
        .with_quads(&MARK_QUADS)
        .with_stroke_color(AnnotColor::Rgb([0.0, 0.0, 1.0]))
        .with_interior_color(AnnotColor::Gray(0.25));

    // /AP /N: a wash over each, then each one's outline: inside a rectangle,
    // along a turned quadrilateral's edges.
    let (ap, ro) = synth_redact(MARK_RECT, &mark).unwrap();
    assert_eq!(ap.bbox, Rect::new(0.0, 0.0, 200.0, 40.0));
    assert_eq!(ro.bbox, ap.bbox);
    let gs = only_resource(&ap, "ExtGState");
    assert_eq!(
        content_text(&ap),
        format!(
            "q\n/{gs} gs\n0 0 1 rg\n0 20 100 20 re\nf\n{TURNED_PATH}f\nQ\n\
             q\n0 0 1 RG\nq\n1 w\n0.5 20.5 99 19 re\nS\nQ\nq\n1 w\n{TURNED_PATH}S\nQ\nQ\n"
        )
    );
    assert_eq!(read_back(&ap), (4, 0));

    // The builder that takes the values one by one passes its quads on.
    let by_values = BuiltAnnot::redact(
        MARK_RECT,
        &MARK_QUADS,
        AnnotColor::Gray(0.25),
        None,
        false,
        None,
        Quadding::Left,
    );
    assert_eq!(by_values.redact_overlay.as_ref(), Some(&ro));
    assert_ne!(by_values.normal_ap.as_ref(), Some(&ap), "no outline color");
    assert_eq!(
        by_values,
        BuiltAnnot::redact_mark(
            MARK_RECT,
            &RedactMark::new()
                .with_quads(&MARK_QUADS)
                .with_interior_color(AnnotColor::Gray(0.25))
        )
    );

    // /RO: the interior color over each, and nothing else without text.
    assert_eq!(
        content_text(&ro),
        format!("q\n0.25 g\n0 20 100 20 re\nf\n{TURNED_PATH}f\nQ\n")
    );
    assert!(ro.resources.is_empty());
    assert_eq!(read_back(&ro), (2, 0));

    // With text: both fills first, then the text in each one's bounding box
    // (less 2 across and 1 up and down).
    let with_text = mark.with_overlay_text("AB").with_default_appearance(&da);
    let (ap_text, ro_text) = synth_redact(MARK_RECT, &with_text).unwrap();
    assert_eq!(ap_text, ap, "the text isn't the mark's");
    let text = content_text(&ro_text);
    let fills = format!("q\n0.25 g\n0 20 100 20 re\nf\n{TURNED_PATH}f\n");
    assert!(text.starts_with(&fills), "{text}");
    let after = &text[fills.len()..];
    assert!(!after.contains("\nf\n"), "no fill after a text: {after}");
    let first = after.find("2 21 96 18 re\nW\nn\n").expect("the first box");
    let second = after
        .find("107 3 81 22 re\nW\nn\n")
        .expect("the second box");
    assert!(first < second);
    assert_eq!(after.matches("(AB) Tj").count(), 2);
    assert_eq!(after.matches("1 g\n").count(), 2, "each text in its color");
    assert_eq!(read_back(&ro_text), (2, 4));

    // Under /Repeat the text is repeated to each one's own width: 100 and 85
    // at a size of 6 are six and five times.
    let small = DefaultAppearance::new(b"Helv".to_vec(), 6.0, Some(Color::Gray(1.0)));
    let repeated = mark
        .with_overlay_text("X")
        .with_repeat(true)
        .with_default_appearance(&small);
    let (_, ro_rep) = synth_redact(MARK_RECT, &repeated).unwrap();
    let text = content_text(&ro_rep);
    assert_eq!(text.matches("(X X X X X X) Tj").count(), 1, "{text}");
    assert_eq!(text.matches("(X X X X X) Tj").count(), 1, "{text}");
    assert_eq!(read_back(&ro_rep), (2, 20));

    // With no /DA the size follows each one's own height (0.55 of it, within
    // 6 and 14): 11 in the box of 20, 13.2 in the one of 24.
    let (_, ro_auto) = synth_redact(MARK_RECT, &mark.with_overlay_text("AB")).unwrap();
    let text = content_text(&ro_auto);
    assert!(text.contains(" 11 Tf\n"), "{text}");
    assert!(text.contains(" 13.2 Tf\n"), "{text}");

    // An empty text is none.
    assert_eq!(
        synth_redact(MARK_RECT, &mark.with_overlay_text("")),
        Some((ap.clone(), ro.clone()))
    );

    // A rectangle written in perimeter order, or turned a quarter, is a
    // rectangle still.
    for points in [
        [100.0, 520.0, 200.0, 520.0, 200.0, 540.0, 100.0, 540.0],
        [200.0, 520.0, 200.0, 540.0, 100.0, 540.0, 100.0, 520.0],
    ] {
        let quads = [QuadPoints(points)];
        let black = RedactMark::new()
            .with_quads(&quads)
            .with_interior_color(AnnotColor::Gray(0.0));
        let (n, o) = synth_redact(MARK_RECT, &black).unwrap();
        let n = content_text(&n);
        assert!(n.contains("\n0 20 100 20 re\nf\n"), "{n}");
        assert!(n.contains("\n0.5 20.5 99 19 re\nS\n"), "{n}");
        assert_eq!(content_text(&o), "q\n0 g\n0 20 100 20 re\nf\nQ\n");
    }

    // A mark whose /Rect is its quads' bounds: a rectangle's outline stays
    // whole inside the form's /BBox (`read_back` holds it).
    let rects = [
        QuadPoints::from_rect(Rect::new(100.0, 520.0, 200.0, 540.0)),
        QuadPoints::from_rect(Rect::new(150.0, 500.0, 300.0, 518.0)),
    ];
    let of_rects = RedactMark::new().with_quads(&rects);
    assert_eq!(of_rects.bounds(), Some(MARK_RECT));
    let built = BuiltAnnot::redact_quads(&of_rects).unwrap();
    assert_eq!(
        built.dict.get(b"Rect"),
        BuiltAnnot::redact_mark(MARK_RECT, &of_rects)
            .dict
            .get(b"Rect")
    );
    assert_eq!(built, BuiltAnnot::redact_mark(MARK_RECT, &of_rects));
    assert_eq!(read_back(built.normal_ap.as_ref().unwrap()), (4, 0));
    // With no interior color the overlay fills nothing.
    assert_eq!(read_back(built.redact_overlay.as_ref().unwrap()), (0, 0));
    let filled = BuiltAnnot::redact_quads(&of_rects.with_interior_color(AnnotColor::Gray(0.0)));
    let filled = filled.unwrap();
    assert_eq!(filled.normal_ap, built.normal_ap);
    assert_eq!(read_back(filled.redact_overlay.as_ref().unwrap()), (2, 0));
}

#[test]
fn a_redaction_marks_bounds_and_debug() {
    // bounds(): the union of the quads' bounds, whatever their order.
    assert_eq!(RedactMark::new().bounds(), None);
    assert_eq!(RedactMark::default(), RedactMark::new());
    assert_eq!(
        RedactMark::new().with_quads(&MARK_QUADS).bounds(),
        Some(Rect::new(100.0, 502.0, 290.0, 540.0))
    );
    assert_eq!(
        RedactMark::new().with_quads(&MARK_QUADS[1..]).bounds(),
        Some(Rect::new(205.0, 502.0, 290.0, 526.0))
    );
    // One with a number that isn't finite is left out; alone, there's none.
    let nan = QuadPoints([f32::NAN; 8]);
    let inf = QuadPoints([0.0, 0.0, f32::INFINITY, 0.0, 0.0, 9.0, 9.0, 9.0]);
    assert_eq!(RedactMark::new().with_quads(&[nan, inf]).bounds(), None);
    assert_eq!(
        RedactMark::new()
            .with_quads(&[nan, MARK_QUADS[1], inf])
            .bounds(),
        Some(Rect::new(205.0, 502.0, 290.0, 526.0))
    );

    // redact_quads: /Rect from the bounds; none without a usable quad or
    // where they span no width or no height.
    assert!(BuiltAnnot::redact_quads(&RedactMark::new()).is_none());
    assert!(BuiltAnnot::redact_quads(&RedactMark::new().with_quads(&[nan])).is_none());
    let flat = [QuadPoints([10.0, 20.0, 50.0, 20.0, 10.0, 20.0, 50.0, 20.0])];
    assert!(BuiltAnnot::redact_quads(&RedactMark::new().with_quads(&flat)).is_none());
    let thin = [QuadPoints([10.0, 20.0, 10.0, 40.0, 10.0, 20.0, 10.0, 40.0])];
    assert!(BuiltAnnot::redact_quads(&RedactMark::new().with_quads(&thin)).is_none());
    let built = BuiltAnnot::redact_quads(&RedactMark::new().with_quads(&MARK_QUADS)).unwrap();
    assert_eq!(
        built.dict.get(b"Rect"),
        Some(&Object::from(vec![
            Object::from(100.0),
            Object::from(502.0),
            Object::from(290.0),
            Object::from(540.0),
        ]))
    );
    assert_eq!(
        built.normal_ap.as_ref().unwrap().bbox,
        Rect::new(0.0, 0.0, 190.0, 38.0)
    );

    // Debug: its quads, repeat and quadding, a text and a /DA's font name of
    // 2,000 bytes never whole (the crate's bound, `hygiene`).
    let long = crate::hygiene::long();
    let da = DefaultAppearance::new(long.clone().into_bytes(), 9.0, None);
    let mark = RedactMark::new()
        .with_quads(&MARK_QUADS)
        .with_overlay_text(&long)
        .with_repeat(true)
        .with_default_appearance(&da)
        .with_quadding(Quadding::Right);
    let shown = format!("{mark:?}");
    assert!(shown.contains("quads: 2"), "{shown}");
    assert!(shown.contains("repeat: true"), "{shown}");
    assert!(shown.contains("Right"), "{shown}");
    crate::hygiene::bounded("RedactMark", &shown);
    let built = BuiltAnnot::redact_mark(MARK_RECT, &mark);
    crate::hygiene::bounded("BuiltAnnot", &format!("{built:?}"));

    fn check<T: Send + Sync + Copy>() {}
    check::<RedactMark<'static>>();
}

#[test]
fn annot_mut_sets_a_redactions_entries_and_the_rollover_appearance() {
    let (ro, n, r) = (
        ObjectId::new(7, 0),
        ObjectId::new(8, 0),
        ObjectId::new(9, 0),
    );
    let mut d = Dict::new();
    let mut m = AnnotMut::new(&mut d);
    m.set_redact_overlay(ro)
        .set_overlay_text("Caf\u{e9} \u{20ac}")
        .set_repeat(true)
        .set_rollover_appearance(r);
    assert_eq!(d.get(b"RO"), Some(&Object::from(ro)));
    assert_eq!(
        d.get(b"OverlayText")
            .and_then(Object::as_str)
            .and_then(Str::text)
            .as_deref(),
        Some("Caf\u{e9} \u{20ac}")
    );
    assert_eq!(d.get(b"Repeat"), Some(&Object::from(true)));
    // With no /AP there's one now, of /R alone.
    assert_eq!(d.get(b"AP"), Some(&Object::from(dict! { "R" => r })));

    // false is /Repeat's default: the key goes.
    AnnotMut::new(&mut d).set_repeat(false);
    assert_eq!(d.get(b"Repeat"), None);
    AnnotMut::new(&mut d).set_repeat(false);
    assert_eq!(d.get(b"Repeat"), None);

    // /R beside /N, either set first; each kept by the other, and replaced
    // by its own setter.
    let mut d = Dict::new();
    AnnotMut::new(&mut d)
        .set_normal_appearance(n)
        .set_rollover_appearance(r);
    assert_eq!(
        d.get(b"AP"),
        Some(&Object::from(dict! { "N" => n, "R" => r }))
    );
    AnnotMut::new(&mut d)
        .set_rollover_appearance(ro)
        .set_normal_appearance(r);
    assert_eq!(
        d.get(b"AP"),
        Some(&Object::from(dict! { "N" => r, "R" => ro }))
    );
    assert_eq!(d.len(), 1);
    assert!(AnnotMut::new(&mut d).has_direct_appearance());

    // An /AP that is an indirect reference (as files often have it) is left
    // alone by the rollover setter: replacing it would drop the /N it names.
    let ap = ObjectId::new(7, 0);
    let mut d = dict! { "AP" => ap };
    assert!(!AnnotMut::new(&mut d).has_direct_appearance());
    AnnotMut::new(&mut d).set_rollover_appearance(r);
    assert_eq!(d.get(b"AP"), Some(&Object::from(ap)));
    // So is one that isn't a dictionary at all.
    let mut d = dict! { "AP" => 3 };
    AnnotMut::new(&mut d).set_rollover_appearance(r);
    assert_eq!(d.get(b"AP"), Some(&Object::from(3)));
    // The normal appearance is the required one, and replaces either, as
    // its docs say.
    let mut d = dict! { "AP" => ap };
    AnnotMut::new(&mut d).set_normal_appearance(n);
    assert_eq!(d.get(b"AP"), Some(&Object::from(dict! { "N" => n })));
    assert!(!AnnotMut::new(&mut Dict::new()).has_direct_appearance());
}

/// A region is drawn as far as it lies inside `/Rect`: one wholly outside
/// isn't drawn, and where none reaches inside, the mark covers its box.
#[test]
fn a_redactions_quads_outside_its_rect_are_not_drawn() {
    let rect = Rect::new(50.0, 600.0, 250.0, 660.0);
    let black = AnnotColor::Gray(0.0);
    let whole = synth_redact(rect, &RedactMark::new().with_interior_color(black)).unwrap();
    assert!(content_text(&whole.0).contains("\n0 0 200 60 re\nf\n"));
    assert_eq!(content_text(&whole.1), "q\n0 g\n0 0 200 60 re\nf\nQ\n");

    // Every quad outside (beside the box, and touching its edge from
    // outside): the whole box, as with no quad.
    let outside = [
        QuadPoints([300.0, 700.0, 400.0, 700.0, 300.0, 680.0, 400.0, 680.0]),
        QuadPoints::from_rect(Rect::new(250.0, 600.0, 300.0, 660.0)),
    ];
    let mark = RedactMark::new()
        .with_quads(&outside)
        .with_interior_color(black);
    assert_eq!(synth_redact(rect, &mark).unwrap(), whole);
    assert_eq!(read_back(&whole.0), (2, 0));

    // As read from a file: the mark `synth_annot` draws is the whole box's.
    let mut store = Store::default();
    let id = store.put(dict! {
        "Type" => Object::name("Annot"),
        "Subtype" => Object::name("Redact"),
        "Rect" => vec![Object::from(50), Object::from(600), Object::from(250), Object::from(660)],
        "QuadPoints" => outside[0].0.iter().map(|&v| Object::from(f64::from(v))).collect::<Vec<_>>(),
    });
    let page = dict! { "Annots" => vec![Object::from(id)] };
    let annots = page_annots(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(crate::synth_annot(&annots[0]).as_ref(), Some(&whole.0));

    // One inside and one outside: the one inside alone.
    let inside = QuadPoints::from_rect(Rect::new(60.0, 610.0, 160.0, 630.0));
    let mixed = [outside[0], inside];
    let (ap, ro) = synth_redact(rect, &mark.with_quads(&mixed)).unwrap();
    assert_eq!(
        (ap.clone(), ro.clone()),
        synth_redact(rect, &mark.with_quads(&[inside])).unwrap()
    );
    assert_eq!(content_text(&ro), "q\n0 g\n10 10 100 20 re\nf\nQ\n");
    assert_eq!(read_back(&ap), (2, 0));

    // One partly outside is drawn where it is, and cut by the form's /BBox.
    let partly = [QuadPoints([
        40.0, 670.0, 100.0, 670.0, 40.0, 650.0, 100.0, 650.0,
    ])];
    let (ap, ro) = synth_redact(rect, &mark.with_quads(&partly)).unwrap();
    assert!(content_text(&ap).contains("\n-10 50 60 20 re\nf\n"));
    assert_eq!(content_text(&ro), "q\n0 g\n-10 50 60 20 re\nf\nQ\n");
    assert_eq!(ap.bbox, Rect::new(0.0, 0.0, 200.0, 60.0));

    // The builder writes /QuadPoints as given, whatever is drawn.
    let built = BuiltAnnot::redact_mark(rect, &mark);
    assert_eq!(
        built
            .dict
            .get(b"QuadPoints")
            .and_then(Object::as_array)
            .map(<[Object]>::len),
        Some(16)
    );
    assert_eq!(built.normal_ap.as_ref(), Some(&whole.0));
}

#[test]
fn a_built_redaction_is_written_with_its_overlay_and_reads_back() {
    let da = DefaultAppearance::new(b"Helv".to_vec(), 9.0, Some(Color::Rgb([1.0, 1.0, 0.0])));
    let mark = RedactMark::new()
        .with_quads(&MARK_QUADS)
        .with_stroke_color(AnnotColor::Rgb([0.0, 0.0, 1.0]))
        .with_interior_color(AnnotColor::Rgb([0.25, 0.5, 0.75]))
        .with_overlay_text("b(5) \u{2014} withheld")
        .with_repeat(true)
        .with_default_appearance(&da)
        .with_quadding(Quadding::Center);
    let built = BuiltAnnot::redact_mark(MARK_RECT, &mark);
    let (ap, ro) = synth_redact(MARK_RECT, &mark).unwrap();
    assert_eq!(built.normal_ap.as_ref(), Some(&ap));
    assert_eq!(built.redact_overlay.as_ref(), Some(&ro));

    // Written on a page: the overlay first, then the mark, each after what
    // it draws with, an object of its own; then the annotation, with /RO,
    // and /AP holding /N and /R, /R the overlay; then the page, which names
    // it.
    let page = ObjectId::new(1, 0);
    let file = BTreeMap::from([(page, Object::from(dict! { "Type" => Object::name("Page") }))]);
    let mut store = Overlay::new(&file, 1);
    let id = built.apply(&mut store, page, &mut HashMap::new()).unwrap();
    let objects = Stored::new(&store);
    let written = objects.resolve(id).unwrap().unwrap().as_dict().unwrap();
    let ro_id = written.get(b"RO").and_then(Object::as_reference).unwrap();
    let ap_id = (written.get(b"AP").and_then(Object::as_dict))
        .and_then(|ap| ap.get(b"N")?.as_reference())
        .unwrap();
    assert!(ro_id < ap_id && ap_id < id, "{ro_id} {ap_id} {id}");
    assert_eq!(id.number as usize, store.puts().len());
    assert_eq!(
        written.get(b"AP"),
        Some(&Object::from(dict! { "N" => ap_id, "R" => ro_id }))
    );
    written_as_objects(objects, ro_id, &ro);
    written_as_objects(objects, ap_id, &ap);
    let page_dict = objects.resolve(page).unwrap().unwrap().as_dict().unwrap();
    assert_eq!(
        page_dict.get(b"Annots"),
        Some(&Object::from(vec![Object::from(id)]))
    );

    // Read back: what was given.
    let mut faults = Vec::new();
    let annots = page_annots_with(
        objects,
        page_dict,
        Some(page),
        Rules::Iso,
        &mut Budget::default(),
        &mut faults,
    )
    .unwrap();
    assert_eq!(faults, Vec::new());
    let annot = &annots[0];
    assert_eq!(*annot.subtype(), AnnotSubtype::Redact);
    assert_eq!(annot.rect(), MARK_RECT);
    assert_eq!(annot.color(), Some(AnnotColor::Rgb([0.0, 0.0, 1.0])));
    let TypedAnnot::Redact(rd) = annot.typed() else {
        panic!("a /Redact");
    };
    assert_eq!(rd.quad_points, MARK_QUADS);
    assert_eq!(rd.interior_color, Some(AnnotColor::Rgb([0.25, 0.5, 0.75])));
    assert_eq!(rd.overlay_form, Some(ro_id));
    assert_eq!(rd.overlay_text.as_deref(), Some("b(5) \u{2014} withheld"));
    assert!(rd.repeat);
    assert_eq!(rd.da.as_ref(), Some(&da));
    assert_eq!(rd.quadding, Quadding::Center);
    let aps = annot.appearances().unwrap();
    assert_eq!(
        aps.stream(AppearanceMode::Normal, false, false),
        Some(ap_id)
    );
    assert_eq!(
        aps.stream(AppearanceMode::Rollover, false, false),
        Some(ro_id)
    );
    assert_eq!(aps.stream(AppearanceMode::Down, false, false), None);
    // What's read draws the mark it was written with: the quads reach
    // `synth_annot`.
    assert_eq!(synth_annot(annot), Some(ap));

    // Without an overlay there's no /RO and no /R; without a mark, no /AP
    // (a rollover appearance needs a normal one).
    // Each written, the one form among what's put.
    let forms = |store: &Overlay<'_, _>| -> Vec<ObjectId> {
        let puts = store.puts().iter();
        let forms = puts.filter(|(_, object)| object.as_stream().is_some());
        forms.map(|(id, _)| *id).collect()
    };
    let mut bare = BuiltAnnot::redact_mark(MARK_RECT, &mark);
    bare.redact_overlay = None;
    let mut store = Overlay::new(&file, 1);
    let id = bare.apply(&mut store, page, &mut HashMap::new()).unwrap();
    let written = store.lookup(id).unwrap().unwrap().as_dict().unwrap();
    assert_eq!(written.get(b"RO"), None);
    assert_eq!(
        written.get(b"AP"),
        Some(&Object::from(dict! { "N" => forms(&store)[0] }))
    );
    let mut bare = BuiltAnnot::redact_mark(MARK_RECT, &mark);
    bare.normal_ap = None;
    let mut store = Overlay::new(&file, 1);
    let id = bare.apply(&mut store, page, &mut HashMap::new()).unwrap();
    let written = store.lookup(id).unwrap().unwrap().as_dict().unwrap();
    assert_eq!(forms(&store).len(), 1);
    assert_eq!(written.get(b"RO"), Some(&Object::from(forms(&store)[0])));
    assert_eq!(written.get(b"AP"), None);

    // /IC is three DeviceRGB numbers whatever the color's space (ISO 32000-2
    // §12.5.6.23 Table 195): gray three times, CMYK by the device formula; a
    // transparent color writes none. The overlay keeps the color as given.
    let rgb = |c: [f64; 3]| Object::from(c.map(Object::from).to_vec());
    for (color, written, drawn) in [
        (AnnotColor::Gray(0.5), Some(rgb([0.5, 0.5, 0.5])), "0.5 g"),
        (
            AnnotColor::Rgb([0.25, 0.5, 0.75]),
            Some(rgb([0.25, 0.5, 0.75])),
            "0.25 0.5 0.75 rg",
        ),
        (
            AnnotColor::Cmyk([0.25, 0.5, 1.0, 0.25]),
            Some(rgb([0.5, 0.25, 0.0])),
            "0.25 0.5 1 0.25 k",
        ),
    ] {
        let built =
            BuiltAnnot::redact_mark(MARK_RECT, &RedactMark::new().with_interior_color(color));
        assert_eq!(built.dict.get(b"IC"), written.as_ref(), "{color:?}");
        let ro = content_text(built.redact_overlay.as_ref().unwrap());
        assert_eq!(
            ro,
            format!("q\n{drawn}\n0 0 200 40 re\nf\nQ\n"),
            "{color:?}"
        );
        let by_values =
            BuiltAnnot::redact(MARK_RECT, &[], color, None, false, None, Quadding::Left);
        assert_eq!(by_values.dict.get(b"IC"), written.as_ref(), "{color:?}");
    }
    let plain = BuiltAnnot::redact_mark(MARK_RECT, &RedactMark::new());
    for key in ["IC", "C", "QuadPoints", "DA", "OverlayText", "Repeat"] {
        assert_eq!(plain.dict.get(key.as_bytes()), None, "{key}");
    }
    assert_eq!(plain.dict.get(b"Q"), Some(&Object::from(0)));

    // No interior color, or a transparent one: no /IC, and an overlay that
    // fills nothing, so the dictionary and the overlay say the same (with
    // /IC absent the region is left transparent). The label is then black,
    // in the stream and in the /DA written beside it.
    for unfilled in [
        RedactMark::new(),
        RedactMark::new().with_interior_color(AnnotColor::Transparent),
    ] {
        let built = BuiltAnnot::redact_mark(MARK_RECT, &unfilled);
        assert_eq!(built.dict.get(b"IC"), None);
        let ro = built.redact_overlay.as_ref().unwrap();
        assert_eq!(content_text(ro), "q\nQ\n");
        assert_eq!(read_back(ro), (0, 0));
        // The mark itself is drawn as ever.
        assert_eq!(
            built.normal_ap,
            BuiltAnnot::redact_mark(
                MARK_RECT,
                &unfilled.with_interior_color(AnnotColor::Gray(0.0))
            )
            .normal_ap
        );

        let labelled = unfilled.with_overlay_text("X");
        let built = BuiltAnnot::redact_mark(MARK_RECT, &labelled);
        assert_eq!(built.dict.get(b"IC"), None);
        assert_eq!(
            built.dict.get(b"DA").and_then(Object::as_bytes),
            Some(&b"/Helv 0 Tf 0 g"[..])
        );
        let ro = content_text(built.redact_overlay.as_ref().unwrap());
        assert!(
            ro.starts_with("q\n0 g\nq\n") || ro.starts_with("q\nq\n"),
            "{ro}"
        );
        assert!(!ro.contains(" re\nf\n"), "{ro}");
        assert!(!ro.contains("1 g\n"), "{ro}");
        assert!(ro.contains("(X) Tj"), "{ro}");
        // A color given in /DA is the text's, filled or not.
        let white = DefaultAppearance::new(b"Helv".to_vec(), 9.0, Some(Color::Gray(1.0)));
        let built = BuiltAnnot::redact_mark(MARK_RECT, &labelled.with_default_appearance(&white));
        let ro = content_text(built.redact_overlay.as_ref().unwrap());
        assert!(ro.contains("1 g\n") && !ro.contains(" re\nf\n"), "{ro}");
    }

    // Overlay text with no /DA given gets the one it was drawn with, which
    // the table asks for beside /OverlayText; read back, it draws the same.
    let no_da = RedactMark::new()
        .with_interior_color(AnnotColor::Gray(0.0))
        .with_overlay_text("NO DA");
    let built = BuiltAnnot::redact_mark(MARK_RECT, &no_da);
    assert_eq!(
        built.dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"/Helv 0 Tf 1 g"[..])
    );
    let read = DefaultAppearance::parse(b"/Helv 0 Tf 1 g", &mut Budget::default()).unwrap();
    assert_eq!(
        synth_redact(MARK_RECT, &no_da.with_default_appearance(&read)),
        synth_redact(MARK_RECT, &no_da)
    );
    // A /DA given is the one written; none without text.
    let built = BuiltAnnot::redact_mark(MARK_RECT, &no_da.with_default_appearance(&da));
    assert_eq!(
        built.dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"/Helv 9 Tf 1 1 0 rg"[..])
    );
    let built = BuiltAnnot::redact_mark(MARK_RECT, &RedactMark::new().with_default_appearance(&da));
    assert!(built.dict.get(b"DA").is_some());
    assert_eq!(built.dict.get(b"OverlayText"), None);
}

/// A font of four Greek letters and, where `space` is set, the space: each a
/// two-byte code that a content stream shows as two ASCII letters, 500 wide.
#[cfg(feature = "text-layout")]
struct Greek {
    space: bool,
}

#[cfg(feature = "text-layout")]
impl Greek {
    fn code(&self, ch: char) -> Option<[u8; 2]> {
        match ch {
            '\u{3B1}' => Some(*b"Ga"),
            '\u{3B2}' => Some(*b"Gb"),
            '\u{3B3}' => Some(*b"Gc"),
            '\u{3B4}' => Some(*b"Gd"),
            ' ' if self.space => Some(*b"Sp"),
            _ => None,
        }
    }
}

#[cfg(feature = "text-layout")]
impl pdf_gfx::LayoutFont for Greek {
    fn font_metrics(&self) -> pdf_fonts::FontMetrics {
        pdf_fonts::FontMetrics::new(800.0, -200.0, None)
    }

    fn char_advance(&self, ch: char) -> Option<f32> {
        self.code(ch).map(|_| 500.0)
    }

    fn encode_char(&self, ch: char, out: &mut Vec<u8>) -> bool {
        match self.code(ch) {
            Some(code) => {
                out.extend(code);
                true
            }
            None => false,
        }
    }
}

/// Whether `ap`'s `q` and `Q` balance.
#[cfg(feature = "text-layout")]
fn balanced(ap: &SynthesizedAp) -> bool {
    let words = || ap.content.split(u8::is_ascii_whitespace);
    words().filter(|w| w == b"q").count() == words().filter(|w| w == b"Q").count()
}

/// What `ap`'s `/Resources /Font` names its fonts as; empty where it has
/// none.
#[cfg(feature = "text-layout")]
fn font_resources(ap: &SynthesizedAp) -> Vec<Object> {
    let fonts = ap.resources.get(b"Font").and_then(Object::as_dict);
    fonts.map_or(Vec::new(), |fonts| {
        fonts.iter().map(|(_, font)| font.clone()).collect()
    })
}

#[cfg(feature = "text-layout")]
#[test]
fn free_text_and_overlay_text_are_drawn_in_the_font_given() {
    use pdf_content_streams::Res;
    use pdf_fonts::Std14;
    use pdf_gfx::{LayoutFont, UnencodableChar};

    use crate::{synth_free_text_with_font, synth_redact_with_font};

    const TEXT: &str = "\u{3B1}\u{3B2} \u{3B3}\u{3B4}";
    let rect = Rect::new(100.0, 500.0, 300.0, 560.0);
    let da = DefaultAppearance::new(b"Helv".to_vec(), 10.0, Some(Color::Gray(0.0)));
    let style = bordered(1.0, BorderStyle::Solid);
    let greek = Greek { space: true };
    let font_id = ObjectId::new(9, 0);
    let res = || Res::written(font_id);

    // A FreeText: the font's codes shown under the one font resource, the
    // reference given, with no Helvetica; the rest of the stream as the
    // default draws it.
    let ap =
        synth_free_text_with_font(rect, TEXT, Some(&da), Quadding::Left, &style, res(), &greek)
            .unwrap()
            .unwrap();
    let name = only_resource(&ap, "Font");
    assert_eq!(font_resources(&ap), [Object::from(font_id)]);
    let text = content_text(&ap);
    assert!(
        text.ends_with(&format!(
            "0 g\nq\n3 3 194 54 re\nW\nn\nBT\n/{name} 10 Tf\n1 0 0 1 3 49 Tm\n\
             (GaGbSpGcGd) Tj\nET\nQ\nQ\n"
        )),
        "{text}"
    );
    let plain = synth_free_text(rect, "", Some(&da), Quadding::Left, &style).unwrap();
    let before_text = content_text(&plain);
    let before_text = before_text.strip_suffix("Q\n").unwrap();
    assert!(text.starts_with(before_text), "{text}");
    assert!(balanced(&ap));

    // Helvetica passed as the font is what no font draws.
    let helvetica = || Res::dict(Std14::Helvetica.dict()).unwrap();
    let latin = "Latin text, wrapped\nand broken";
    assert_eq!(
        synth_free_text_with_font(
            rect,
            latin,
            Some(&da),
            Quadding::Center,
            &style,
            helvetica(),
            &Std14::Helvetica
        ),
        Ok(synth_free_text(
            rect,
            latin,
            Some(&da),
            Quadding::Center,
            &style
        ))
    );
    // And a font behind a trait object is taken.
    let dynamic: &dyn LayoutFont = &greek;
    assert_eq!(
        synth_free_text_with_font(
            rect,
            TEXT,
            Some(&da),
            Quadding::Left,
            &style,
            res(),
            dynamic
        ),
        Ok(Some(ap.clone()))
    );

    // The builder: the same appearance, the dictionary free_text's (its
    // /DA as given, not renamed to the font).
    let built =
        BuiltAnnot::free_text_with_font(rect, TEXT, &da, Quadding::Left, &style, res(), &greek)
            .unwrap();
    assert_eq!(built.normal_ap.as_ref(), Some(&ap));
    assert_eq!(built.redact_overlay, None);
    let default = BuiltAnnot::free_text(rect, TEXT, &da, Quadding::Left, &style);
    assert_eq!(built.dict, default.dict);
    assert_eq!(
        built.dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"/Helv 10 Tf 0 g"[..])
    );
    // The default drops text Helvetica can't draw, with no font named.
    let dropped = default.normal_ap.unwrap();
    assert_eq!(font_resources(&dropped), []);
    assert_eq!(content_text(&dropped), format!("{before_text}0 g\nQ\n"));

    // A redaction over two regions: the overlay shows the label in each
    // under the one font, repeated; the mark is the default's.
    let mark = RedactMark::new()
        .with_quads(&MARK_QUADS)
        .with_interior_color(AnnotColor::Gray(0.0))
        .with_overlay_text("\u{3B1}\u{3B2}")
        .with_repeat(true)
        .with_default_appearance(&da);
    let (mark_ap, ro) = synth_redact_with_font(MARK_RECT, &mark, res(), &greek)
        .unwrap()
        .unwrap();
    let (default_ap, default_ro) = synth_redact(MARK_RECT, &mark).unwrap();
    assert_eq!(mark_ap, default_ap);
    assert_eq!(font_resources(&mark_ap), []);
    let name = only_resource(&ro, "Font");
    assert_eq!(font_resources(&ro), [Object::from(font_id)]);
    let text = content_text(&ro);
    // Four repeats across the first region's box, three across the second's.
    assert!(
        text.ends_with(&format!(
            "0 g\nq\n2 21 96 18 re\nW\nn\nBT\n/{name} 10 Tf\n1 0 0 1 2 31 Tm\n\
             (GaGbSpGaGbSpGaGbSpGaGb) Tj\nET\nQ\n\
             0 g\nq\n107 3 81 22 re\nW\nn\nBT\n/{name} 10 Tf\n1 0 0 1 107 17 Tm\n\
             (GaGbSpGaGbSpGaGb) Tj\nET\nQ\nQ\n"
        )),
        "{text}"
    );
    assert!(!text.contains("Helvetica"));
    assert!(!content_text(&default_ro).contains("Tj"), "dropped");
    // Its fills are the default's: the text alone differs.
    let fills = "q\n0 g\n0 20 100 20 re\nf\n";
    assert!(text.starts_with(fills) && content_text(&default_ro).starts_with(fills));
    assert!(balanced(&ro));

    let built = BuiltAnnot::redact_with_font(MARK_RECT, &mark, res(), &greek).unwrap();
    assert_eq!(built.normal_ap.as_ref(), Some(&mark_ap));
    assert_eq!(built.redact_overlay.as_ref(), Some(&ro));
    assert_eq!(built.dict, BuiltAnnot::redact_mark(MARK_RECT, &mark).dict);
    // With no /DA given the dictionary gets the default one, unrenamed.
    let bare = RedactMark::new()
        .with_interior_color(AnnotColor::Gray(0.0))
        .with_overlay_text("\u{3B1}");
    let built = BuiltAnnot::redact_with_font(MARK_RECT, &bare, res(), &greek).unwrap();
    assert_eq!(
        built.dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"/Helv 0 Tf 1 g"[..])
    );
    assert!(content_text(built.redact_overlay.as_ref().unwrap()).contains("(Ga) Tj"));

    // A character the font can't draw: an error naming it, nothing built.
    let refused = UnencodableChar {
        at: 4,
        character: 'x',
    };
    let bad = "\u{3B1}\u{3B2}x\u{3B3}";
    assert_eq!(
        synth_free_text_with_font(rect, bad, Some(&da), Quadding::Left, &style, res(), &greek),
        Err(refused)
    );
    assert_eq!(
        BuiltAnnot::free_text_with_font(rect, bad, &da, Quadding::Left, &style, res(), &greek)
            .map(|built| built.dict),
        Err(refused)
    );
    let bad_mark = mark.with_overlay_text(bad).with_repeat(false);
    assert_eq!(
        synth_redact_with_font(MARK_RECT, &bad_mark, res(), &greek),
        Err(refused)
    );
    assert_eq!(
        BuiltAnnot::redact_with_font(MARK_RECT, &bad_mark, res(), &greek).map(|built| built.dict),
        Err(refused)
    );
    // With no quad too, and in the second region as in the first.
    assert_eq!(
        synth_redact_with_font(MARK_RECT, &bad_mark.with_quads(&[]), res(), &greek),
        Err(refused)
    );
    // An error in one region isn't lost to a later one that draws nothing
    // (too low for any text).
    let low = [
        MARK_QUADS[0],
        QuadPoints::from_rect(Rect::new(100.0, 500.0, 300.0, 501.0)),
    ];
    assert_eq!(
        synth_redact_with_font(MARK_RECT, &bad_mark.with_quads(&low), res(), &greek),
        Err(refused)
    );
    // The space between repeats is the font's to draw as well: the offset
    // counts into the copies joined by spaces, so the label's own length
    // (4 bytes here) is the first joining space.
    let spaceless = Greek { space: false };
    assert_eq!(
        synth_redact_with_font(MARK_RECT, &mark, res(), &spaceless),
        Err(UnencodableChar {
            at: 4,
            character: ' '
        })
    );
    assert!(synth_redact_with_font(MARK_RECT, &mark.with_repeat(false), res(), &spaceless).is_ok());

    // Nothing to draw is no error whatever the font, and names no font: no
    // text, no box, a box the padding leaves nothing of.
    let none = Greek { space: false };
    let empty =
        synth_free_text_with_font(rect, "", Some(&da), Quadding::Left, &style, res(), &none)
            .unwrap()
            .unwrap();
    assert_eq!(empty, plain);
    let no_box = Rect::new(0.0, 0.0, 0.0, 10.0);
    assert_eq!(
        synth_free_text_with_font(no_box, "x", None, Quadding::Left, &style, res(), &none),
        Ok(None)
    );
    assert_eq!(
        synth_redact_with_font(no_box, &bad_mark, res(), &none),
        Ok(None)
    );
    let tiny = Rect::new(0.0, 0.0, 4.0, 4.0);
    let squeezed =
        synth_free_text_with_font(tiny, "x", None, Quadding::Left, &style, res(), &none).unwrap();
    assert_eq!(font_resources(&squeezed.unwrap()), []);
    let unlabelled = RedactMark::new().with_overlay_text("");
    let (_, ro) = synth_redact_with_font(MARK_RECT, &unlabelled, res(), &none)
        .unwrap()
        .unwrap();
    assert_eq!(font_resources(&ro), []);
}

/// The font a builder draws in is kept for the document's form, the
/// dictionary as given: by the two builders that take one, whatever the
/// `/DA`, none by any other; `apply` writes the annotation and its streams
/// on the page alone, `/DA` unrenamed; and `Debug` says whether there's one,
/// not which.
#[cfg(feature = "text-layout")]
#[test]
fn a_font_given_to_a_builder_is_kept_for_the_form() {
    use pdf_content_streams::Res;

    let rect = Rect::new(100.0, 500.0, 300.0, 560.0);
    let da = DefaultAppearance::new(b"Helv".to_vec(), 10.0, Some(Color::Gray(0.0)));
    let style = bordered(1.0, BorderStyle::Solid);
    let greek = Greek { space: true };
    let font = Res::written(ObjectId::new(9, 0));

    let note = BuiltAnnot::free_text_with_font(
        rect,
        "\u{3B1}",
        &da,
        Quadding::Left,
        &style,
        font.clone(),
        &greek,
    )
    .unwrap();
    assert_eq!(note.da_font, Some(font.clone()));
    let mark = RedactMark::new()
        .with_quads(&MARK_QUADS)
        .with_overlay_text("\u{3B1}");
    let redaction = BuiltAnnot::redact_with_font(MARK_RECT, &mark, font.clone(), &greek).unwrap();
    assert_eq!(redaction.da_font, Some(font.clone()));
    // With no overlay text and no /DA, the font is kept all the same; the
    // dictionary has no /DA to name it.
    let bare =
        BuiltAnnot::redact_with_font(MARK_RECT, &RedactMark::new(), font.clone(), &greek).unwrap();
    assert_eq!(bare.da_font, Some(font.clone()));
    assert!(!bare.dict.has(b"DA"));

    let quads = [QuadPoints::from_rect(rect)];
    let line = PaintStyle::new(Some(AnnotColor::Gray(0.0)), None);
    let others = [
        BuiltAnnot::link_uri(rect, "https://example.com/"),
        BuiltAnnot::text_markup(
            TextMarkupKind::Highlight,
            &quads,
            AnnotColor::Gray(0.5),
            1.0,
        ),
        BuiltAnnot::shape(ShapeKind::Square, rect, &line),
        BuiltAnnot::line(
            Point::new(0.0, 0.0),
            Point::new(10.0, 10.0),
            (LineEnding::None, LineEnding::None),
            &line,
        ),
        BuiltAnnot::poly(
            PolyKind::Polygon,
            &[
                Point::new(0.0, 0.0),
                Point::new(10.0, 0.0),
                Point::new(5.0, 8.0),
            ],
            (LineEnding::None, LineEnding::None),
            &line,
        ),
        BuiltAnnot::ink(
            &[vec![Point::new(0.0, 0.0), Point::new(4.0, 4.0)]],
            AnnotColor::Gray(0.0),
            &Border::default(),
            1.0,
        ),
        BuiltAnnot::stamp(rect, StampName::Approved, None, AnnotColor::Gray(0.0), 1.0),
        BuiltAnnot::text_note(rect, "a note", TextIcon::Note, AnnotColor::Gray(0.0)),
        BuiltAnnot::free_text(rect, "text", &da, Quadding::Left, &style),
        BuiltAnnot::redact_mark(MARK_RECT, &mark),
        BuiltAnnot::redact_quads(&mark).unwrap(),
    ];
    for built in &others {
        assert_eq!(built.da_font, None);
        assert!(format!("{built:?}").contains("da_font: false"));
    }

    // apply: the stream and the annotation, the font bound where it was
    // written and not written again, /DA as given; then the page.
    let debug = format!("{note:?}");
    assert!(
        debug.contains("da_font: true") && !debug.contains("Written"),
        "{debug}"
    );
    let page = ObjectId::new(1, 0);
    let file = BTreeMap::from([
        (page, Object::from(dict! { "Type" => Object::name("Page") })),
        // Occupied, so any un-renumbered `(1, 0)` reference is caught.
        (
            ObjectId::new(2, 0),
            Object::from(dict! { "Type" => Object::name("Catalog") }),
        ),
    ]);
    let mut store = Overlay::new(&file, 2);
    let id = note.apply(&mut store, page, &mut HashMap::new()).unwrap();
    assert_eq!(store.puts().len(), 3);
    assert_eq!(id, ObjectId::new(4, 0));
    let dict = store.puts()[&id].as_dict().unwrap();
    assert_eq!(
        dict.get(b"DA").and_then(Object::as_bytes),
        Some(&b"/Helv 10 Tf 0 g"[..])
    );
    let ap = (dict.get(b"AP").and_then(Object::as_dict))
        .and_then(|ap| ap.get(b"N")?.as_reference())
        .unwrap();
    assert_eq!(ap, ObjectId::new(3, 0));
    let form = store.puts()[&ap].as_stream().unwrap();
    let fonts = (form.dict.get(b"Resources").and_then(Object::as_dict))
        .and_then(|resources| resources.get(b"Font")?.as_dict())
        .unwrap();
    assert!(
        fonts
            .iter()
            .all(|(_, font)| font.as_reference() == Some(ObjectId::new(9, 0)))
    );

    // Multi-object `Res::of`: internal `(1, 0)` references are never leaked into
    // `SynthesizedAp::resources` / `to_stream()`, and `SynthesizedAp::apply`
    // and `BuiltAnnot::apply` write and renumber them cleanly.
    let multi_font = Res::of(vec![
        Object::from(dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type1"),
            "BaseFont" => Object::name("Helvetica"),
            "Encoding" => Object::reference(1),
        }),
        Object::from(dict! {
            "Type" => Object::name("Encoding"),
            "BaseEncoding" => Object::name("WinAnsiEncoding"),
        }),
    ])
    .unwrap();
    let multi_note = BuiltAnnot::free_text_with_font(
        rect,
        "\u{3B1}",
        &da,
        Quadding::Left,
        &style,
        multi_font.clone(),
        &greek,
    )
    .unwrap();
    let multi_ap = multi_note.normal_ap.as_ref().unwrap();
    assert!(multi_ap.resources.is_empty(), "{:?}", multi_ap.resources);
    assert!(!multi_ap.to_stream().dict.has(b"Resources"));

    // Numbers from 10 on, over the page and the catalog.
    let mut store = Overlay::new(&file, 9);
    let ap_id = multi_ap.clone().apply(&mut store, &mut HashMap::new());
    let store = store.into_puts();
    assert_eq!(store.keys().next(), Some(&ObjectId::new(10, 0)));
    let ap_stream = store[&ap_id].as_stream().unwrap();
    let ap_fonts = ap_stream
        .dict
        .get(b"Resources")
        .unwrap()
        .as_dict()
        .unwrap()
        .get(b"Font")
        .unwrap()
        .as_dict()
        .unwrap();
    let (_, font_ref) = ap_fonts.iter().next().unwrap();
    let font_oid = font_ref.as_reference().unwrap();
    let enc_oid = store[&font_oid]
        .as_dict()
        .unwrap()
        .get(b"Encoding")
        .unwrap()
        .as_reference()
        .unwrap();
    assert_ne!(enc_oid, ObjectId::new(1, 0));
    assert_eq!(
        store[&enc_oid].as_dict().unwrap().get(b"BaseEncoding"),
        Some(&Object::name("WinAnsiEncoding"))
    );

    let mut store2 = Overlay::new(&file, 19);
    let annot_id = multi_note
        .apply(&mut store2, page, &mut HashMap::new())
        .unwrap();
    // Encoding + Font + AP stream + Annot = 4 objects, and the page.
    let store2 = store2.into_puts();
    assert_eq!(store2.len(), 5);
    assert_eq!(store2.keys().last(), Some(&annot_id));
    assert!(store2.contains_key(&page));
}

/// The size a FreeText's first line is drawn at.
fn tf_size(ap: &SynthesizedAp) -> f32 {
    let text = content_text(ap);
    let line = text.lines().find(|line| line.ends_with(" Tf")).unwrap();
    line.split(' ').nth(1).unwrap().parse().unwrap()
}

#[test]
fn free_text_is_sized_to_its_box_only_for_a_size_of_zero() {
    let rect = Rect::new(0.0, 0.0, 120.0, 40.0);
    let style = PaintStyle::new(None, None);
    let long = "Enough words to fill a small box several times over, so that they fit \
                only at a size well below twelve.";
    let draw = |text: &str, da: Option<&DefaultAppearance>| {
        synth_free_text(rect, text, da, Quadding::Left, &style).unwrap()
    };
    let sized = |size: f32| DefaultAppearance::new(b"Helv".to_vec(), size, None);
    let twelve = draw(long, Some(&sized(12.0)));
    assert_eq!(tf_size(&twelve), 12.0);

    // No /DA, a /DA with no Tf, and a size below 0 or not a number: 12.
    assert_eq!(draw(long, None), twelve);
    assert_eq!(draw(long, Some(&DefaultAppearance::default())), twelve);
    assert_eq!(draw(long, Some(&sized(-5.0))), twelve);
    assert_eq!(draw(long, Some(&sized(f32::NAN))), twelve);
    // A size above 0 as given.
    assert_eq!(tf_size(&draw(long, Some(&sized(7.5)))), 7.5);
    assert_eq!(tf_size(&draw(long, Some(&sized(30.0)))), 30.0);

    // Exactly 0: sized to the box where the layout can, between 4 and 12.
    let auto = draw(long, Some(&sized(0.0)));
    let short = draw("Short", Some(&sized(0.0)));
    if cfg!(feature = "text-layout") {
        let size = tf_size(&auto);
        assert!((4.0..10.0).contains(&size), "{size}");
        // All of it is drawn: as many glyphs as a size that small draws.
        let small = draw(long, Some(&sized(size)));
        assert_eq!(read_back(&auto).1, read_back(&small).1);
        assert!(read_back(&auto).1 > read_back(&twelve).1 || read_back(&twelve).1 == 0);
        // Text that fits at the upper bound is drawn at it, exactly.
        assert_eq!(tf_size(&short), 12.0);
        assert!(content_text(&short).contains(" 12 Tf\n"));
        assert_eq!(tf_size(&draw(long, Some(&sized(-0.0)))), tf_size(&auto));
    } else {
        assert_eq!(auto, twelve);
        assert_eq!(tf_size(&short), 12.0);
    }
    // The builder draws what the synthesizer does.
    let built = BuiltAnnot::free_text(rect, long, &sized(0.0), Quadding::Left, &style);
    assert_eq!(built.normal_ap, Some(auto.clone()));

    // In a font given, the same rule.
    #[cfg(feature = "text-layout")]
    {
        use pdf_content_streams::Res;

        let greek = Greek { space: true };
        let text = "\u{3B1}\u{3B2}\u{3B3} ".repeat(30);
        let draw = |da: Option<&DefaultAppearance>| {
            let res = Res::written(ObjectId::new(9, 0));
            crate::synth_free_text_with_font(rect, &text, da, Quadding::Left, &style, res, &greek)
                .unwrap()
                .unwrap()
        };
        assert_eq!(tf_size(&draw(None)), 12.0);
        assert_eq!(tf_size(&draw(Some(&sized(-1.0)))), 12.0);
        assert_eq!(tf_size(&draw(Some(&sized(9.0)))), 9.0);
        assert!((4.0..11.0).contains(&tf_size(&draw(Some(&sized(0.0))))));
    }

    // A redaction's label keeps its own default for 0: its region's height.
    let mark = RedactMark::new()
        .with_interior_color(AnnotColor::Gray(0.0))
        .with_overlay_text("LABEL");
    let (_, by_default) = synth_redact(MARK_RECT, &mark).unwrap();
    let zero = DefaultAppearance::new(b"Helv".to_vec(), 0.0, Some(Color::Gray(1.0)));
    let (_, by_zero) = synth_redact(MARK_RECT, &mark.with_default_appearance(&zero)).unwrap();
    assert_eq!(by_zero, by_default);
    assert_eq!(tf_size(&by_default), 14.0);
}

#[test]
fn a_default_appearances_other_operators_are_not_applied_to_the_text() {
    let rect = Rect::new(0.0, 0.0, 200.0, 60.0);
    let style = PaintStyle::new(None, None);
    let plain = DefaultAppearance::parse(b"/Helv 10 Tf 0 g", &mut Budget::default()).unwrap();
    // Invisible text (3 Tr) and the rest: read, kept, and the text still
    // filled where it was.
    let all = DefaultAppearance::parse(
        b"/Helv 10 Tf 0 g 3 Tr 2 Tc 3 Tw 50 Tz 40 TL 5 Ts",
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(
        all.text_mode,
        Some(pdf_content_streams::TextMode::Invisible)
    );
    let draw = |da: &DefaultAppearance| {
        synth_free_text(rect, "Still shown", Some(da), Quadding::Left, &style).unwrap()
    };
    let shown = draw(&all);
    assert_eq!(shown, draw(&plain));
    let text = content_text(&shown);
    assert!(text.contains("(Still shown) Tj"), "{text}");
    for operator in [" Tr", " Tc", " Tw", " Tz", " TL", " Ts"] {
        assert!(!text.contains(operator), "{operator}");
    }
    assert_eq!(read_back(&shown), (0, 11));

    let mark = RedactMark::new().with_overlay_text("LABEL");
    let (_, ro) = synth_redact(MARK_RECT, &mark.with_default_appearance(&all)).unwrap();
    assert_eq!(
        Some(ro),
        synth_redact(MARK_RECT, &mark.with_default_appearance(&plain)).map(|(_, ro)| ro)
    );
}

/// What `ap.resources` binds `need` to: its category's entry by its name.
fn bound<'a>(ap: &'a SynthesizedAp, need: &pdf_content_streams::Need) -> &'a Object {
    let category = ap.resources.get(need.kind.key()).and_then(Object::as_dict);
    category.and_then(|c| c.get(&need.name)).unwrap()
}

#[test]
fn an_appearance_the_caller_drew_is_held_as_a_synthesized_one_is() {
    use pdf_content_streams::{GState, Res, ResBody, Reserved};

    // A form the caller has written already, by its number, under an
    // opacity, an ExtGState made of its dictionary.
    let written = ObjectId::new(12, 0);
    let draw = || {
        let mut canvas = pdf_gfx::Canvas::new();
        let mut state = GState::default();
        state.fill_alpha = Some(0.5);
        canvas.gstate(state);
        canvas.draw_xobject(Res::written(written), Matrix::translate(2.0, 3.0));
        canvas
    };
    let bbox = Rect::new(0.0, 0.0, 40.0, 20.0);
    // A quarter turn that lands the box on `[0 0 20 40]`.
    let matrix = Matrix::new(0.0, 1.0, -1.0, 0.0, 20.0, 0.0);
    let ap = SynthesizedAp::drawn(bbox, matrix, draw());
    let (content, needs) = draw().finish(&Reserved::default());
    assert_eq!((ap.bbox, ap.matrix), (bbox, matrix));
    assert_eq!((&ap.content, &ap.needs), (&content, &needs));
    assert_eq!(needs.0.len(), 2, "the form and the opacity");
    for need in &needs.0 {
        match need.res.body() {
            ResBody::Written(id) => assert_eq!(bound(&ap, need), &Object::from(*id)),
            ResBody::Objects(objects) => assert_eq!(bound(&ap, need), &objects[0]),
            other => panic!("{other:?}"),
        }
    }
    let stream = ap.to_stream();
    assert_eq!(
        stream.dict.get(b"Matrix"),
        Some(&Object::from(matrix.to_pdf_array()))
    );
    assert_eq!(
        stream.dict.get(b"Resources"),
        Some(&Object::from(ap.resources.clone()))
    );
    assert_eq!(
        stream.data.bytes(),
        Some(&content[..]),
        "the content as drawn"
    );

    // Drawn at the identity, as every synthesized appearance is, its form
    // has no /Matrix.
    let upright = SynthesizedAp::drawn(bbox, Matrix::IDENTITY, draw());
    assert_eq!(upright.to_stream().dict.get(b"Matrix"), None);
    let dbg = format!("{ap:?}");
    assert!(dbg.contains("needs: 2"), "{dbg}");
    assert!(!dbg.contains(" Do"), "no content in {dbg}");
}

#[test]
fn a_synthesized_appearance_is_at_the_identity_and_binds_what_it_needs() {
    let style = PaintStyle::new(Some(AnnotColor::Rgb([1.0, 0.0, 0.0])), None).with_opacity(0.5);
    let shape = crate::synth_shape(ShapeKind::Square, MARK_RECT, &style, None).unwrap();
    let text = synth_free_text(MARK_RECT, "Shown", None, Quadding::Left, &style).unwrap();
    for ap in [&shape, &text] {
        assert_eq!(ap.matrix, Matrix::IDENTITY);
        assert_eq!(ap.to_stream().dict.get(b"Matrix"), None);
        assert!(!ap.needs.0.is_empty());
        let mut categories = std::collections::BTreeSet::new();
        for need in &ap.needs.0 {
            let pdf_content_streams::ResBody::Objects(objects) = need.res.body() else {
                panic!("a synthesized appearance's resource is its objects");
            };
            assert_eq!(bound(ap, need), &objects[0]);
            categories.insert(need.kind.key());
        }
        let bound_names: usize = (ap.resources.iter())
            .map(|(_, c)| c.as_dict().map_or(0, Dict::len))
            .sum();
        assert_eq!(bound_names, ap.needs.0.len(), "nothing bound but its needs");
        assert_eq!(categories.len(), ap.resources.len());
    }
}

/// Every point of every path `ap` paints, in the page's default user space
/// (the form's `/Matrix` and a placement aside), in order.
fn painted_points(ap: &SynthesizedAp) -> Vec<Point> {
    use std::ops::ControlFlow;

    use pdf_content_streams::Paint;
    use pdf_gfx::{Kind, Seg};

    let objects: BTreeMap<ObjectId, Object> = BTreeMap::new();
    let streams = pdf_objects::WithStreams::new(&objects, |id: ObjectId, _limit: usize| {
        Err(pdf_objects::Unreadable::new(id, Why::Damaged, "missing"))
    });
    let resources = Object::from(ap.resources.clone());
    let slices = [&ap.content[..]];
    let mut faults = Vec::new();
    let mut points = Vec::new();
    pdf_gfx::interpret_with(
        streams,
        &pdf_content_streams::Concat::new(&slices),
        Some(&resources),
        &pdf_fonts::Fonts::default(),
        pdf_gfx::Opts::default(),
        &mut pdf_objects::limits::Budget::default(),
        &mut faults,
        |ev| {
            if let Kind::Path(path) = &ev.kind
                && !matches!(path.paint, Paint::None)
            {
                points.extend(path.segments.iter().flat_map(Seg::points));
            }
            ControlFlow::Continue(())
        },
    )
    .unwrap();
    assert!(faults.is_empty());
    points
}

/// `ap`'s content with every number taken out: what it draws, by its
/// operators.
fn operators(ap: &SynthesizedAp) -> Vec<String> {
    String::from_utf8(ap.content.clone())
        .unwrap()
        .split_ascii_whitespace()
        .filter(|w| w.parse::<f32>().is_err())
        .map(str::to_owned)
        .collect()
}

#[test]
fn an_appearance_drawn_in_place_is_the_one_drawn_in_its_own_space_moved() {
    use crate::ApRect;

    let quad = |x0: f32, y0: f32, x1: f32, y1: f32| QuadPoints([x0, y1, x1, y1, x0, y0, x1, y0]);
    let style = |fill: bool, dashed: bool| {
        let mut style = bordered(1.5, BorderStyle::Solid);
        if !fill {
            style.fill = None;
        }
        if dashed {
            style.border.style = BorderStyle::Dashed;
            style.border.dash = vec![4.0, 3.0];
        }
        style
    };
    let red = AnnotColor::Rgb([1.0, 0.0, 0.0]);
    // Each kind drawn for `rect`, from geometry given in the page's space.
    let drawings = |rect: ApRect| -> Vec<(&'static str, Option<SynthesizedAp>)> {
        let r = rect.rect();
        let (x, y) = (r.x0, r.y0);
        let quads = [
            quad(x + 2.0, y + 3.0, x + 50.0, y + 15.0),
            quad(x + 2.0, y + 18.0, x + 30.0, y + 30.0),
        ];
        let path = [
            Point::new(x + 3.0, y + 4.0),
            Point::new(x + 40.25, y + 30.5),
            Point::new(x + 70.0, y + 9.0),
        ];
        let rd = Some([2.5, 3.0, 2.0, 4.0]);
        let ink = Border {
            width: 2.0,
            ..Border::default()
        };
        vec![
            (
                "highlight",
                crate::synth_text_markup(TextMarkupKind::Highlight, rect, &quads, red, 0.5),
            ),
            (
                "underline",
                crate::synth_text_markup(TextMarkupKind::Underline, rect, &quads, red, 1.0),
            ),
            (
                "squiggly",
                crate::synth_text_markup(TextMarkupKind::Squiggly, rect, &quads, red, 1.0),
            ),
            (
                "square",
                crate::synth_shape(ShapeKind::Square, rect, &style(true, false), rd),
            ),
            (
                "square dashed",
                crate::synth_shape(ShapeKind::Square, rect, &style(false, true), rd),
            ),
            (
                "circle",
                crate::synth_shape(ShapeKind::Circle, rect, &style(true, false), rd),
            ),
            (
                "line",
                crate::synth_line(
                    rect,
                    path[0],
                    path[2],
                    (LineEnding::ClosedArrow, LineEnding::Circle),
                    &style(true, false),
                ),
            ),
            (
                "polygon",
                crate::synth_poly(
                    PolyKind::Polygon,
                    rect,
                    &path,
                    (LineEnding::None, LineEnding::None),
                    &style(true, true),
                ),
            ),
            (
                "polyline",
                crate::synth_poly(
                    PolyKind::PolyLine,
                    rect,
                    &path,
                    (LineEnding::OpenArrow, LineEnding::Square),
                    &style(false, false),
                ),
            ),
            (
                "ink",
                crate::synth_ink(rect, &[path.to_vec(), vec![path[1]]], red, &ink, 0.75),
            ),
        ]
    };

    let rect = Rect::new(100.25, 200.5, 180.75, 240.125);
    let own = drawings(ApRect::from(rect));
    let placed = drawings(ApRect::InPlace(rect));
    assert_eq!(ApRect::from(rect), ApRect::Form(rect));
    for ((what, own), (_, placed)) in own.iter().zip(&placed) {
        let (own, placed) = (own.as_ref().unwrap(), placed.as_ref().unwrap());
        assert_eq!(
            own.bbox,
            Rect::new(0.0, 0.0, rect.width(), rect.height()),
            "{what}"
        );
        assert_eq!(placed.bbox, rect, "{what}");
        assert_eq!(
            (own.matrix, placed.matrix),
            (Matrix::IDENTITY, Matrix::IDENTITY)
        );
        assert_eq!(own.needs, placed.needs, "{what}");
        assert_eq!(own.resources, placed.resources, "{what}");
        // The same operators, the same paths: in place each point is the
        // one drawn in the form's own space, moved to the `/Rect`'s corner.
        assert_eq!(operators(own), operators(placed), "{what}");
        let (moved, there) = (painted_points(own), painted_points(placed));
        assert!(!there.is_empty(), "{what}");
        assert_eq!(moved.len(), there.len(), "{what}");
        for (m, t) in moved.iter().zip(&there) {
            let m = Point::new(m.x + rect.x0, m.y + rect.y0);
            assert!(
                (m.x - t.x).abs() < 1e-3 && (m.y - t.y).abs() < 1e-3,
                "{what}: {m:?} moved, {t:?} in place"
            );
        }
        // Drawn where it is, every path inside the `/Rect`.
        read_back(placed);
    }
    // At the origin the two are one.
    let at_origin = Rect::new(0.0, 0.0, 80.5, 39.625);
    for ((what, own), (_, placed)) in drawings(ApRect::Form(at_origin))
        .iter()
        .zip(&drawings(ApRect::InPlace(at_origin)))
    {
        assert_eq!(own, placed, "{what}");
    }
    // A `/Rect` with no area draws nothing either way.
    let flat = Rect::new(10.0, 10.0, 90.0, 10.0);
    for space in [ApRect::Form(flat), ApRect::InPlace(flat)] {
        assert!(drawings(space).iter().all(|(_, ap)| ap.is_none()));
    }
}

/// The frame of the box `[x0 y0 x1 y1]` turned with a page whose `/Rotate`
/// is `degrees`, so that what's drawn through it reads upright on the
/// page as shown: the unit square's top left where the box's reads.
fn turned_frame(r: Rect, degrees: u16) -> Matrix {
    let (w, h) = (r.width(), r.height());
    match degrees {
        // The square's x up the page, its y to the right of it.
        90 => Matrix {
            a: 0.0,
            b: h,
            c: w,
            d: 0.0,
            e: r.x0,
            f: r.y0,
        },
        180 => Matrix {
            a: -w,
            b: 0.0,
            c: 0.0,
            d: h,
            e: r.x1,
            f: r.y0,
        },
        270 => Matrix {
            a: 0.0,
            b: -h,
            c: -w,
            d: 0.0,
            e: r.x1,
            f: r.y1,
        },
        _ => Matrix {
            a: w,
            b: 0.0,
            c: 0.0,
            d: -h,
            e: r.x0,
            f: r.y1,
        },
    }
}

#[test]
fn a_caret_is_its_triangle_through_its_frame_and_is_drawn_so() {
    use crate::{ApRect, caret_outline, synth_caret};

    // Upright: its base along the bottom, its tip at the top's middle.
    let b = Rect::new(10.0, 20.0, 22.0, 32.0);
    let upright = caret_outline(turned_frame(b, 0));
    assert_eq!(
        upright,
        [
            Point::new(10.0, 20.0),
            Point::new(16.0, 32.0),
            Point::new(22.0, 20.0)
        ]
    );
    // On a turned page it reads upright as the page is shown: its tip on
    // the side the page's top is, the base on the other.
    assert_eq!(
        caret_outline(turned_frame(b, 90)),
        [
            Point::new(22.0, 20.0),
            Point::new(10.0, 26.0),
            Point::new(22.0, 32.0)
        ]
    );
    assert_eq!(
        caret_outline(turned_frame(b, 180)),
        [
            Point::new(22.0, 32.0),
            Point::new(16.0, 20.0),
            Point::new(10.0, 32.0)
        ]
    );
    assert_eq!(
        caret_outline(turned_frame(b, 270)),
        [
            Point::new(10.0, 32.0),
            Point::new(22.0, 26.0),
            Point::new(10.0, 20.0)
        ]
    );
    // Each point is the frame applied to its own place in the square, to
    // the bit, whatever the frame: a viewer that paints the caret by the
    // same frame paints these numbers.
    let odd = Matrix {
        a: 7.3,
        b: 0.0,
        c: 0.0,
        d: 4.1,
        e: 100.3,
        f: 200.7,
    };
    let unit = [(0.0, 1.0), (0.5, 0.0), (1.0, 1.0)].map(|(x, y)| odd.apply(Point::new(x, y)));
    let got = caret_outline(odd);
    for (g, u) in got.iter().zip(&unit) {
        assert_eq!(
            (g.x.to_bits(), g.y.to_bits()),
            (u.x.to_bits(), u.y.to_bits())
        );
    }

    // Drawn: the triangle filled, in the form's space or in place.
    let rect = Rect::new(8.0, 18.0, 24.0, 34.0);
    let red = AnnotColor::Rgb([1.0, 0.0, 0.0]);
    let frame = turned_frame(b, 0);
    let own = synth_caret(rect, frame, red, 1.0).unwrap();
    assert_eq!(
        content_text(&own),
        "q\n1 0 0 rg\n2 2 m\n8 14 l\n14 2 l\nh\nf\nQ\n"
    );
    assert_eq!(own.bbox, Rect::new(0.0, 0.0, 16.0, 16.0));
    let placed = synth_caret(ApRect::InPlace(rect), frame, red, 1.0).unwrap();
    assert_eq!(
        content_text(&placed),
        "q\n1 0 0 rg\n10 20 m\n16 32 l\n22 20 l\nh\nf\nQ\n"
    );
    assert_eq!((placed.bbox, placed.matrix), (rect, Matrix::IDENTITY));
    assert!(placed.needs.0.is_empty());
    for ap in [&own, &placed] {
        assert_eq!(read_back(ap), (1, 0));
    }
    // Translucent: under an ExtGState of its alpha.
    let faint = synth_caret(ApRect::InPlace(rect), frame, red, 0.5).unwrap();
    assert_eq!(faint.needs.0.len(), 1);
    assert!(content_text(&faint).contains(" gs\n1 0 0 rg\n10 20 m\n"));
    // Nothing to draw in, or nowhere.
    let clear = synth_caret(rect, frame, AnnotColor::Transparent, 1.0).unwrap();
    assert!(clear.content.is_empty());
    let flat = Rect::new(8.0, 18.0, 24.0, 18.0);
    assert!(synth_caret(flat, frame, red, 1.0).is_none());

    // As read from a file: in the box `/RD` leaves, upright on the page.
    let mut store = Store::default();
    let id = store.put(dict! {
        "Type" => Object::name("Annot"),
        "Subtype" => Object::name("Caret"),
        "Rect" => vec![Object::from(8), Object::from(18), Object::from(24), Object::from(34)],
        "RD" => vec![Object::from(2), Object::from(2), Object::from(2), Object::from(2)],
        "C" => vec![Object::from(1), Object::from(0), Object::from(0)],
        "Sy" => Object::name("None"),
    });
    let page = dict! { "Annots" => vec![Object::from(id)] };
    let annots = page_annots(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(synth_annot(&annots[0]), Some(own));
}

#[test]
fn an_attachment_s_icon_is_its_strokes_through_its_frame_and_is_drawn_so() {
    use crate::{ApRect, attachment_icon_strokes, synth_file_attachment};

    let icons = [
        AttachmentIcon::PushPin,
        AttachmentIcon::Paperclip,
        AttachmentIcon::Graph,
        AttachmentIcon::Tag,
    ];
    let b = Rect::new(100.0, 200.0, 120.0, 220.0);
    let frame = turned_frame(b, 0);
    // A pushpin's head and pin, a paperclip's wire, a graph's axes and
    // three bars, a tag's outline and hole: each inside its box, a line
    // of two points or more.
    for (icon, strokes) in icons.iter().zip([2, 1, 4, 2]) {
        let drawn = attachment_icon_strokes(icon, frame);
        assert_eq!(drawn.len(), strokes, "{icon:?}");
        for p in drawn.iter().flatten() {
            assert!(
                p.x > b.x0 && p.x < b.x1 && p.y > b.y0 && p.y < b.y1,
                "{icon:?}: {p:?}"
            );
        }
        assert!(drawn.iter().all(|s| s.len() >= 2), "{icon:?}");
    }
    // Upright, a pin's point is at the bottom of its box; on a page turned
    // a quarter, toward the right of it, the page's bottom as shown.
    let pin = |frame| attachment_icon_strokes(&AttachmentIcon::PushPin, frame)[1].clone();
    assert_eq!(
        pin(frame),
        [Point::new(110.0, 208.8), Point::new(110.0, 201.2)]
    );
    let quarter = pin(turned_frame(b, 90));
    assert!((quarter[1].x - 118.8).abs() < 1e-4 && (quarter[1].y - 210.0).abs() < 1e-4);
    // A name the standard doesn't have is the default, the pushpin.
    assert_eq!(
        attachment_icon_strokes(&AttachmentIcon::Other(Box::from(&b"Star"[..])), frame),
        attachment_icon_strokes(&AttachmentIcon::PushPin, frame)
    );
    // Each point is the frame applied to its own place in the square, to
    // the bit.
    let odd = Matrix {
        a: 7.3,
        b: 0.0,
        c: 0.0,
        d: 4.1,
        e: 100.3,
        f: 200.7,
    };
    let clip = attachment_icon_strokes(&AttachmentIcon::Paperclip, odd);
    let first = odd.apply(Point::new(0.36, 0.72));
    assert_eq!(
        (clip[0][0].x.to_bits(), clip[0][0].y.to_bits()),
        (first.x.to_bits(), first.y.to_bits())
    );

    // Drawn: each stroke in the pen, round at its ends and joins.
    let rect = Rect::new(97.5, 197.5, 122.5, 222.5);
    let red = AnnotColor::Rgb([1.0, 0.0, 0.0]);
    let graph = AttachmentIcon::Graph;
    let placed = synth_file_attachment(ApRect::InPlace(rect), &graph, frame, red, 1.0).unwrap();
    assert_eq!(
        content_text(&placed),
        "q\n1 0 0 RG\n1.5 w\n1 J\n1 j\n102.8 218 m\n102.8 202.8 l\n118 202.8 l\nS\n\
         106.4 202.8 m\n106.4 208.4 l\nS\n110.4 202.8 m\n110.4 212.8 l\nS\n\
         114.4 202.8 m\n114.4 216.4 l\nS\nQ\n"
    );
    assert_eq!((placed.bbox, placed.matrix), (rect, Matrix::IDENTITY));
    let own = synth_file_attachment(rect, &graph, frame, red, 1.0).unwrap();
    assert_eq!(own.bbox, Rect::new(0.0, 0.0, 25.0, 25.0));
    assert!(content_text(&own).contains("\n5.3 20.5 m\n5.3 5.3 l\n20.5 5.3 l\nS\n"));
    for ap in [&own, &placed] {
        assert_eq!(read_back(ap), (4, 0));
    }
    let faint = synth_file_attachment(rect, &graph, frame, red, 0.25).unwrap();
    assert_eq!(faint.needs.0.len(), 1);
    let clear = synth_file_attachment(rect, &graph, frame, AnnotColor::Transparent, 1.0).unwrap();
    assert!(clear.content.is_empty());
    let flat = Rect::new(97.5, 197.5, 97.5, 222.5);
    assert!(synth_file_attachment(flat, &graph, frame, red, 1.0).is_none());

    // As read from a file: its icon over its whole `/Rect`, upright.
    let mut store = Store::default();
    let id = store.put(dict! {
        "Type" => Object::name("Annot"),
        "Subtype" => Object::name("FileAttachment"),
        "Rect" => vec![Object::from(100), Object::from(200), Object::from(120), Object::from(220)],
        "Name" => Object::name("Graph"),
        "C" => vec![Object::from(1), Object::from(0), Object::from(0)],
    });
    let page = dict! { "Annots" => vec![Object::from(id)] };
    let annots = page_annots(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    assert_eq!(
        synth_annot(&annots[0]),
        synth_file_attachment(b, &graph, frame, red, 1.0)
    );
}

#[test]
fn clouds_bulge_outward_whichever_way_round() {
    use crate::{ApRect, cloud_outline, cloud_step, synth_cloud, synth_poly, synth_shape};

    // A scallop's length: 9 and three times the width, at most 30, times
    // the intensity.
    assert_eq!(cloud_step(1.5, 1.0), 13.5);
    assert_eq!(cloud_step(10.0, 1.0), 30.0);
    assert_eq!(cloud_step(1.0, 2.0), 24.0);
    assert_eq!(cloud_step(1.0, 0.0), 0.0);

    let square = [
        Point::new(100.0, 100.0),
        Point::new(200.0, 100.0),
        Point::new(200.0, 200.0),
        Point::new(100.0, 200.0),
    ];
    let reversed: Vec<Point> = square.iter().rev().copied().collect();
    for pts in [square.to_vec(), reversed] {
        let curves = cloud_outline(&pts, 20.0);
        assert_eq!(curves.len(), 20);
        for (i, [from, c1, c2, to]) in curves.iter().enumerate() {
            // Every control point is outside the square, and each scallop
            // starts where the one before it ends.
            for c in [c1, c2] {
                let inside = c.x > 100.0 && c.x < 200.0 && c.y > 100.0 && c.y < 200.0;
                assert!(!inside, "{c:?}");
            }
            let next = curves[(i + 1) % curves.len()][0];
            assert_eq!(*to, next, "{i}");
            assert!(pts.contains(from) || i % 5 != 0);
        }
    }
    // None for an outline that isn't one, or a step that cuts nothing or
    // too much; a side under 0.01 has none.
    assert!(cloud_outline(&square[..2], 20.0).is_empty());
    for step in [0.0, -1.0, f32::NAN, f32::INFINITY] {
        assert!(cloud_outline(&square, step).is_empty(), "{step}");
    }
    let huge = square.map(|p| Point::new(p.x * 1e6, p.y * 1e6));
    assert!(cloud_outline(&huge, 1.0).is_empty());
    let mut repeated = square.to_vec();
    repeated.insert(1, square[0]);
    assert_eq!(cloud_outline(&repeated, 20.0), cloud_outline(&square, 20.0));

    // Drawn round an outline of the caller's: one path of the scallops,
    // filled and stroked, in place or in the form's space alike.
    let red = AnnotColor::Rgb([1.0, 0.0, 0.0]);
    let mut style = PaintStyle::new(Some(red), Some(AnnotColor::Gray(0.8))).with_border(Border {
        width: 1.5,
        cloudy_intensity: Some(1.0),
        ..Border::default()
    });
    let rect = Rect::new(80.0, 80.0, 220.0, 220.0);
    let placed = synth_cloud(ApRect::InPlace(rect), &square, &style).unwrap();
    let curves = cloud_outline(&square, cloud_step(1.5, 1.0));
    let text = content_text(&placed);
    assert!(
        text.starts_with("q\n1 0 0 RG\n1.5 w\n0.8 g\n100 100 m\n"),
        "{text}"
    );
    assert_eq!(text.matches(" c\n").count(), curves.len());
    assert!(text.ends_with("h\nB\nQ\n"), "{text}");
    assert_eq!(read_back(&placed), (1, 0));
    let own = synth_cloud(rect, &square, &style).unwrap();
    assert_eq!(operators(&own), operators(&placed));
    assert_eq!(painted_points(&own).len(), painted_points(&placed).len());
    // A dashed one under its dashes; with no line, filled alone; with
    // nothing to paint, empty; an outline that makes no scallops, as it is.
    style.border.style = BorderStyle::Dashed;
    style.border.dash = vec![4.0, 3.0];
    let dashed = content_text(&synth_cloud(rect, &square, &style).unwrap());
    assert!(
        dashed.starts_with("q\n1 0 0 RG\n1.5 w\n[4 3] 0 d\n0.8 g\n"),
        "{dashed}"
    );
    style.border.width = 0.0;
    let filled = content_text(&synth_cloud(rect, &square, &style).unwrap());
    assert!(
        filled.starts_with("q\n0.8 g\n") && filled.ends_with("h\nf\nQ\n"),
        "{filled}"
    );
    style.fill = None;
    assert!(
        synth_cloud(rect, &square, &style)
            .unwrap()
            .content
            .is_empty()
    );
    style.border.width = 1.5;
    style.border.cloudy_intensity = Some(0.0);
    let plain = content_text(&synth_cloud(rect, &square, &style).unwrap());
    assert!(
        plain.ends_with("20 20 m\n120 20 l\n120 120 l\n20 120 l\nh\nS\nQ\n"),
        "{plain}"
    );
    let flat = Rect::new(80.0, 80.0, 220.0, 80.0);
    assert!(synth_cloud(flat, &square, &style).is_none());

    // A cloudy circle: scallops round its 32 sides; a cloudy polygon round
    // its vertices; a polyline has none; an intensity of 0 is no cloud.
    let cloudy = |intensity| {
        PaintStyle::new(Some(red), None).with_border(Border {
            width: 1.0,
            cloudy_intensity: Some(intensity),
            ..Border::default()
        })
    };
    let rd = Some([10.0; 4]);
    let circle = synth_shape(ShapeKind::Circle, rect, &cloudy(1.0), rd).unwrap();
    assert_eq!(content_text(&circle).matches(" c\n").count(), 32);
    assert_eq!(read_back(&circle), (1, 0));
    let polygon = synth_poly(
        PolyKind::Polygon,
        rect,
        &square,
        (LineEnding::None, LineEnding::None),
        &cloudy(1.0),
    )
    .unwrap();
    assert_eq!(
        content_text(&polygon).matches(" c\n").count(),
        cloud_outline(&square, cloud_step(1.0, 1.0)).len()
    );
    let polyline = synth_poly(
        PolyKind::PolyLine,
        rect,
        &square,
        (LineEnding::None, LineEnding::None),
        &cloudy(1.0),
    )
    .unwrap();
    assert!(!content_text(&polyline).contains(" c\n"));
    let none = synth_shape(ShapeKind::Square, rect, &cloudy(0.0), rd).unwrap();
    let mut plain_style = cloudy(0.0);
    plain_style.border.cloudy_intensity = None;
    assert_eq!(
        none,
        synth_shape(ShapeKind::Square, rect, &plain_style, rd).unwrap()
    );

    // As read from a file: a `/Square` with `/BE /S /C` is drawn cloudy.
    let mut store = Store::default();
    let id = store.put(dict! {
        "Type" => Object::name("Annot"),
        "Subtype" => Object::name("Square"),
        "Rect" => vec![Object::from(80), Object::from(80), Object::from(220), Object::from(220)],
        "RD" => vec![Object::from(10), Object::from(10), Object::from(10), Object::from(10)],
        "C" => vec![Object::from(1), Object::from(0), Object::from(0)],
        "BE" => dict! { "S" => Object::name("C"), "I" => 1 },
    });
    let page = dict! { "Annots" => vec![Object::from(id)] };
    let annots = page_annots(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    let read = synth_annot(&annots[0]).unwrap();
    assert_eq!(
        read,
        synth_shape(ShapeKind::Square, rect, &cloudy(1.0), rd).unwrap()
    );
    assert!(content_text(&read).matches(" c\n").count() > 4);
}

/// A page's annotations spend the budget they're read within: a unit of work
/// each entry of `/Annots`, read or not, and of memory what's kept of each, its
/// own size and its text, quadrilaterals and points. Past what's left, the read
/// is refused; at it, nothing's left out.
#[test]
fn a_pages_annotations_spend_the_budget_and_stop_where_it_runs_out() {
    let mut store = Store::default();
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(10),
            Object::from(10),
        ]
    };
    let mark = store.put(dict! {
        "Subtype" => Object::name("Highlight"),
        "Rect" => rect(),
        "QuadPoints" => (0..16).map(Object::from).collect::<Vec<_>>(),
        "Contents" => Object::text("abc"),
    });
    let ink = store.put(dict! {
        "Subtype" => Object::name("Ink"),
        "Rect" => rect(),
        "InkList" => vec![Object::from((0..6).map(Object::from).collect::<Vec<_>>())],
    });
    let missing = ObjectId::new(99, 0);
    let page = dict! {
        "Annots" => vec![Object::from(mark), Object::from(ink), Object::from(missing)],
    };
    let read = |bounds: Bounds| {
        page_annots(
            &store.objects,
            &page,
            None,
            Rules::Iso,
            &mut bounds.budget(),
        )
    };
    let mut budget = Bounds::DEFAULT.budget();
    let whole = page_annots(&store.objects, &page, None, Rules::Iso, &mut budget).unwrap();
    assert_eq!(whole.len(), 2);
    assert_eq!(budget.work_used(), 3);
    let bytes = budget.memory_used();
    let kept = 2 * size_of::<Annot<'_>>()
        + 2 * size_of::<QuadPoints>()
        + 3 * size_of::<Point>()
        + size_of::<Vec<Point>>()
        + "abc".len();
    assert!(bytes >= kept, "{bytes} {kept}");

    assert_eq!(read(Bounds::DEFAULT.with_work(3)).as_ref(), Ok(&whole));
    assert_eq!(
        read(Bounds::DEFAULT.with_work(2)),
        Err(Error::Budget(BudgetExhausted::Work {
            used: 0,
            requested: 3,
            limit: 2,
        }))
    );
    assert_eq!(
        read(Bounds::DEFAULT.with_memory(bytes)).as_ref(),
        Ok(&whole)
    );
    assert!(matches!(
        read(Bounds::DEFAULT.with_memory(bytes - 1)),
        Err(Error::Budget(BudgetExhausted::Memory { .. }))
    ));
}

/// What an annotation keeps of its arrays and its text is charged before it's
/// kept: a thousand quadrilaterals, an ink list's thousand points, or text of
/// ten thousand bytes past what's left of the memory aren't read at all.
#[test]
fn quads_points_and_text_past_the_memory_are_refused() {
    let objects = BTreeMap::new();
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(10),
            Object::from(10),
        ]
    };
    let numbers = |count: i64| (0..count).map(Object::from).collect::<Vec<_>>();
    let mark = dict! {
        "Subtype" => Object::name("Highlight"),
        "Rect" => rect(),
        "QuadPoints" => numbers(8_000),
    };
    let ink = dict! {
        "Subtype" => Object::name("Ink"),
        "Rect" => rect(),
        "InkList" => vec![Object::from(numbers(2_000))],
    };
    let note = dict! {
        "Subtype" => Object::name("Text"),
        "Rect" => rect(),
        "Contents" => Object::text(&"a".repeat(10_000)),
    };
    fn from<'o>(
        objects: &'o BTreeMap<ObjectId, Object>,
        dict: &'o Dict,
        memory: usize,
    ) -> Result<Annot<'o>, Error> {
        let mut budget = Bounds::DEFAULT.with_memory(memory).budget();
        Annot::from_dict(objects, dict, None, Rules::Iso, &mut budget)
    }
    let each = [
        (&mark, 1_000 * size_of::<QuadPoints>()),
        (&ink, 1_000 * size_of::<Point>()),
        (&note, 10_000),
    ];
    for (dict, kept) in each {
        let read = from(&objects, dict, 1 << 20).unwrap();
        assert!(matches!(
            from(&objects, dict, kept - 1),
            Err(Error::Budget(BudgetExhausted::Memory { .. }))
        ));
        assert_eq!(from(&objects, dict, kept + (64 << 10)).as_ref(), Ok(&read));
    }
}

/// A reply is followed to its root `REPLY_DEPTH` hops up `/IRT`: a chain one
/// deeper leaves its last reply a root of its own, which is told.
#[test]
fn a_reply_chain_is_followed_as_far_as_reply_depth() {
    let mut store = Store::default();
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(10),
            Object::from(10),
        ]
    };
    let mut ids = vec![store.put(dict! { "Subtype" => Object::name("Text"), "Rect" => rect() })];
    for _ in 0..=REPLY_DEPTH {
        let above = *ids.last().unwrap();
        ids.push(store.put(dict! {
            "Subtype" => Object::name("Text"),
            "Rect" => rect(),
            "IRT" => above,
        }));
    }
    let page = dict! { "Annots" => ids.iter().copied().map(Object::from).collect::<Vec<_>>() };
    let annots = page_annots(
        &store.objects,
        &page,
        None,
        Rules::Iso,
        &mut Budget::default(),
    )
    .unwrap();
    let mut told = Vec::new();
    let threads = resolve_threads(&annots, &mut told);
    assert_eq!(threads.len(), 2);
    assert_eq!(threads[0].root_index, 0);
    assert_eq!(threads[0].replies, (1..=REPLY_DEPTH).collect::<Vec<_>>());
    assert_eq!(threads[1].root_index, REPLY_DEPTH + 1);
    let faults: Vec<_> = told.iter().map(|(_, fault)| fault.clone()).collect();
    assert_eq!(faults, [Fault::InvalidReplyChain]);
    assert_eq!(REPLY_DEPTH, 256);
}

/// An annotation's own `/DA` is parsed once, as it's read, and what departs
/// in it is told once, in the annotation's object, with the operator and its
/// offset in the string where it has one; what parses is kept. One that
/// names no font is told so, whatever the subtype that has one (ISO 32000-2,
/// §12.7.4.3), and kept, its font none.
#[test]
fn a_default_appearance_string_s_departures_are_told_once_where_they_are() {
    use pdf_content_streams::Operator;
    use pdf_objects::fault::Place;

    let mut store = Store::default();
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(10),
            Object::from(10),
        ]
    };
    // `rg` with two operands, a `Tr` of no mode, and a font after them.
    let widget = store.put(dict! {
        "Subtype" => Object::name("Widget"),
        "Rect" => rect(),
        "DA" => Object::text("1 0 rg 9 Tr /Helv 12 Tf"),
    });
    let free_text = store.put(dict! {
        "Subtype" => Object::name("FreeText"),
        "Rect" => rect(),
        "DA" => Object::text("0 0 1 rg"),
    });
    let unlexed = store.put(dict! {
        "Subtype" => Object::name("Redact"),
        "Rect" => rect(),
        "DA" => Object::text("/Helv 12 Tf (open"),
    });
    // A square has no `/DA` to read: none is told of it.
    let square = store.put(dict! {
        "Subtype" => Object::name("Square"),
        "Rect" => rect(),
        "DA" => Object::text("9 Tr"),
    });
    let page = dict! {
        "Annots" => vec![
            Object::from(widget),
            Object::from(free_text),
            Object::from(unlexed),
            Object::from(square),
        ],
    };
    for rules in [Rules::Iso, Rules::Pdfium] {
        let mut told = Vec::new();
        let annots = page_annots_with(
            &store.objects,
            &page,
            None,
            rules,
            &mut Budget::default(),
            &mut told,
        )
        .unwrap();
        let da = |fault| Fault::DefaultAppearance(fault);
        assert_eq!(
            told,
            [
                (
                    Place::new(Some(widget), None),
                    da(pdf_gfx::Fault::DefaultAppearanceOperand {
                        at: 4,
                        operator: Operator::FillRgb,
                    })
                ),
                (
                    Place::new(Some(widget), None),
                    da(pdf_gfx::Fault::DefaultAppearanceTextMode { at: 9 })
                ),
                (
                    Place::new(Some(free_text), None),
                    da(pdf_gfx::Fault::DefaultAppearanceNoFont)
                ),
                (
                    Place::new(Some(unlexed), None),
                    da(pdf_gfx::Fault::DefaultAppearanceUnreadable(
                        match &told[3].1 {
                            Fault::DefaultAppearance(
                                pdf_gfx::Fault::DefaultAppearanceUnreadable(error),
                            ) => *error,
                            other => panic!("{other:?}"),
                        }
                    ))
                ),
            ],
            "{rules:?}"
        );
        // Its words name the operator and the offset.
        assert_eq!(
            told[0].1.to_string(),
            "a default appearance string's rg at byte 4 lacks an operand it needs"
        );
        assert_eq!(
            told[1].1.to_string(),
            "a default appearance string's Tr at byte 9 gives no text rendering mode"
        );
        assert_eq!(
            told[2].1.to_string(),
            "a default appearance string names no font"
        );
        let TypedAnnot::Widget(typed) = annots[0].typed() else {
            panic!("a widget")
        };
        let kept = typed.da.as_ref().unwrap();
        assert_eq!(kept.font_name.as_deref(), Some(&b"Helv"[..]));
        assert_eq!(kept.font_size, Some(12.0));
        let TypedAnnot::FreeText(typed) = annots[1].typed() else {
            panic!("a free text annotation")
        };
        let kept = typed.da.as_ref().unwrap();
        assert_eq!(kept.font_name, None);
        assert_eq!(kept.color, Some(Color::Rgb([0.0, 0.0, 1.0])));
        let TypedAnnot::Redact(typed) = annots[2].typed() else {
            panic!("a redaction")
        };
        assert_eq!(typed.da, None);
        // The same read, told nothing, reads the same.
        let quiet = page_annots(&store.objects, &page, None, rules, &mut Budget::default());
        assert_eq!(quiet.unwrap(), annots);
    }
}

/// An error of `pdf-semantics` of a kind this crate doesn't name is kept as it
/// is: its words, once, which its chain gives too. A kind this crate names
/// keeps its name.
#[test]
fn a_semantics_error_of_a_kind_not_named_is_kept_and_printed_once() {
    use pdf_objects::chain;
    use pdf_semantics::dest;

    let lower = pdf_semantics::Error::Dest(dest::Error::TooManyDests);
    let error = Error::Semantics(lower.clone());
    assert_eq!(error.to_string(), lower.to_string());
    assert_eq!(chain(&error).to_string(), lower.to_string());
    assert_eq!(
        Error::from(dest::Error::TooManyDests),
        Error::Limit(Cap::DestTree)
    );
    let unreadable = pdf_objects::Unreadable::new(ObjectId::new(3, 0), Why::Locked, "locked");
    let error = Error::from(dest::Error::Unreadable(unreadable.clone()));
    assert_eq!(error, Error::Unreadable(unreadable.clone()));
    assert_eq!(error.to_string(), unreadable.to_string());
}

/// A page's `/Annots` reached through a reference to a reference is flattened
/// as `page_annots` reads it: the annotations not flattened are kept, each in
/// its slot.
#[test]
fn flattening_keeps_what_it_passes_over_of_annots_reached_through_references() {
    let mut store = Store::default();
    let stamp = flat_annot(&mut store, "Stamp", 0);
    let square = flat_annot(&mut store, "Square", 20);
    let array = store.put(vec![Object::from(stamp), Object::from(square)]);
    let between = store.put(Object::from(array));
    for annots in [Object::from(array), Object::from(between)] {
        let page = dict! { "Type" => Object::name("Page"), "Annots" => annots };
        let plan = plan_flatten_filtered(
            &store.objects,
            &page,
            None,
            None,
            Rules::Iso,
            FlattenOpts::DEFAULT,
            |a| *a.subtype() == AnnotSubtype::Stamp,
            &mut Budget::default(),
        )
        .unwrap();
        assert_eq!((plan.drawn_count, plan.removed_count), (1, 1));
        assert_eq!(plan.kept_annots, [Object::from(square)]);
    }
}

/// A value is followed through `HOPS` references at most, as every reader of
/// the family follows one by ISO's rules: a page's `/Annots` one reference
/// further is past the cap, which ISO 32000-2 doesn't set, so the read fails
/// (`Why::Capped`); a chain that meets a reference again is a loop, the
/// file's damage, none and told.
#[test]
fn a_chain_of_references_is_followed_as_far_as_hops() {
    use pdf_objects::Why;
    use pdf_objects::limits::HOPS;

    let far = |length: usize, looped: bool| {
        let mut store = Store::default();
        let annot = flat_annot(&mut store, "Square", 0);
        let ids: Vec<ObjectId> = (0..length)
            .map(|_| store.put(Object::from(Value::Null)))
            .collect();
        for pair in ids.windows(2) {
            store.objects.insert(pair[0], Object::from(pair[1]));
        }
        let last = match looped {
            true => Object::from(ids[0]),
            false => Object::from(vec![Object::from(annot)]),
        };
        store.objects.insert(ids[length - 1], last);
        let page = dict! { "Annots" => ids[0] };
        let mut told = Vec::new();
        let annots = page_annots_with(
            &store.objects,
            &page,
            None,
            Rules::Iso,
            &mut Budget::default(),
            &mut told,
        );
        let told: Vec<Fault> = told.into_iter().map(|(_, fault)| fault).collect();
        (annots.map(|annots| annots.len()), told)
    };
    assert_eq!(far(HOPS, false), (Ok(1), vec![]));
    let (past, told) = far(HOPS + 1, false);
    assert!(
        matches!(past, Err(Error::Unreadable(ref u)) if u.why == Why::Capped),
        "{past:?}"
    );
    assert_eq!(told, vec![]);
    assert_eq!(far(3, true), (Ok(0), vec![Fault::ReferenceLoop]));
    assert_eq!(far(1, true), (Ok(0), vec![Fault::ReferenceLoop]));
    // A loop longer than `HOPS` is a loop still, not a chain past the cap.
    let loop_past = far(HOPS + 1, true);
    assert_eq!(loop_past, (Ok(0), vec![Fault::ReferenceLoop]));
}

/// An appearance is placed by the box and matrix its form is drawn by: the
/// header as pdf-gfx reads it by each rules, the box's corners in order, and
/// not placed where there's no box or the box as the matrix turns it has no
/// width or height. By PDFium's rules, which its recorded cases hold: a
/// matrix of exactly six, one of seven the identity, what's no number in it
/// 0; a box of exactly four, another length an empty one, so not placed; and
/// one reference followed, a reference to a reference not. By ISO's: six
/// numbers and four, anything else no matrix and no box, a chain of
/// references followed. Nothing else of the form is read: one whose
/// `/Resources` doesn't read, for any reason, is placed.
#[test]
fn an_appearance_is_placed_by_the_header_its_form_is_drawn_by() {
    use pdf_gfx::FormHeader;

    let numbers =
        |values: &[i64]| Object::from(values.iter().map(|&n| Object::from(n)).collect::<Vec<_>>());
    let r = |id: ObjectId| Object::from(id);
    let mut store = Store::default();
    let turned = store.put(numbers(&[0, 1, -1, 0, 0, 0]));
    let turned_far = store.put(r(turned));
    let boxed = store.put(numbers(&[0, 0, 20, 10]));
    let boxed_far = store.put(r(boxed));
    let five = store.put(Object::from(5));
    let five_far = store.put(r(five));
    let rect = Rect::new(100.0, 200.0, 180.0, 240.0);
    let mut form = |bbox: Object, matrix: Option<Object>| {
        let mut dict = dict! { "Subtype" => Object::name("Form"), "BBox" => bbox };
        if let Some(matrix) = matrix {
            dict.set("Matrix", matrix);
        }
        store.put_stream(dict, Vec::new())
    };
    let whole = || numbers(&[0, 0, 20, 10]);
    let n = |n: i64| Object::from(n);
    let cases = [
        // (the form, the box and matrix by PDFium's rules, and by ISO's):
        // none where it isn't placed.
        (form(whole(), None), Some((0.0, false)), Some((0.0, false))),
        (
            form(whole(), Some(numbers(&[0, 1, -1, 0, 0, 0]))),
            Some((0.0, true)),
            Some((0.0, true)),
        ),
        // A matrix of seven, and of five.
        (
            form(whole(), Some(numbers(&[0, 1, -1, 0, 0, 0, 9]))),
            Some((0.0, false)),
            Some((0.0, false)),
        ),
        (
            form(whole(), Some(numbers(&[0, 1, -1, 0, 0]))),
            Some((0.0, false)),
            Some((0.0, false)),
        ),
        // A name in it: 0 there, the turn kept; and no matrix.
        (
            form(
                whole(),
                Some(Object::from(vec![
                    n(0),
                    n(1),
                    n(-1),
                    n(0),
                    Object::name("X"),
                    n(0),
                ])),
            ),
            Some((0.0, true)),
            Some((0.0, false)),
        ),
        // By a reference, and by a reference to one.
        (
            form(whole(), Some(r(turned))),
            Some((0.0, true)),
            Some((0.0, true)),
        ),
        (
            form(whole(), Some(r(turned_far))),
            Some((0.0, false)),
            Some((0.0, true)),
        ),
        // The box upside down, of five, of three, no array.
        (
            form(numbers(&[20, 10, 0, 0]), None),
            Some((0.0, false)),
            Some((0.0, false)),
        ),
        (form(numbers(&[0, 0, 20, 10, 9]), None), None, None),
        (form(numbers(&[0, 0, 20]), None), None, None),
        (form(n(7), None), None, None),
        // A name in it: 0 there, and no box.
        (
            form(
                Object::from(vec![n(0), Object::name("X"), n(20), n(10)]),
                None,
            ),
            Some((0.0, false)),
            None,
        ),
        // By a reference, by a reference to one, and a number so.
        (form(r(boxed), None), Some((0.0, false)), Some((0.0, false))),
        (form(r(boxed_far), None), None, Some((0.0, false))),
        (
            form(Object::from(vec![n(0), r(five), n(20), n(10)]), None),
            Some((5.0, false)),
            Some((5.0, false)),
        ),
        (
            form(Object::from(vec![n(0), r(five_far), n(20), n(10)]), None),
            Some((0.0, false)),
            Some((5.0, false)),
        ),
        // A number that isn't finite as a float: 0, an empty box; and no box.
        (
            form(
                Object::from(vec![n(0), n(0), Object::from(1e39), n(10)]),
                None,
            ),
            None,
            None,
        ),
        // A whole number past 32 bits is 0 to PDFium, an empty box.
        (
            form(Object::from(vec![n(0), n(0), n(1 << 32), n(10)]), None),
            None,
            Some((0.0, false)),
        ),
    ];
    let plain = form(whole(), Some(r(turned)));
    let no_box = form(r(boxed), None);
    let resources = store.put(dict! {});
    let resourced = store.put_stream(
        dict! {
            "Subtype" => Object::name("Form"),
            "BBox" => whole(),
            "Matrix" => r(turned),
            "Resources" => r(resources),
        },
        Vec::new(),
    );
    let turn = Matrix::new(0.0, 1.0, -1.0, 0.0, 0.0, 0.0);
    for (at, (form, by_pdfium, by_iso)) in cases.into_iter().enumerate() {
        for (rules, placed) in [(Rules::Pdfium, by_pdfium), (Rules::Iso, by_iso)] {
            let read = stream_placement_matrix(&store.objects, form, rect, rules).unwrap();
            let Some((bottom, turned)) = placed else {
                assert_eq!(read, None, "case {at} by {rules:?}");
                continue;
            };
            let (bbox, matrix, place) = read.unwrap_or_else(|| panic!("case {at} by {rules:?}"));
            let wide = if at == 17 { 4_294_967_296.0 } else { 20.0 };
            assert_eq!(bbox, Rect::new(0.0, bottom, wide, 10.0), "case {at}");
            let expected = if turned { turn } else { Matrix::IDENTITY };
            assert_eq!(matrix, expected, "case {at} by {rules:?}");
            // The header's own, and the box as the matrix turns it placed on
            // the annotation's.
            let dict = &store.objects[&form].as_stream().unwrap().dict;
            let header = FormHeader::read(&store.objects, dict, rules).unwrap();
            assert_eq!((header.bbox, header.matrix), (Some(bbox), matrix));
            assert_eq!(matrix.then(place).apply_rect(bbox), rect, "case {at}");
        }
    }

    // What the file damaged is none, untold: placed by what's left, or not
    // at all; what doesn't read for the caller's reason is the error.
    for rules in [Rules::Pdfium, Rules::Iso] {
        let through = |failing: ObjectId, why: Why, form: ObjectId| {
            let objects = pdf_objects::resolve_fn(|id| store.objects.get(&id));
            struct Failing<R>(R, ObjectId, Why);
            impl<'o, R: pdf_objects::Resolve<'o>> pdf_objects::Resolve<'o> for &Failing<R> {
                fn resolve(
                    &self,
                    id: ObjectId,
                ) -> Result<Option<&'o Object>, pdf_objects::Unreadable> {
                    if id == self.1 {
                        return Err(pdf_objects::Unreadable::new(id, self.2, "the header"));
                    }
                    self.0.resolve(id)
                }
            }
            let failing = Failing(&objects, failing, why);
            stream_placement_matrix(&failing, form, rect, rules)
                .map(|placed| placed.map(|(_, matrix, _)| matrix))
        };
        assert_eq!(
            through(turned, Why::Damaged, plain),
            Ok(Some(Matrix::IDENTITY))
        );
        assert_eq!(through(boxed, Why::Damaged, no_box), Ok(None));
        assert_eq!(through(plain, Why::Damaged, plain), Ok(None));
        for why in [Why::Locked, Why::Bounds, Why::Capped, Why::Source] {
            for (failing, form) in [(turned, plain), (boxed, no_box), (plain, plain)] {
                let error = through(failing, why, form).unwrap_err();
                assert!(
                    matches!(&error, Error::Unreadable(unread) if (unread.id, unread.why) == (failing, why)),
                    "{error:?}"
                );
            }
        }
        // The form's `/Resources` isn't read: it's placed whatever they are.
        for why in [
            Why::Damaged,
            Why::Limit,
            Why::Bounds,
            Why::Capped,
            Why::Locked,
            Why::Source,
            Why::Filter,
            Why::Detached,
        ] {
            assert_eq!(
                through(resources, why, resourced),
                Ok(Some(turn)),
                "{why:?}"
            );
        }
    }
}

/// Each kind of `pdf_objects::access`' faults is told as this crate's, as the
/// crate's one mapping of them has it: a damaged object and a loop as
/// themselves, and every other kind as the reader's own fault for what it
/// reads, or not at all where it has none. A kind `access` gains fails this
/// until it's placed.
#[test]
fn every_kind_of_access_fault_is_told_as_the_crates() {
    use pdf_objects::access::{self, FaultKind};

    let id = ObjectId::new(7, 0);
    let wrong = Fault::WrongType { key: "F" };
    for &kind in FaultKind::ALL {
        let fault = match kind {
            FaultKind::Damaged => access::Fault::Damaged { id },
            FaultKind::Chained => access::Fault::Chained { id },
            FaultKind::Loop => access::Fault::Loop { id },
            FaultKind::WrongType => access::Fault::WrongType,
            FaultKind::OutOfRange => access::Fault::OutOfRange,
            FaultKind::StreamAsDict => access::Fault::StreamAsDict,
            _ => panic!("{kind:?}: a kind of access' faults placed nowhere"),
        };
        assert_eq!(fault.kind(), kind);
        let (with, alone) = match kind {
            FaultKind::Damaged => (Fault::DamagedObject(id), Some(Fault::DamagedObject(id))),
            FaultKind::Loop => (Fault::ReferenceLoop, Some(Fault::ReferenceLoop)),
            _ => (wrong.clone(), None),
        };
        assert_eq!(
            crate::resolve::told(fault, Some(&wrong)),
            Some(with),
            "{kind:?}"
        );
        assert_eq!(crate::resolve::told(fault, None), alone, "{kind:?}");
    }
}

/// `/F` is a word of 32 flags. By PDFium's rules it's read as `GetIntegerFor`
/// reads it: an integer from `i32::MIN` to `u32::MAX` its 32 bits, untold,
/// and one past them no flags, as PDFium's parser holds it (recorded cases);
/// a real cut toward zero, and a reference to a reference no flags, told. By
/// ISO's an integer through its chain of references, the same 32 bits, and
/// one past them, or what's no integer, no flags, told.
/// `AnnotFlags::from_pdf_int` holds an integer as PDFium does.
#[test]
fn a_word_of_flags_is_its_32_bits() {
    let mut store = Store::default();
    let flags = store.put(Object::from(4_294_967_295_i64));
    let to_flags = store.put(Object::from(flags));
    let f = |value: Object, rules| {
        let dict = dict! {
            "Subtype" => Object::name("Square"),
            "Rect" => vec![Object::from(0), Object::from(0), Object::from(10), Object::from(10)],
            "F" => value,
        };
        let mut told: Vec<(pdf_objects::fault::Place, Fault)> = Vec::new();
        let annot = Annot::from_dict_with(
            &store.objects,
            &dict,
            None,
            rules,
            &mut Budget::default(),
            &mut told,
        )
        .unwrap();
        let told: Vec<_> = told.into_iter().map(|(_, fault)| fault).collect();
        (annot.flags().bits(), told)
    };
    let wrong = || vec![Fault::WrongType { key: "F" }];
    for rules in [Rules::Iso, Rules::Pdfium] {
        assert_eq!(f(Object::from(4), rules), (4, vec![]), "{rules:?}");
        assert_eq!(f(Object::from(-1), rules), (u32::MAX, vec![]), "{rules:?}");
        assert_eq!(
            f(Object::from(flags), rules),
            (u32::MAX, vec![]),
            "{rules:?}"
        );
        let i32_min = i64::from(i32::MIN);
        assert_eq!(
            f(Object::from(i32_min), rules),
            (1 << 31, vec![]),
            "{rules:?}"
        );
    }
    assert_eq!(
        f(Object::from(4_294_967_296_i64), Rules::Pdfium),
        (0, vec![])
    );
    assert_eq!(f(Object::from(4_294_967_296_i64), Rules::Iso), (0, wrong()));
    assert_eq!(f(Object::from(4.9), Rules::Pdfium), (4, wrong()));
    assert_eq!(f(Object::from(4.9), Rules::Iso), (0, wrong()));
    assert_eq!(f(Object::from(to_flags), Rules::Pdfium), (0, wrong()));
    assert_eq!(f(Object::from(to_flags), Rules::Iso), (u32::MAX, vec![]));

    for (value, bits) in [
        (4, 4),
        (-1, u32::MAX),
        (4_294_967_295, u32::MAX),
        (i64::from(i32::MIN), 1 << 31),
        (4_294_967_296, 0),
        (i64::from(i32::MIN) - 1, 0),
    ] {
        assert_eq!(AnnotFlags::from_pdf_int(value).bits(), bits, "{value}");
    }
}

#[test]
fn a_fault_of_an_array_reached_by_reference_is_placed_on_the_array() {
    // Each array is object 1, written at 80..90; the annotation, object 9,
    // names it by a reference written at 30..36 in it. A fault of the array
    // as a whole is told in the object the array is, at its own span.
    let (written, held) = (
        pdf_objects::Span::new(None, 30, 36),
        pdf_objects::Span::new(None, 80, 90),
    );
    let numbers = |numbers: &[i64]| {
        let items: Vec<Object> = numbers.iter().map(|&n| Object::from(n)).collect();
        Object::from(items).with_span(held)
    };
    let by_reference = Object::reference(1).with_span(written);
    let (array, annot) = (ObjectId::new(1, 0), ObjectId::new(9, 0));
    let rect = || {
        vec![
            Object::from(0),
            Object::from(0),
            Object::from(10),
            Object::from(10),
        ]
    };
    let cases = [
        (
            "Square",
            "C",
            numbers(&[1, 0]),
            Fault::InvalidColor { key: "C" },
        ),
        (
            "Highlight",
            "QuadPoints",
            numbers(&[0, 0, 1, 0, 0, 1]),
            Fault::InvalidQuadPoints,
        ),
        (
            "Ink",
            "InkList",
            numbers(&[0, 0, 1]),
            Fault::InvalidPoints { key: "InkList" },
        ),
    ];
    for (subtype, key, value, fault) in cases {
        let objects = BTreeMap::from([(array, value)]);
        let entry = if key == "InkList" {
            Object::from(vec![by_reference.clone()])
        } else {
            by_reference.clone()
        };
        let mut dict = dict! { "Subtype" => Object::name(subtype), "Rect" => rect() };
        dict.set(key, entry);
        for rules in [Rules::Iso, Rules::Pdfium] {
            let mut told: Vec<(pdf_objects::fault::Place, Fault)> = Vec::new();
            Annot::from_dict_with(
                &objects,
                &dict,
                Some(annot),
                rules,
                &mut Budget::default(),
                &mut told,
            )
            .unwrap();
            // What else is told (a markup's quadrilaterals none at all) is
            // told in the annotation.
            let on_array: Vec<_> = told
                .into_iter()
                .filter(|(place, _)| place.object == Some(array))
                .collect();
            let place = pdf_objects::fault::Place::new(Some(array), Some(held));
            assert_eq!(
                on_array,
                [(place, fault.clone())],
                "{subtype} under {rules:?}"
            );
        }
    }
}

/// A `/Square` or `/Circle` with no `/C` that reads as a color is stroked in
/// black at its border's width, as PDFium (chromium/8152) strokes it; with an
/// empty one, which is transparent (ISO 32000-2, Table 166), by nothing.
#[test]
fn a_square_or_circle_with_no_color_is_stroked_in_black() {
    let ints = |v: &[i64]| v.iter().map(|&n| Object::from(n)).collect::<Vec<_>>();
    let shape = |subtype: &'static str, more: Dict, rules: Rules| {
        let mut annot = dict! {
            "Subtype" => Object::name(subtype),
            "Rect" => ints(&[20, 20, 100, 80]),
        };
        for entry in more.entries() {
            annot.set(entry.key().to_vec(), entry.value().clone());
        }
        let page = dict! { "Annots" => vec![Object::from(annot)] };
        let store = Store::default();
        let annots =
            page_annots(&store.objects, &page, None, rules, &mut Budget::default()).unwrap();
        content_text(&synth_annot(&annots[0]).unwrap())
    };
    for rules in [Rules::Iso, Rules::Pdfium] {
        for subtype in ["Square", "Circle"] {
            let black = shape(subtype, dict! { "C" => ints(&[0]) }, rules);
            assert!(black.contains("0 G"), "{subtype}: {black}");
            // None, `null`, no color, and a color of two components.
            for none in [
                dict! {},
                dict! { "C" => Object::null() },
                dict! { "C" => Object::name("Red") },
                dict! { "C" => ints(&[0, 1]) },
            ] {
                assert_eq!(shape(subtype, none, rules), black, "{subtype}");
            }
            // At the border's width, and around an interior.
            let border = || dict! { "W" => 2 };
            assert_eq!(
                shape(subtype, dict! { "BS" => border() }, rules),
                shape(
                    subtype,
                    dict! { "BS" => border(), "C" => ints(&[0]) },
                    rules
                )
            );
            let filled = shape(subtype, dict! { "IC" => ints(&[1, 0, 0]) }, rules);
            assert!(filled.contains("0 G") && filled.contains("1 0 0 rg"));
            // No stroke with a transparent one, or a border of no width.
            for more in [
                dict! { "C" => ints(&[]) },
                dict! { "BS" => dict! { "W" => 0 } },
            ] {
                assert_eq!(shape(subtype, more, rules), "", "{subtype}");
            }
        }
        // Nor of a polygon, which PDFium draws none of.
        let vertices = ints(&[20, 20, 100, 20, 60, 80]);
        assert_eq!(
            shape("Polygon", dict! { "Vertices" => vertices }, rules),
            ""
        );
    }
}

/// A shape or a line built with no stroke says so in its dictionary, by an
/// empty `/C`: its appearance made from that is the one it was built with, and one with
/// a stroke's is too.
#[test]
fn a_shape_built_with_no_stroke_is_read_as_one() {
    let rect = Rect::new(10.0, 10.0, 100.0, 60.0);
    let red = AnnotColor::Rgb([1.0, 0.0, 0.0]);
    let store = Store::default();
    let shape = |kind| move |style: &PaintStyle| BuiltAnnot::shape(kind, rect, style);
    let line = |style: &PaintStyle| {
        let (start, end) = (Point::new(10.0, 10.0), Point::new(100.0, 60.0));
        let endings = (LineEnding::OpenArrow, LineEnding::Circle);
        BuiltAnnot::line(start, end, endings, style)
    };
    type Build<'b> = &'b dyn Fn(&PaintStyle) -> BuiltAnnot;
    let kinds: [(&str, Build<'_>); 3] = [
        ("square", &shape(ShapeKind::Square)),
        ("circle", &shape(ShapeKind::Circle)),
        ("line", &line),
    ];
    for (kind, build) in kinds {
        for (stroke, fill) in [(None, Some(red)), (None, None), (Some(red), None)] {
            let built = build(&PaintStyle::new(stroke, fill));
            for rules in [Rules::Iso, Rules::Pdfium] {
                let budget = &mut Budget::default();
                let read =
                    Annot::from_dict(&store.objects, &built.dict, None, rules, budget).unwrap();
                assert_eq!(read.color(), stroke.or(Some(AnnotColor::Transparent)));
                assert!(built.normal_ap.is_some());
                assert!(synth_annot(&read) == built.normal_ap, "{kind} {stroke:?}");
            }
        }
    }
}

/// The state drawn of a state dictionary with no `/AS`, or an empty one: by
/// PDFium's rules the one PDFium shows (`GetAnnotAPInternal`, as of
/// chromium/8152), whatever `strict_state` is, flattening among its readers;
/// by ISO's none, or the only one there is where the caller lets it guess.
#[test]
fn a_state_dictionary_with_no_as_draws_the_state_pdfium_shows() {
    let mut store = Store::default();
    let mut form = || {
        let ten = vec![
            Object::from(0),
            Object::from(0),
            Object::from(10),
            Object::from(10),
        ];
        let form = dict! { "Subtype" => Object::name("Form"), "BBox" => ten };
        store.put_stream(form, b"0 0 10 10 re f".to_vec())
    };
    let (yes, off) = (form(), form());
    let parent = store.put(dict! { "V" => Object::name("Yes") });
    let both = || dict! { "Yes" => yes, "Off" => off };
    let holding = |held: Object| dict! { "Yes" => held, "Off" => off };
    let named = |v: &str| dict! { "V" => Object::name(v) };
    let with = |key: &str, value: Object, mut dict: Dict| {
        dict.set(key.as_bytes().to_vec(), value);
        dict
    };
    let gone = Object::reference(99);
    // Each annotation's entries beside its `/AP`, its normal states, what
    // PDFium shows, and what ISO's rules guess when they may.
    let shapes = [
        (named("Yes"), holding(Object::null()), None, Some(off)),
        (named("Yes"), both(), Some(yes), None),
        (named("Yes"), holding(gone), None, Some(off)),
        (named("Yes"), holding(Object::from(4)), None, Some(off)),
        (named("Nope"), both(), Some(off), None),
        (dict! {}, both(), Some(off), None),
        (dict! {}, dict! { "Yes" => yes }, None, Some(yes)),
        (dict! { "Parent" => parent }, both(), Some(yes), None),
        (
            with("AS", Object::text(""), named("Yes")),
            both(),
            Some(yes),
            None,
        ),
        // An annotation's own `/V` before its parent's, but an empty one.
        (
            with("Parent", Object::from(parent), named("Off")),
            both(),
            Some(off),
            None,
        ),
        (
            with("Parent", Object::from(parent), named("")),
            both(),
            Some(yes),
            None,
        ),
        // A string and a number name a state as a name does.
        (
            dict! { "V" => Object::text("Yes") },
            both(),
            Some(yes),
            None,
        ),
        (
            dict! { "V" => 1 },
            dict! { "1" => yes, "Off" => off },
            Some(yes),
            None,
        ),
    ];
    for (i, (entries, states, shown, guessed)) in shapes.into_iter().enumerate() {
        let rect = vec![
            Object::from(100),
            Object::from(100),
            Object::from(180),
            Object::from(140),
        ];
        let annot = with("Subtype", Object::name("Widget"), entries);
        let annot = with("Rect", Object::from(rect), annot);
        let annot = with("AP", Object::from(dict! { "N" => states }), annot);
        for (rules, strict, drawn) in [
            (Rules::Pdfium, true, shown),
            (Rules::Pdfium, false, shown),
            (Rules::Iso, true, None),
            (Rules::Iso, false, guessed),
        ] {
            let read = Appearances::read(&store.objects, &annot, None, rules)
                .unwrap()
                .unwrap();
            let stream = read.stream(AppearanceMode::Normal, strict, false);
            assert_eq!(stream, drawn, "shape {i}, {rules:?}, strict {strict}");
            // With no slot of its own, a mode falls back to it.
            assert_eq!(read.stream(AppearanceMode::Down, strict, true), drawn);
            assert_eq!(read.stream(AppearanceMode::Down, strict, false), None);

            let page = dict! { "Annots" => vec![Object::from(annot.clone())] };
            let plan = plan_flatten(
                &store.objects,
                &page,
                None,
                None,
                rules,
                FlattenOpts::DEFAULT.with_strict_state(strict),
                &mut Budget::default(),
            )
            .unwrap();
            assert_eq!(plan.removed_count, 1);
            let bound = plan.xobject_bindings.first().map(|(_, id)| *id);
            assert_eq!(bound, drawn, "shape {i} flattened, {rules:?}");
        }
    }
}

/// Each slot's state is its own, `/AS` or a caller's state goes before it,
/// and what `/V` is isn't judged on the way.
#[test]
fn the_state_with_no_as_is_each_slots_own() {
    let mut store = Store::default();
    let mut form = || store.put_stream(dict! { "Subtype" => Object::name("Form") }, Vec::new());
    let (yes, off, down) = (form(), form(), form());
    let annot = |value: Object| {
        dict! {
            "V" => value,
            "AP" => dict! {
                "N" => dict! { "Yes" => yes, "Off" => off },
                "D" => dict! { "Off" => down },
            },
        }
    };
    let checked = annot(Object::name("Yes"));
    let read = Appearances::read(&store.objects, &checked, None, Rules::Pdfium);
    let mut read = read.unwrap().unwrap();
    assert_eq!(read.stream(AppearanceMode::Normal, true, false), Some(yes));
    assert_eq!(read.stream(AppearanceMode::Down, true, false), Some(down));
    assert_eq!(read.stream(AppearanceMode::Rollover, true, true), Some(yes));
    read.state = Some(Box::from(&b"Off"[..]));
    assert_eq!(read.stream(AppearanceMode::Normal, true, false), Some(off));
    read.state = Some(Box::from(&b"Nope"[..]));
    assert_eq!(read.stream(AppearanceMode::Normal, true, false), None);

    // An array of values names no state, and isn't told; an object the file
    // damaged is.
    let gone = ObjectId::new(50, 0);
    let objects = Failing(&store.objects, gone, Why::Damaged);
    for (value, told) in [
        (Object::from(vec![Object::name("Yes")]), vec![]),
        (Object::from(gone), vec![Fault::DamagedObject(gone)]),
    ] {
        let mut faults = Vec::new();
        let annot = annot(value);
        let read =
            Appearances::read_with(&objects, &annot, None, Rules::Pdfium, &mut faults).unwrap();
        let drawn = read.unwrap().stream(AppearanceMode::Normal, true, false);
        assert_eq!(drawn, Some(off));
        let faults: Vec<Fault> = faults.into_iter().map(|(_, fault)| fault).collect();
        assert_eq!(faults, told);
    }
}
