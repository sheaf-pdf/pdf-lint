//! What a change made to a file after it was signed would do to a signature,
//! by what the signature permits.

use std::fmt;

use crate::integrity::Integrity;
use crate::lock::Lock;
use crate::permits::{Access, Permits};
use crate::rights::{Rights, UsageRights};

/// What would be changed in a signed file, and how it would be written, for
/// [`sig_impact`] and [`UsageRights::allow`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct Change<'a> {
    /// How the file would be written.
    pub how: Written,
    /// What would be changed: every kind of change that's among it, those
    /// that have no kind here as [`Changes::OTHER`].
    pub what: Changes,
    /// The full names of the fields whose values would change, a signature
    /// field that would be signed among them; not the field a document
    /// timestamp brings with it. Where there's one, and
    /// [`what`](Self::what) has neither [`Changes::FILL`] nor
    /// [`Changes::SIGN`], it's read as a fill too. Where there's none and it
    /// has either, which they are isn't known, so it's taken to change one
    /// that's locked, of a signature that locks any.
    pub fields: &'a [&'a str],
}

impl<'a> Change<'a> {
    /// The change `what`, written as `how` says, of the fields named `fields`.
    #[must_use]
    pub const fn new(how: Written, what: Changes, fields: &'a [&'a str]) -> Self {
        Self { how, what, fields }
    }

    /// Its kinds of change, that its fields say among them.
    fn kinds(&self) -> Changes {
        if self.fields.is_empty() || self.what.intersects(Changes::FILL | Changes::SIGN) {
            self.what
        } else {
            self.what | Changes::FILL
        }
    }
}

/// How a changed file is written. Exhaustive on purpose: its bytes are kept,
/// or they aren't.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Written {
    /// Whole, anew: no signature's `/ByteRange` names the bytes it did, so
    /// each is broken, whatever was changed.
    Rewritten,
    /// As an incremental update after the bytes there are, which stay as they
    /// were (ISO 32000-2, 7.5.6).
    Appended,
}

/// Kinds of change, a set of them.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Changes(u8);

impl Changes {
    /// No change.
    pub const NONE: Self = Self(0);
    /// Fields filled in: their values changed, and the appearances that show
    /// them.
    pub const FILL: Self = Self(1);
    /// A signature field the document has, signed. One that's added to be
    /// signed is [`OTHER`](Self::OTHER) beside it: the standard permits
    /// signing, and says nothing of adding a field.
    pub const SIGN: Self = Self(1 << 1);
    /// Annotations added, but fields' widgets.
    pub const ANNOTATE_CREATE: Self = Self(1 << 2);
    /// Annotations changed.
    pub const ANNOTATE_MODIFY: Self = Self(1 << 3);
    /// Annotations deleted.
    pub const ANNOTATE_DELETE: Self = Self(1 << 4);
    /// Annotations added, changed and deleted: what to say where which isn't
    /// known. DocMDP permits all three or none; usage rights are granted one
    /// at a time.
    pub const ANNOTATE: Self =
        Self(Self::ANNOTATE_CREATE.0 | Self::ANNOTATE_MODIFY.0 | Self::ANNOTATE_DELETE.0);
    /// What proves the signatures there are for longer, and nothing else: a
    /// document security store (`/DSS`, ISO 32000-2, 12.8.4.3), and a
    /// document timestamp (12.8.5) with the field that holds it. DocMDP
    /// counts neither as a change (12.8.2.2.2, 12.8.5.3).
    pub const VALIDATION: Self = Self(1 << 5);
    /// Anything else. A page made of one of the document's page templates is,
    /// though DocMDP permits it where it permits filling in: it isn't told
    /// apart here.
    pub const OTHER: Self = Self(1 << 6);

    /// Whether every kind of `other` is among them.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether a kind of `other` is among them.
    #[must_use]
    pub const fn intersects(self, other: Self) -> bool {
        self.0 & other.0 != 0
    }

    /// Whether there's none.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }

    /// Them, but those of `other`.
    const fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }
}

