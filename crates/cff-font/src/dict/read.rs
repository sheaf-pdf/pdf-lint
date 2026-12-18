//! A DICT read (Technical Note #5176, §4): each entry held to what its
//! operator takes, the last good one of each operator kept, and the kept
//! entries' operands decoded once, at the read.

use alloc::vec::Vec;
use core::fmt;
use core::mem::size_of;

use super::token::{Token, token};
use super::{ESCAPE, Number, Operands, Operator, Table, VARIANTS};
use crate::error::{Error, Malformed};
use crate::fault::{Fault, Place, Sink};
use crate::limits::{Budget, Caps, DICT_OPERANDS};
use crate::reading::Reading;
use crate::strings::Sid;

/// How many operators there are, each a slot of a [`Dict`].
const OPERATORS: usize = VARIANTS.len();

// A slot's place in the kept operands and its count fit its fields: 52
// operators of 48 operands at the most.
const _: () = assert!(OPERATORS * DICT_OPERANDS <= u16::MAX as usize);
const _: () = assert!(DICT_OPERANDS <= u8::MAX as usize);

/// A DICT read (§4): for each of the 52 operators, the operands of its entry,
/// where the DICT gives it one that's what the operator takes, decoded once,
/// at the read.
///
/// A DICT is a run of entries, each its operands, numbers, then its
/// operator. The read holds each entry to what its operator takes
/// ([`Operator::takes`] and Table 6's kinds), to [`DICT_OPERANDS`] operands,
/// and to the DICT it's in, and sets aside what isn't, with a
/// [`Fault`](crate::Fault) at its place; of an operator given twice, the later
/// good entry is kept. What's kept is decoded into the `Dict`, so that a
/// lookup ([`Dict::get`] and the getters after it) is a slice of what's
/// decoded, whatever the bytes were, and can't fail.
///
/// An entry set aside is read as though the DICT lacked it, but by the
/// font's read in two things: a Top DICT that writes `ROS` or
/// `SyntheticBase` is a CIDFont's or a synthetic font's, its entry kept or
/// set aside, as the operator's being there says the kind of font (§§17,
/// 18); and an offset to a structure the font's read reads, set aside, is an
/// error ([`Malformed::Offset`](crate::Malformed::Offset)), as the
/// operator's default, or its lacking, would read a structure the font
/// didn't give.
///
/// The getters that take a default ([`Dict::number`] and those after it)
/// give the Technical Note's, where the DICT lacks the operator, for an
/// operator of its own: a Top DICT's are Table 9's, and Table 10's where it
/// writes `ROS`, but for `Encoding`, as a CIDFont has no encoding (§18); a
/// Font DICT's Tables 9 and 10; a Private DICT's Table 23. Of another DICT's
/// operator they give `None`, as [`Dict::get`] does: a Top DICT has no
/// `defaultWidthX` of its own to give, whatever Table 23's default.
///
/// It isn't `Clone`: its operands are working memory the read charged to
/// its budget. Its `Debug` gives where it is, its length and the operators
/// it has, never its bytes or operands.
pub struct Dict<'a> {
    /// The DICT's bytes.
    bytes: &'a [u8],
    /// Where they are: the structure they're in, and their offset from the
    /// data's first byte.
    place: Place,
    /// The DICT it is, which says the operators it's given.
    kind: Kind,
    /// Each operator's kept entry, by its discriminant.
    slots: [Slot; OPERATORS],
    /// The kept entries' operands, in the operators' order.
    numbers: Vec<Number>,
    /// The working memory charged for `numbers`.
    held: usize,
}

/// One operator's kept entry: where it begins and ends in the DICT, and its
/// operands' place in the kept operands. No operator takes no operand, so a
/// count of 0 is an entry not kept; and whether the DICT writes the operator
/// at all.
#[derive(Clone, Copy, Default)]
struct Slot {
    /// The entry's first byte, its first operand's, from the DICT's first;
    /// where none is kept, that of the last entry of the operator set aside.
    at: usize,
    /// One past its operator's last byte, where one is kept.
    end: usize,
    /// Its first operand's index in the kept operands.
    first: u16,
    /// How many operands it has.
    count: u8,
    /// Whether the DICT writes the operator: an entry of it read to its
    /// operator, kept or set aside.
    written: bool,
}

/// The DICT a read is of, which says the operators it's given for (§§9, 15,
/// 18).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A Top DICT: Table 9's operators, and Table 10's where it has `ROS`.
    Top,
    /// A CIDFont's Font DICT (§18): Table 9's and Table 10's operators, as
    /// a Top DICT's, whatever it has, as its `FontName` is Table 10's.
    Font,
    /// A Private DICT: Table 23's.
    Private,
}

/// What a DICT's read takes from the set it's in.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Context {
    /// The caps the set was read under.
    pub(crate) caps: Caps,
    /// How many strings the set's String INDEX holds, which a SID past them
    /// names none of.
    pub(crate) strings: usize,
    /// The reading the font is read by: [`Reading::Pdfium`] refuses a DICT
    /// with an entry short of the operands PDFium reads it with
    /// ([`pdfium_takes`]).
    pub(crate) reading: Reading,
}

impl Context {
    /// The context with the strict reading: for the DICTs PDFium doesn't
    /// read, which its rule isn't held to.
    pub(crate) const fn strict(self) -> Context {
        Context {
            reading: Reading::Strict,
            ..self
        }
    }
}

/// The first entry of a DICT that has fewer operands than PDFium reads its
/// operator with ([`pdfium_takes`]).
#[derive(Clone, Copy)]
struct Short {
    /// The entry's first byte, from the DICT's first.
    at: usize,
    /// Its operator's code.
    code: u16,
    /// How many operands PDFium counts before the operator.
    operands: usize,
    /// How many it reads the operator with at the least.
    takes: usize,
}

/// An entry pass 1 kept: where it begins and ends, and how many operands it
/// has.
#[derive(Clone, Copy)]
struct Kept {
    /// The entry's first byte, from the DICT's first.
    at: usize,
    /// One past its operator's last byte.
    end: usize,
    /// How many operands it has.
    count: usize,
}

impl<'a> Dict<'a> {
    /// Reads the DICT of `bytes`, at `place` in the data, a DICT of `kind`.
    ///
    /// It charges `budget` a unit of work for each of its bytes before it
    /// reads them, and then a unit for each operand it keeps, and the
    /// working memory they take, before it decodes them. Each departure goes
    /// to `faults` at its place in the data, `place.offset` and the byte's
    /// in the DICT.
    ///
    /// # Errors
    ///
    /// [`Error::Exhausted`] where `budget` refuses the work or the memory;
    /// and by [`Reading::Pdfium`], [`Error::Operands`] where an entry has
    /// fewer operands than PDFium reads its operator with, or
    /// [`Malformed::Escape`] where there's none and the DICT ends in an
    /// escape byte, after every fault of the entries, before the kept
    /// operands are decoded.
    pub(crate) fn read<S: Sink<Fault>>(
        bytes: &'a [u8],
        place: Place,
        kind: Kind,
        context: Context,
        budget: &mut Budget,
        faults: &mut S,
    ) -> Result<Dict<'a>, Error> {
        budget.charge_work(bytes.len() as u64)?;
        let at = |offset: usize| Place::new(place.structure, place.offset.saturating_add(offset));
        let (kept, written, short, cut) = entries(bytes, kind, context.caps, &at, faults);
        if context.reading == Reading::Pdfium {
            if let Some(short) = short {
                return Err(Error::Operands {
                    place: at(short.at),
                    operator: short.code,
                    operands: short.operands,
                    takes: short.takes,
                });
            }
            if let Some(cut) = cut {
                let place = at(cut);
                let why = Malformed::Escape;
                return Err(Error::Malformed { place, why });
            }
        }

