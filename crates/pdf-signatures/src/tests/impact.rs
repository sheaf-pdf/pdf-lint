//! What a change would do to a signature: the table, a row a kind of change,
//! and the fields a signature locks.

use crate::{
    Access, Change, Changes, Checked, Digest, Impact, ImpactGiven, Integrity, Lock, Names, Origin,
    Permits, Rights, Unchecked, Unproven, UsageRights, Written, sig_impact,
};

const KINDS: [Changes; 7] = [
    Changes::FILL,
    Changes::SIGN,
    Changes::ANNOTATE_CREATE,
    Changes::ANNOTATE_MODIFY,
    Changes::ANNOTATE_DELETE,
    Changes::VALIDATION,
    Changes::OTHER,
];

const REASONS: [Unproven; 5] = [
    Unproven::NoRevision,
    Unproven::Unreadable,
    Unproven::NoRange,
    Unproven::NotInRevision,
    Unproven::Terms,
];

fn permits(access: Option<Access>, locks: Vec<Lock>) -> Permits {
    let mut permits = Permits::nothing(Unproven::NoRevision);
    permits.access = access;
    permits.locks = locks;
    permits.why_nothing = None;
    permits
}

fn appended<'a>(what: Changes, fields: &'a [&'a str]) -> Change<'a> {
    Change::new(Written::Appended, what, fields)
}

fn names(names: &[&str]) -> Names {
    Names::new(names.iter().map(|&name| name.to_owned()))
}

/// Every set of kinds of change.
fn every() -> impl Iterator<Item = Changes> {
    (0..1_u32 << KINDS.len()).map(|bits| {
        (KINDS.iter().enumerate())
            .filter(|(at, _)| bits & 1 << at != 0)
            .fold(Changes::NONE, |all, (_, kind)| all | *kind)
    })
}

/// The table `sig_impact`'s doc has: each kind of change against each access,
/// no access said, and what isn't known; and every set of them, which does
/// the most any of it does.
#[test]
fn the_whole_table() {
    use Impact::{Allowed, Breaks, Flagged, Noted};
    let columns = [
        permits(Some(Access::Nothing), vec![]),
        permits(Some(Access::Fill), vec![]),
        permits(Some(Access::Annotate), vec![]),
        permits(None, vec![]),
        Permits::nothing(Unproven::NoRevision),
    ];
    let rows = [
        (Changes::NONE, [Allowed; 5]),
        (
            Changes::VALIDATION,
            [Allowed, Allowed, Allowed, Allowed, Breaks],
        ),
        (Changes::FILL, [Breaks, Allowed, Allowed, Noted, Breaks]),
        (Changes::SIGN, [Breaks, Allowed, Allowed, Noted, Breaks]),
        (
            Changes::ANNOTATE_CREATE,
            [Breaks, Breaks, Allowed, Noted, Breaks],
        ),
        (
            Changes::ANNOTATE_MODIFY,
            [Breaks, Breaks, Allowed, Noted, Breaks],
        ),
        (
            Changes::ANNOTATE_DELETE,
            [Breaks, Breaks, Allowed, Noted, Breaks],
        ),
        (Changes::ANNOTATE, [Breaks, Breaks, Allowed, Noted, Breaks]),
        (Changes::OTHER, [Breaks, Breaks, Breaks, Flagged, Breaks]),
    ];
    for (what, impacts) in rows {
        for (permits, impact) in columns.iter().zip(impacts) {
            let access = permits.access;
            assert_eq!(
                sig_impact(permits, &appended(what, &[])),
                impact,
                "{what:?}, {access:?}"
            );
            let whole = Change::new(Written::Rewritten, what, &[]);
            assert_eq!(sig_impact(permits, &whole), Breaks, "{what:?}, {access:?}");
        }
    }
    for permits in &columns {
        for what in every() {
            let most = (rows.iter())
                .filter(|(kind, _)| what.contains(*kind))
                .map(|(kind, _)| sig_impact(permits, &appended(*kind, &[])))
                .max();
            assert_eq!(
                Some(sig_impact(permits, &appended(what, &[]))),
                most,
                "{what:?}, {permits:?}"
            );
        }
    }
    // Whatever the reason it isn't known, and whatever it says beside it.
    for why in REASONS {
        let mut unknown = permits(Some(Access::Annotate), vec![]);
        unknown.why_nothing = Some(why);
        for kind in KINDS {
            let impact = sig_impact(&unknown, &appended(kind, &[]));
            assert_eq!(impact, Breaks, "{kind:?}, {why:?}");
        }
    }
}

/// A field that's locked makes a fill, or a signature made in it, more than
/// the signature permits; one that isn't changes nothing.
#[test]
fn a_locked_field_is_past_what_is_permitted() {
    use Impact::{Allowed, Breaks, Flagged, Noted};
    let of = |access, lock: &Lock, what, fields: &[&str]| {
        sig_impact(
            &permits(access, vec![lock.clone()]),
            &appended(what, fields),
        )
    };
    let fill = Some(Access::Fill);
    for what in [Changes::FILL, Changes::SIGN] {
        // Which field isn't said: one that's locked, where any is.
        assert_eq!(of(fill, &Lock::All, what, &[]), Breaks);
        assert_eq!(of(None, &Lock::All, what, &[]), Flagged);
        for some in [Lock::Include(names(&["a"])), Lock::Exclude(names(&[]))] {
            assert_eq!(of(fill, &some, what, &[]), Breaks, "{some:?}");
        }
        assert_eq!(of(fill, &Lock::Include(names(&[])), what, &[]), Allowed);
        assert_eq!(of(fill, &Lock::All, what, &["x"]), Breaks);
        assert_eq!(of(None, &Lock::All, what, &["x"]), Flagged);
        let include = Lock::Include(names(&["a"]));
        for (fields, impact) in [
            (&["a"][..], Breaks),
            (&["a.b"], Breaks),
            (&["ab"], Allowed),
            (&["b", "c.a"], Allowed),
            (&["b", "a"], Breaks),
        ] {
            assert_eq!(of(fill, &include, what, fields), impact, "{fields:?}");
        }
        let exclude = Lock::Exclude(names(&["a"]));
        for (fields, impact) in [
            (&["a"][..], Noted),
            (&["a.b"], Noted),
            (&["b"], Flagged),
            (&["a", "ab"], Flagged),
        ] {
            assert_eq!(of(None, &exclude, what, fields), impact, "{fields:?}");
        }
    }
    // What fills no field asks nothing of the fields.
    let annotate = Some(Access::Annotate);
    for what in [Changes::ANNOTATE, Changes::VALIDATION, Changes::NONE] {
        assert_eq!(of(annotate, &Lock::All, what, &[]), Allowed, "{what:?}");
    }
    // The second of two locks holds as the first does.
    let two = permits(
        fill,
        vec![Lock::Include(names(&["a"])), Lock::Include(names(&["b"]))],
    );
    let filled = |fields| sig_impact(&two, &appended(Changes::FILL, fields));
    assert_eq!((filled(&["b"]), filled(&["c"])), (Breaks, Allowed));
}

/// A field's change is a fill where the kinds given don't say it: so none
/// passes as validation data, or as no change.
#[test]
fn a_field_named_is_a_fill_at_least() {
    let nothing = permits(Some(Access::Nothing), vec![]);
    let fill = permits(Some(Access::Fill), vec![]);
    for what in [Changes::NONE, Changes::VALIDATION] {
        let change = appended(what, &["x"]);
        assert_eq!(sig_impact(&nothing, &change), Impact::Breaks, "{what:?}");
        assert_eq!(sig_impact(&fill, &change), Impact::Allowed, "{what:?}");
    }
    let rights = |granted| UsageRights {
        granted,
        why_none: None,
    };
    let signs = rights(Rights::SIGNATURE_MODIFY);
    assert!(signs.allow(&appended(Changes::SIGN, &["x"])));
    assert!(!signs.allow(&appended(Changes::NONE, &["x"])));
    assert!(rights(Rights::FORM_FILL_IN).allow(&appended(Changes::NONE, &["x"])));
}

/// Harm to a signature whose bytes don't match is none, and only then: one
/// that can't be told is harmed as one that matches, and what does no harm is
/// said of any.
#[test]
fn a_broken_signature_is_not_broken_again() {
    let checked = Checked {
        digest: Digest::Sha256,
        origin: Origin::Header,
    };
    let broken = Integrity::Broken(checked);
    let others = [
        Integrity::Intact(checked),
        Integrity::Unknown(Unchecked::Malformed),
    ];
    for impact in [
        Impact::Allowed,
        Impact::Noted,
        Impact::Flagged,
        Impact::Breaks,
    ] {
        for integrity in &others {
            assert_eq!(impact.given(integrity), ImpactGiven::Impact(impact));
        }
        let harms = matches!(impact, Impact::Flagged | Impact::Breaks);
        let expected = match harms {
            true => ImpactGiven::AlreadyBroken,
            false => ImpactGiven::Impact(impact),
        };
        assert_eq!(impact.given(&broken), expected);
    }
}

/// Each right lets its own change by and no other, and nothing lets a file
/// written anew, validation data, or anything else.
#[test]
fn usage_rights_allow_what_they_grant() {
    let rights = |granted| UsageRights {
        granted,
        why_none: None,
    };
    let needs = [
        (Changes::FILL, Rights::FORM_FILL_IN),
        (Changes::SIGN, Rights::SIGNATURE_MODIFY),
        (Changes::ANNOTATE_CREATE, Rights::ANNOTS_CREATE),
        (Changes::ANNOTATE_MODIFY, Rights::ANNOTS_MODIFY),
        (Changes::ANNOTATE_DELETE, Rights::ANNOTS_DELETE),
    ];
    let mut all = Rights::SAVE;
    for (_, right) in needs {
        all = all | right;
        for kind in KINDS {
            let expected = needs.contains(&(kind, right));
            let allowed = rights(right).allow(&appended(kind, &[]));
            assert_eq!(allowed, expected, "{kind:?}, {right:?}");
        }
    }
    let some = rights(Rights::FORM_FILL_IN | Rights::ANNOTS_CREATE | Rights::ANNOTS_DELETE);
    let filled = Changes::FILL;
    assert!(some.allow(&appended(filled | Changes::ANNOTATE_CREATE, &["a"])));
    assert!(some.allow(&appended(
        Changes::ANNOTATE_CREATE | Changes::ANNOTATE_DELETE,
        &[]
    )));
    assert!(!some.allow(&appended(Changes::ANNOTATE, &[])));
    assert!(!some.allow(&appended(filled | Changes::OTHER, &[])));
    let all = rights(all);
    for what in every() {
        let kept = what.intersects(Changes::VALIDATION | Changes::OTHER);
        assert_eq!(all.allow(&appended(what, &[])), !kept, "{what:?}");
        let whole = Change::new(Written::Rewritten, what, &[]);
        assert!(!all.allow(&whole));
        let none = UsageRights::none(Unproven::NoRevision);
        assert_eq!(none.allow(&appended(what, &[])), what.is_empty());
    }
}

/// A set says its kinds by their names.
#[test]
fn changes_say_what_they_are() {
    assert_eq!(format!("{:?}", Changes::NONE), "{}");
    assert_eq!(Changes::default(), Changes::NONE);
    let some = Changes::FILL | Changes::VALIDATION | Changes::ANNOTATE_DELETE;
    assert_eq!(format!("{some:?}"), "{FILL, ANNOTATE_DELETE, VALIDATION}");
    assert!(!KINDS.iter().any(|kind| kind.is_empty()));
}
