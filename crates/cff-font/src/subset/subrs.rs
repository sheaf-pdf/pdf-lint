//! A subset's subroutines (Technical Note #5176, §16; #5177, §4.7): each
//! Subr INDEX pruned to the subroutines the closure keeps and renumbered,
//! and each kept program rewritten, its calls' numbers for the new
//! numbering, never inlined.
//!
//! **The numbering, §16's own.** A call's number is its subroutine's place
//! in its INDEX less the bias, which the INDEX's count gives, and a number
//! takes 1, 2 or 3 bytes by its size (Tables 24-26). So the kept
//! subroutines are ordered most called first, by their static call counts
//! (the calls of them the kept programs make), and take the places whose
//! numbers are cheapest under the bias of their count, in §16's "ordered
//! index": a number's size, then its place. So the call tokens take the
//! fewest bytes the kept counts allow. Subroutines called as often are
//! ordered by their own places in the source's §16 order, under the
//! source's count: so a subset of a subset finds each where its count puts
//! it already, and moves none.
//!
//! **A frozen INDEX.** One call's number can't be of two numberings: a
//! global subroutine whose own program makes local calls for glyphs of two
//! Private DICTs (a shared one, [`Closure::shared_global_subrs`]) calls
//! each with the same token. So where a closure has one, each Private
//! DICT whose Local Subrs a global subroutine called keeps its source's
//! numbering, its count and so its bias, each subroutine at its place; one
//! the subset doesn't keep is a lone `return`.
//!
//! **The rewrite.** Each kept program is copied to its end (bytes after its
//! own `endchar` or `return` no run reads are left out), each call's number
//! token written for the new numbering in its smallest form (§3.2): a
//! number of the 255 form, a whole one as the analyzer holds it, becomes an
//! integer. A rewritten program longer than a charstring may be is refused.

use alloc::vec::Vec;
use core::cmp::Reverse;
use core::mem::size_of;

use super::sites::{Grouped, Recorded};
use crate::charstring::{Closure, SubrRef};
use crate::error::{Error, Refusal};
use crate::fault::{Place, Structure};
use crate::font::{self, Font};
use crate::index::Index;
use crate::limits::{Budget, CHARSTRING_BYTES};
use crate::write::{self, Out, count};

/// A place no subroutine takes: a source subroutine the subset leaves out,
/// or a frozen INDEX's place of one, a lone `return`.
const LEFT: u16 = u16::MAX;

/// `return`'s byte (§4.7): a frozen INDEX's subroutine the subset leaves
/// out, which no kept program calls.
const RETURN: u8 = 11;

/// The bytes a number of a Type 2 charstring of `value` takes at the least
/// (§3.2), as the place of a subroutine, less its bias, is one.
pub(super) const fn size(value: i32) -> u8 {
    match value.unsigned_abs() {
        0..=107 => 1,
        108..=1131 => 2,
        _ => 3,
    }
}

/// The place in a Subr INDEX of bias `bias` of the subroutine `ordered`
/// places from the most called (§16, Tables 24-26: the "reorder index" of
/// an "ordered index"): the places whose numbers take 1 byte first, then 2,
/// then 3, each in their own order. For a count of the bias, every place
/// below the count is one ordered place's.
pub(super) const fn reorder(ordered: usize, bias: u16) -> usize {
    match bias {
        107 => ordered,
        1131 => match ordered {
            0..=214 => ordered + 1024,
            215..=1238 => ordered - 215,
            _ => ordered,
        },
        _ => match ordered {
            0..=214 => ordered + 32_661,
            215..=1238 => ordered - 215 + 31_637,
            1239..=2262 => ordered - 1239 + 32_876,
            2263..=33_899 => ordered - 2263,
            _ => ordered,
        },
    }
}