        // Pass 2: the kept entries' operands, charged before they're decoded
        // into memory of exactly their count, in the operators' order.
        let total: usize = kept.iter().flatten().map(|kept| kept.count).sum();
        budget.charge_work(total as u64)?;
        let held = total * size_of::<Number>();
        budget.charge_working(held)?;
        let mut numbers = Vec::with_capacity(total);
        let mut slots = [Slot::default(); OPERATORS];
        for ((&operator, kept), written) in VARIANTS.iter().zip(kept).zip(written) {
            let Some(kept) = kept else {
                // An operator whose every entry was set aside: where the
                // last was.
                if let Some(at) = written {
                    let written = true;
                    slots[operator as usize] = Slot {
                        at,
                        written,
                        ..Slot::default()
                    };
                }
                continue;
            };
            let first = numbers.len();
            let mut next = kept.at;
            for i in 0..kept.count {
                // Pass 1 read these as operands, so none is else.
                let Some((Token::Operand(number, lossy), after)) = token(bytes, next) else {
                    break;
                };
                if lossy {
                    faults.fault(at(next), Fault::DecimalDigits);
                }
                // A fault-only check, skipped where the sink wants none.
                if is_sid(operator, i) && faults.wants() {
                    sid(number, at(next), context.strings, faults);
                }
                numbers.push(number);
                next = after;
            }
            // Within the asserted bounds: 2,496 operands and 48 an entry.
            slots[operator as usize] = Slot {
                at: kept.at,
                end: kept.end,
                first: first as u16,
                count: (numbers.len() - first) as u8,
                written: true,
            };
        }
        Ok(Dict {
            bytes,
            place,
            kind,
            slots,
            numbers,
            held,
        })
    }

    /// A Private DICT of no bytes at `place`, which holds nothing: every
    /// operator of Table 23 takes its default.
    pub(crate) fn empty(place: Place) -> Dict<'a> {
        Dict {
            bytes: &[],
            place,
            kind: Kind::Private,
            slots: [Slot::default(); OPERATORS],
            numbers: Vec::new(),
            held: 0,
        }
    }

    /// The working memory it holds, charged at its read.
    pub(crate) const fn held(&self) -> usize {
        self.held
    }

    /// Where it is in the data.
    pub(crate) const fn place(&self) -> Place {
        self.place
    }

    /// Where `operator`'s kept entry is in the data, its first byte; `None`
    /// where none is kept.
    pub(crate) fn entry(&self, operator: Operator) -> Option<Place> {
        let slot = self.slots[operator as usize];
        (slot.count > 0).then(|| self.at(slot.at))
    }

    /// Where the DICT writes `operator`, in the data: its kept entry's first
    /// byte, or where it keeps none, that of the last entry of it set aside
    /// for a fault; `None` where it writes none. What the font's read takes
    /// its kind by (`ROS`, `SyntheticBase`) and refuses an offset set aside
    /// by.
    pub(crate) fn written(&self, operator: Operator) -> Option<Place> {
        let slot = self.slots[operator as usize];
        slot.written.then(|| self.at(slot.at))
    }

    /// The kept entries, in the DICT's own order, each its operator and its
    /// bytes, its operands' and its operator's, as the data holds them: what
    /// a writer copies.
    pub(crate) fn spans(&self) -> impl Iterator<Item = (Operator, &'a [u8])> + use<'a> {
        let mut kept = [(0, Operator::Version, 0); OPERATORS];
        let mut count = 0;
        for (&operator, slot) in VARIANTS.iter().zip(&self.slots) {
            if slot.count > 0 {
                kept[count] = (slot.at, operator, slot.end);
                count += 1;
            }
        }
        // At most 52, the DICT's own operators: a sort of a fixed array.
        kept[..count].sort_unstable_by_key(|&(at, _, _)| at);
        let bytes = self.bytes;
        (0..count).filter_map(move |i| {
            let (at, operator, end) = kept[i];
            Some((operator, bytes.get(at..end)?))
        })
    }

    /// How many entries it keeps.
    pub(crate) fn kept(&self) -> usize {
        self.slots.iter().filter(|slot| slot.count > 0).count()
    }

    /// The bytes of `operator`'s kept entry's operands, a token each, as the
    /// data holds them; none where it keeps no entry of it.
    pub(crate) fn tokens(&self, operator: Operator) -> impl Iterator<Item = &'a [u8]> + use<'a> {
        let slot = self.slots[operator as usize];
        let bytes = self.bytes;
        let mut next = slot.at;
        (0..slot.count).map_while(move |_| {
            // The read kept these as operands, each a token.
            let (_, after) = token(bytes, next)?;
            let operand = bytes.get(next..after)?;
            next = after;
            Some(operand)
        })
    }

    /// The place `offset` bytes into the DICT.
    fn at(&self, offset: usize) -> Place {
        let offset = self.place.offset.saturating_add(offset);
        Place::new(self.place.structure, offset)
    }

    /// Its bytes, as the data holds them.
    #[must_use]
    pub const fn bytes(&self) -> &'a [u8] {
        self.bytes
    }

    /// Where its first byte is, from the data's first.
    #[must_use]
    pub const fn offset(&self) -> usize {
        self.place.offset
    }

    /// `operator`'s operands, as the DICT gives them: `None` where it lacks
    /// the operator, or its entry was set aside for a fault. They're what the
    /// operator takes, as [`Operator::takes`] counts them, and of the kinds
    /// it takes (Table 6). A delta's are as written, each after the first a
    /// difference from the one before it.
    #[must_use]
    pub fn get(&self, operator: Operator) -> Option<&[Number]> {
        let slot = self.slots[operator as usize];
        let first = usize::from(slot.first);
        match slot.count {
            0 => None,
            count => self.numbers.get(first..first + usize::from(count)),
        }
    }

    /// Each operator it gives operands, with them, in [`Operator`]'s order.
    pub fn iter(&self) -> impl Iterator<Item = (Operator, &[Number])> + '_ {
        (VARIANTS.iter()).filter_map(|&operator| Some((operator, self.get(operator)?)))
    }

    /// `operator`'s number, where the DICT gives it one, or else its default,
    /// where that's one number and the operator is the DICT's own; `None`
    /// where neither is (an operator with no default, one of more than one
    /// number, or another DICT's).
    #[must_use]
    pub fn number(&self, operator: Operator) -> Option<Number> {
        match self.get(operator) {
            Some(&[number]) => Some(number),
            Some(_) => None,
            None => match self.default(operator) {
                Some(&[number]) => Some(number),
                _ => None,
            },
        }
    }

    /// `operator`'s [`Dict::number`], where it's an integer.
    #[must_use]
    pub fn integer(&self, operator: Operator) -> Option<i32> {
        self.number(operator)?.integer()
    }

    /// `operator`'s [`Dict::number`] as a boolean, where it's 0 (false) or 1
    /// (true), Table 6's booleans.
    #[must_use]
    pub fn boolean(&self, operator: Operator) -> Option<bool> {
        match self.integer(operator)? {
            0 => Some(false),
            1 => Some(true),
            _ => None,
        }
    }

    /// `operator`'s [`Dict::number`] as a SID (§10), where it's an integer
    /// from 0 to 65,535.
    #[must_use]
    pub fn sid(&self, operator: Operator) -> Option<Sid> {
        let n = self.integer(operator)?;
        u16::try_from(n).ok().map(Sid::new)
    }

    /// `operator`'s `N` operands, where the DICT gives it `N`, or else its
    /// default, where that's `N` numbers and the operator is the DICT's own:
    /// so a Top DICT's `array::<6>(FontMatrix)` is the font's matrix, given
    /// or not.
    #[must_use]
    pub fn array<const N: usize>(&self, operator: Operator) -> Option<[Number; N]> {
        match self.get(operator) {
            Some(given) => given.try_into().ok(),
            None => self.default(operator)?.try_into().ok(),
        }
    }

    /// `operator`'s default, where it has one and the DICT is given it.
    fn default(&self, operator: Operator) -> Option<&'static [Number]> {
        if self.gives(operator) {
            operator.default_operands()
        } else {
            None
        }
    }

    /// Whether the DICT is given `operator`, whose default is then its own:
    /// a Top DICT Table 9's, and Table 10's where it writes `ROS`, but not
    /// `Encoding` then, a CIDFont having no encoding (§18); a Font DICT
    /// Tables 9 and 10; a Private DICT Table 23. As its read keeps them.
    fn gives(&self, operator: Operator) -> bool {
        let cid = self.slots[Operator::Ros as usize].written;
        match (self.kind, operator.table()) {
            (Kind::Private, table) => table == Table::PrivateDict,
            (Kind::Font, table) => table != Table::PrivateDict,
            (Kind::Top, Table::PrivateDict) => false,
            (Kind::Top, Table::CidFont) => cid,
            (Kind::Top, Table::TopDict) => !(cid && operator == Operator::Encoding),
        }
    }
}

/// Where it is, its length, and the operators it has: never its bytes, nor
/// its operands.
impl fmt::Debug for Dict<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Dict")
            .field("structure", &self.place.structure)
            .field("offset", &self.place.offset)
            .field("len", &self.bytes.len())
            .field("operators", &Operators(self))
            .finish()
    }
}

/// A DICT's operators, for its `Debug`.
struct Operators<'d, 'a>(&'d Dict<'a>);

impl fmt::Debug for Operators<'_, '_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list()
            .entries(self.0.iter().map(|(operator, _)| operator))
            .finish()
    }
}

/// Each operator's entry pass 1 kept; where the last entry of each operator
/// was, kept or set aside; the first entry short of the operands PDFium
/// reads it with; and where the DICT's end cuts an operator of two bytes
/// after its first, the escape, which is the DICT's last byte.
type Entries = (
    [Option<Kept>; OPERATORS],
    [Option<usize>; OPERATORS],
    Option<Short>,
    Option<usize>,
);

