//! The fields a signature locks: a FieldMDP reference's parameters (ISO
//! 32000-2, 12.8.2.4) and a signature field's `/Lock` (12.7.5.5).

use std::cmp::Ordering;
use std::fmt;

use pdf_forms::{Field, FieldType};
use pdf_objects::fault::Sink;
use pdf_objects::limits::{Budget, WORK_BYTES};
use pdf_objects::pdf_tokenizer::Rules;
use pdf_objects::{Dict, ObjectId, Resolve};

use crate::error::Error;
use crate::fault::Fault;
use crate::permits::Access;
use crate::read::{Found, Reader};

/// The fields a signature locks (`/Action` with its `/Fields`), by their full
/// names. Exhaustive on purpose: `/Action` has these three.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Lock {
    /// Every field: `/All`, and one that doesn't read.
    All,
    /// The fields named.
    Include(Names),
    /// Every field but those named.
    Exclude(Names),
}

impl Lock {
    /// What signing the signature field `field` locks: its own `/Lock`,
    /// whether it's signed or not. None where it has none, and for a field of
    /// another type. One that's there and doesn't read, or that's there
    /// twice, or has an entry twice, locks every field and permits nothing.
    ///
    /// **It's what the revision `objects` is of says.** What a signature that
    /// was made locks is in the revision it signed: see
    /// [`Signature::permits_in`](crate::Signature::permits_in).
    ///
    /// PDFium reads no `/Lock`, so `rules` say how the names are decoded, as
    /// the form's are, and the entries are read as ISO 32000-2 has them by
    /// either.
    ///
    /// # Errors
    ///
    /// [`Error::Budget`] where the names are past what's left of the budget,
    /// and [`Error::Unreadable`] where an object doesn't read for a reason
    /// that's the caller's.
    pub fn read<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized>(
        objects: R,
        field: &Field<'o>,
        rules: Rules,
        budget: &mut Budget,
        sink: &mut S,
    ) -> Result<Option<FieldLock>, Error> {
        if field.field_type() != Some(FieldType::Signature) {
            return Ok(None);
        }
        let mut reader = Reader::new(objects, rules, budget, sink);
        if reader.twice(field.dict(), field.id(), &["Lock"])? {
            return Ok(Some(FieldLock::NOTHING));
        }
        reader.by_iso(
            |reader| match reader.dict(field.dict(), field.id(), "Lock")? {
                Found::Absent => Ok(None),
                Found::Unread => Ok(Some(FieldLock::NOTHING)),
                Found::Read((dict, at)) => {
                    let (lock, _) = reader.field_lock(dict, at)?;
                    Ok(Some(lock))
                }
            },
        )
    }

    /// Whether it locks the field named `name`, or a node of the field tree
    /// so named. A name it includes locks the nodes over and under it too, as
    /// changing either changes it; one it excludes frees itself and the nodes
    /// under it alone.
    ///
    /// ```
    /// use pdf_signatures::{Lock, Names};
    ///
    /// let names = || Names::new(["address.city".to_owned()]);
    /// let lock = Lock::Include(names());
    /// assert!(lock.locks("address.city") && lock.locks("address"));
    /// assert!(lock.locks("address.city.line1"));
    /// assert!(!lock.locks("address.zip") && !lock.locks("address.citycode"));
    ///
    /// let lock = Lock::Exclude(names());
    /// assert!(!lock.locks("address.city") && !lock.locks("address.city.line1"));
    /// assert!(lock.locks("address.zip") && lock.locks("address"));
    /// ```
    #[must_use]
    pub fn locks(&self, name: &str) -> bool {
        match self {
            Self::All => true,
            Self::Include(names) => names.hold(name) || names.any_under(name),
            Self::Exclude(names) => !names.hold(name),
        }
    }

    /// Whether it locks a field of some name: all but one that includes none.
    pub(crate) fn locks_any(&self) -> bool {
        !matches!(self, Self::Include(names) if names.names.is_empty())
    }
}

/// The names a [`Lock`] lists, sorted, so that a name is looked up among them
/// and not held to each.
///
/// `Debug` prints their count.
#[derive(Clone, PartialEq, Eq)]
pub struct Names {
    /// In [`in_tree_order`], each once.
    names: Vec<String>,
    /// Where each name that's under no other of them is.
    tops: Vec<usize>,
}

impl Names {
    /// The names given, in any order.
    #[must_use]
    pub fn new(names: impl IntoIterator<Item = String>) -> Self {
        let mut names: Vec<String> = names.into_iter().collect();
        names.sort_unstable_by(|a, b| in_tree_order(a, b));
        names.dedup();
        // What's under a name comes right after it.
        let mut tops: Vec<usize> = Vec::new();
        for (at, name) in names.iter().enumerate() {
            if tops.last().is_none_or(|&top| !within(name, &names[top])) {
                tops.push(at);
            }
        }
        Self { names, tops }
    }

