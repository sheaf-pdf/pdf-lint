//! Usage rights: what a UR signature grants (ISO 32000-2, 12.8.2.3), read
//! from the revision it signed.

use std::fmt;

use pdf_objects::access;
use pdf_objects::fault::Sink;
use pdf_objects::limits::Budget;
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve};

use crate::error::Error;
use crate::fault::Fault;
use crate::permits::Unproven;
use crate::read::{Found, Reader};
use crate::signature::Signature;
use crate::signatures::Signatures;

/// What a usage rights signature grants ([`Signature::rights_in`]): what a
/// reader that honors them lets its user do with the file. Deprecated in PDF
/// 2.0.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub struct UsageRights {
    /// The rights it names; none of them where it names none, or can't be
    /// read.
    pub granted: Rights,
    /// Why it grants none, where that's for want of proof.
    pub why_none: Option<Unproven>,
}

impl UsageRights {
    /// None granted, for `why`.
    #[must_use]
    pub const fn none(why: Unproven) -> Self {
        Self {
            granted: Rights::NONE,
            why_none: Some(why),
        }
    }
}

/// The rights a UR transform's parameters name (ISO 32000-2, Table 258).
#[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct Rights(u32);

impl Rights {
    /// No right.
    pub const NONE: Self = Self(0);
    /// `/Document /FullSave`: to save the file with what was filled in or
    /// commented. The rights to change annotations bring it without being
    /// named (Table 258), which isn't told here.
    pub const SAVE: Self = Self(1);
    /// `/Annots /Create`.
    pub const ANNOTS_CREATE: Self = Self(1 << 1);
    /// `/Annots /Delete`.
    pub const ANNOTS_DELETE: Self = Self(1 << 2);
    /// `/Annots /Modify`.
    pub const ANNOTS_MODIFY: Self = Self(1 << 3);
    /// `/Annots /Copy`.
    pub const ANNOTS_COPY: Self = Self(1 << 4);
    /// `/Annots /Import`.
    pub const ANNOTS_IMPORT: Self = Self(1 << 5);
    /// `/Annots /Export`.
    pub const ANNOTS_EXPORT: Self = Self(1 << 6);
    /// `/Annots /Online`: to share comments through a server.
    pub const ANNOTS_ONLINE: Self = Self(1 << 7);
    /// `/Annots /SummaryView`: to be shown a summary of the comments.
    pub const ANNOTS_SUMMARY_VIEW: Self = Self(1 << 8);
    /// `/Form /Add`: to add fields.
    pub const FORM_ADD: Self = Self(1 << 9);
    /// `/Form /Delete`: to delete fields.
    pub const FORM_DELETE: Self = Self(1 << 10);
    /// `/Form /FillIn`: to save the form filled in.
    pub const FORM_FILL_IN: Self = Self(1 << 11);
    /// `/Form /Import`: to import a form's data.
    pub const FORM_IMPORT: Self = Self(1 << 12);
    /// `/Form /Export`: to export it.
    pub const FORM_EXPORT: Self = Self(1 << 13);
    /// `/Form /SubmitStandalone`: to submit the form outside a browser.
    pub const FORM_SUBMIT_STANDALONE: Self = Self(1 << 14);
    /// `/Form /SpawnTemplate`: to make pages of named page templates.
    pub const FORM_SPAWN_TEMPLATE: Self = Self(1 << 15);
    /// `/Form /BarcodePlaintext`: to write text fields into a barcode.
    pub const FORM_BARCODE_PLAINTEXT: Self = Self(1 << 16);
    /// `/Form /Online`: to use a form through a server.
    pub const FORM_ONLINE: Self = Self(1 << 17);
    /// `/Signature /Modify`: to sign a signature field, or clear one.
    pub const SIGNATURE_MODIFY: Self = Self(1 << 18);
    /// `/EF /Create`: to embed files.
    pub const FILES_CREATE: Self = Self(1 << 19);
    /// `/EF /Delete`.
    pub const FILES_DELETE: Self = Self(1 << 20);
    /// `/EF /Modify`.
    pub const FILES_MODIFY: Self = Self(1 << 21);
    /// `/EF /Import`.
    pub const FILES_IMPORT: Self = Self(1 << 22);

    /// The rights as a set of bits, each constant's one; not a form any file
    /// has.
    #[must_use]
    pub const fn bits(self) -> u32 {
        self.0
    }

    /// Whether every right of `other` is among them.
    #[must_use]
    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    /// Whether there's none.
    #[must_use]
    pub const fn is_empty(self) -> bool {
        self.0 == 0
    }
}

impl std::ops::BitOr for Rights {
    type Output = Self;

    fn bitor(self, rhs: Self) -> Self {
        Self(self.0 | rhs.0)
    }
}

impl std::ops::BitAnd for Rights {
    type Output = Self;

    fn bitand(self, rhs: Self) -> Self {
        Self(self.0 & rhs.0)
    }
}

impl fmt::Debug for Rights {
    /// The rights by the entry and the name each is in.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut set = f.debug_set();
        for (key, names) in NAMES {
            for (name, right) in names {
                if self.contains(*right) {
                    set.entry(&format_args!("{key}/{name}"));
                }
            }
        }
        set.finish()
    }
}