/// The fewest operands PDFium, as of chromium/8152, reads the operator of
/// `code` with in a DICT of `kind`, by its recorded answers: a font with an
/// entry of fewer in a DICT it reads has no program loaded. 0 for an
/// operator it reads with any count, or doesn't read there: an array of a
/// Private DICT, `XUID`, `BaseFontName` and `BaseFontBlend`, an operator of
/// the other kind of DICT, and a code no table gives.
///
/// The answers are the probes `program-cff-takes-*`: for each kind of DICT,
/// a font whose entry is an operand short of each count here, of which
/// PDFium loads no program, and one whose DICT has every operator at its
/// count, none where it's 0, which it loads (`-all`).
///
/// In a Top DICT or a Font DICT: `FontBBox` four, `FontMatrix` six,
/// `Private` two, `ROS` three, and one for each other operator of Tables 9
/// and 10 but those named above. In a Private DICT: one for each operator
/// of Table 23 that takes a number or a boolean but `Subrs`, which the
/// read refuses short by either reading, and for `ForceBoldThreshold`
/// (12 15) and `lenIV` (12 16), which Appendix H reserves.
const fn pdfium_takes(kind: Kind, code: u16) -> usize {
    match kind {
        Kind::Top | Kind::Font => match code {
            // FontBBox.
            5 => 4,
            // FontMatrix.
            0x0c07 => 6,
            // Private.
            18 => 2,
            // ROS.
            0x0c1e => 3,
            0..=4 | 13 | 15..=17 => 1,
            0x0c00..=0x0c06 | 0x0c08 | 0x0c14 | 0x0c15 | 0x0c1f..=0x0c26 => 1,
            _ => 0,
        },
        Kind::Private => match code {
            10 | 11 | 20 | 21 | 0x0c09..=0x0c0b | 0x0c0e..=0x0c13 => 1,
            _ => 0,
        },
    }
}

/// Pass 1: reads `bytes`' entries, gives each departure to `faults` at its
/// place (`at`), and says the entry kept for each operator, and where each
/// operator was last written.
fn entries<S: Sink<Fault>>(
    bytes: &[u8],
    kind: Kind,
    caps: Caps,
    at: &impl Fn(usize) -> Place,
    faults: &mut S,
) -> Entries {
    let mut kept: [Option<Kept>; OPERATORS] = [None; OPERATORS];
    let mut written: [Option<usize>; OPERATORS] = [None; OPERATORS];
    // The entry being read: its first byte, its first operand's, its
    // operands (as many as the stack holds) and their count, and whether
    // it's set aside. The stack holds `DICT_OPERANDS`, so an entry of more
    // has no slice of it whatever the caps say: a cap past it is its.
    let mut start = 0;
    let mut first = None;
    let mut stack = [Number::Integer(0); DICT_OPERANDS];
    let mut count = 0_usize;
    let mut aside = false;
    // How many operands PDFium counts before the next operator: each number,
    // a real that writes none among them, and byte 27, since the last
    // operator or reserved byte but 27; and the first entry short of what
    // PDFium reads its operator with.
    let mut stacked = 0_usize;
    let mut short = None;
    // Whether an entry has ended before the one being read.
    let mut ended = false;
    let mut next = 0;
    while next < bytes.len() {
        let Some((token, after)) = token(bytes, next) else {
            // The rest is set aside, the entry being read with it.
            faults.fault(at(next), Fault::DictTruncated);
            // A number the end cuts is read past by PDFium too; an operator
            // isn't.
            let cut = (bytes.get(next) == Some(&ESCAPE)).then_some(next);
            return (
                finish(kept, &written, kind, at, faults),
                written,
                short,
                cut,
            );
        };
        match token {
            Token::Reserved(byte) => {
                faults.fault(at(next), Fault::Reserved(byte));
                aside = true;
                stacked = match byte {
                    27 => stacked + 1,
                    _ => 0,
                };
            }
            Token::Unreadable => {
                faults.fault(at(next), Fault::Real);
                aside = true;
                first.get_or_insert(next);
                count += 1;
                stacked += 1;
            }
            Token::Operand(number, _) => {
                if let Some(slot) = stack.get_mut(count) {
                    *slot = number;
                }
                first.get_or_insert(next);
                count += 1;
                stacked += 1;
            }
            Token::Operator(code) => {
                let takes = pdfium_takes(kind, code);
                if stacked < takes && short.is_none() {
                    short = Some(Short {
                        at: start,
                        code,
                        operands: stacked,
                        takes,
                    });
                }
                stacked = 0;
                if let Some(operator) = Operator::from_code(code) {
                    written[operator as usize] = Some(start);
                }
                if !aside {
                    let operands = stack.get(..count).filter(|_| count <= caps.dict_operands);
                    let entry = Entry {
                        code,
                        at: start,
                        end: after,
                        operands,
                        count,
                        first: !ended,
                    };
                    entry.keep(kind, &mut kept, at, faults);
                }
                ended = true;
                start = after;
                first = None;
                count = 0;
                aside = false;
            }
        }
        next = after;
    }
    if let Some(first) = first {
        faults.fault(at(first), Fault::TrailingOperands);
    }
    (
        finish(kept, &written, kind, at, faults),
        written,
        short,
        None,
    )
}

/// One entry pass 1 has read to its operator, not set aside for a reserved
/// byte or an unreadable real.
struct Entry<'s> {
    /// The operator's code.
    code: u16,
    /// The entry's first byte.
    at: usize,
    /// One past its operator's last byte.
    end: usize,
    /// Its operands, `None` where they're more than the cap.
    operands: Option<&'s [Number]>,
    /// How many there are.
    count: usize,
    /// Whether it's the DICT's first entry.
    first: bool,
}

impl Entry<'_> {
    /// Holds the entry to what its operator takes, and keeps it in `kept`
    /// where it is.
    fn keep<S: Sink<Fault>>(
        &self,
        kind: Kind,
        kept: &mut [Option<Kept>; OPERATORS],
        at: &impl Fn(usize) -> Place,
        faults: &mut S,
    ) {
        let place = at(self.at);
        let operator = Operator::from_code(self.code);
        let set_aside = match (self.operands, operator) {
            (None, _) => Some(Fault::TooManyOperands { count: self.count }),
            (Some(_), None) => Some(Fault::UnknownOperator(self.code)),
            (Some(_), Some(operator)) if !given(kind, operator) => Some(Fault::Misplaced(operator)),
            (Some(operands), Some(operator)) if !fits(operator, operands) => {
                Some(Fault::Operands(operator))
            }
            (Some(_), Some(_)) => None,
        };
        if let Some(fault) = set_aside {
            faults.fault(place, fault);
            return;
        }
        let Some(operator) = operator else { return };
        let slot = &mut kept[operator as usize];
        if slot.is_some() {
            faults.fault(place, Fault::Repeated(operator));
        }
        let first_operator = matches!(operator, Operator::Ros | Operator::SyntheticBase);
        if first_operator && kind == Kind::Top && !self.first {
            faults.fault(place, Fault::NotFirst(operator));
        }
        *slot = Some(Kept {
            at: self.at,
            end: self.end,
            count: self.count,
        });
    }
}

/// Pass 1's end: what can be said only of the DICT whole, given where each
/// operator was `written`. A Top DICT that doesn't write `ROS` isn't a
/// CIDFont's, so Table 10's operators it has are set aside (§18); one that
/// does is, its entry kept or set aside, as the operator's being there says
/// the kind of font (§18), and a CIDFont has no encoding, so its `Encoding` is
/// set aside (§18); and a Private DICT's `OtherBlues` and `FamilyOtherBlues`
/// must come after `BlueValues` and `FamilyBlues` (§15).
fn finish<S: Sink<Fault>>(
    mut kept: [Option<Kept>; OPERATORS],
    written: &[Option<usize>; OPERATORS],
    kind: Kind,
    at: &impl Fn(usize) -> Place,
    faults: &mut S,
) -> [Option<Kept>; OPERATORS] {
    match kind {
        Kind::Top if written[Operator::Ros as usize].is_none() => {
            for (&operator, slot) in VARIANTS.iter().zip(&mut kept) {
                if operator.table() == Table::CidFont
                    && let Some(entry) = slot.take()
                {
                    faults.fault(at(entry.at), Fault::Misplaced(operator));
                }
            }
        }
        Kind::Top => {
            if let Some(entry) = kept[Operator::Encoding as usize].take() {
                faults.fault(at(entry.at), Fault::CidFontEncoding);
            }
        }
        Kind::Font => {}
        // A fault-only check, skipped where the sink wants none.
        Kind::Private if !faults.wants() => {}
        Kind::Private => {
            let order = [
                (Operator::OtherBlues, Operator::BlueValues),
                (Operator::FamilyOtherBlues, Operator::FamilyBlues),
            ];
            for (later, earlier) in order {
                if let (Some(later_entry), Some(earlier_entry)) =
                    (kept[later as usize], kept[earlier as usize])
                    && later_entry.at < earlier_entry.at
                {
                    faults.fault(at(later_entry.at), Fault::Order(later));
                }
            }
        }
    }
    kept
}

/// Whether a DICT of `kind` is given `operator`, as far as its own operators
/// say: Table 10's in a Top DICT are held to `ROS` at the DICT's end.
fn given(kind: Kind, operator: Operator) -> bool {
    match kind {
        Kind::Top | Kind::Font => operator.table() != Table::PrivateDict,
        Kind::Private => operator.table() == Table::PrivateDict,
    }
}

