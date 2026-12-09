//! Why a call fails.

use crate::fault::Place;
use crate::limits::Exhausted;

/// Why a call failed: what stopped it before it could give what it was asked
/// for. Damage a reader reads past isn't an error but a fault, given to the
/// call's [`Sink`](crate::Sink).
///
/// Damage is an error where it leaves a structure the font is read by
/// unreadable: an offset or a count that doesn't fit the data or the format.
/// Such an error names the structure and the offset ([`Place`]).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call's budget ran out: never the data's fault as such, so that with
    /// more ([`Limits`](crate::Limits)) the same call may go through.
    #[error(transparent)]
    Exhausted(#[from] Exhausted),
    /// The header's major version isn't 1, the one Technical Note #5176
    /// gives (§6): a reader of version 1 rejects a version it doesn't know
    /// rather than guess at its layout. Any minor version is read, as one
    /// adds only what a reader of an older one needn't see.
    #[error("CFF version {major}.{minor}, where this reader reads major version 1")]
    Version {
        /// The header's major version.
        major: u8,
        /// The header's minor version.
        minor: u8,
    },
    /// The data ends inside a structure. `place` is the structure and where
    /// the field or object begins that the data ends before the end of: the
    /// header's first missing byte, an INDEX's count, offSize or first offset
    /// past the end, or the first of its objects its offsets reach past the
    /// end with.
    #[error("the data ends inside the {place}")]
    Truncated {
        /// The structure, and where the field or object begins that the data
        /// ends inside.
        place: Place,
    },
    /// A structure the format can't read: `why` says what's wrong, `place`
    /// where.
    #[error("malformed {place}: {why}")]
    Malformed {
        /// The structure, and the field that's wrong.
        place: Place,
        /// What's wrong.
        why: Malformed,
    },
    /// The font set has no font: its Name INDEX or its Top DICT INDEX is
    /// empty, where a set holds at least one font (§7).
    #[error("the font set has no font: its Name INDEX or Top DICT INDEX is empty")]
    NoFont,
}

/// What's wrong with a structure the format can't read
/// ([`Error::Malformed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum Malformed {
    /// The header's hdrSize is less than the header's own four bytes (§6,
    /// Table 8), so it can't say where the Name INDEX begins. Placed at the
    /// field.
    #[error("a header size of {0}, less than the header's own 4 bytes")]
    HeaderSize(u8),
    /// An INDEX's offSize is outside 1 to 4 (§5, Table 7; Table 2), so its
    /// offsets can't be read. Placed at the field.
    #[error("an offset size of {0}, outside 1 to 4")]
    OffsetSize(u8),
    /// An INDEX's first offset isn't 1, which it always is, its offsets
    /// counting from the byte before its objects (§5). Placed at the offset.
    #[error("a first offset of {0}, where it's always 1")]
    FirstOffset(u32),
    /// One of an INDEX's offsets is less than the one before it, so an object
    /// would end before it begins (§5). Placed at the offset.
    #[error("an offset less than the one before it")]
    Offsets,
}

#[cfg(test)]
mod tests {
    use core::error::Error as _;
    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    /// Each error's number, by a match with no wildcard arm: a variant added
    /// without one doesn't build, and the test below holds each number to a
    /// fixture that makes its error.
    fn variant(error: &Error) -> usize {
        match error {
            Error::Exhausted(_) => 0,
            Error::Version { .. } => 1,
            Error::Truncated { .. } => 2,
            Error::Malformed { .. } => 3,
            Error::NoFont => 4,
        }
    }

    /// How many [`variant`] numbers.
    const ERRORS: usize = 5;

    /// Each malformation's number, as [`variant`] is each error's.
    fn malformation(why: &Malformed) -> usize {
        match why {
            Malformed::HeaderSize(_) => 0,
            Malformed::OffsetSize(_) => 1,
            Malformed::FirstOffset(_) => 2,
            Malformed::Offsets => 3,
        }
    }

    /// How many [`malformation`] numbers.
    const MALFORMATIONS: usize = 4;

    /// Reads `data`'s set under `limits`, for its error.
    fn error(data: &[u8], limits: crate::Limits) -> Error {
        let mut budget = crate::Budget::new(limits);
        crate::FontSet::read(data, &mut budget, ()).unwrap_err()
    }

