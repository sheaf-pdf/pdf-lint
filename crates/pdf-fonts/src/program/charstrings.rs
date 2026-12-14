//! A CFF program's charstrings, as its glyphs are drawn: cff-font's handle on them
//! ([`cff_font::Outlines`]), which draws a glyph's Type 2 charstring (Adobe's Technical
//! Note #5177) as PDFium draws it as of chromium/8152 ([`cff_font::Reading::Pdfium`]),
//! and the numbers of its DICTs that place what's drawn (Technical Note #5176, §§9, 15,
//! 18): the Top DICT's `FontMatrix` and `FontBBox`, each Font DICT's `FontMatrix`, and
//! each Private DICT's `defaultWidthX` and `nominalWidthX`. Both are read once, as the
//! program's keys are ([`Keys`](super::keys::Keys)), within the budget the program is
//! opened within, and kept for the face's life; no DICT is read again for a glyph.
//!
//! The numbers are read-fonts' reading of each DICT's bytes, in the 16.16 PDFium's
//! FreeType holds them in, by these rules:
//!
//! - **The Top DICT:** an entry that doesn't read is passed over; the last
//!   `FontMatrix` is kept, normalized, as PDFium keeps the last of two
//!   (`program-cff-draw-matrix-twice`), its first six numbers where it has more
//!   (`-matrix-seven`), and the last `FontBBox`, all 0 where there's none.
//! - **A CIDFont's Font DICT:** one with an entry that doesn't read, or with no
//!   `Private`, draws none of its glyphs, whose boxes are unknown; its `FontMatrix` is
//!   kept as written.
//! - **A Private DICT:** an entry that doesn't read is passed over; `defaultWidthX` and
//!   `nominalWidthX` are cut down to whole numbers, as PDFium has them
//!   (`program-cff-draw-widths-real`, `-widths-negative`), a `defaultWidthX` that isn't
//!   written none, so a glyph whose charstring gives no width has no advance from the
//!   program, and a `nominalWidthX` that isn't 0.
//! - **A glyph's Font DICT** is its FDSelect's; a name-keyed font's glyphs take its one
//!   Private DICT and no Font DICT's matrix. A font with an FDArray and no `ROS` is
//!   name-keyed, drawn by its Top DICT's Private DICT, as PDFium draws it
//!   (`program-cff-draw-fdarray-only`).
//!
//! A glyph is drawn through an adapter ([`Told`]) from cff-font's path to read-fonts'
//! `CommandSink`, so the sinks that place a point as PDFium places it are one code for
//! CFF and Type 1.

use std::mem::size_of;

use cff_font::charstring::Width;
use cff_font::{Error, Font, Outlines, Path, Point};
use skrifa::raw::ps::cff::dict::{self, Entry};
use skrifa::raw::ps::charstring::CommandSink;
use skrifa::raw::ps::{FontMatrix, ScaledFontMatrix};
use skrifa::raw::types::Fixed;

use super::{PsRun, mul_div};
use crate::cff::{draw_cost, draw_limits};

/// A CFF program's charstrings and the numbers that place them, read once as the
/// program is opened ([`Charstrings::of`]) and held for the face's life.
#[derive(Debug)]
pub(crate) struct Charstrings {
    /// cff-font's handle: where the charstrings and subroutines are, each glyph's Font
    /// DICT, and an accented character's components' glyphs.
    outlines: Outlines,
    /// The Top DICT's `FontMatrix`, normalized; none where it has none.
    top: Option<ScaledFontMatrix>,
    /// The Top DICT's `FontBBox`, all 0 where it has none.
    bbox: [Fixed; 4],
    /// Each Font DICT's numbers, by Font DICT: one, a name-keyed font's.
    numbers: Box<[Numbers]>,
}