/// Whether `operands` are what `operator` takes: a count it takes, and each
/// of the kind it takes (Table 6). A SID is an integer of 0 to 65,535; a
/// boolean 0 or 1; and an offset, a size, a count, an index or a charstring
/// type ([`whole`]) an integer of 0 or more.
fn fits(operator: Operator, operands: &[Number]) -> bool {
    let sid = |n: &Number| matches!(n, Number::Integer(0..=0xFFFF));
    let whole_number = |n: &Number| matches!(n, Number::Integer(0..));
    operator.takes(operands.len())
        && match operator.operands() {
            Operands::Number if whole(operator) => operands.iter().all(whole_number),
            Operands::Number | Operands::Array | Operands::Delta => true,
            Operands::Boolean => operands.iter().all(|n| matches!(n, Number::Integer(0 | 1))),
            Operands::Sid => operands.iter().all(sid),
            Operands::SidSidNumber => operands.iter().take(2).all(sid),
            Operands::NumberNumber => operands.iter().all(whole_number),
        }
}

/// Whether `operator`, a number, is an offset, a count, an index or a
/// charstring type, which is an integer of 0 or more.
const fn whole(operator: Operator) -> bool {
    matches!(
        operator,
        Operator::Charset
            | Operator::Encoding
            | Operator::CharStrings
            | Operator::CharstringType
            | Operator::SyntheticBase
            | Operator::CidCount
            | Operator::FdArray
            | Operator::FdSelect
            | Operator::Subrs
    )
}

/// Whether `operator`'s operand `i` is a SID.
fn is_sid(operator: Operator, i: usize) -> bool {
    match operator.operands() {
        Operands::Sid => true,
        Operands::SidSidNumber => i < 2,
        _ => false,
    }
}

/// Gives a kept SID's faults: one past [`Sid::MAX`], and one that names no
/// string, past the standard strings and the set's `strings`.
fn sid<S: Sink<Fault>>(number: Number, place: Place, strings: usize, faults: &mut S) {
    let Some(sid) = number.integer().and_then(|n| u16::try_from(n).ok()) else {
        return;
    };
    let sid = Sid::new(sid);
    if sid > Sid::MAX {
        faults.fault(place, Fault::SidPastMax(sid));
    }
    if sid
        .string_index()
        .is_some_and(|i| usize::from(i) >= strings)
    {
        faults.fault(place, Fault::NoString(sid));
    }
}

#[cfg(test)]
mod tests {
    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::*;
    use crate::dict::Decimal;
    use crate::fault::Structure;
    use crate::fixture::{entry, int, op, real};
    use crate::limits::Limits;

    /// Where the tests' DICTs are: a Private DICT's at offset 1,000.
    const AT: usize = 1000;

    /// The strings the tests' set holds: SIDs 391 to 393.
    const STRINGS: usize = 3;

    /// Reads `bytes` as a DICT of `kind` at [`AT`] under `caps`, with its
    /// faults.
    fn read_under(bytes: &[u8], kind: Kind, caps: Caps) -> (Dict<'_>, Vec<(Place, Fault)>) {
        let structure = match kind {
            Kind::Top => Structure::TopDictIndex,
            Kind::Font => Structure::FontDictIndex,
            Kind::Private => Structure::PrivateDict,
        };
        let place = Place::new(structure, AT);
        let context = Context {
            caps,
            strings: STRINGS,
            reading: Reading::Strict,
        };
        let mut faults = Vec::new();
        let mut budget = Budget::default();
        let dict = Dict::read(bytes, place, kind, context, &mut budget, &mut faults).unwrap();
        (dict, faults)
    }

    /// Reads `bytes` as a DICT of `kind` under the default caps.
    fn read(bytes: &[u8], kind: Kind) -> (Dict<'_>, Vec<(Place, Fault)>) {
        read_under(bytes, kind, Caps::DEFAULT)
    }

    /// A Private DICT's place `offset` bytes into it.
    fn private(offset: usize) -> Place {
        Place::new(Structure::PrivateDict, AT + offset)
    }

    /// A Top DICT's place `offset` bytes into it.
    fn top(offset: usize) -> Place {
        Place::new(Structure::TopDictIndex, AT + offset)
    }

    fn integers(numbers: &[i32]) -> Vec<Number> {
        numbers.iter().map(|&n| Number::Integer(n)).collect()
    }

    /// A Top DICT of Appendix D's layout with values of the tests' own, its
    /// bytes typed by hand from Table 3: what it gives, through each getter.
    #[test]
    fn a_top_dict_reads_through_each_getter() {
        let bytes = [
            &[0xf8, 0x1b, 0x00][..],                           // 391 version
            &[0xf8, 0x1c, 0x02],                               // 392 FullName
            &[0xf8, 0x1d, 0x03],                               // 393 FamilyName
            &[0xf8, 0x18, 0x04],                               // 388 Weight
            &[0x1d, 0x00, 0x3d, 0x09, 0x00, 0x0d],             // 4000000 UniqueID
            &[0x59, 0xfb, 0x5c, 0xf9, 0x1e, 0xf9, 0xb4, 0x05], // FontBBox
            &[0xe9, 0x11],                                     // 94 CharStrings
            &[0xb8, 0xf1, 0x12],                               // 45 102 Private
        ]
        .concat();
        assert_eq!(bytes.len(), 31);
        let (dict, faults) = read(&bytes, Kind::Top);
        assert_eq!(faults, []);
        assert_eq!(dict.sid(Operator::Version), Some(Sid::new(391)));
        assert_eq!(dict.get(Operator::FullName), Some(&integers(&[392])[..]));
        assert_eq!(dict.sid(Operator::Weight), Some(Sid::new(388)));
        assert_eq!(dict.integer(Operator::UniqueId), Some(4_000_000));
        let bbox = [-50, -200, 650, 800];
        assert_eq!(dict.get(Operator::FontBBox), Some(&integers(&bbox)[..]));
        assert_eq!(
            dict.array::<4>(Operator::FontBBox),
            Some(bbox.map(Number::Integer))
        );
        assert_eq!(dict.integer(Operator::CharStrings), Some(94));
        assert_eq!(dict.get(Operator::Private), Some(&integers(&[45, 102])[..]));
        assert_eq!(dict.entry(Operator::Private), Some(top(28)));
        assert_eq!(dict.get(Operator::Notice), None);
        assert_eq!(dict.bytes(), &bytes[..]);
        assert_eq!(dict.offset(), AT);
        let operators: Vec<Operator> = dict.iter().map(|(operator, _)| operator).collect();
        assert_eq!(
            operators,
            [
                Operator::Version,
                Operator::FullName,
                Operator::FamilyName,
                Operator::Weight,
                Operator::UniqueId,
                Operator::FontBBox,
                Operator::CharStrings,
                Operator::Private,
            ]
        );
        assert_eq!(dict.held(), 12 * size_of::<Number>());
    }

    /// Where a DICT lacks an operator of its own, the getters give its
    /// default, as `default_operands` has it: a Private DICT Table 23's, a
    /// Top DICT Table 9's.
    #[test]
    fn a_getter_gives_the_default_where_the_dict_lacks_the_operator() {
        let dict_bytes = [];
        let (dict, faults) = read(&dict_bytes, Kind::Private);
        assert_eq!(faults, []);
        assert_eq!(dict.iter().count(), 0);
        assert_eq!(dict.get(Operator::BlueScale), None);
        let blue_scale = Number::Real(Decimal::new(false, 39625, -6));
        assert_eq!(dict.number(Operator::BlueScale), Some(blue_scale));
        assert_eq!(dict.integer(Operator::BlueScale), None, "a real");
        assert_eq!(dict.integer(Operator::BlueShift), Some(7));
        assert_eq!(dict.boolean(Operator::ForceBold), Some(false));
        assert_eq!(dict.number(Operator::StdHw), None, "no default");
        assert_eq!(dict.held(), 0);

        let (dict, faults) = read(&dict_bytes, Kind::Top);
        assert_eq!(faults, []);
        assert_eq!(dict.integer(Operator::CharstringType), Some(2));
        assert_eq!(dict.number(Operator::FontMatrix), None, "six numbers");
        let matrix = dict.array::<6>(Operator::FontMatrix).unwrap();
        assert_eq!(matrix[0], Number::Real(Decimal::new(false, 1, -3)));
        assert_eq!(dict.array::<4>(Operator::FontMatrix), None);
        assert_eq!(
            dict.array::<4>(Operator::FontBBox),
            Some([Number::Integer(0); 4])
        );
        assert_eq!(dict.integer(Operator::Encoding), Some(0));
        assert_eq!(dict.sid(Operator::Version), None);
    }