impl std::ops::BitOr for Changes {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl fmt::Debug for Changes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        const NAMES: [(Changes, &str); 7] = [
            (Changes::FILL, "FILL"),
            (Changes::SIGN, "SIGN"),
            (Changes::ANNOTATE_CREATE, "ANNOTATE_CREATE"),
            (Changes::ANNOTATE_MODIFY, "ANNOTATE_MODIFY"),
            (Changes::ANNOTATE_DELETE, "ANNOTATE_DELETE"),
            (Changes::VALIDATION, "VALIDATION"),
            (Changes::OTHER, "OTHER"),
        ];
        let mut set = f.debug_set();
        for (_, name) in NAMES.iter().filter(|(kind, _)| self.contains(*kind)) {
            set.entry(&format_args!("{name}"));
        }
        set.finish()
    }
}

/// What a change would do to a signature ([`sig_impact`]), the least harm
/// first.
///
/// **It says nothing of whether the signature is good now,** which
/// [`given`](Self::given) asks of its bytes alone.
///
/// Exhaustive on purpose: a caller says what it does of each.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Impact {
    /// None: it's within what the signature permits.
    Allowed,
    /// Its bytes stay as they were, and it doesn't say what may follow it: a
    /// viewer is expected to tell its reader what changed since, and no more.
    Noted,
    /// Its bytes stay as they were, and a viewer is expected to say that what
    /// changed since is more than follows a signature.
    Flagged,
    /// The change invalidates it: its bytes, or by what it permits. Or it may,
    /// where what it permits isn't known ([`Permits::why_nothing`]).
    Breaks,
}

impl Impact {
    /// It, of a signature whose bytes are as `integrity` says: harm to one
    /// whose bytes don't match already is none, and is said so. One that can't
    /// be told is harmed as an intact one is.
    ///
    /// Only [`Flagged`](Self::Flagged) and [`Breaks`](Self::Breaks) ask it, so
    /// a caller that has another needn't have the file hashed.
    #[must_use]
    pub const fn given(self, integrity: &Integrity) -> ImpactGiven {
        match (self, integrity) {
            (Self::Flagged | Self::Breaks, Integrity::Broken(_)) => ImpactGiven::AlreadyBroken,
            _ => ImpactGiven::Impact(self),
        }
    }
}

/// What a change would do to a signature whose bytes were looked at
/// ([`Impact::given`]). Exhaustive on purpose, as [`Impact`] is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ImpactGiven {
    /// What it would do to any.
    Impact(Impact),
    /// It would have harmed the signature, whose bytes don't match its digest
    /// as it is.
    AlreadyBroken,
}