/// What a glyph's drawing takes of its Font DICT and Private DICT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Numbers {
    /// Whether its Font DICT reads: every entry of it, and a `Private` among them.
    /// Always, for a name-keyed font, which has none.
    reads: bool,
    /// The Font DICT's `FontMatrix`, as written; none where it has none.
    matrix: Option<ScaledFontMatrix>,
    /// The Private DICT's `defaultWidthX`, cut down to a whole number; none where it
    /// isn't written.
    default_width: Option<Fixed>,
    /// The Private DICT's `nominalWidthX`, cut down to a whole number.
    nominal_width: Fixed,
}

/// The bytes an entry of a program's numbers is charged, a Font DICT's, for the tests.
#[cfg(test)]
pub(crate) const NUMBERS_BYTES: usize = size_of::<Numbers>();

impl Charstrings {
    /// `font`'s charstrings, as a drawing takes them, read within `within`.
    ///
    /// It charges `within`'s work what cff-font's handle takes
    /// ([`Font::outlines`]) and what each DICT read for its numbers costs to read
    /// ([`reading`]), before it's read: a unit a byte, and its bytes over again for
    /// each `FontMatrix` operator it could hold past one, as read-fonts goes through
    /// them. The Top DICT is charged that twice and its bytes once more, for the three
    /// times it's gone through at the most, each Font DICT once, and each Private DICT
    /// once, however many Font DICTs name it. It charges its working memory what the
    /// handle holds and an entry a Font DICT, before either is made, which `within`
    /// holds until it's given back ([`Charstrings::held`]). Where a charge is refused,
    /// nothing is held and no DICT past it is read.
    pub(super) fn of(font: &Font<'_>, within: &mut cff_font::Budget) -> Result<Charstrings, Error> {
        let outlines = font.outlines(within)?;
        let read = top_dict(font, within).and_then(|top| Ok((top, font_dicts(font, within)?)));
        match read {
            Ok(((top, bbox), numbers)) => Ok(Charstrings {
                outlines,
                top,
                bbox,
                numbers,
            }),
            Err(error) => {
                outlines.release(within);
                Err(error)
            }
        }
    }

    /// The memory it holds, as [`Charstrings::of`] charged it.
    pub(super) fn held(&self) -> usize {
        (self.outlines.held()).saturating_add(self.numbers.len() * size_of::<Numbers>())
    }

    /// How many glyphs the program has.
    pub(crate) fn glyphs(&self) -> u32 {
        u32::try_from(self.outlines.glyph_count()).unwrap_or(u32::MAX)
    }

    /// The Top DICT's `FontBBox`: left, bottom, right and top.
    pub(crate) fn bbox(&self) -> [Fixed; 4] {
        self.bbox
    }

    /// The units an em the Top DICT's `FontMatrix` gives; none where it has none.
    pub(crate) fn units(&self) -> Option<i32> {
        self.top.map(|top| top.scale)
    }

    /// The glyph an accented character's component of Standard Encoding code `code`
    /// is, as PDFium finds it ([`Outlines::component`]).
    #[cfg(any(test, fuzzing))]
    pub(super) fn component(&self, code: u8) -> Option<u16> {
        self.outlines.component(code)
    }