    /// A DICT gives no default for another DICT's operator, as it gives no
    /// operands for one: a Private DICT none of Table 9's or 10's; a Top
    /// DICT none of Table 23's, nor of Table 10's without `ROS`, nor, a
    /// CIDFont's, `Encoding`'s; a Font DICT none of Table 23's.
    #[test]
    fn a_getter_gives_no_default_for_another_dicts_operator() {
        let (private, _) = read(&[], Kind::Private);
        assert_eq!(private.integer(Operator::CharstringType), None);
        assert_eq!(private.integer(Operator::CidCount), None);
        assert_eq!(private.array::<6>(Operator::FontMatrix), None);
        assert_eq!(private.integer(Operator::Charset), None);

        let (name_keyed, _) = read(&[], Kind::Top);
        assert_eq!(name_keyed.number(Operator::DefaultWidthX), None);
        assert_eq!(name_keyed.number(Operator::BlueScale), None);
        assert_eq!(name_keyed.integer(Operator::CidCount), None);

        let ros = entry(&[391, 392, 0], Operator::Ros);
        let (cid, faults) = read(&ros, Kind::Top);
        assert_eq!(faults, []);
        assert_eq!(cid.integer(Operator::CidCount), Some(8720));
        assert_eq!(cid.integer(Operator::Encoding), None, "a CIDFont's");
        assert_eq!(cid.integer(Operator::Charset), Some(0));
        assert_eq!(cid.number(Operator::DefaultWidthX), None);
        // `ROS` set aside still makes it a CIDFont's.
        let two = entry(&[391, 392], Operator::Ros);
        let (aside, _) = read(&two, Kind::Top);
        assert_eq!(aside.integer(Operator::CidCount), Some(8720));
        assert_eq!(aside.integer(Operator::Encoding), None);

        let (font, _) = read(&[], Kind::Font);
        assert_eq!(font.integer(Operator::CidCount), Some(8720));
        assert_eq!(font.integer(Operator::CharstringType), Some(2));
        assert_eq!(font.number(Operator::DefaultWidthX), None);
    }

    /// A given operand is the getters' over the default; a boolean is 0 or 1;
    /// a SID is an integer of 0 to 65,535.
    #[test]
    fn a_getter_gives_what_the_dict_gives() {
        let bytes = [
            entry(&[1], Operator::ForceBold),
            entry(&[3], Operator::BlueShift),
            [real("0.05"), op(Operator::BlueScale)].concat(),
        ]
        .concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        assert_eq!(faults, []);
        assert_eq!(dict.boolean(Operator::ForceBold), Some(true));
        assert_eq!(dict.integer(Operator::BlueShift), Some(3));
        let scale = Number::Real(Decimal::new(false, 5, -2));
        assert_eq!(dict.number(Operator::BlueScale), Some(scale));
        assert_eq!(dict.boolean(Operator::BlueShift), None, "3 isn't a boolean");
        assert_eq!(dict.sid(Operator::BlueShift), Some(Sid::new(3)));
        assert_eq!(
            dict.array::<1>(Operator::BlueShift),
            Some([Number::Integer(3)])
        );
        assert_eq!(dict.array::<2>(Operator::BlueShift), None);
    }

    /// A reserved byte among an entry's operands sets it aside whole, those
    /// after the byte with it, and the next entry reads.
    #[test]
    fn a_reserved_byte_sets_its_entry_aside_whole_and_the_next_reads() {
        for reserved in [22, 23, 24, 25, 26, 27, 31, 255] {
            let bytes = [
                int(10),
                vec![reserved],
                int(40),
                op(Operator::StdHw),
                entry(&[90], Operator::StdVw),
            ]
            .concat();
            let (dict, faults) = read(&bytes, Kind::Private);
            assert_eq!(faults, [(private(1), Fault::Reserved(reserved))]);
            assert_eq!(dict.get(Operator::StdHw), None);
            assert_eq!(dict.integer(Operator::StdVw), Some(90));
        }
        // Where the operator itself is reserved, its entry is set aside too.
        let bytes = [int(10), vec![12, 15], entry(&[90], Operator::StdVw)].concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        assert_eq!(faults, [(private(0), Fault::UnknownOperator(0x0c0f))]);
        assert_eq!(dict.integer(Operator::StdVw), Some(90));
    }

    /// A matrix of five numbers and a box of three aren't what the operators
    /// take: set aside, so the getters give the defaults.
    #[test]
    fn a_font_matrix_of_five_and_a_font_bbox_of_three_are_operands_faults() {
        let matrix = entry(&[1, 0, 0, 1, 0], Operator::FontMatrix);
        let bytes = [matrix.clone(), entry(&[0, 0, 500], Operator::FontBBox)].concat();
        let (dict, faults) = read(&bytes, Kind::Top);
        assert_eq!(
            faults,
            [
                (top(0), Fault::Operands(Operator::FontMatrix)),
                (top(matrix.len()), Fault::Operands(Operator::FontBBox)),
            ]
        );
        assert_eq!(dict.get(Operator::FontMatrix), None);
        assert_eq!(
            dict.array::<4>(Operator::FontBBox),
            Some([Number::Integer(0); 4])
        );
    }

    /// Operands of a kind the operator doesn't take: a real for an integer,
    /// a boolean past 1, a SID past 65,535 or below 0, a negative offset or
    /// size. Each entry is set aside alone.
    #[test]
    fn operands_of_another_kind_set_their_entry_aside() {
        let cases: [(Vec<u8>, Kind, Operator); 9] = [
            (
                [real("1.5"), op(Operator::CharStrings)].concat(),
                Kind::Top,
                Operator::CharStrings,
            ),
            (
                entry(&[-1], Operator::CharStrings),
                Kind::Top,
                Operator::CharStrings,
            ),
            (
                entry(&[10, -1], Operator::Private),
                Kind::Top,
                Operator::Private,
            ),
            (
                entry(&[-1, 10], Operator::Private),
                Kind::Top,
                Operator::Private,
            ),
            (
                entry(&[2], Operator::IsFixedPitch),
                Kind::Top,
                Operator::IsFixedPitch,
            ),
            (
                entry(&[65_536], Operator::Notice),
                Kind::Top,
                Operator::Notice,
            ),
            (entry(&[-1], Operator::Notice), Kind::Top, Operator::Notice),
            (
                [real("1"), op(Operator::Weight)].concat(),
                Kind::Top,
                Operator::Weight,
            ),
            (
                entry(&[-5], Operator::Subrs),
                Kind::Private,
                Operator::Subrs,
            ),
        ];
        for (bytes, kind, operator) in cases {
            let (dict, faults) = read(&bytes, kind);
            let at = match kind {
                Kind::Top => top(0),
                Kind::Font => unreachable!("no case is a Font DICT's"),
                Kind::Private => private(0),
            };
            assert_eq!(
                faults,
                [(at, Fault::Operands(operator))],
                "{}",
                operator.name()
            );
            assert_eq!(dict.get(operator), None);
        }
        // ROS's supplement is a number of any kind; its two SIDs aren't.
        let ros = [int(391), int(392), real("1.5"), op(Operator::Ros)].concat();
        let (dict, faults) = read(&ros, Kind::Top);
        assert_eq!(faults, []);
        assert_eq!(dict.get(Operator::Ros).map(<[Number]>::len), Some(3));
        let (_, faults) = read(&entry(&[391, -2, 0], Operator::Ros), Kind::Top);
        assert_eq!(faults, [(top(0), Fault::Operands(Operator::Ros))]);
    }

    /// Of the operators that take a number, the nine that are an offset, a
    /// size, a count, an index or a charstring type (Table 6), typed here,
    /// are held to an integer of 0 or more: -1 and 1.5 set their entry
    /// aside. Every other takes either. A CIDFont's operator is read after
    /// an ROS.
    #[test]
    fn an_offset_count_index_or_charstring_type_alone_is_held_to_a_whole_number() {
        use crate::dict::{Table, VARIANTS};
        const WHOLE: [Operator; 9] = [
            Operator::CharstringType,
            Operator::Charset,
            Operator::Encoding,
            Operator::CharStrings,
            Operator::SyntheticBase,
            Operator::CidCount,
            Operator::FdArray,
            Operator::FdSelect,
            Operator::Subrs,
        ];
        let ros = entry(&[391, 392, 0], Operator::Ros);
        let mut held = Vec::new();
        for &operator in VARIANTS {
            if operator.operands() != Operands::Number {
                continue;
            }
            let (kind, before, structure) = match operator.table() {
                Table::TopDict => (Kind::Top, &[][..], Structure::TopDictIndex),
                Table::CidFont => (Kind::Top, &ros[..], Structure::TopDictIndex),
                Table::PrivateDict => (Kind::Private, &[][..], Structure::PrivateDict),
            };
            let at = Place::new(structure, AT + before.len());
            let whole = WHOLE.contains(&operator);
            for operand in [int(-1), real("1.5")] {
                let bytes = [before, &operand, &op(operator)].concat();
                let (dict, faults) = read(&bytes, kind);
                let name = operator.name();
                if whole {
                    assert_eq!(faults, [(at, Fault::Operands(operator))], "{name}");
                    assert_eq!(dict.get(operator), None, "{name}");
                    assert_eq!(dict.written(operator), Some(at), "{name}");
                } else {
                    assert_eq!(faults, [], "{name}");
                    assert_eq!(dict.get(operator).map(<[Number]>::len), Some(1), "{name}");
                }
            }
            if whole {
                held.push(operator);
            }
        }
        assert_eq!(held, WHOLE, "each takes a number, in the tables' order");
    }