/// What `change` would do to a signature that permits `permits`
/// ([`Signature::permits_in`](crate::Signature::permits_in)).
///
/// It answers by what it's given alone, reads nothing, and **keeps no one from
/// making the change.** It takes `change` at the caller's word: telling what
/// was changed in a file that's there is another question.
///
/// Of an update appended to the file, by the access the signature gives, none
/// of the fields changed being one it locks:
///
/// | | [`Nothing`](Access::Nothing) (1) | [`Fill`](Access::Fill) (2) | [`Annotate`](Access::Annotate) (3) | None said | Not known |
/// |---|---|---|---|---|---|
/// | No change | Allowed | Allowed | Allowed | Allowed | Allowed |
/// | [`VALIDATION`](Changes::VALIDATION) | Allowed | Allowed | Allowed | Allowed | Breaks |
/// | [`FILL`](Changes::FILL), [`SIGN`](Changes::SIGN) | Breaks | Allowed | Allowed | Noted | Breaks |
/// | [`ANNOTATE`](Changes::ANNOTATE) | Breaks | Breaks | Allowed | Noted | Breaks |
/// | [`OTHER`](Changes::OTHER) | Breaks | Breaks | Breaks | Flagged | Breaks |
///
/// Of several kinds of change, the most harm any does. A field that it locks
/// ([`Permits::locks`]) makes the change one of the last row, and so does a
/// fill or a signature that names no field, where it locks any. A file written
/// whole anew breaks every signature.
///
/// - **The standard's:** the first three columns (ISO 32000-2, 12.8.2.2,
///   Table 257), and the row of validation data in them; and that a file
///   rewritten breaks them all, whose bytes a `/ByteRange` no longer names.
/// - **Not the standard's:** the column of a signature that says no access,
///   an approval signature's, for which it has no rule. Filling in, signing
///   and annotating after one are taken here for what viewers let pass. A
///   field one locks is told as [`Impact::Flagged`], where the
///   standard has a change of it invalidate the signature (12.8.2.4): its
///   bytes still match.
/// - **Ours:** the last column. What isn't known to be permitted may break it.
///
/// **None of it was checked against Acrobat,** or any other viewer.
///
/// ```
/// use pdf_signatures::{Change, Changes, Impact, Permits, Unproven, Written, sig_impact};
///
/// let filled = Change::new(Written::Appended, Changes::FILL, &["name"]);
/// // The revision it signed isn't to be had, so it may forbid anything.
/// let unknown = Permits::nothing(Unproven::NoRevision);
/// assert_eq!(sig_impact(&unknown, &filled), Impact::Breaks);
/// ```
#[must_use]
pub fn sig_impact(permits: &Permits, change: &Change<'_>) -> Impact {
    let kinds = change.kinds();
    if change.how == Written::Rewritten {
        return Impact::Breaks;
    }
    if kinds.is_empty() {
        return Impact::Allowed;
    }
    if permits.why_nothing.is_some() {
        return Impact::Breaks;
    }
    let kinds = kinds.without(Changes::VALIDATION);
    if kinds.is_empty() {
        return Impact::Allowed;
    }
    let fill = Changes::FILL | Changes::SIGN;
    let within = match permits.access {
        Some(Access::Nothing) => Changes::NONE,
        Some(Access::Fill) => fill,
        Some(Access::Annotate) | None => fill | Changes::ANNOTATE,
    };
    let locked = || match change.fields {
        [] => kinds.intersects(fill) && permits.locks.iter().any(Lock::locks_any),
        fields => fields.iter().any(|name| permits.locks(name)),
    };
    let is_within = within.contains(kinds) && !locked();
    match (permits.access, is_within) {
        (Some(_), true) => Impact::Allowed,
        (Some(_), false) => Impact::Breaks,
        (None, true) => Impact::Noted,
        (None, false) => Impact::Flagged,
    }
}

impl UsageRights {
    /// Whether `change` is within the rights granted, so that the usage rights
    /// signature still grants them after it (ISO 32000-2, 12.8.2.3): an update
    /// that fills in fields with [`Rights::FORM_FILL_IN`], signs with
    /// [`Rights::SIGNATURE_MODIFY`], and adds, changes or deletes annotations
    /// with the right of each.
    ///
    /// Nothing else is: not a file written whole anew, whose signature is
    /// broken, and not [`Changes::VALIDATION`], which only DocMDP passes over.
    /// Of rights not known ([`why_none`](Self::why_none)) none is granted. It
    /// doesn't ask [`Rights::SAVE`], which says what a reader's own user may
    /// do, and not what the signature outlasts.
    #[must_use]
    pub fn allow(&self, change: &Change<'_>) -> bool {
        const NEEDS: [(Changes, Rights); 5] = [
            (Changes::FILL, Rights::FORM_FILL_IN),
            (Changes::SIGN, Rights::SIGNATURE_MODIFY),
            (Changes::ANNOTATE_CREATE, Rights::ANNOTS_CREATE),
            (Changes::ANNOTATE_MODIFY, Rights::ANNOTS_MODIFY),
            (Changes::ANNOTATE_DELETE, Rights::ANNOTS_DELETE),
        ];
        let within = (NEEDS.iter())
            .filter(|(_, right)| self.granted.contains(*right))
            .fold(Changes::NONE, |within, (kind, _)| within | *kind);
        change.how == Written::Appended && within.contains(change.kinds())
    }
}
