//! What a reading of a file's parts told, kept as a finding needs it: the
//! common structures' through pdf-semantics, a color space's through
//! pdf-color and a font's through pdf-fonts, each crate's faults by the one
//! sink ([`Kept`]), pdf-objects' `Sink` over whichever crate's fault, each
//! place kept as pdf-objects' [`Place`]; and what pdf-linearize's check
//! of a linearized file told, each place given its bytes by the check's own
//! sink ([`Kept::keep_each`]).

use std::collections::HashMap;
use std::collections::hash_map::Entry;

use pdf_objects::fault::{Place, Sink};

use super::code::Kinded;
use crate::object::ObjectId;

/// Keeps, of each kind of fault in each object, the first told, where it
/// was, and how many were told, in the order each was first told: what a
/// finding needs, so that what's kept grows with the objects and kinds of
/// fault, never with the faults, which a file can make millions of (a
/// `/Names` of a million keys out of order, a `/Kids` listing one page a
/// million times). One told again at the bytes its kind was last told at
/// in the object is the same fault read again, as the page tree's walk
/// reads a page's `/Parent` for the node it names and again for what it
/// inherits, and isn't counted again; one at no bytes known always is. A
/// kind is a variant of `F`, the fault of the crate whose sink it is, as
/// the fault says it ([`Kinded`]).
pub(crate) struct Kept<F: Kinded> {
    /// Each object's kind: its first fault, where, and how many.
    told: Vec<(Place, F, usize)>,
    /// The place each of `told` was last told at.
    last: Vec<Place>,
    /// Where each object's kind is in `told`, only looked up.
    index: HashMap<(Option<ObjectId>, F::Kind), usize>,
}

/// Nothing kept. Written out, as a derive would ask the fault to have a
/// default, which none has.
impl<F: Kinded> Default for Kept<F> {
    fn default() -> Kept<F> {
        Kept {
            told: Vec::new(),
            last: Vec::new(),
            index: HashMap::new(),
        }
    }
}

impl<F: Kinded> Kept<F> {
    /// Keeps `fault`, told at `at`, as the type's documentation says.
    fn keep(&mut self, at: Place, fault: F) {
        self.kept(at, fault, false);
    }

    /// Keeps `fault`, told at `at`, as [`Kept::keep`] does, but counted
    /// however many times its kind is told at the same bytes: for a check
    /// that tells each fault once, as pdf-linearize's does, where two told
    /// at one place are two, as two pages' entries in a hint table, each
    /// at the table's first byte.
    pub(crate) fn keep_each(&mut self, at: Place, fault: F) {
        self.kept(at, fault, true);
    }

    /// Keeps `fault`, told at `at`: one told again at the bytes its kind was
    /// last told at in the object counted only where `each`.
    fn kept(&mut self, at: Place, fault: F, each: bool) {
        let has_span = at.at().is_some() || at.decoded().is_some();
        match self.index.entry((at.object, fault.kind())) {
            Entry::Occupied(kind) => {
                let i = *kind.get();
                if each || !has_span || at != self.last[i] {
                    self.told[i].2 += 1;
                    self.last[i] = at;
                }
            }
            Entry::Vacant(kind) => {
                kind.insert(self.told.len());
                self.told.push((at, fault, 1));
                self.last.push(at);
            }
        }
    }

    /// What's kept, in the order each was first told.
    pub(crate) fn told(&self) -> &[(Place, F, usize)] {
        &self.told
    }
}

/// Keeps each crate's faults alike, whichever crate's `F` is.
impl<F: Kinded> Sink<F> for Kept<F> {
    fn fault(&mut self, at: Place, fault: F) {
        self.keep(at, fault);
    }
}

/// A sink that keeps each fault told in what it holds, counted however many
/// times its kind is told at the same bytes ([`Kept::keep_each`]): for a
/// read that tells each fault once, as pdf-semantics' read of an XMP packet
/// does, where two attributes that don't read in one tag are told at the
/// tag's bytes, and are two.
pub(crate) struct Each<'k, F: Kinded>(pub(crate) &'k mut Kept<F>);

impl<F: Kinded> Sink<F> for Each<'_, F> {
    fn fault(&mut self, at: Place, fault: F) {
        self.0.keep_each(at, fault);
    }
}

#[cfg(test)]
mod tests {
    //! What's kept of what each crate's reading tells: the same, whichever
    //! crate's it is.

    use std::fmt::Debug;

    use pdf_semantics::Fault;

    use super::*;
    use crate::object::Span;

    /// A fault's place in `object`, at no bytes in particular.
    fn at(object: Option<ObjectId>) -> Place {
        Place::new(object, None)
    }

