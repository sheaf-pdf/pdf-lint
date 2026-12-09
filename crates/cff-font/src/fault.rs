//! What a reader reads past, where in CFF data it's found, and the sink a
//! reader's faults go to.

use alloc::vec::Vec;
use core::fmt;

/// A departure from Technical Note #5176 that the reader reads past, given to
/// the call's [`Sink`] with its [`Place`]. Each variant's docs say what the
/// reader makes of it; none is a guess at what the font meant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Fault {
    /// The header's offSize, the size of offsets counted from the data's first
    /// byte (§6, Table 8), is outside 1 to 4, the sizes an offset may be
    /// (Table 2). No field of the format is sized by it (a DICT's offsets are
    /// DICT numbers), so nothing reads it, and the reader reads on. Placed at
    /// the field.
    #[error("the header's offset size is {0}, outside 1 to 4")]
    HeaderOffsetSize(u8),
    /// A name in the Name INDEX sorts before the one before it, where the names
    /// are sorted by their bytes, a name before any it's a prefix of (§7). A
    /// deleted font's name, whose first byte is NUL, is left out, as §7 has a
    /// search skip it. The reader reads on; it checks only where the sink
    /// wants faults. Placed at the name's first byte.
    #[error("a font's name sorts before the one before it")]
    NamesUnsorted,
    /// The Name INDEX and the Top DICT INDEX hold different counts, where they
    /// match "in both order and number" (§8). The set's fonts are the lesser
    /// count's ([`FontSet::font_count`](crate::FontSet::font_count)). Placed
    /// at the Top DICT INDEX.
    #[error("{names} names and {top_dicts} Top DICTs, where each font has one of each")]
    FontCount {
        /// The Name INDEX's count.
        names: usize,
        /// The Top DICT INDEX's count.
        top_dicts: usize,
    },
}

/// One of the structures CFF data is laid out in, as Technical Note #5176's
/// Table 1 lists them.
///
/// The Table lists one more, "Copyright and Trademark Notices", which nothing
/// in the format points at: the section that described it was taken out of the
/// Technical Note in its revision of 16 March 2000, so it has no variant.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Structure {
    /// The header, at the data's first byte.
    Header,
    /// The Name INDEX: the fonts' names.
    NameIndex,
    /// The Top DICT INDEX: each font's Top DICT.
    TopDictIndex,
    /// The String INDEX: the strings past the standard ones.
    StringIndex,
    /// The Global Subr INDEX: the subroutines every font's charstrings may
    /// call.
    GlobalSubrIndex,
    /// A font's encoding: which glyph each code shows.
    Encoding,
    /// A font's charset: each glyph's name, or a CIDFont's CID.
    Charset,
    /// A CIDFont's FDSelect: which Font DICT each glyph takes.
    FdSelect,
    /// A font's CharStrings INDEX: its glyphs' charstrings.
    CharStringsIndex,
    /// A CIDFont's Font DICT INDEX: its Font DICTs.
    FontDictIndex,
    /// A Private DICT: a font's, or one of a CIDFont's Font DICTs'.
    PrivateDict,
    /// A Local Subr INDEX: the subroutines of the glyphs one Private DICT
    /// serves.
    LocalSubrIndex,
}

/// Where in CFF data a fault was found: the structure it's in, and its offset.
///
/// One number places a fault anywhere in the data, a charstring or a
/// subroutine included: its offset from the data's first byte, whatever the
/// format's own offset to the structure counts from (an INDEX's offsets count
/// from the byte before its data, a Private DICT's Subrs from the DICT).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Place {
    /// The structure the fault is in.
    pub structure: Structure,
    /// Its offset in bytes from the CFF data's first byte, the byte its header
    /// opens with.
    pub offset: usize,
}

impl Place {
    /// The place `offset` bytes from the data's first byte, in `structure`.
    #[must_use]
    pub const fn new(structure: Structure, offset: usize) -> Place {
        Place { structure, offset }
    }
}

/// The structure as Technical Note #5176 names it: `Name INDEX`, `Private
/// DICT`, `charset`.
impl fmt::Display for Structure {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Structure::Header => "header",
            Structure::NameIndex => "Name INDEX",
            Structure::TopDictIndex => "Top DICT INDEX",
            Structure::StringIndex => "String INDEX",
            Structure::GlobalSubrIndex => "Global Subr INDEX",
            Structure::Encoding => "encoding",
            Structure::Charset => "charset",
            Structure::FdSelect => "FDSelect",
            Structure::CharStringsIndex => "CharStrings INDEX",
            Structure::FontDictIndex => "Font DICT INDEX",
            Structure::PrivateDict => "Private DICT",
            Structure::LocalSubrIndex => "Local Subr INDEX",
        })
    }
}