    /// Of an operator given twice, the later good entry is kept; one set
    /// aside for a fault of its own displaces none.
    #[test]
    fn a_good_entry_is_displaced_by_a_later_good_one_alone() {
        let first = entry(&[40], Operator::StdHw);
        let aside = [real("4.0.0"), op(Operator::StdHw)].concat();
        let bytes = [first.clone(), aside.clone()].concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        assert_eq!(faults, [(private(first.len()), Fault::Real)]);
        assert_eq!(dict.integer(Operator::StdHw), Some(40));
        assert_eq!(dict.written(Operator::StdHw), Some(private(0)), "the kept");
        let (dict, _) = read(&aside, Kind::Private);
        assert_eq!(dict.get(Operator::StdHw), None);
        assert_eq!(dict.written(Operator::StdHw), Some(private(0)), "set aside");

        let later = entry(&[41], Operator::StdHw);
        let bytes = [first.clone(), aside.clone(), later].concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        let second = first.len() + aside.len();
        assert_eq!(
            faults,
            [
                (private(first.len()), Fault::Real),
                (private(second), Fault::Repeated(Operator::StdHw)),
            ]
        );
        assert_eq!(dict.integer(Operator::StdHw), Some(41));
        assert_eq!(dict.entry(Operator::StdHw), Some(private(second)));
    }

    /// §4's 48 operands an operator takes at the most: 48 read, 49 set
    /// aside; and under a cap of 2, the tests' and the fuzz bodies', 3 set
    /// aside and 2 read.
    #[test]
    fn forty_eight_operands_are_read_and_forty_nine_refused() {
        let ones = |count: usize| vec![1; count];
        let dict_bytes = entry(&ones(48), Operator::StemSnapH);
        let (dict, faults) = read(&dict_bytes, Kind::Private);
        assert_eq!(faults, []);
        assert_eq!(dict.get(Operator::StemSnapH).map(<[Number]>::len), Some(48));
        assert_eq!(dict.held(), 48 * size_of::<Number>());

        let bytes = [
            entry(&ones(49), Operator::StemSnapH),
            entry(&[90], Operator::StdVw),
        ]
        .concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        assert_eq!(faults, [(private(0), Fault::TooManyOperands { count: 49 })]);
        assert_eq!(dict.get(Operator::StemSnapH), None);
        assert_eq!(dict.integer(Operator::StdVw), Some(90));

        // Far past the cap, the count is still the entry's.
        let (_, faults) = read(&entry(&ones(1000), Operator::StemSnapH), Kind::Private);
        assert_eq!(
            faults,
            [(private(0), Fault::TooManyOperands { count: 1000 })]
        );

        let small = Caps::DEFAULT.with_dict_operands(2);
        let dict_bytes = entry(&[1, 2, 3], Operator::StemSnapV);
        let (dict, faults) = read_under(&dict_bytes, Kind::Private, small);
        assert_eq!(faults, [(private(0), Fault::TooManyOperands { count: 3 })]);
        assert_eq!(dict.get(Operator::StemSnapV), None);
        let dict_bytes = entry(&[1, 2], Operator::StemSnapV);
        let (dict, faults) = read_under(&dict_bytes, Kind::Private, small);
        assert_eq!(faults, []);
        assert_eq!(dict.get(Operator::StemSnapV), Some(&integers(&[1, 2])[..]));
        // A cap past 48 is 48's.
        let large = Caps::DEFAULT.with_dict_operands(1000);
        let (_, faults) = read_under(&entry(&ones(49), Operator::StemSnapH), Kind::Private, large);
        assert_eq!(faults, [(private(0), Fault::TooManyOperands { count: 49 })]);
    }

    /// A 20-digit real keeps 19, with a fault where the digit dropped isn't
    /// 0; an exponent of 2^31 is past an `i32`, a `Real` fault, and the entry
    /// set aside.
    #[test]
    fn a_twenty_digit_real_keeps_nineteen_and_an_exponent_of_two_to_the_31_is_refused() {
        let lossy = [real("12345678901234567891"), op(Operator::BlueScale)].concat();
        let (dict, faults) = read(&lossy, Kind::Private);
        assert_eq!(faults, [(private(0), Fault::DecimalDigits)]);
        let kept = Number::Real(Decimal::new(false, 1_234_567_890_123_456_789, 1));
        assert_eq!(dict.number(Operator::BlueScale), Some(kept));

        let exact = [real("12345678901234567890"), op(Operator::BlueScale)].concat();
        let (dict, faults) = read(&exact, Kind::Private);
        assert_eq!(faults, []);
        assert_eq!(dict.number(Operator::BlueScale), Some(kept));

        let past = [
            real("1E2147483648"),
            op(Operator::BlueScale),
            entry(&[3], Operator::BlueShift),
        ];
        let dict_bytes = past.concat();
        let (dict, faults) = read(&dict_bytes, Kind::Private);
        assert_eq!(faults, [(private(0), Fault::Real)]);
        assert_eq!(dict.get(Operator::BlueScale), None);
        assert_eq!(dict.integer(Operator::BlueShift), Some(3));
        let within = [real("1E2147483647"), op(Operator::BlueScale)].concat();
        let (dict, faults) = read(&within, Kind::Private);
        assert_eq!(faults, []);
        let value = Number::Real(Decimal::new(false, 1, i32::MAX));
        assert_eq!(dict.number(Operator::BlueScale), Some(value));
    }

    /// A DICT's end inside a token sets the rest aside; operands with no
    /// operator after them are set aside at the end.
    #[test]
    fn a_cut_token_and_trailing_operands_are_set_aside() {
        let good = entry(&[90], Operator::StdVw);
        for cut in [
            vec![28, 1],
            vec![29, 0, 0],
            vec![247],
            vec![30, 0x12],
            vec![12],
        ] {
            let bytes = [good.clone(), int(5), cut].concat();
            let (dict, faults) = read(&bytes, Kind::Private);
            let at = good.len() + int(5).len();
            assert_eq!(faults, [(private(at), Fault::DictTruncated)], "{bytes:?}");
            assert_eq!(dict.integer(Operator::StdVw), Some(90));
        }
        let bytes = [good.clone(), int(5), int(6)].concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        assert_eq!(faults, [(private(good.len()), Fault::TrailingOperands)]);
        assert_eq!(dict.iter().count(), 1);
    }

    /// An operator of another DICT is set aside: a Private's in a Top DICT, a
    /// Top DICT's (and `PostScript`) in a Private, and Table 10's in a Top
    /// DICT without `ROS`, wherever `ROS` would be.
    #[test]
    fn an_operator_of_another_dict_is_misplaced() {
        let dict_bytes = entry(&[40], Operator::StdHw);
        let (dict, faults) = read(&dict_bytes, Kind::Top);
        assert_eq!(faults, [(top(0), Fault::Misplaced(Operator::StdHw))]);
        assert_eq!(dict.get(Operator::StdHw), None);
        for operator in [
            Operator::PostScript,
            Operator::CharStrings,
            Operator::CidCount,
        ] {
            let dict_bytes = entry(&[391], operator);
            let (dict, faults) = read(&dict_bytes, Kind::Private);
            assert_eq!(faults, [(private(0), Fault::Misplaced(operator))]);
            assert_eq!(dict.get(operator), None);
        }
        let count = entry(&[8720], Operator::CidCount);
        let (dict, faults) = read(&count, Kind::Top);
        assert_eq!(faults, [(top(0), Fault::Misplaced(Operator::CidCount))]);
        assert_eq!(dict.get(Operator::CidCount), None);
        let ros = entry(&[391, 392, 0], Operator::Ros);
        let dict_bytes = [ros.clone(), count.clone()].concat();
        let (dict, faults) = read(&dict_bytes, Kind::Top);
        assert_eq!(faults, []);
        assert_eq!(dict.integer(Operator::CidCount), Some(8720));
        // ROS after it: kept both, ROS with a fault of its own.
        let dict_bytes = [count.clone(), ros].concat();
        let (dict, faults) = read(&dict_bytes, Kind::Top);
        assert_eq!(faults, [(top(count.len()), Fault::NotFirst(Operator::Ros))]);
        assert_eq!(dict.integer(Operator::CidCount), Some(8720));
        assert!(dict.get(Operator::Ros).is_some());
    }