    /// Glyph `gid` of the program `cff` drawn to the sink `make_sink` makes of the
    /// glyph's matrix and scale, within `fuel` units of cff-font's work: a unit a byte
    /// of charstring run, a call, the glyph and a fault ([`draw_limits`]), all of the
    /// fuel where it runs out. `upem` is the program's units an em where its Top DICT
    /// has no matrix. The sink is told at most `most` path commands, past which the
    /// drawing is over its budget, whatever its fuel.
    ///
    /// The matrix is the Top DICT's; a CIDFont's glyph's is its Font DICT's with it,
    /// and a scale where the two differ in their units, as PDFium's FreeType places a
    /// CIDFont's glyph.
    pub(super) fn run<S: CommandSink>(
        &self,
        cff: &[u8],
        gid: u32,
        upem: u16,
        fuel: usize,
        most: usize,
        make_sink: impl FnOnce(Option<FontMatrix>, Option<i64>) -> S,
    ) -> PsRun<S> {
        let Ok(gid) = u16::try_from(gid) else {
            return PsRun::Missing;
        };
        let Some(fd) = self.outlines.fd_index(gid) else {
            return PsRun::Missing;
        };
        let Some(numbers) = (self.numbers.get(usize::from(fd))).filter(|numbers| numbers.reads)
        else {
            return PsRun::Malformed;
        };
        let top = self.top;
        let top_units = top.map_or(i32::from(upem), |m| m.scale);
        let (matrix, scale) = match (self.outlines.is_cid(), numbers.matrix) {
            (true, Some(sub)) => {
                let sub = match top {
                    Some(top) => top.combine(&sub),
                    None => sub.normalize(),
                };
                let scale = (sub.scale != top_units)
                    .then(|| mul_div(0x10000, i64::from(top_units), i64::from(sub.scale)));
                (Some(sub.matrix), scale)
            }
            _ => (top.map(|m| m.matrix), None),
        };
        let matrix = matrix.filter(|&m| m != FontMatrix::IDENTITY);
        let mut sink = make_sink(matrix, scale);
        let mut within = cff_font::Budget::new(draw_limits(fuel));
        let mut told = Told {
            sink: &mut sink,
            left: most,
            over: false,
        };
        let drawn = self.outlines.draw(cff, gid, &mut told, &mut within, ());
        let (over, spent) = (told.over, draw_cost(&within));
        match drawn {
            Ok(_) if over => PsRun::OverBudget { spent },
            Ok(glyph) => {
                let raw_width = match glyph.width() {
                    Width::Stated { delta, .. } => {
                        Some(Fixed::from_bits(delta.to_bits()) + numbers.nominal_width)
                    }
                    Width::Default(_) => numbers.default_width,
                };
                PsRun::Ok {
                    sink,
                    raw_width,
                    spent,
                }
            }
            Err(Error::Exhausted(_)) => PsRun::OverBudget { spent: fuel },
            // What PDFium draws nothing of: its glyph doesn't load.
            Err(Error::Undrawn { .. }) => PsRun::Missing,
            Err(_) => PsRun::Malformed,
        }
    }
}

/// `font`'s Top DICT's matrix, normalized, and its box, read within `within`
/// ([`Charstrings::of`]).
fn top_dict(
    font: &Font<'_>,
    within: &mut cff_font::Budget,
) -> Result<(Option<ScaledFontMatrix>, [Fixed; 4]), Error> {
    let top_dict = font.top_dict().bytes();
    // Its entries read, where its last matrix is found, and that matrix read, from
    // bytes of it that hold no more of the operator than all of it does.
    let found = top_dict.len() as u64;
    within.charge_work(reading(top_dict).saturating_mul(2).saturating_add(found))?;
    let (mut top, mut bbox) = (None, [Fixed::ZERO; 4]);
    for entry in dict::entries(top_dict, None).filter_map(Result::ok) {
        match entry {
            Entry::FontMatrix(matrix) => top = Some(matrix),
            Entry::FontBbox(sides) => bbox = sides,
            _ => {}
        }
    }
    // read-fonts reads each `FontMatrix` after the first from the first's bytes, so
    // the last is read from where it's written, the first entry of the bytes from
    // there on.
    if let Some(at) = last_entry(top_dict, FONT_MATRIX) {
        let from = dict::entries(top_dict.get(at..).unwrap_or_default(), None);
        top = from.filter_map(Result::ok).find_map(|entry| match entry {
            Entry::FontMatrix(matrix) => Some(matrix),
            _ => None,
        });
    }
    Ok((top.map(|matrix| matrix.normalize()), bbox))
}