    /// Of each kind in each object, the first told and its place, and how
    /// many, in the order each kind was first told there: a kind told in
    /// another object is another, and a kind's fields don't part it.
    #[test]
    fn kept_is_each_kind_s_first_in_each_object_with_how_many() {
        let mut kept = Kept::default();
        let first = Place::new(Some(ObjectId::new(3, 0)), Some(Span::new(None, 5, 9)));
        kept.fault(
            first,
            Fault::PageTreeRepeated {
                id: ObjectId::new(5, 0),
            },
        );
        kept.fault(at(Some(ObjectId::new(3, 0))), Fault::TreeKeyOrder);
        kept.fault(
            at(Some(ObjectId::new(3, 0))),
            Fault::PageTreeRepeated {
                id: ObjectId::new(6, 0),
            },
        );
        kept.fault(
            at(Some(ObjectId::new(4, 0))),
            Fault::PageTreeRepeated {
                id: ObjectId::new(5, 0),
            },
        );
        kept.fault(at(None), Fault::TreeKeyOrder);
        for _ in 0..1000 {
            kept.fault(at(Some(ObjectId::new(3, 0))), Fault::TreeKeyOrder);
        }
        kept.fault(at(None), Fault::TreeKeyOrder);
        assert_eq!(
            kept.told(),
            [
                (
                    first,
                    Fault::PageTreeRepeated {
                        id: ObjectId::new(5, 0)
                    },
                    2
                ),
                (at(Some(ObjectId::new(3, 0))), Fault::TreeKeyOrder, 1001),
                (
                    at(Some(ObjectId::new(4, 0))),
                    Fault::PageTreeRepeated {
                        id: ObjectId::new(5, 0)
                    },
                    1
                ),
                (at(None), Fault::TreeKeyOrder, 2),
            ]
        );
        assert_eq!(kept.index.len(), 4);

        // Told again at the bytes its kind was last told at in the object,
        // as a walk reads a value twice, it's once; at other bytes, or at
        // none known, again.
        let mut kept = Kept::default();
        let bytes = |start| {
            Place::new(
                Some(ObjectId::new(2, 0)),
                Some(Span::new(None, start, start + 5)),
            )
        };
        for start in [10, 10, 20, 10, 10] {
            kept.fault(bytes(start), Fault::PageTreeKidNotDictionary);
        }
        kept.fault(
            at(Some(ObjectId::new(2, 0))),
            Fault::PageTreeKidNotDictionary,
        );
        kept.fault(
            at(Some(ObjectId::new(2, 0))),
            Fault::PageTreeKidNotDictionary,
        );
        assert_eq!(
            kept.told(),
            [(bytes(10), Fault::PageTreeKidNotDictionary, 5)]
        );
    }

    /// Kept each, a kind told again at the bytes it was last told at in the
    /// object is counted again, as a check that tells each fault once has
    /// it; what's kept is otherwise as [`Kept::keep`] keeps it: of each kind
    /// in each object the first, where, and how many, in the order each was
    /// first told.
    #[test]
    fn kept_each_counts_a_kind_told_again_at_the_same_bytes() {
        let bytes = |start| {
            Place::new(
                Some(ObjectId::new(2, 0)),
                Some(Span::new(None, start, start + 5)),
            )
        };
        let mut kept = Kept::default();
        for start in [10, 10, 20, 10] {
            kept.keep_each(bytes(start), Fault::PageTreeKidNotDictionary);
        }
        kept.keep_each(
            at(Some(ObjectId::new(2, 0))),
            Fault::PageTreeKidNotDictionary,
        );
        kept.keep_each(
            at(Some(ObjectId::new(3, 0))),
            Fault::PageTreeKidNotDictionary,
        );
        kept.keep_each(at(Some(ObjectId::new(2, 0))), Fault::TreeKeyOrder);
        assert_eq!(
            kept.told(),
            [
                (bytes(10), Fault::PageTreeKidNotDictionary, 5),
                (
                    at(Some(ObjectId::new(3, 0))),
                    Fault::PageTreeKidNotDictionary,
                    1
                ),
                (at(Some(ObjectId::new(2, 0))), Fault::TreeKeyOrder, 1),
            ]
        );
    }

    /// What's kept of two kinds of a crate's faults, `a` and `b`, each told
    /// through its sink by `tell`: `a` in object 3 at bytes 10 to 15, `b`
    /// there at none, `a` again at those bytes, at bytes 20 to 25 and at
    /// none, `a` in object 4, and `b` in no object.
    fn kept_of<F: Copy + Kinded>(
        a: F,
        b: F,
        tell: fn(&mut Kept<F>, Place, F),
    ) -> Vec<(Place, F, usize)> {
        let bytes = |start| {
            Place::new(
                Some(ObjectId::new(3, 0)),
                Some(Span::new(None, start, start + 5)),
            )
        };
        let mut kept = Kept::default();
        tell(&mut kept, bytes(10), a);
        tell(&mut kept, at(Some(ObjectId::new(3, 0))), b);
        tell(&mut kept, bytes(10), a);
        tell(&mut kept, bytes(20), a);
        tell(&mut kept, at(Some(ObjectId::new(3, 0))), a);
        tell(&mut kept, at(Some(ObjectId::new(4, 0))), a);
        tell(&mut kept, at(None), b);
        kept.told().to_vec()
    }

    /// Each crate's faults are kept alike, through the one sink: of each
    /// kind in each object the first, where, and how many, one told again
    /// at its kind's last bytes there not counted again, in the order each
    /// was first told.
    #[test]
    fn each_crate_s_faults_are_kept_alike() {
        fn alike<F: Copy + PartialEq + Debug + Kinded>(a: F, b: F) {
            let tell: fn(&mut Kept<F>, Place, F) = |kept, at, fault| {
                Sink::fault(kept, at, fault);
            };
            let first = Place::new(Some(ObjectId::new(3, 0)), Some(Span::new(None, 10, 15)));
            let expected = [
                (first, a, 3),
                (at(Some(ObjectId::new(3, 0))), b, 1),
                (at(Some(ObjectId::new(4, 0))), a, 1),
                (at(None), b, 1),
            ];
            assert_eq!(kept_of(a, b, tell), expected);
        }
        alike(Fault::PageTreeKidNotDictionary, Fault::TreeKeyOrder);
        alike(pdf_color::Fault::LookupLength, pdf_color::Fault::Hival);
        alike(pdf_fonts::Fault::NoWidths, pdf_fonts::Fault::W);
    }
}
