//! Decoding: what can be wrong with coded data, [`FaultKind`] and
//! [`Fault`]; the [`Sink`] a decoder gives each fault to; and, under them,
//! the row decoder, which reads a row's codes into its changes.

use alloc::vec::Vec;

mod row;

/// What's wrong with coded data. The first seven kinds end decoding
/// ([`FaultKind::ends`]): the rows end with the last whole row before the
/// fault, as ISO 32000-2 has a filter correct nothing (7.4.6), and the row
/// it's met in isn't given, its pixels being a guess. The rest don't: the
/// pixels, or where the block ends, are determined all the same.
///
/// `#[non_exhaustive]`: the Group 3 codings and PDFium's reading may bring
/// their own.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[non_exhaustive]
pub enum FaultKind {
    /// Bits that are no code word: seven to ten zeros then a one where a
    /// mode code is to begin, nine or ten where a run's code is. Ends
    /// decoding.
    #[error("bits that are no code word")]
    Code,
    /// The entrance to uncompressed mode, an extension code whose three
    /// bits are 111 (T.6, 2.3.1 and 2.4.1.3), where a mode code or a run's
    /// code is to begin. This crate doesn't decode that mode. Ends
    /// decoding.
    #[error("the entrance to uncompressed mode, which isn't decoded")]
    Uncompressed,
    /// Any other extension code (T.6, 2.4.1.3), whose meaning the
    /// Recommendation leaves undefined. Ends decoding.
    #[error("an extension code")]
    Extension,
    /// A change past the row's width: a vertical code's, or a run's whose
    /// sum passes what's left of the row. Ends decoding.
    #[error("a change past the row's end")]
    Overrun,
    /// A change left of the one before it, or left of the row's start: a
    /// vertical code's. Ends decoding.
    #[error("a change left of the one before it")]
    Backwards,
    /// The data ends inside a row, or inside a code. Ends decoding.
    #[error("the data ends inside a row")]
    Truncated,
    /// An end-of-line code, eleven zeros or more then a one, inside a row.
    /// Ends decoding.
    #[error("an end-of-line code inside a row")]
    ShortRow,
    /// Bits that aren't zeros where a row is to start on a byte. They're
    /// skipped all the same, as ISO 32000-2 has the filter skip to the
    /// byte (7.4.6, Table 11).
    #[error("bits before an aligned row that aren't zeros")]
    Fill,
    /// A pass code with nothing to pass: no change, or one alone, right of
    /// a0 on the row above. The row ends there, in a0's color.
    #[error("a pass code with nothing to pass")]
    Pass,
    /// A run of no pixels where none belongs: anywhere but a row's first
    /// white run and the second run of a horizontal pair that ends the
    /// row, a vertical code that lands on a0 among them. It cancels the
    /// change before it where that's on the same pixel, and is a change of
    /// its own where not (after a pass).
    #[error("a run of no pixels")]
    ZeroRun,
    /// No end-of-line code between two rows where the parameters promise
    /// them.
    #[error("no end-of-line code between rows")]
    NoEndOfLine,
    /// The data ended, between rows, before the rows stated.
    #[error("fewer rows than stated")]
    MissingRows,
    /// No end-of-block pattern after the rows stated where the parameters
    /// promise one: the data ends there.
    #[error("no end-of-block pattern after the rows")]
    NoEndOfBlock,
    /// Data after the rows stated where the parameters promise the
    /// end-of-block pattern, and the pattern isn't next. None of it is
    /// read.
    #[error("data after the rows other than the end-of-block pattern")]
    DataAfterRows,
    /// An end-of-block pattern where the parameters promise none. It ends
    /// the data all the same.
    #[error("an end-of-block pattern that wasn't promised")]
    StrayEndOfBlock,
}

impl FaultKind {
    /// Whether a fault of this kind ends decoding: [`Code`](FaultKind::Code),
    /// [`Uncompressed`](FaultKind::Uncompressed),
    /// [`Extension`](FaultKind::Extension), [`Overrun`](FaultKind::Overrun),
    /// [`Backwards`](FaultKind::Backwards),
    /// [`Truncated`](FaultKind::Truncated) and
    /// [`ShortRow`](FaultKind::ShortRow).
    #[must_use]
    pub const fn ends(self) -> bool {
        matches!(
            self,
            FaultKind::Code
                | FaultKind::Uncompressed
                | FaultKind::Extension
                | FaultKind::Overrun
                | FaultKind::Backwards
                | FaultKind::Truncated
                | FaultKind::ShortRow
        )
    }
}

/// A fault in coded data: what's wrong, and where.
///
/// Exhaustive on purpose: built by a literal and compared by `==`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, thiserror::Error)]
#[error("{kind}, in row {row} at bit {bit}")]
pub struct Fault {
    /// What's wrong.
    pub kind: FaultKind,
    /// The row it was met in, from 0: also how many rows were whole before
    /// it.
    pub row: u32,
    /// The bit of the data its code begins at, from 0; for
    /// [`Truncated`](FaultKind::Truncated), the data's end.
    pub bit: u64,
}

impl Fault {
    /// The byte of the data its code begins in; for a fault at the data's
    /// end, the data's length.
    #[must_use]
    pub const fn byte(&self) -> usize {
        (self.bit / 8) as usize
    }
}