/// The structure and the offset: `Name INDEX at offset 4`.
impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at offset {}", self.structure, self.offset)
    }
}

/// Where a reader's faults go: each departure from the format it reads past,
/// with its [`Place`].
///
/// `F` is what a reader says of a fault, its own type. A caller picks the sink:
/// `()` wants none; an `Option<(Place, F)>` keeps the first; a
/// `Vec<(Place, F)>` keeps every one; or a sink of its own, which a `&mut`
/// lends. Whatever the sink, a reader reads the data the same and gives the
/// same answer.
pub trait Sink<F> {
    /// Takes `fault`, found at `at`.
    fn fault(&mut self, at: Place, fault: F);

    /// Whether the sink wants faults now: where it doesn't, a reader skips the
    /// work it would do only to find or to say one. `true` unless a sink says
    /// otherwise.
    #[must_use]
    fn wants(&self) -> bool {
        true
    }
}

/// Wants no fault, so a reader skips the work done only for one.
impl<F> Sink<F> for () {
    #[inline]
    fn fault(&mut self, _: Place, _: F) {}

    #[inline]
    fn wants(&self) -> bool {
        false
    }
}

/// Lends a sink, `dyn` or not, to a reader.
impl<F, S: Sink<F> + ?Sized> Sink<F> for &mut S {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        (**self).fault(at, fault);
    }

    #[inline]
    fn wants(&self) -> bool {
        (**self).wants()
    }
}

/// Keeps the first fault, and wants none once it has it: a caller asking
/// whether there was any fault costs a reader nothing after the first.
impl<F> Sink<F> for Option<(Place, F)> {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        if self.is_none() {
            *self = Some((at, fault));
        }
    }

    #[inline]
    fn wants(&self) -> bool {
        self.is_none()
    }
}

/// Keeps every fault, in the order they're found. It grows an entry a fault,
/// a [`Place`] (two `usize`s, 16 bytes on a 64-bit target) and the fault:
/// each fault a reader finds follows work it charged to the call's budget, so
/// [`Limits::work`](crate::Limits::work) bounds how many there may be.
///
/// **Hazard:** the sink's memory is the caller's, and isn't counted in
/// [`Limits::working`](crate::Limits::working). At
/// [`Limits::DEFAULT`](crate::Limits::DEFAULT)'s 2^26 units of work, a font
/// that faults at every unit fills it with a gibibyte of places alone on a
/// 64-bit target, with the fault's own bytes on top. On untrusted data, give
/// a reader `()`, an `Option<(Place, F)>`, or a sink of the caller's own that
/// keeps no more faults than it chooses.
impl<F> Sink<F> for Vec<(Place, F)> {
    #[inline]
    fn fault(&mut self, at: Place, fault: F) {
        self.push((at, fault));
    }
}

#[cfg(test)]
mod tests {
    use std::vec;
    use std::vec::Vec;

    use super::*;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Odd {
        First,
        Second,
        Third,
    }

    fn at(offset: usize) -> Place {
        Place::new(Structure::Charset, offset)
    }

    /// What a reader does with its sink: asks whether it wants faults, and
    /// gives each one it finds.
    fn read<S: Sink<Odd>>(mut sink: S) -> S {
        for (offset, fault) in [(4, Odd::First), (9, Odd::Second), (12, Odd::Third)] {
            if sink.wants() {
                sink.fault(at(offset), fault);
            }
        }
        sink
    }

    /// Whether a sink wants faults, taken by value as a reader takes it.
    fn wants<S: Sink<Odd>>(sink: S) -> bool {
        sink.wants()
    }

    /// Each fault's number, by a match with no wildcard arm: a variant added
    /// without one doesn't build, and the test below holds each number to a
    /// fixture that makes its fault.
    fn variant(fault: &Fault) -> usize {
        match fault {
            Fault::HeaderOffsetSize(_) => 0,
            Fault::NamesUnsorted => 1,
            Fault::FontCount { .. } => 2,
        }
    }

    /// How many [`variant`] numbers.
    const FAULTS: usize = 3;