/// Each of `font`'s Font DICTs' numbers, one's for a name-keyed font, read within
/// `within` ([`Charstrings::of`]).
fn font_dicts(font: &Font<'_>, within: &mut cff_font::Budget) -> Result<Box<[Numbers]>, Error> {
    let count = font.fd_count();
    // Where each Private DICT is, and how long: what tells one from another.
    let place = |fd: usize| {
        let private = font.private(fd).map(cff_font::Private::dict);
        private.map(|dict| (dict.offset(), dict.bytes().len()))
    };
    let mut work = 0u64;
    for fd in 0..count {
        let dict = font.font_dict(fd).map_or(0, |dict| reading(dict.bytes()));
        let private = match (0..fd).any(|earlier| place(earlier) == place(fd)) {
            true => 0,
            false => (font.private(fd)).map_or(0, |private| reading(private.dict().bytes())),
        };
        work = work.saturating_add(dict).saturating_add(private);
    }
    within.charge_work(work)?;
    // 256 Font DICTs at the most: no overflow.
    let held = count * size_of::<Numbers>();
    within.charge_working(held)?;
    let mut numbers: Vec<Numbers> = Vec::with_capacity(count);
    for fd in 0..count {
        let (reads, matrix) = match font.font_dict(fd) {
            Some(dict) => font_dict(dict.bytes()),
            None => (true, None),
        };
        let earlier = (0..fd).find(|&earlier| place(earlier) == place(fd));
        let (default_width, nominal_width) = match earlier.and_then(|fd| numbers.get(fd)) {
            Some(read) => (read.default_width, read.nominal_width),
            None => widths(font.private(fd).map_or(&[], |p| p.dict().bytes())),
        };
        numbers.push(Numbers {
            reads,
            matrix,
            default_width,
            nominal_width,
        });
    }
    Ok(numbers.into_boxed_slice())
}

/// `FontMatrix`'s operator, the byte after the escape, 12 (Technical Note #5176,
/// Table 9).
const FONT_MATRIX: u8 = 7;

/// The work read-fonts' reading of a DICT of `bytes` is charged
/// ([`dict::entries`], read to its end): a unit a byte, and its bytes over again for
/// each `FontMatrix` operator it could hold past one.
///
/// read-fonts 0.47 reads a `FontMatrix`'s numbers anew from where the last entry of
/// another operator ended, not from where its own begin, so each of a run of the
/// operator reads again whatever number stands there, however long: a DICT of one
/// real number of half its bytes and the operator over and over costs its length
/// squared, where every other entry costs its own bytes. So the operators are counted
/// and each is charged the DICT's bytes, the most its reading goes through. They're
/// counted as the pairs of bytes `12 7` wherever one stands, an operand's bytes among
/// them, which is no fewer than read-fonts finds however it tells a number's end; a
/// DICT of at most one such pair, as a font tool writes one, is charged its bytes
/// once, and what it costs is at most twice what it's charged.
fn reading(bytes: &[u8]) -> u64 {
    let matrices = (bytes.windows(2))
        .filter(|pair| *pair == [12, FONT_MATRIX])
        .count();
    (bytes.len() as u64).saturating_mul(matrices.max(1) as u64)
}

/// Where the last entry of the operator `12 operator` starts in a DICT of `bytes`:
/// its first operand's byte, or its own where it has none. A DICT is operands and
/// operators (Technical Note #5176, §4, Table 3): an operand is of one byte (32 to
/// 246), two (247 to 254), three (28), five (29), or a real number (30) to the byte
/// whose nibble ends it; an operator is a byte of 0 to 21, with a second after 12.
/// None where the DICT has no such entry, or a byte of it is none of those or is cut
/// short, where its entries aren't told apart.
fn last_entry(bytes: &[u8], operator: u8) -> Option<usize> {
    let (mut at, mut entry, mut last) = (0, 0, None);
    while let Some(&byte) = bytes.get(at) {
        at += match byte {
            12 => {
                if *bytes.get(at + 1)? == operator {
                    last = Some(entry);
                }
                entry = at + 2;
                2
            }
            0..=21 => {
                entry = at + 1;
                1
            }
            28 => 3,
            29 => 5,
            30 => {
                let ends = |byte: &u8| byte & 0xF == 0xF || byte >> 4 == 0xF;
                2 + bytes.get(at + 1..)?.iter().position(ends)?
            }
            32..=246 => 1,
            247..=254 => 2,
            _ => return None,
        };
    }
    // An operand cut short by the DICT's end is past it.
    (at == bytes.len()).then_some(last).flatten()
}