/// What a decoder gives each fault to, as it's met and in order.
///
/// A sink that doesn't [want](Sink::wants) faults is given none, and the
/// decoder skips the work that only finds a fault or works out its place;
/// the rows decoded, and how decoding ends, are the same whatever the sink.
/// `()` is that sink. `&mut S` forwards to `S`. A `Vec<Fault>` keeps every
/// fault given, in order.
pub trait Sink {
    /// Takes `fault`.
    fn fault(&mut self, fault: Fault);

    /// Whether the sink wants faults: true unless it says otherwise.
    #[must_use]
    fn wants(&self) -> bool {
        true
    }
}

/// Takes no fault and wants none, so that a decoder does no work for them.
impl Sink for () {
    #[inline]
    fn fault(&mut self, _: Fault) {}

    #[inline]
    fn wants(&self) -> bool {
        false
    }
}

impl<S: Sink + ?Sized> Sink for &mut S {
    #[inline]
    fn fault(&mut self, fault: Fault) {
        (**self).fault(fault);
    }

    #[inline]
    fn wants(&self) -> bool {
        (**self).wants()
    }
}

/// Keeps each fault given, in the order met. Every fault is given, so this
/// grows with the faults in the data, 16 bytes for each: as many as one
/// for every three bits read, on data made of runs of no pixels. A caller
/// who wants a bound keeps, say, the first of each kind, in a sink of its
/// own.
impl Sink for Vec<Fault> {
    #[inline]
    fn fault(&mut self, fault: Fault) {
        self.push(fault);
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::string::ToString;
    use std::vec;
    use std::vec::Vec;

    use super::*;

    /// Each kind, whether it ends decoding, and its message.
    const KINDS: [(FaultKind, bool, &str); 15] = [
        (FaultKind::Code, true, "bits that are no code word"),
        (
            FaultKind::Uncompressed,
            true,
            "the entrance to uncompressed mode, which isn't decoded",
        ),
        (FaultKind::Extension, true, "an extension code"),
        (FaultKind::Overrun, true, "a change past the row's end"),
        (
            FaultKind::Backwards,
            true,
            "a change left of the one before it",
        ),
        (FaultKind::Truncated, true, "the data ends inside a row"),
        (
            FaultKind::ShortRow,
            true,
            "an end-of-line code inside a row",
        ),
        (
            FaultKind::Fill,
            false,
            "bits before an aligned row that aren't zeros",
        ),
        (FaultKind::Pass, false, "a pass code with nothing to pass"),
        (FaultKind::ZeroRun, false, "a run of no pixels"),
        (
            FaultKind::NoEndOfLine,
            false,
            "no end-of-line code between rows",
        ),
        (FaultKind::MissingRows, false, "fewer rows than stated"),
        (
            FaultKind::NoEndOfBlock,
            false,
            "no end-of-block pattern after the rows",
        ),
        (
            FaultKind::DataAfterRows,
            false,
            "data after the rows other than the end-of-block pattern",
        ),
        (
            FaultKind::StrayEndOfBlock,
            false,
            "an end-of-block pattern that wasn't promised",
        ),
    ];

    #[test]
    fn each_kind_says_whether_it_ends_decoding_and_what_it_is() {
        for (kind, ends, message) in KINDS {
            assert_eq!(kind.ends(), ends, "{kind:?}");
            assert_eq!(kind.to_string(), message, "{kind:?}");
        }
        // The seven that end it come first.
        assert!(KINDS.iter().take(7).all(|(kind, ..)| kind.ends()));
    }

    #[test]
    fn a_fault_says_its_kind_row_and_bit_and_its_byte() {
        let fault = Fault {
            kind: FaultKind::ZeroRun,
            row: 7,
            bit: 4_099,
        };
        assert_eq!(
            fault.to_string(),
            "a run of no pixels, in row 7 at bit 4099"
        );
        assert_eq!(fault.byte(), 512);
        let at_the_end = Fault {
            kind: FaultKind::Truncated,
            row: 0,
            bit: 24,
        };
        assert_eq!(at_the_end.byte(), 3);
        assert_eq!(Fault { bit: 0, ..fault }.byte(), 0);
    }

    /// Gives `sink` `fault`, and says whether it wanted it.
    fn give<S: Sink>(mut sink: S, fault: Fault) -> bool {
        let wants = sink.wants();
        sink.fault(fault);
        wants
    }

    /// `()` takes none and wants none; a `Vec` keeps each in order and
    /// wants them; `&mut S` forwards both, whatever `S`, a `dyn Sink` too.
    #[test]
    fn each_sink_takes_what_it_says() {
        let faults = [
            Fault {
                kind: FaultKind::Pass,
                row: 0,
                bit: 3,
            },
            Fault {
                kind: FaultKind::ZeroRun,
                row: 2,
                bit: 90,
            },
        ];
        assert!(!give((), faults[0]));
        assert!(!give(&mut (), faults[0]));
        assert!(!give(&mut &mut (), faults[1]));
        assert!(!give(&mut () as &mut dyn Sink, faults[1]));

        let mut kept = Vec::new();
        assert!(give(&mut kept, faults[0]));
        assert!(give(&mut &mut kept, faults[1]));
        assert!(give(&mut kept as &mut dyn Sink, faults[0]));
        assert_eq!(kept, vec![faults[0], faults[1], faults[0]]);
    }

    #[test]
    fn faults_can_be_sent_and_shared_between_threads() {
        fn holds<T: Send + Sync>() {}
        holds::<Fault>();
        holds::<FaultKind>();
    }
}