    /// Each error, made by a fixture of its own, at the place the builder says.
    #[test]
    fn every_error_is_made_at_its_place() {
        use crate::fixture::{self, Font, Set};
        use crate::{Limits, Place, Structure};
        let font = Font::default().build();
        let mut short_header = font.data.clone();
        short_header[fixture::HEADER_SIZE] = 3;
        let version = Set {
            major: 2,
            minor: 1,
            ..Set::default()
        };
        let no_font = Set {
            names: vec![b"A".to_vec()],
            ..Set::default()
        };
        let made = [
            (
                font.data.clone(),
                Limits::DEFAULT.with_work(1),
                Error::Exhausted(Exhausted::Work {
                    used: 1,
                    requested: 2,
                    limit: 1,
                }),
            ),
            (
                version.build().data,
                Limits::DEFAULT,
                Error::Version { major: 2, minor: 1 },
            ),
            (
                font.data[..3].to_vec(),
                Limits::DEFAULT,
                Error::Truncated {
                    place: Place::new(Structure::Header, 3),
                },
            ),
            (
                short_header,
                Limits::DEFAULT,
                Error::Malformed {
                    place: Place::new(Structure::Header, fixture::HEADER_SIZE),
                    why: Malformed::HeaderSize(3),
                },
            ),
            (no_font.build().data, Limits::DEFAULT, Error::NoFont),
        ];
        let mut made_each = [false; ERRORS];
        for (data, limits, made) in made {
            assert_eq!(error(&data, limits), made);
            made_each[variant(&made)] = true;
        }
        assert_eq!(made_each, [true; ERRORS]);
    }

    /// Each malformation, made by a fixture of its own, at the place the
    /// builder says.
    #[test]
    fn every_malformation_is_made_at_its_place() {
        use crate::fixture::{self, Font};
        use crate::{Limits, Place, Structure};
        let font = Font::default().build();
        let set = &font.set;
        let changed = |change: &dyn Fn(&mut Vec<u8>)| {
            let mut data = font.data.clone();
            change(&mut data);
            data
        };
        let made = [
            (
                changed(&|data| data[fixture::HEADER_SIZE] = 2),
                Place::new(Structure::Header, fixture::HEADER_SIZE),
                Malformed::HeaderSize(2),
            ),
            (
                changed(&|data| data[set.names.offset_size] = 0),
                Place::new(Structure::NameIndex, set.names.offset_size),
                Malformed::OffsetSize(0),
            ),
            (
                changed(&|data| fixture::set_offset(data, &set.top_dicts, 0, 2)),
                Place::new(Structure::TopDictIndex, set.top_dicts.offsets[0]),
                Malformed::FirstOffset(2),
            ),
            (
                changed(&|data| fixture::set_offset(data, &set.strings, 2, 2)),
                Place::new(Structure::StringIndex, set.strings.offsets[2]),
                Malformed::Offsets,
            ),
        ];
        let mut made_each = [false; MALFORMATIONS];
        for (data, place, why) in made {
            assert_eq!(
                error(&data, Limits::DEFAULT),
                Error::Malformed { place, why }
            );
            made_each[malformation(&why)] = true;
        }
        assert_eq!(made_each, [true; MALFORMATIONS]);
    }

    #[test]
    fn a_refused_charge_is_an_error_that_says_it() {
        let refused = Exhausted::Work {
            used: 2,
            requested: 3,
            limit: 4,
        };
        let error = Error::from(refused);
        assert_eq!(error, Error::Exhausted(refused));
        assert_eq!(error.to_string(), refused.to_string());
        assert!(error.source().is_none(), "the refusal is the error itself");

        let working = Exhausted::Working {
            used: 5,
            requested: 6,
            limit: 7,
        };
        let from: Error = working.into();
        assert_eq!(from, Error::Exhausted(working));
    }

    #[test]
    fn a_charge_refused_inside_a_call_comes_out_by_the_question_mark() {
        fn spend(budget: &mut crate::Budget, units: u64) -> Result<(), Error> {
            budget.charge_work(units)?;
            Ok(())
        }
        let mut budget = crate::Budget::new(crate::Limits::DEFAULT.with_work(1));
        assert_eq!(spend(&mut budget, 1), Ok(()));
        assert_eq!(
            spend(&mut budget, 1),
            Err(Error::Exhausted(Exhausted::Work {
                used: 1,
                requested: 1,
                limit: 1
            }))
        );
    }
}