/// Whether a Font DICT of these bytes reads, every entry of it and a `Private` among
/// them, and its `FontMatrix` as written.
fn font_dict(bytes: &[u8]) -> (bool, Option<ScaledFontMatrix>) {
    let (mut matrix, mut private) = (None, false);
    for entry in dict::entries(bytes, None) {
        match entry {
            Ok(Entry::FontMatrix(written)) => matrix = Some(written),
            Ok(Entry::PrivateDictRange(_)) => private = true,
            Ok(_) => {}
            Err(_) => return (false, None),
        }
    }
    (private, matrix)
}

/// A Private DICT of these bytes' `defaultWidthX`, where it's written, and its
/// `nominalWidthX`, each cut down to a whole number; an entry that doesn't read passed
/// over.
fn widths(bytes: &[u8]) -> (Option<Fixed>, Fixed) {
    let (mut default_width, mut nominal_width) = (None, Fixed::ZERO);
    for entry in dict::entries(bytes, None).filter_map(Result::ok) {
        match entry {
            Entry::DefaultWidthX(width) => default_width = Some(width.floor()),
            Entry::NominalWidthX(width) => nominal_width = width.floor(),
            _ => {}
        }
    }
    (default_width, nominal_width)
}

/// cff-font's path told to a read-fonts sink: each subpath's move, its lines and
/// curves, and its close, as the charstring gives them, a point's 16.16 bits as they
/// are. So a sink holds a move until something is drawn from it, and leaves out a line
/// that goes nowhere, by its own rules, as it does for a Type 1 charstring.
///
/// A mask isn't told: PDFium leaves a line that goes nowhere out though a `hintmask`
/// came before it, as of chromium/8152 (`program-cff-draw-path`), where a sink told of
/// the mask would draw its point.
///
/// At most `left` commands are told; past them none is, and the drawing is over
/// ([`Told::over`]), so what a sink keeps of one glyph is bounded whatever its fuel.
struct Told<'s, S> {
    sink: &'s mut S,
    /// The commands the sink may yet be told.
    left: usize,
    /// Whether a command came with none left.
    over: bool,
}

impl<S> Told<'_, S> {
    /// Whether the sink may be told one more command, which is counted.
    fn tells(&mut self) -> bool {
        match self.left.checked_sub(1) {
            Some(left) => self.left = left,
            None => self.over = true,
        }
        !self.over
    }
}

/// A cff-font coordinate as read-fonts': the same 16.16 bits.
fn fixed(point: Point) -> (Fixed, Fixed) {
    (
        Fixed::from_bits(point.x.to_bits()),
        Fixed::from_bits(point.y.to_bits()),
    )
}

impl<S: CommandSink> Path for Told<'_, S> {
    fn move_to(&mut self, to: Point) {
        if self.tells() {
            let (x, y) = fixed(to);
            self.sink.move_to(x, y);
        }
    }

    fn line_to(&mut self, to: Point) {
        if self.tells() {
            let (x, y) = fixed(to);
            self.sink.line_to(x, y);
        }
    }

    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        if self.tells() {
            let ((cx0, cy0), (cx1, cy1), (x, y)) = (fixed(c1), fixed(c2), fixed(to));
            self.sink.curve_to(cx0, cy0, cx1, cy1, x, y);
        }
    }

    fn close(&mut self) {
        if self.tells() {
            self.sink.close();
        }
    }
}

#[cfg(test)]
mod tests;