/// One Subr INDEX of a subset, renumbered, and its programs' lengths once
/// rewritten. Its `Debug` gives its counts.
pub(super) struct Numbering<'a> {
    /// The source's INDEX.
    index: Index<'a>,
    /// The Private DICT whose Local Subrs it is; `None` for the Global
    /// Subrs.
    fd: Option<u8>,
    /// Its bias in the subset.
    bias: u16,
    /// Each source subroutine's place in the subset, or [`LEFT`].
    new: Vec<u16>,
    /// Each of the subset's places' source subroutine, or [`LEFT`] for a
    /// lone `return`.
    old: Vec<u16>,
    /// Each of the subset's places' program's length.
    lengths: Vec<u32>,
    /// Their bytes in all.
    data: u64,
}

impl core::fmt::Debug for Numbering<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Numbering")
            .field("fd", &self.fd)
            .field("source", &self.new.len())
            .field("subset", &self.old.len())
            .field("bias", &self.bias)
            .field("data", &self.data)
            .finish()
    }
}

impl<'a> Numbering<'a> {
    /// `index`'s numbering in a subset that keeps `kept` of its
    /// subroutines, ascending, by their static call counts in `grouped`;
    /// `frozen`, its source's own. Its tables charged first, 2 bytes an
    /// entry of each and 4 a place for its length; a unit of work an entry
    /// of the source's, and n·⌈log2 n⌉ for the order of n subroutines.
    fn new(
        index: Index<'a>,
        fd: Option<u8>,
        kept: &[u16],
        frozen: bool,
        grouped: &Grouped,
        budget: &mut Budget,
    ) -> Result<Numbering<'a>, Error> {
        let source = index.len();
        let places = if frozen { source } else { kept.len() };
        let order = if frozen { 0 } else { kept.len() };
        let bytes = size_of::<u16>() * (source + places + order) + size_of::<u32>() * places;
        budget.charge_working(bytes)?;
        // The order's table is given back once it's placed the subroutines.
        let order_bytes = size_of::<u16>() * order;
        budget.charge_work((source + places) as u64 + super::sort_work(kept.len()))?;
        let mut new = Vec::with_capacity(source);
        new.resize(source, LEFT);
        let mut old = Vec::with_capacity(places);
        old.resize(places, LEFT);
        let bias = font::bias(places);
        if frozen {
            for &i in kept {
                if let (Some(n), Some(o)) =
                    (new.get_mut(usize::from(i)), old.get_mut(usize::from(i)))
                {
                    *n = i;
                    *o = i;
                }
            }
        } else {
            let subr = |index: u16| match fd {
                Some(fd) => SubrRef::Local { fd, index },
                None => SubrRef::Global { index },
            };
            let source_bias = i32::from(font::bias(source));
            let mut order = Vec::with_capacity(kept.len());
            order.extend_from_slice(kept);
            order.sort_unstable_by_key(|&i| {
                let number = i32::from(i) - source_bias;
                (Reverse(grouped.count(subr(i))), size(number), i)
            });
            for (ordered, &i) in order.iter().enumerate() {
                let place = reorder(ordered, bias);
                // A kept count's places are below it, each a Card16's.
                if let (Some(n), Some(o)) = (new.get_mut(usize::from(i)), old.get_mut(place)) {
                    *n = place as u16;
                    *o = i;
                }
            }
        }
        budget.release_working(order_bytes);
        Ok(Numbering {
            index,
            fd,
            bias,
            new,
            old,
            lengths: Vec::new(),
            data: 0,
        })
    }

    /// The subroutine at source place `i`.
    const fn subr(&self, index: u16) -> SubrRef {
        match self.fd {
            Some(fd) => SubrRef::Local { fd, index },
            None => SubrRef::Global { index },
        }
    }

    /// The number a call of source subroutine `i` is written with in the
    /// subset: its place less the bias; `None` for one it leaves out.
    fn number(&self, i: u16) -> Option<i16> {
        let place = *self
            .new
            .get(usize::from(i))
            .filter(|&&place| place != LEFT)?;
        // A place below 65,535 less a bias of 32,768 at the most, of a count
        // the bias holds: within an `i16`.
        i16::try_from(i32::from(place) - i32::from(self.bias)).ok()
    }

    /// How many subroutines the subset's INDEX holds.
    pub(super) fn count(&self) -> usize {
        self.old.len()
    }

    /// Its INDEX's size in the subset.
    pub(super) fn size(&self) -> u64 {
        write::index_size(self.count(), self.data)
    }

    /// The structure its programs are in.
    const fn structure(&self) -> Structure {
        match self.fd {
            Some(_) => Structure::LocalSubrIndex,
            None => Structure::GlobalSubrIndex,
        }
    }
}