    /// Each fault, made by a fixture of its own, at the place the builder says.
    #[test]
    fn every_fault_is_made_at_its_place() {
        use crate::fixture::{self, Font, Set};
        let header = Font {
            set: Set {
                offset_size: Some(9),
                ..Font::default().set
            },
            ..Font::default()
        }
        .build();
        let unsorted = Font {
            names: vec![b"Fixture-B".to_vec(), b"Fixture-A".to_vec()],
            ..Font::default()
        }
        .build();
        let counts = Set {
            names: vec![b"A".to_vec(), b"B".to_vec()],
            top_dicts: vec![Vec::new()],
            ..Set::default()
        }
        .build();
        let made = [
            (
                header.data,
                Place::new(Structure::Header, fixture::OFFSET_SIZE),
                Fault::HeaderOffsetSize(9),
            ),
            (
                unsorted.data,
                Place::new(Structure::NameIndex, unsorted.set.names.objects[1]),
                Fault::NamesUnsorted,
            ),
            (
                counts.data,
                Place::new(Structure::TopDictIndex, counts.top_dicts.start),
                Fault::FontCount {
                    names: 2,
                    top_dicts: 1,
                },
            ),
        ];
        let mut made_each = [false; FAULTS];
        for (data, place, fault) in made {
            let mut faults = Vec::new();
            crate::FontSet::read(&data, &mut crate::Budget::default(), &mut faults).unwrap();
            assert_eq!(faults, [(place, fault)]);
            made_each[variant(&fault)] = true;
        }
        assert_eq!(made_each, [true; FAULTS]);
    }

    #[test]
    fn a_place_and_a_structure_say_themselves_as_the_note_names_them() {
        use std::string::ToString;
        let place = Place::new(Structure::GlobalSubrIndex, 77);
        assert_eq!(place.to_string(), "Global Subr INDEX at offset 77");
        assert_eq!(Structure::FdSelect.to_string(), "FDSelect");
        assert_eq!(Structure::Header.to_string(), "header");
        assert_eq!(
            Fault::HeaderOffsetSize(7).to_string(),
            "the header's offset size is 7, outside 1 to 4"
        );
    }

    #[test]
    fn a_place_is_its_structure_and_offset() {
        let place = Place::new(Structure::PrivateDict, 1234);
        assert_eq!(place.structure, Structure::PrivateDict);
        assert_eq!(place.offset, 1234);
        assert_ne!(place, Place::new(Structure::LocalSubrIndex, 1234));
        assert_ne!(place, Place::new(Structure::PrivateDict, 1235));
    }

    /// The `Vec` sink's docs give an entry's place and what the default work
    /// limit lets one come to.
    #[test]
    fn a_kept_place_is_two_words_and_the_default_work_a_gibibyte_of_them() {
        use core::mem::size_of;
        assert_eq!(size_of::<Place>(), 2 * size_of::<usize>());
        #[cfg(target_pointer_width = "64")]
        assert_eq!(
            crate::Limits::DEFAULT.work * size_of::<Place>() as u64,
            1 << 30
        );
    }

    #[test]
    fn the_unit_sink_wants_nothing() {
        let mut sink = ();
        assert!(!Sink::<Odd>::wants(&sink));
        sink.fault(at(0), Odd::First);
        assert!(!Sink::<Odd>::wants(&sink));
        read(());
    }

    #[test]
    fn an_option_keeps_the_first_and_stops_wanting() {
        let mut sink: Option<(Place, Odd)> = None;
        assert!(sink.wants());
        sink = read(sink);
        assert_eq!(sink, Some((at(4), Odd::First)));
        assert!(!sink.wants());
        // Given one more all the same, it keeps the first.
        sink.fault(at(99), Odd::Third);
        assert_eq!(sink, Some((at(4), Odd::First)));
    }

    #[test]
    fn a_vec_keeps_every_fault_in_order() {
        let mut sink: Vec<(Place, Odd)> = Vec::new();
        assert!(sink.wants());
        sink = read(sink);
        assert_eq!(
            sink,
            vec![
                (at(4), Odd::First),
                (at(9), Odd::Second),
                (at(12), Odd::Third)
            ]
        );
        assert!(sink.wants());
    }

    #[test]
    fn a_borrowed_sink_forwards_both_calls() {
        let mut first: Option<(Place, Odd)> = None;
        read(&mut first);
        assert_eq!(first, Some((at(4), Odd::First)));
        assert!(!wants(&mut first));

        let mut every: Vec<(Place, Odd)> = Vec::new();
        read(&mut every);
        assert_eq!(every.len(), 3);
        assert!(wants(&mut every));

        let mut none = ();
        assert!(!wants(&mut none));

        // A sink of the caller's own, lent as a trait object.
        struct Counted(usize);
        impl Sink<Odd> for Counted {
            fn fault(&mut self, _: Place, _: Odd) {
                self.0 += 1;
            }
            fn wants(&self) -> bool {
                self.0 < 2
            }
        }
        let mut counted = Counted(0);
        let lent: &mut dyn Sink<Odd> = &mut counted;
        assert!(wants(&mut *lent));
        read(&mut *lent);
        assert!(!wants(lent));
        assert_eq!(counted.0, 2, "it took faults while it wanted them");
    }
}