    /// `ROS` set aside for a fault of its own still says the Top DICT is a
    /// CIDFont's, as the operator's being there does (§18): it's written,
    /// though `get` gives nothing, Table 10's operators are kept and its
    /// `Encoding` is set aside, whatever set the entry aside.
    #[test]
    fn an_ros_set_aside_still_makes_a_cidfonts_top_dict() {
        let count = entry(&[8720], Operator::CidCount);
        let encoding = entry(&[0], Operator::Encoding);
        let reserved = [int(391), vec![22], int(392), int(0), op(Operator::Ros)].concat();
        let cases = [
            (
                entry(&[391, 392], Operator::Ros),
                Fault::Operands(Operator::Ros),
            ),
            (
                [real("391.5"), int(392), int(0), op(Operator::Ros)].concat(),
                Fault::Operands(Operator::Ros),
            ),
            (reserved.clone(), Fault::Reserved(22)),
        ];
        for (ros, fault) in cases {
            let bytes = [ros.clone(), count.clone(), encoding.clone()].concat();
            let (dict, faults) = read(&bytes, Kind::Top);
            let fault_at = match fault {
                Fault::Reserved(_) => top(int(391).len()),
                _ => top(0),
            };
            let encoding_at = top(ros.len() + count.len());
            assert_eq!(
                faults,
                [(fault_at, fault), (encoding_at, Fault::CidFontEncoding)]
            );
            assert_eq!(dict.get(Operator::Ros), None);
            assert_eq!(dict.written(Operator::Ros), Some(top(0)));
            assert_eq!(dict.integer(Operator::CidCount), Some(8720));
            assert_eq!(dict.get(Operator::Encoding), None);
            assert_eq!(dict.written(Operator::Encoding), Some(encoding_at));
        }
        // Without `ROS` written, Table 10's are set aside, and written all
        // the same.
        let (dict, faults) = read(&count, Kind::Top);
        assert_eq!(faults, [(top(0), Fault::Misplaced(Operator::CidCount))]);
        assert_eq!(dict.written(Operator::Ros), None);
        assert_eq!(dict.written(Operator::CidCount), Some(top(0)));
    }

    /// A Font DICT takes Table 9's and Table 10's operators, its own
    /// `FontName` and `Private` among them, with no `ROS`; a Private DICT's
    /// is misplaced in it; and no operator there need be its first.
    #[test]
    fn a_font_dict_takes_the_top_dicts_operators_and_table_10s() {
        let font_name = entry(&[391], Operator::FontName);
        let before = [
            font_name.clone(),
            entry(&[1, 0, 0, 1, 0, 0], Operator::FontMatrix),
            entry(&[8720], Operator::CidCount),
        ]
        .concat();
        let bytes = [
            before.clone(),
            entry(&[40], Operator::StdHw),
            entry(&[0, 0], Operator::Private),
            entry(&[391, 392, 0], Operator::Ros),
        ]
        .concat();
        let (dict, faults) = read(&bytes, Kind::Font);
        let place = |offset| Place::new(Structure::FontDictIndex, AT + offset);
        let std_hw = before.len();
        assert_eq!(faults, [(place(std_hw), Fault::Misplaced(Operator::StdHw))]);
        assert_eq!(dict.sid(Operator::FontName), Some(Sid::new(391)));
        assert_eq!(dict.get(Operator::FontMatrix).map(<[Number]>::len), Some(6));
        assert_eq!(dict.integer(Operator::CidCount), Some(8720));
        assert_eq!(dict.get(Operator::Private), Some(&integers(&[0, 0])[..]));
        assert!(dict.get(Operator::Ros).is_some(), "kept, and not first");
        assert_eq!(dict.get(Operator::StdHw), None);
        // In a Top DICT without `ROS`, Table 10's are set aside.
        let (_, faults) = read(&font_name, Kind::Top);
        assert_eq!(faults, [(top(0), Fault::Misplaced(Operator::FontName))]);
    }

    /// `SyntheticBase` not first is kept with a fault, as `ROS` is.
    #[test]
    fn synthetic_base_not_first_is_kept() {
        let version = entry(&[391], Operator::Version);
        let bytes = [version.clone(), entry(&[0], Operator::SyntheticBase)].concat();
        let (dict, faults) = read(&bytes, Kind::Top);
        assert_eq!(
            faults,
            [(top(version.len()), Fault::NotFirst(Operator::SyntheticBase))]
        );
        assert_eq!(dict.integer(Operator::SyntheticBase), Some(0));
        let (_, faults) = read(&entry(&[0], Operator::SyntheticBase), Kind::Top);
        assert_eq!(faults, []);
    }

    /// `OtherBlues` before `BlueValues`, and `FamilyOtherBlues` before
    /// `FamilyBlues`: both kept, with a fault at the first.
    #[test]
    fn the_other_blues_before_the_blues_are_kept_with_a_fault() {
        let other = entry(&[-250, -240], Operator::OtherBlues);
        let family_other = entry(&[-250, -240], Operator::FamilyOtherBlues);
        let blues = entry(&[-15, 0, 500, 515], Operator::BlueValues);
        let family = entry(&[-15, 0, 500, 515], Operator::FamilyBlues);
        let bytes = [
            other.clone(),
            blues.clone(),
            family_other.clone(),
            family.clone(),
        ]
        .concat();
        let (dict, faults) = read(&bytes, Kind::Private);
        let second = other.len() + blues.len();
        assert_eq!(
            faults,
            [
                (private(0), Fault::Order(Operator::OtherBlues)),
                (private(second), Fault::Order(Operator::FamilyOtherBlues)),
            ]
        );
        assert_eq!(dict.iter().count(), 4);
        let (_, faults) = read(
            &[blues, other, family, family_other].concat(),
            Kind::Private,
        );
        assert_eq!(faults, []);
    }

    /// A kept SID past 64,999 or naming no string is kept with its faults;
    /// one in an entry set aside draws none.
    #[test]
    fn a_kept_sids_faults_are_given_at_it() {
        let dict_bytes = entry(&[393], Operator::Notice);
        let (dict, faults) = read(&dict_bytes, Kind::Top);
        assert_eq!(
            (faults, dict.sid(Operator::Notice)),
            (vec![], Some(Sid::new(393)))
        );
        let dict_bytes = entry(&[394], Operator::Notice);
        let (dict, faults) = read(&dict_bytes, Kind::Top);
        assert_eq!(faults, [(top(0), Fault::NoString(Sid::new(394)))]);
        assert_eq!(dict.sid(Operator::Notice), Some(Sid::new(394)));
        let (_, faults) = read(&entry(&[390], Operator::Notice), Kind::Top);
        assert_eq!(faults, [], "a standard string");
        // 64,999, the last SID of a string (Table 2), names none here, and
        // isn't past the last.
        let (_, faults) = read(&entry(&[64_999], Operator::Notice), Kind::Top);
        assert_eq!(faults, [(top(0), Fault::NoString(Sid::MAX))]);
        let dict_bytes = entry(&[65_535], Operator::Notice);
        let (dict, faults) = read(&dict_bytes, Kind::Top);
        let sid = Sid::new(65_535);
        assert_eq!(
            faults,
            [
                (top(0), Fault::SidPastMax(sid)),
                (top(0), Fault::NoString(sid))
            ]
        );
        assert_eq!(dict.sid(Operator::Notice), Some(sid));
        // ROS's two SIDs each at its own operand; its supplement no SID,
        // past a SID's range or in it.
        let second = int(400).len();
        for supplement in [70_000, 402] {
            let bytes = entry(&[400, 401, supplement], Operator::Ros);
            let (_, faults) = read(&bytes, Kind::Top);
            assert_eq!(
                faults,
                [
                    (top(0), Fault::NoString(Sid::new(400))),
                    (top(second), Fault::NoString(Sid::new(401))),
                ],
                "supplement {supplement}"
            );
        }
        let (_, faults) = read(
            &[int(400), vec![22], op(Operator::Notice)].concat(),
            Kind::Top,
        );
        assert_eq!(faults, [(top(int(400).len()), Fault::Reserved(22))]);
    }

    /// The read charges a unit of work a byte, then a unit an operand kept
    /// and its memory, and holds that memory: so it reads at those limits
    /// exactly, and one short of either refuses.
    #[test]
    fn the_read_charges_its_bytes_then_its_kept_operands_and_their_memory() {
        let bytes = [
            entry(&[-15, 0, 500, 515], Operator::BlueValues),
            entry(&[40], Operator::StdHw),
            entry(&[41], Operator::StdHw),
            [int(1), vec![22], op(Operator::StdVw)].concat(),
        ]
        .concat();
        let kept = 5;
        let work = bytes.len() as u64 + kept;
        let working = kept as usize * size_of::<Number>();
        let read = |limits: Limits| {
            let mut budget = Budget::new(limits);
            let place = Place::new(Structure::PrivateDict, AT);
            let context = Context {
                caps: Caps::DEFAULT,
                strings: STRINGS,
                reading: Reading::Strict,
            };
            let dict = Dict::read(&bytes, place, Kind::Private, context, &mut budget, &mut ());
            dict.map(|dict| (dict.held(), budget.work_used(), budget.working_used()))
        };
        let exact = Limits::DEFAULT.with_work(work).with_working(working);
        assert_eq!(read(exact), Ok((working, work, working)));
        let short = exact.with_work(work - 1);
        assert!(matches!(read(short), Err(Error::Exhausted(_))));
        let short = exact.with_working(working - 1);
        assert!(matches!(read(short), Err(Error::Exhausted(_))));
        // The bytes are charged before they're read.
        let short = exact.with_work(bytes.len() as u64 - 1);
        assert!(matches!(read(short), Err(Error::Exhausted(_))));
    }