/// A piece of a rewritten program: its bytes as they are, or a call's
/// number, written anew.
fn rewrite(
    out: &mut impl Out,
    bytes: &[u8],
    sites: &[Recorded],
    number: impl Fn(SubrRef) -> Option<i16>,
) {
    let mut from = 0;
    for site in sites {
        let at = usize::from(site.at);
        out.put(bytes.get(from..at).unwrap_or_default());
        let Some(callee) = site.callee() else {
            // Its end: no run reads what's after it.
            return;
        };
        let end = at + usize::from(site.len);
        match number(callee) {
            Some(n) => write::charstring_int(out, n),
            // Every call kept is of a subroutine kept: the token as it is,
            // where one weren't.
            None => out.put(bytes.get(at..end).unwrap_or_default()),
        }
        from = end;
    }
    out.put(bytes.get(from..).unwrap_or_default());
}

/// A subset's programs: its Subr INDEXes renumbered, and each kept
/// program's length once rewritten. Its `Debug` gives its counts.
pub(super) struct Renumbered<'a> {
    /// The sites.
    grouped: Grouped,
    /// The Global Subrs.
    global: Numbering<'a>,
    /// Each source Private DICT's Local Subrs, where the subset keeps any.
    locals: Vec<Option<Numbering<'a>>>,
    /// Each kept glyph's program's length, in the subset's order.
    glyphs: Vec<u32>,
    /// Their bytes in all.
    glyph_data: u64,
}

impl core::fmt::Debug for Renumbered<'_> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.debug_struct("Renumbered")
            .field("grouped", &self.grouped)
            .field("global", &self.global)
            .field("locals", &self.locals.iter().flatten().count())
            .field("glyphs", &self.glyphs.len())
            .finish_non_exhaustive()
    }
}

impl<'a> Renumbered<'a> {
    /// `font`'s Subr INDEXes renumbered for the subset that keeps
    /// `glyphs`, `closure`'s, whose runs kept the sites `grouped`; and each
    /// kept program's length, a unit of work a program and a site, each
    /// one refused where it's longer than a charstring may be.
    pub(super) fn new(
        font: &Font<'a>,
        closure: &Closure,
        grouped: Grouped,
        glyphs: &[u16],
        budget: &mut Budget,
    ) -> Result<Renumbered<'a>, Error> {
        let frozen = closure.shared_global_subrs().next().is_some();
        let global = *font.global_subrs().index();
        let global = numbering(
            global,
            None,
            closure.global_subrs(),
            false,
            &grouped,
            budget,
        )?;
        let fds = font.fd_count();
        budget.charge_working(fds * size_of::<Option<Numbering<'a>>>())?;
        let mut locals = Vec::with_capacity(fds);
        for fd in 0..fds {
            let index = font.private(fd).and_then(|private| private.local_subrs());
            let frozen = frozen && grouped.called_into(fd);
            let mut kept = closure.local_subrs(fd).peekable();
            // A Private DICT no glyph kept takes, and one whose Local Subrs
            // the subset keeps none of, has no numbering, and no table.
            let numbered = grouped.programs.locals(fd) > 0 && (frozen || kept.peek().is_some());
            let local = match (index, u8::try_from(fd)) {
                (Some(index), Ok(n)) if numbered => {
                    let numbering =
                        numbering(*index.index(), Some(n), kept, frozen, &grouped, budget)?;
                    Some(numbering).filter(|numbering| numbering.count() > 0)
                }
                _ => None,
            };
            locals.push(local);
        }
        let mut renumbered = Renumbered {
            grouped,
            global,
            locals,
            glyphs: Vec::new(),
            glyph_data: 0,
        };
        renumbered.lengths(font, glyphs, budget)?;
        Ok(renumbered)
    }