    /// Each name once, a node's before those under it.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = &str> {
        self.names.iter().map(String::as_str)
    }

    /// Whether `name` is one of them, or under one.
    fn hold(&self, name: &str) -> bool {
        let after = self.after(name);
        (self.tops[..after].last()).is_some_and(|&top| within(name, &self.names[top]))
    }

    /// Whether one of them is under `name`.
    fn any_under(&self, name: &str) -> bool {
        let after = self.after(name);
        (self.tops.get(after)).is_some_and(|&top| within(&self.names[top], name))
    }

    /// How many of the tops come before `name`, or are it.
    fn after(&self, name: &str) -> usize {
        self.tops
            .partition_point(|&top| in_tree_order(&self.names[top], name).is_le())
    }
}

impl fmt::Debug for Names {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Names({})", self.names.len())
    }
}

/// Whether `name` is `of`, or a node under it.
fn within(name: &str, of: &str) -> bool {
    (name.strip_prefix(of)).is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// The order that puts every node under one right after it: byte by byte, the
/// `.` between two partial names before any other.
fn in_tree_order(a: &str, b: &str) -> Ordering {
    let key = |byte: u8| match byte {
        b'.' => 0,
        other => u16::from(other) + 1,
    };
    a.bytes().map(key).cmp(b.bytes().map(key))
}

/// A signature field's `/Lock` (ISO 32000-2, Table 236): what signing the
/// field locks.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct FieldLock {
    /// The fields it locks.
    pub lock: Lock,
    /// What may be done to the document after it (`/P`, PDF 2.0); none where
    /// it doesn't say, and nothing where that doesn't read.
    pub access: Option<Access>,
}

impl FieldLock {
    /// Every field locked and nothing permitted: what one that doesn't read
    /// does.
    const NOTHING: Self = Self {
        lock: Lock::All,
        access: Some(Access::Nothing),
    };
}

impl<'o, R: Resolve<'o>, S: Sink<Fault> + ?Sized> Reader<'_, R, S> {
    /// The fields `dict` locks, a FieldMDP reference's parameters or a
    /// field's `/Lock`: all of them where it names no action of the three, or
    /// a name it includes doesn't read. One it excludes that doesn't read
    /// stays locked.
    pub(crate) fn lock(&mut self, dict: &'o Dict, within: Option<ObjectId>) -> Result<Lock, Error> {
        self.open(dict)?;
        let include = match self.name(dict, within, "Action")? {
            Found::Read(b"All") => return Ok(Lock::All),
            Found::Read(b"Include") => true,
            Found::Read(b"Exclude") => false,
            found => {
                if !matches!(found, Found::Unread) {
                    let at = dict.get("Action").and_then(|action| action.at());
                    self.say(within, at, Fault::BadValue { key: "Action" });
                }
                return Ok(Lock::All);
            }
        };
        let (items, owner) = match self.array(dict, within, "Fields")? {
            Found::Read(array) => array,
            Found::Absent => {
                self.say(within, None, Fault::BadValue { key: "Fields" });
                return Ok(Lock::All);
            }
            Found::Unread => return Ok(Lock::All),
        };
        let mut names = Vec::new();
        let mut bytes = 0;
        for item in items {
            match self.text_of(item, owner, "Fields")? {
                Found::Read(name) => {
                    // The name, and its place among the tops.
                    let kept = size_of::<String>() + size_of::<usize>();
                    self.budget.charge_memory(kept)?;
                    bytes += name.len() as u64;
                    names.push(name);
                }
                Found::Absent | Found::Unread if include => return Ok(Lock::All),
                Found::Absent | Found::Unread => {}
            }
        }
        // Sorting them goes through their bytes about as often as their count
        // halves.
        let rounds = u64::from(names.len().checked_ilog2().unwrap_or(0) + 1);
        let sorting = bytes.saturating_mul(rounds) / WORK_BYTES;
        self.budget
            .charge_work(sorting + rounds * names.len() as u64)?;
        let names = Names::new(names);
        Ok(if include {
            Lock::Include(names)
        } else {
            Lock::Exclude(names)
        })
    }

    /// A signature field's `/Lock`, `dict`, and whether what it permits reads:
    /// its `/P` where there's one, and each entry there once.
    pub(crate) fn field_lock(
        &mut self,
        dict: &'o Dict,
        within: Option<ObjectId>,
    ) -> Result<(FieldLock, bool), Error> {
        if self.twice(dict, within, &["Action", "Fields", "P"])? {
            return Ok((FieldLock::NOTHING, false));
        }
        let lock = self.lock(dict, within)?;
        let (access, reads) = match self.access(dict, within)? {
            Found::Read(access) => (Some(access), true),
            Found::Absent => (None, true),
            Found::Unread => (Some(Access::Nothing), false),
        };
        Ok((FieldLock { lock, access }, reads))
    }
}