    /// It reads the same and does the same work whatever the sink.
    #[test]
    fn a_sink_changes_nothing_but_what_it_keeps() {
        let bytes = [
            entry(&[394], Operator::Notice),
            entry(&[40], Operator::StdHw),
            [int(1), vec![22], op(Operator::Weight)].concat(),
        ]
        .concat();
        let place = Place::new(Structure::TopDictIndex, AT);
        let context = Context {
            caps: Caps::DEFAULT,
            strings: STRINGS,
            reading: Reading::Strict,
        };
        let mut none = Budget::default();
        let a = Dict::read(&bytes, place, Kind::Top, context, &mut none, &mut ()).unwrap();
        let mut kept = Budget::default();
        let mut faults = Vec::new();
        let b = Dict::read(&bytes, place, Kind::Top, context, &mut kept, &mut faults).unwrap();
        assert_eq!(faults.len(), 3);
        assert_eq!(none.work_used(), kept.work_used());
        assert_eq!(a.iter().collect::<Vec<_>>(), b.iter().collect::<Vec<_>>());
    }

    /// Its `Debug` says where it is, its length and its operators: never an
    /// operand or a byte.
    #[test]
    fn debug_gives_its_place_length_and_operators() {
        let bytes = [
            entry(&[12_345], Operator::StdHw),
            entry(&[6_789], Operator::StdVw),
        ]
        .concat();
        let (dict, _) = read(&bytes, Kind::Private);
        assert_eq!(
            format!("{dict:?}"),
            "Dict { structure: PrivateDict, offset: 1000, len: 8, operators: [StdHw, StdVw] }"
        );
        let text = format!("{dict:#?}");
        assert!(!text.contains("12345") && !text.contains("6789"), "{text}");
    }

    /// Reads `bytes` as a DICT of `kind` at [`AT`] as PDFium reads one: the
    /// refusal, where its reading refuses it.
    fn pdfium(bytes: &[u8], kind: Kind) -> Option<Error> {
        let context = Context {
            caps: Caps::DEFAULT,
            strings: STRINGS,
            reading: Reading::Pdfium,
        };
        let place = match kind {
            Kind::Top => top(0),
            Kind::Font => Place::new(Structure::FontDictIndex, AT),
            Kind::Private => private(0),
        };
        let mut budget = Budget::default();
        Dict::read(bytes, place, kind, context, &mut budget, &mut ()).err()
    }

    /// An operator's bytes, by its code.
    fn operator(code: u16) -> Vec<u8> {
        match code.to_be_bytes() {
            [0, byte] => vec![byte],
            bytes => bytes.to_vec(),
        }
    }

    /// The fewest operands PDFium read each operator with in a font it
    /// loaded a program of, as of chromium/8152: every one-byte operator and
    /// every escaped one to 12 38, after 0 to 7 numbers, first in a Top
    /// DICT, a Font DICT and a Private DICT. An entry of fewer is refused by
    /// [`Reading::Pdfium`], at the entry, saying its operator and both
    /// counts; and by none other, nor by the strict reading whatever it has.
    #[test]
    fn an_entry_short_of_the_operands_pdfium_reads_it_with_is_refused_by_its_reading() {
        // The operators it read with one operand at the least, typed again:
        // the probes `program-cff-takes-*` hold each count to PDFium's answer.
        let top_one = [
            0, 1, 2, 3, 4, 13, 15, 16, 17, 0x0c00, 0x0c01, 0x0c02, 0x0c03, 0x0c04, 0x0c05, 0x0c06,
            0x0c08, 0x0c14, 0x0c15, 0x0c1f, 0x0c20, 0x0c21, 0x0c22, 0x0c23, 0x0c24, 0x0c25, 0x0c26,
        ];
        let private_one = [
            10, 11, 20, 21, 0x0c09, 0x0c0a, 0x0c0b, 0x0c0e, 0x0c0f, 0x0c10, 0x0c11, 0x0c12, 0x0c13,
        ];
        let takes = |kind: Kind, code: u16| match (kind, code) {
            (Kind::Top | Kind::Font, 5) => 4,
            (Kind::Top | Kind::Font, 0x0c07) => 6,
            (Kind::Top | Kind::Font, 18) => 2,
            (Kind::Top | Kind::Font, 0x0c1e) => 3,
            (Kind::Top | Kind::Font, code) => usize::from(top_one.contains(&code)),
            (Kind::Private, code) => usize::from(private_one.contains(&code)),
        };
        let structure = |kind: Kind| match kind {
            Kind::Top => Structure::TopDictIndex,
            Kind::Font => Structure::FontDictIndex,
            Kind::Private => Structure::PrivateDict,
        };
        let codes = (0..=21).filter(|&code| code != 12).chain(0x0c00..=0x0c26);
        for code in codes {
            for kind in [Kind::Top, Kind::Font, Kind::Private] {
                for operands in 0..=7_usize {
                    // After an entry of its own, so the place is the entry's.
                    let before = [int(7), int(7), int(7), int(7), operator(14)].concat();
                    let numbers = vec![int(1); operands].concat();
                    let bytes = [before.clone(), numbers, operator(code)].concat();
                    let expected = (operands < takes(kind, code)).then(|| Error::Operands {
                        place: Place::new(structure(kind), AT + before.len()),
                        operator: code,
                        operands,
                        takes: takes(kind, code),
                    });
                    assert_eq!(pdfium(&bytes, kind), expected, "{code:#06x} {kind:?}");
                    let _ = read(&bytes, kind);
                }
            }
        }
    }

    /// What PDFium counts as an operand before an operator, as of
    /// chromium/8152: each number, a real whose nibbles write none, and the
    /// reserved byte 27; counted from the last operator, whichever it is,
    /// or the last other reserved byte.
    #[test]
    fn pdfiums_reading_counts_the_operands_since_the_last_operator_or_reserved_byte() {
        let version = operator(0);
        let refused = |bytes: &[u8]| pdfium(bytes, Kind::Top).is_some();
        let read = |parts: &[&[u8]]| !refused(&parts.concat());
        let one = int(1);
        assert!(read(&[&one, &version]));
        assert!(!read(&[&version]));
        // A real of no number, and byte 27, each an operand.
        assert!(read(&[&[30, 0xdd, 0xff], &version]));
        assert!(read(&[&[27], &version]));
        let three = [int(0), int(1), int(2)].concat();
        assert!(read(&[&[27], &three, &operator(5)]));
        assert!(!read(&[&three, &operator(5)]));
        // Another reserved byte, an operator no table gives, and a Private
        // DICT's, each empty the count; before the operand they don't.
        for between in [&[22][..], &[26], &[31], &[255], &[12, 50], &[21]] {
            assert!(!read(&[&one, between, &version]), "{between:?}");
            assert!(read(&[between, &one, &version]), "{between:?}");
        }
        // More operands than an operator takes are read.
        assert!(read(&[&vec![int(1); 49].concat(), &version]));
        // The first short entry is the one told, each count its own.
        let two = [&one[..], &operator(0x0c07), &version].concat();
        let Some(Error::Operands {
            place,
            operator,
            operands,
            takes,
        }) = pdfium(&two, Kind::Top)
        else {
            panic!("read");
        };
        assert_eq!((place, operator, operands, takes), (top(0), 0x0c07, 1, 6));
    }

    /// A DICT whose last byte is an escape, an operator's first of two, is
    /// refused by [`Reading::Pdfium`] at the byte, as PDFium loads no
    /// program of it, as of chromium/8152; a number the DICT's end cuts
    /// isn't, nor a byte 12 that ends a number or an operator.
    #[test]
    fn a_dict_that_ends_in_an_escape_is_refused_by_pdfiums_reading() {
        let one = entry(&[1], Operator::Version);
        for kind in [Kind::Top, Kind::Font, Kind::Private] {
            let cut = [&one[..], &[12]].concat();
            let Some(Error::Malformed { place, why }) = pdfium(&cut, kind) else {
                panic!("{kind:?} read");
            };
            assert_eq!((place.offset, why), (AT + one.len(), Malformed::Escape));
            let (_, faults) = read(&cut, kind);
            assert!(
                faults
                    .iter()
                    .any(|&(_, fault)| fault == Fault::DictTruncated)
            );
            // After operands too.
            let cut = [&one[..], &int(1), &[12]].concat();
            assert!(matches!(pdfium(&cut, kind), Some(Error::Malformed { .. })));
            for read in [
                &[28][..],
                &[28, 12],
                &[29, 0, 0, 12],
                &[247],
                &[30, 0x12],
                &[28, 0, 12],
            ] {
                let bytes = [&one[..], read].concat();
                assert_eq!(pdfium(&bytes, kind), None, "{read:?}");
            }
        }
        // A whole operator of two bytes, the second 12 (`StemSnapH`).
        assert_eq!(pdfium(&[12, 12], Kind::Private), None);
        // The short entry before it is the one told.
        let short = [&operator(0)[..], &[12]].concat();
        assert!(matches!(
            pdfium(&short, Kind::Top),
            Some(Error::Operands { .. })
        ));
    }
}