/// Each entry of a UR transform's parameters that names rights, and the names
/// it may hold.
const NAMES: [(&str, &[(&str, Rights)]); 5] = [
    ("Document", &[("FullSave", Rights::SAVE)]),
    (
        "Annots",
        &[
            ("Create", Rights::ANNOTS_CREATE),
            ("Delete", Rights::ANNOTS_DELETE),
            ("Modify", Rights::ANNOTS_MODIFY),
            ("Copy", Rights::ANNOTS_COPY),
            ("Import", Rights::ANNOTS_IMPORT),
            ("Export", Rights::ANNOTS_EXPORT),
            ("Online", Rights::ANNOTS_ONLINE),
            ("SummaryView", Rights::ANNOTS_SUMMARY_VIEW),
        ],
    ),
    (
        "Form",
        &[
            ("Add", Rights::FORM_ADD),
            ("Delete", Rights::FORM_DELETE),
            ("FillIn", Rights::FORM_FILL_IN),
            ("Import", Rights::FORM_IMPORT),
            ("Export", Rights::FORM_EXPORT),
            ("SubmitStandalone", Rights::FORM_SUBMIT_STANDALONE),
            ("SpawnTemplate", Rights::FORM_SPAWN_TEMPLATE),
            ("BarcodePlaintext", Rights::FORM_BARCODE_PLAINTEXT),
            ("Online", Rights::FORM_ONLINE),
        ],
    ),
    ("Signature", &[("Modify", Rights::SIGNATURE_MODIFY)]),
    (
        "EF",
        &[
            ("Create", Rights::FILES_CREATE),
            ("Delete", Rights::FILES_DELETE),
            ("Modify", Rights::FILES_MODIFY),
            ("Import", Rights::FILES_IMPORT),
        ],
    ),
];

impl<'o> Signature<'o> {
    /// What it grants, as a usage rights signature
    /// ([`Signatures::usage_rights`]), read from the revision of the file that
    /// it signed: `signed`, that revision's own signatures, read from
    /// `objects`, a resolver over that revision, for the reasons
    /// [`permits_in`](Self::permits_in) gives, and found there as it finds
    /// one, among that revision's usage rights alone.
    ///
    /// It grants none, and says why ([`UsageRights::why_none`]), where it
    /// doesn't read, where that revision doesn't have it, where a reference
    /// or its parameters don't read, and where their version isn't 2.2, the
    /// one the standard has, or one of their entries is there twice. A name
    /// that's no right is told, and grants nothing. Of more references than
    /// one it grants only what every one of them does.
    ///
    /// # Errors
    ///
    /// As [`permits_in`](Self::permits_in).
    pub fn rights_in<'s, R: Resolve<'s>, S: Sink<Fault> + ?Sized>(
        &self,
        objects: R,
        signed: &Signatures<'s>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<UsageRights, Error> {
        let mut reader = Reader::new(objects, rules, budget, sink);
        let found = match self.found_in(signed.usage_rights(), reader.budget)? {
            Ok(found) => found,
            Err(why) => return Ok(UsageRights::none(why)),
        };
        let mut granted: Option<Rights> = None;
        let mut unread = false;
        for (_, read) in found {
            reader.references(read.dict, read.within, |reader, method, params| {
                match (method, params) {
                    (Some(b"UR3" | b"UR"), Found::Read((params, at))) => {
                        match reader.by_iso(|reader| reader.rights(params, at))? {
                            Some(rights) => {
                                granted = Some(granted.map_or(rights, |held| held & rights));
                            }
                            None => unread = true,
                        }
                    }
                    (Some(b"UR3" | b"UR"), Found::Absent) => granted = Some(Rights::NONE),
                    (None, _) | (Some(b"UR3" | b"UR"), Found::Unread) => unread = true,
                    _ => {}
                }
                Ok(())
            })?;
        }
        Ok(match granted {
            Some(granted) if !unread => UsageRights {
                granted,
                why_none: None,
            },
            _ => UsageRights::none(Unproven::Terms),
        })
    }
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'_, R, S> {
    /// The rights a UR transform's parameters name; none for another version
    /// of them, and where one of their entries is there twice.
    fn rights(
        &mut self,
        params: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<Option<Rights>, Error> {
        let keys = ["V", "Document", "Annots", "Form", "Signature", "EF"];
        self.tell_references(params, within, &keys);
        if self.twice(params, within, &keys)? {
            return Ok(None);
        }
        match self.name(params, within, "V")? {
            Found::Absent | Found::Read(b"2.2") => {}
            Found::Unread => return Ok(None),
            Found::Read(_) => {
                let at = params.get("V").and_then(|version| version.at());
                self.say(within, at, Fault::BadValue { key: "V" });
                return Ok(None);
            }
        }
        let mut rights = Rights::NONE;
        for (key, names) in NAMES {
            let Found::Read((items, owner)) = self.array(params, within, key)? else {
                continue;
            };
            for item in items {
                let name = self.found(item, owner, key, |objects, rules, sink| {
                    access::name_of_with(objects, item, owner, rules, sink)
                })?;
                let Found::Read(name) = name else {
                    continue;
                };
                match names.iter().find(|(known, _)| known.as_bytes() == name) {
                    Some((_, right)) => rights = rights | *right,
                    None => self.say(owner, item.at(), Fault::BadValue { key }),
                }
            }
        }
        Ok(Some(rights))
    }
}