    /// The number a call of `callee` is written with in the subset.
    fn number(&self, callee: SubrRef) -> Option<i16> {
        match callee {
            SubrRef::Global { index } => self.global.number(index),
            SubrRef::Local { fd, index } => {
                let local = self.locals.get(usize::from(fd))?.as_ref()?;
                local.number(index)
            }
        }
    }

    /// Writes `bytes`, program `number`'s, rewritten.
    fn write(&self, out: &mut impl Out, bytes: &[u8], number: usize) {
        let sites = self.grouped.of(number);
        rewrite(out, bytes, sites, |callee| self.number(callee));
    }

    /// Program `number`'s length once rewritten, its `bytes`'.
    fn length(&self, bytes: &[u8], number: usize) -> u64 {
        count(|out| self.write(out, bytes, number))
    }

    /// Each kept program's length: the glyphs', then each INDEX's
    /// subroutines', each charged a unit and a unit a site, and refused
    /// where it's longer than a charstring may be.
    fn lengths(
        &mut self,
        font: &Font<'a>,
        glyphs: &[u16],
        budget: &mut Budget,
    ) -> Result<(), Error> {
        let cap = font.caps().charstring_bytes.min(CHARSTRING_BYTES) as u64;
        budget.charge_working(size_of::<u32>() * glyphs.len())?;
        let mut lengths = Vec::with_capacity(glyphs.len());
        let mut data = 0;
        for &gid in glyphs {
            let number = usize::from(gid);
            budget.charge_work(1 + self.grouped.of(number).len() as u64)?;
            let bytes = font.charstring(gid).unwrap_or_default();
            let len = self.length(bytes, number);
            if len > cap {
                let start = font.charstrings().offset(number).unwrap_or(0);
                return Err(Error::Charstring {
                    glyph: gid,
                    subr: None,
                    place: Place::new(Structure::CharStringsIndex, start).with_glyph(gid),
                    why: Refusal::TooLong {
                        bytes: len as usize,
                    },
                });
            }
            lengths.push(len as u32);
            data += len;
        }
        self.glyphs = lengths;
        self.glyph_data = data;

        let (lengths, data) = self.subr_lengths(&self.global, cap, budget)?;
        (self.global.lengths, self.global.data) = (lengths, data);
        for fd in 0..self.locals.len() {
            let Some(local) = self.local(fd) else {
                continue;
            };
            let (lengths, data) = self.subr_lengths(local, cap, budget)?;
            if let Some(Some(local)) = self.locals.get_mut(fd) {
                (local.lengths, local.data) = (lengths, data);
            }
        }
        Ok(())
    }

    /// `numbering`'s programs' lengths, by their places, and their sum, in
    /// a table [`Numbering::new`] charged.
    fn subr_lengths(
        &self,
        numbering: &Numbering<'a>,
        cap: u64,
        budget: &mut Budget,
    ) -> Result<(Vec<u32>, u64), Error> {
        let mut lengths = Vec::with_capacity(numbering.count());
        let mut data = 0;
        for &i in &numbering.old {
            if i == LEFT {
                lengths.push(1);
                data += 1;
                continue;
            }
            let subr = numbering.subr(i);
            let number = self.grouped.programs.subr(subr).unwrap_or(usize::MAX);
            budget.charge_work(1 + self.grouped.of(number).len() as u64)?;
            let bytes = numbering.index.get(usize::from(i)).unwrap_or_default();
            let len = self.length(bytes, number);
            if len > cap {
                let glyph = self.grouped.first(subr);
                let start = numbering.index.offset(usize::from(i)).unwrap_or(0);
                return Err(Error::Charstring {
                    glyph,
                    subr: Some(subr),
                    place: Place::new(numbering.structure(), start).with_glyph(glyph),
                    why: Refusal::TooLong {
                        bytes: len as usize,
                    },
                });
            }
            lengths.push(len as u32);
            data += len;
        }
        Ok((lengths, data))
    }

    /// The CharStrings INDEX's size in the subset.
    pub(super) fn charstrings_size(&self) -> u64 {
        write::index_size(self.glyphs.len(), self.glyph_data)
    }

    /// The Global Subr INDEX's size in the subset.
    pub(super) fn global_size(&self) -> u64 {
        self.global.size()
    }

    /// Private DICT `fd`'s Local Subr INDEX's size in the subset, where it
    /// keeps one.
    pub(super) fn local_size(&self, fd: usize) -> Option<u64> {
        self.local(fd).map(Numbering::size)
    }

    /// Private DICT `fd`'s Local Subrs in the subset, where it keeps any.
    pub(super) fn local(&self, fd: usize) -> Option<&Numbering<'a>> {
        self.locals.get(fd).and_then(Option::as_ref)
    }

    /// Writes the CharStrings INDEX of `glyphs`, `font`'s, rewritten.
    pub(super) fn write_glyphs(&self, out: &mut Vec<u8>, font: &Font<'_>, glyphs: &[u16]) {
        let lengths = self.glyphs.iter().map(|&len| len as usize);
        // A glyph count is a Card16's.
        write::index_head(out, glyphs.len() as u16, self.glyph_data, lengths);
        for &gid in glyphs {
            let bytes = font.charstring(gid).unwrap_or_default();
            self.write(out, bytes, usize::from(gid));
        }
    }

    /// Writes the Global Subr INDEX.
    pub(super) fn write_global(&self, out: &mut Vec<u8>) {
        self.write_subrs(out, &self.global);
    }

    /// Writes Private DICT `fd`'s Local Subr INDEX, where it keeps one.
    pub(super) fn write_local(&self, out: &mut Vec<u8>, fd: usize) {
        if let Some(local) = self.local(fd) {
            self.write_subrs(out, local);
        }
    }

    /// Writes `numbering`'s INDEX, its programs rewritten.
    fn write_subrs(&self, out: &mut Vec<u8>, numbering: &Numbering<'_>) {
        let lengths = numbering.lengths.iter().map(|&len| len as usize);
        // A count no more than its source's, a Card16.
        write::index_head(out, numbering.count() as u16, numbering.data, lengths);
        for &i in &numbering.old {
            if i == LEFT {
                out.push(RETURN);
                continue;
            }
            let subr = numbering.subr(i);
            let number = self.grouped.programs.subr(subr).unwrap_or(usize::MAX);
            let bytes = numbering.index.get(usize::from(i)).unwrap_or_default();
            self.write(out, bytes, number);
        }
    }
}

/// `index`'s numbering in a subset that keeps `kept` of its subroutines, a
/// table of them charged first, 2 bytes a subroutine, and given back once
/// the numbering is made.
fn numbering<'a>(
    index: Index<'a>,
    fd: Option<u8>,
    kept: impl Iterator<Item = u16>,
    frozen: bool,
    grouped: &Grouped,
    budget: &mut Budget,
) -> Result<Numbering<'a>, Error> {
    let count = index.len();
    let bytes = size_of::<u16>() * count;
    budget.charge_working(bytes)?;
    let mut list = Vec::with_capacity(count);
    list.extend(kept.take(count));
    let numbering = Numbering::new(index, fd, &list, frozen, grouped, budget);
    drop(list);
    budget.release_working(bytes);
    numbering
}
