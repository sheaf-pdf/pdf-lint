//! A subset (Technical Note #5176): a font set of one font that keeps some of
//! a font's glyphs, made in three phases: what's kept (the closure of the
//! glyphs asked and `.notdef`, the strings, the Font DICTs and Private DICTs
//! they take), the layout (each structure's size, and the offsets at their
//! least widths), and the bytes, written once, to the size the layout found.

use alloc::vec::Vec;
use core::fmt;
use core::iter;
use core::mem::size_of;

use crate::charsets::PredefinedCharset;
use crate::charstring::{Closure, NoOutline, Summaries};
use crate::dict::{Dict, Operands, Operator};
use crate::encodings::PredefinedEncoding;
use crate::error::Error;
use crate::fault::{Fault, Sink};
use crate::font::{EncodingFormat, Font};
use crate::index::Index;
use crate::limits::{Budget, Exhausted, OUTPUT_BYTES};
use crate::strings::Sid;
use crate::write::{
    self, CharsetForm, ENCODING_CODES, EncodingForm, EncodingTable, FdSelectForm, Operand, Out,
    count,
};

mod sites;
mod subrs;
#[cfg(test)]
pub(crate) mod tests;

use sites::{Sites, Taken};
use subrs::Renumbered;
#[cfg(kani)]
pub(crate) use subrs::{reorder, size};

/// How a subset names its glyphs ([`Font::subset`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Keying<'a> {
    /// As its source names them: a name-keyed font's glyphs by their names'
    /// SIDs, with its encoding; a CIDFont's by their CIDs, with its `ROS`,
    /// its Font DICTs and its FDSelect. The glyphs are in their source order.
    Source,
    /// By CIDs (Technical Note #5176, §18): each glyph's CID the one `cids`
    /// gives, of the character collection `collection` names, the subset's
    /// `ROS`. The CIDs are the caller's, and so is the collection they're
    /// of: [`Collection::ADOBE_IDENTITY`] for CIDs of no registered
    /// collection, such as a font's GIDs kept as CIDs ([`Cids::Gid`]). A
    /// CIDFont keeps its Font DICTs and its Private DICTs; a name-keyed
    /// font is written as a CIDFont of one Font DICT, which holds its
    /// Private DICT, and without its encoding. The glyphs are in the order
    /// of their CIDs.
    Cid {
        /// Each glyph's CID.
        cids: Cids<'a>,
        /// The character collection the CIDs are of.
        collection: Collection<'a>,
    },
}

/// Each glyph's CID in a subset keyed by CIDs ([`Keying::Cid`]).
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Cids<'a> {
    /// Its GID in the font: so the glyphs keep their order, and a caller
    /// that shows them by their GIDs, such as a PDF CIDFont whose codes
    /// are a font's GIDs, shows them by their CIDs.
    Gid,
    /// `map[gid]`, a CID for each of the font's glyphs, by its GID in the
    /// font: at least as many as the font's glyphs, the first 0,
    /// `.notdef`'s (§18), and no two glyphs kept of one CID.
    Map(&'a [u16]),
}

impl Cids<'_> {
    /// Glyph `gid`'s CID: 0 past a map, which the subset holds to the
    /// font's glyphs.
    fn cid(self, gid: u16) -> u16 {
        match self {
            Cids::Gid => gid,
            Cids::Map(map) => map.get(usize::from(gid)).copied().unwrap_or(0),
        }
    }
}

/// Its kind, and a map's length: never the map.
impl fmt::Debug for Cids<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Cids::Gid => f.write_str("Gid"),
            Cids::Map(map) => f.debug_struct("Map").field("len", &map.len()).finish(),
        }
    }
}

/// A character collection, which a CIDFont's CIDs are of, as its Top
/// DICT's `ROS` names it (Technical Note #5176, §18, Table 10): its
/// registry and its ordering, each a string, and its supplement.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Collection<'a> {
    /// Its registry, such as `Adobe`.
    pub registry: &'a [u8],
    /// Its ordering, such as `Identity` or `Japan1`.
    pub ordering: &'a [u8],
    /// Its supplement.
    pub supplement: i32,
}

impl Collection<'static> {
    /// `Adobe`, `Identity`, 0: CIDs of no registered character collection,
    /// each glyph's CID its own, as a font's GIDs kept as CIDs are.
    pub const ADOBE_IDENTITY: Collection<'static> = Collection::new(ADOBE, IDENTITY, 0);
}

impl<'a> Collection<'a> {
    /// The collection of `registry`, `ordering` and `supplement`. A subset
    /// that keeps a CIDFont's own makes it of what [`Font::ros`] gives:
    /// `Collection::new(font.string(ros.registry)?, font.string(ros.ordering)?, ros.supplement.integer()?)`.
    #[must_use]
    pub const fn new(registry: &'a [u8], ordering: &'a [u8], supplement: i32) -> Collection<'a> {
        Collection {
            registry,
            ordering,
            supplement,
        }
    }
}

/// A subset keyed by CIDs: each glyph's CID, and the collection.
#[derive(Clone, Copy, Debug)]
struct ByCid<'k> {
    /// Each glyph's CID.
    cids: Cids<'k>,
    /// The collection, its `ROS`.
    collection: Collection<'k>,
}

/// What a subset wrote ([`Font::subset`]): each of its glyphs' GID in the
/// source, by its GID in the subset.
///
/// It holds the working memory its table takes ([`Subset::held`]), charged
/// to the budget of the call that made it, until [`Subset::release`] gives it
/// back. Its `Debug` gives its counts, not its table.
#[must_use = "a subset holds working memory charged to its budget until `Subset::release`"]
pub struct Subset {
    /// Each glyph's source GID, by its GID in the subset.
    glyphs: Vec<u16>,
    /// The bytes of working memory it holds.
    held: usize,
}

impl Subset {
    /// Each glyph's GID in the source, by its GID in the subset: the first
    /// is 0, `.notdef`; ascending under [`Keying::Source`], and in the order
    /// of their CIDs under [`Keying::Cid`].
    #[must_use]
    pub fn glyphs(&self) -> &[u16] {
        &self.glyphs
    }

    /// How many glyphs the subset has, `.notdef` among them.
    #[must_use]
    pub fn glyph_count(&self) -> usize {
        self.glyphs.len()
    }

    /// The bytes of working memory it holds, which [`Font::subset`] charged
    /// to its budget and holds charged until [`Subset::release`] gives them
    /// back: two a glyph.
    #[must_use]
    pub const fn held(&self) -> usize {
        self.held
    }

    /// Drops the subset's table and gives `budget` back the working memory
    /// it holds, [`Subset::held`]: `budget` is the one [`Font::subset`]
    /// charged, or one that stands for it.
    pub fn release(self, budget: &mut Budget) {
        budget.release_working(self.held);
    }
}

/// Its counts: never its table.
impl fmt::Debug for Subset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Subset")
            .field("glyph_count", &self.glyphs.len())
            .field("held", &self.held)
            .finish()
    }
}

impl Font<'_> {
    /// Writes a subset of the font that keeps `glyphs`, their `seac`s'
    /// components and `.notdef`, glyph 0: a font set of this one font, keyed
    /// as `keying` says, appended to `out`, which is left as it was where the
    /// subset is refused. The [`Subset`] gives each of its glyphs' GID in the
    /// font.
    ///
    /// The glyphs are the closure of those asked and `.notdef`, as
    /// [`Font::closure`] finds it, so a glyph's charstring the analyzer
    /// refuses, or that a subset can't keep, refuses the subset; and kept in
    /// the font's order (keyed by CIDs, in theirs, below), so a glyph's GID
    /// in the subset is its place among them. Each is written as the font
    /// has it: its charstring, its name or CID, and a name-keyed font's
    /// codes.
    ///
    /// Keyed by CIDs ([`Keying::Cid`]), each glyph is named by the CID the
    /// caller's [`Cids`] give it, the glyphs in the order of their CIDs, in a
    /// charset of its own (never a predefined one, §18), and the subset is a
    /// CIDFont whose `ROS`, written first, is the caller's [`Collection`]:
    /// its registry and ordering found among the strings the subset keeps,
    /// or the standard strings, by their bytes, or added after them. Its
    /// `CIDCount` is the font's where that counts every CID written (a
    /// CIDFont's entry, or none, whose default is 8,720; a name-keyed font's
    /// none), and else the largest CID and one, written. A CIDFont keeps its
    /// Font DICTs and FDSelect as under its own keying; a name-keyed font is
    /// written with one Font DICT, which holds its Private DICT alone (one
    /// of no bytes where the font has none), an FDSelect of the smaller of
    /// formats 0 and 3, and no encoding, its
    /// Top DICT's other entries, a `FontMatrix` among them, where they were.
    /// The entries that identify a font's glyphs to a cache, `UniqueID`,
    /// `XUID` and `UIDBase`, are left out, as its glyphs' keys are new. A
    /// glyph whose `endchar` is a `seac`'s (Appendix C), whose components a
    /// CIDFont has no names for, is refused. Its programs, and so its
    /// subroutines, are the same bytes under every keying: the numbering
    /// reads the calls alone.
    ///
    /// Its subroutines are those the closure keeps, renumbered, never
    /// written into the glyphs that call them (Technical Note #5176, §16).
    /// Each is counted by the calls of it the kept programs make; most
    /// called first, each takes the number whose token is shortest under
    /// the bias of the kept count, §16's order of them, a tie kept in the
    /// order the font's own numbers rank them under its count, so a subset of
    /// a subset moves none. Each kept call's number, the token written just
    /// before its `callsubr` or `callgsubr` (which the analyzer holds every
    /// call to), is written anew in its least form (#5177, §3.2), and every
    /// other byte of a kept program is copied; a Private DICT that keeps no
    /// local subroutine has no `Subrs`. Where a global subroutine calls the
    /// Local Subrs of two Font DICTs
    /// ([`Closure::shared_global_subrs`](crate::charstring::Closure::shared_global_subrs)),
    /// one token can't hold two numberings: then each Font DICT whose Local
    /// Subrs a global subroutine calls keeps the font's numbering, each
    /// subroutine the subset leaves out a lone `return`. A program's bytes
    /// after its own `endchar` or `return`, which no run reads, are left
    /// out.
    ///
    /// The rest is the font's own, but for what a subset leaves out: the
    /// strings no structure it writes names; the Font DICTs no glyph it keeps
    /// takes; the DICT entries the font's read set aside; and an offset in a
    /// DICT to a structure the subset doesn't write, a CIDFont's Top DICT's
    /// own `Private`, or a Font DICT's `charset`, say. Each DICT entry is
    /// copied as the font has it but an offset, written for the subset's
    /// structure, and a SID, written for the subset's string: so no real
    /// number is written anew. A CIDFont whose
    /// `ROS` didn't read is written `Adobe`, `Identity` and 0, so that it's a
    /// CIDFont still. Each structure the subset writes itself is in its
    /// smallest form: a charset of the smallest of formats 0, 1 and 2, or a
    /// predefined one where it names the glyphs, by its ID (ISOAdobe's too,
    /// whose entry a Top DICT may leave out but some readers want); an
    /// encoding of the smaller
    /// of formats 0 and 1, with supplements for a glyph's other codes, or the
    /// font's predefined one; an FDSelect of the smaller of formats 0 and 3;
    /// each INDEX's offsets and each DICT's offsets the fewest bytes that
    /// hold them, found by widening each from one byte until none needs
    /// more. A custom encoding is written from the codes the font's read
    /// gave each glyph ([`Encoding::gid`](crate::Encoding::gid)), by its
    /// reading ([`Font::reading`]), so each
    /// code the subset gives a glyph, the font gives it, and each code the
    /// font gives a glyph kept, the subset gives it, but where the font's
    /// read gave a fault for its charset: a glyph of a name an earlier glyph
    /// kept shares has no supplement, which would name the earlier.
    ///
    /// It charges what [`Font::closure`] charges for the closure, and
    /// beside it: a unit of work for each glyph asked and `.notdef`, for the
    /// Font DICTs they take; four bytes of working memory for each of the
    /// font's glyphs and global subroutines and each local subroutine of a
    /// Private DICT those take, and a unit of work for each eight bytes of
    /// them; twelve bytes and a unit for each place a kept program calls a
    /// subroutine or ends with bytes after it, their table charged by its
    /// capacity as it grows; to group those by program, four bytes a
    /// program and a subroutine and twelve a place, the first table then
    /// given back, and a unit for each program and each place; to renumber
    /// each Subr INDEX it keeps a subroutine of, up to twelve bytes a
    /// subroutine, a unit for each and n·⌈log2 n⌉ for the order of the n it
    /// keeps, the order's and the list's tables given back once it's
    /// renumbered; and four bytes and a unit
    /// for each glyph kept, and a unit for each subroutine kept and for each
    /// call in a kept program, for its length written anew. Then a unit of
    /// work for each glyph kept for each pass over them (its table, its
    /// name's check, and the charset's and the FDSelect's formats), a unit
    /// for each of the set's strings, two for each of the 256 codes of a
    /// custom encoding, a unit for each DICT entry for each pass of the
    /// layout, and a unit for each eight bytes written, charged before `out`
    /// grows; and the working memory of the table of glyphs, two bytes a
    /// glyph, which the subset holds until [`Subset::release`] gives it
    /// back, and of the strings' table, two bytes a string, and the Font
    /// DICTs' and Private DICTs' plans, given back with the rest when it
    /// returns. Keyed by a map of CIDs ([`Cids::Map`]), n·⌈log2 n⌉ units for
    /// the order of the n glyphs kept, in place; and by CIDs, a unit for each
    /// of the standard strings and the set's, for each of the collection's
    /// two strings looked for among them. The subset's size is found before a
    /// byte of it is written, held to
    /// [`Limits::output`](crate::Limits::output) and to [`OUTPUT_BYTES`], and
    /// `out` is grown once, to it. Faults are given to `faults` as
    /// [`Font::closure`] gives them; the subset gives none of its own.
    ///
    /// **Hazard:** a CIDFont's Font DICTs may share one Private DICT, and so
    /// its Local Subrs, which the font's read reads once. The closure runs
    /// the shared subroutines once for each Font DICT the glyphs take
    /// ([`Font::closure`]'s hazard), and a subset writes each Font DICT it
    /// keeps a Private DICT and Local Subrs of its own, so it writes the
    /// shared subroutines once for each too. A font of 218,596 bytes whose
    /// 256 Font DICTs share 1,001 subroutines, read for 7,991 units of work,
    /// subsets whole for 64,471,983 units, 53,280,399 of them the closure's,
    /// to 53,758,174 bytes, 246 times its size, within
    /// [`Limits::DEFAULT`](crate::Limits::DEFAULT)'s work.
    /// [`Limits::work`](crate::Limits::work) bounds the closure, and so the
    /// subset's time; the size is held to
    /// [`Limits::output`](crate::Limits::output) before a byte is written,
    /// but after the closure is made: on untrusted fonts, set both.
    ///
    /// # Errors
    ///
    /// Each of [`Font::closure`]'s; [`Error::Unkeyed`] for a glyph kept that
    /// the font's charset gives no name a subset can write, under its own
    /// keying; under a map of CIDs, [`Error::CidMap`] for one shorter than
    /// the font's glyphs and [`Error::NotdefCid`] for one that gives
    /// `.notdef` a CID but 0, each before the closure is made, and
    /// [`Error::CidTwice`] for two glyphs kept of one CID;
    /// [`Error::Charstring`] with [`Refusal::SeacInCidFont`](crate::Refusal::SeacInCidFont)
    /// for a `seac` kept under a keying by CIDs, at its `endchar`;
    /// [`Error::Charstring`] with [`Refusal::TooLong`](crate::Refusal::TooLong)
    /// for a kept program whose calls' numbers, written anew, would take it
    /// past [`CHARSTRING_BYTES`](crate::CHARSTRING_BYTES), naming the glyph,
    /// or the subroutine and the first glyph whose run reached it;
    /// [`Error::TooLarge`] for a subset past [`OUTPUT_BYTES`], or more than
    /// `out` can grow by; and [`Error::Exhausted`] where the work or the
    /// working memory runs out, or the subset would pass
    /// [`Limits::output`](crate::Limits::output) ([`Exhausted::Output`]). On
    /// an error it holds nothing, and `out` is as it was.
    pub fn subset(
        &self,
        glyphs: &[u16],
        keying: Keying<'_>,
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
        out: &mut Vec<u8>,
    ) -> Result<Subset, Error> {
        let before = budget.working_used();
        let made = subset(self, glyphs, keying, budget, &mut faults, out);
        // What the call charged and holds no more: all of it on an error,
        // and all but the subset's table on success.
        let held = made.as_ref().map_or(0, Subset::held);
        let charged = budget.working_used().saturating_sub(before);
        budget.release_working(charged.saturating_sub(held));
        made
    }
}

/// [`Font::subset`]'s subset, which may fail with working memory still
/// charged.
fn subset<S: Sink<Fault>>(
    font: &Font<'_>,
    asked: &[u16],
    keying: Keying<'_>,
    budget: &mut Budget,
    faults: &mut S,
    out: &mut Vec<u8>,
) -> Result<Subset, Error> {
    let by_cid = match keying {
        Keying::Source => None,
        Keying::Cid { cids, collection } => {
            if let Cids::Map(map) = cids {
                let glyphs = font.glyph_count();
                if map.len() < glyphs {
                    let cids = map.len();
                    return Err(Error::CidMap { cids, glyphs });
                }
                // A font has a glyph at least, `.notdef`.
                if let Some(&cid) = map.first().filter(|&&cid| cid != 0) {
                    return Err(Error::NotdefCid { cid });
                }
            }
            Some(ByCid { cids, collection })
        }
    };
    let cids = by_cid.map(|by_cid| by_cid.cids);
    let (glyphs, programs) = kept(font, asked, cids, budget, faults)?;
    let mut plan = Plan::new(font, &glyphs.glyphs, &programs, by_cid, budget)?;
    let places = plan.lay_out(budget)?;
    let size = places.total;
    let bytes = usize::try_from(size).unwrap_or(usize::MAX);
    let too_large = Error::TooLarge { bytes };
    if size > font.caps().output_bytes.min(OUTPUT_BYTES) as u64 {
        return Err(too_large);
    }
    let limit = budget.limits().output;
    if bytes > limit {
        return Err(Exhausted::Output { bytes, limit }.into());
    }
    // `out` grows once, by the size, which a `Vec` holds within `isize::MAX`
    // bytes in all.
    if out
        .len()
        .checked_add(bytes)
        .is_none_or(|len| len > isize::MAX as usize)
    {
        return Err(too_large);
    }
    budget.charge_work(size.div_ceil(8))?;
    out.try_reserve_exact(bytes).map_err(|_| too_large)?;
    let start = out.len();
    plan.emit(out, &places);
    debug_assert_eq!(out.len() - start, bytes, "the bytes are the layout's");
    Ok(glyphs)
}

/// The glyphs a subset keeps, the closure of `asked` and `.notdef`, in GID
/// order, or keyed by `cids`, in the order of their CIDs, as a [`Subset`]'s
/// table: charged before it's made; and its programs, renumbered from the
/// sites the closure's runs told; the closure and its summaries given back.
/// Keyed by CIDs, a `seac` is refused, as its components would have no
/// names.
fn kept<'a, S: Sink<Fault>>(
    font: &Font<'a>,
    asked: &[u16],
    cids: Option<Cids<'_>>,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<(Subset, Renumbered<'a>), Error> {
    let asked = iter::once(0).chain(asked.iter().copied());
    let taken = taken(font, asked.clone(), budget)?;
    let mut sites = Sites::new(font, cids.is_some(), taken, budget)?;
    let mut summaries = Summaries::new();
    let closure = Closure::marked::<NoOutline, _, _, _>(
        font,
        asked,
        &mut sites,
        &mut summaries,
        budget,
        faults,
    );
    summaries.release(budget);
    let closure = closure?;
    let count = closure.glyphs().count();
    let held = count * size_of::<u16>();
    budget.charge_work(count as u64)?;
    budget.charge_working(held)?;
    let mut glyphs = Vec::with_capacity(count);
    glyphs.extend(closure.glyphs());
    if let Some(Cids::Map(map)) = cids {
        in_cid_order(&mut glyphs, map, budget)?;
    }
    let grouped = sites.group(budget)?;
    let programs = Renumbered::new(font, &closure, grouped, &glyphs, budget)?;
    closure.release(budget);
    Ok((Subset { glyphs, held }, programs))
}

/// The Font DICTs the glyphs kept take, whose Local Subrs alone their runs
/// call, of `asked`, the glyphs asked and `.notdef`: a CIDFont's glyphs'
/// (a `seac`, whose components would be more, is refused in a CIDFont), and
/// a name-keyed font's one, its Private DICT's. A unit of work a glyph.
fn taken(
    font: &Font<'_>,
    asked: impl Iterator<Item = u16> + Clone,
    budget: &mut Budget,
) -> Result<Taken, Error> {
    budget.charge_work(asked.clone().count() as u64)?;
    let mut taken = Taken::default();
    for fd in asked.filter_map(|gid| font.fd_index(gid)) {
        taken.insert(fd);
    }
    Ok(taken)
}

/// Puts `glyphs`, in GID order, in the order of the CIDs `map` gives them,
/// in place, n·⌈log2 n⌉ units of work for the n; and refuses two of one
/// CID, by the two GIDs, ascending. Under [`Cids::Gid`] the GID order is
/// the CIDs', and no two share one.
fn in_cid_order(glyphs: &mut [u16], map: &[u16], budget: &mut Budget) -> Result<(), Error> {
    budget.charge_work(sort_work(glyphs.len()))?;
    let cids = Cids::Map(map);
    // Ties by GID, so the two of one CID are in GID order.
    glyphs.sort_unstable_by_key(|&gid| (cids.cid(gid), gid));
    for pair in glyphs.windows(2) {
        if let &[first, second] = pair
            && cids.cid(first) == cids.cid(second)
        {
            let cid = cids.cid(first);
            return Err(Error::CidTwice {
                cid,
                glyphs: [first, second],
            });
        }
    }
    Ok(())
}

/// The work a sort of `n` is charged: n·⌈log2 n⌉ units, as a charset's
/// read charges its inverse's sort.
fn sort_work(n: usize) -> u64 {
    n as u64 * u64::from(n.next_power_of_two().trailing_zeros())
}

/// The predefined charsets, by ID, which a subset's names may match.
const CHARSETS: [PredefinedCharset; 3] = [
    PredefinedCharset::IsoAdobe,
    PredefinedCharset::Expert,
    PredefinedCharset::ExpertSubset,
];

/// `CIDCount`'s default (Table 10).
const CID_COUNT: i32 = 8720;

/// The strings a subset's ROS names where its source's didn't read.
const ADOBE: &[u8] = b"Adobe";
/// [`ADOBE`]'s ordering.
const IDENTITY: &[u8] = b"Identity";

/// A place in the subset, an offset, and the width of the form a DICT writes
/// it in (§4, Table 3): 1, 2, 3 or 5 bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Offset {
    /// Where it is, from the subset's first byte.
    value: u64,
    /// Its width.
    width: u8,
}

impl Offset {
    /// The first width every offset is laid out at.
    const NARROW: Offset = Offset { value: 0, width: 1 };

    /// At `value`, its width widened to what `value` needs.
    fn at(self, value: u64) -> Offset {
        Offset { value, ..self }.widened()
    }

    /// Its width widened to what its value needs.
    fn widened(self) -> Offset {
        let width = self.width.max(write::offset_width(self.value));
        Offset { width, ..self }
    }

    /// The operand a DICT writes it as: an offset the layout held to an
    /// `i32`.
    fn operand(self) -> Operand<'static> {
        Operand::At(int(self.value), self.width)
    }
}

/// A size or an offset as a DICT's integer: one the layout held to the
/// output's cap, within an `i32`, and only counted where it's past it.
fn int(value: u64) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

/// Where a subset's structures are, as one pass of its layout finds them.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Places {
    /// The encoding, where the subset writes one of its own.
    encoding: Offset,
    /// The charset, where the subset writes one of its own.
    charset: Offset,
    /// A CIDFont's FDSelect.
    fd_select: Offset,
    /// The CharStrings INDEX.
    charstrings: Offset,
    /// A CIDFont's Font DICT INDEX.
    fd_array: Offset,
    /// A name-keyed font's Private DICT, where it has one.
    private: Offset,
    /// Where the first Private DICT begins.
    privates: u64,
    /// The subset's size.
    total: u64,
}

impl Places {
    /// Every offset at its first width.
    const NARROW: Places = Places {
        encoding: Offset::NARROW,
        charset: Offset::NARROW,
        fd_select: Offset::NARROW,
        charstrings: Offset::NARROW,
        fd_array: Offset::NARROW,
        private: Offset::NARROW,
        privates: 0,
        total: 0,
    };

    /// Each offset's width widened to what its place needs.
    fn widened(self) -> Places {
        Places {
            encoding: self.encoding.widened(),
            charset: self.charset.widened(),
            fd_select: self.fd_select.widened(),
            charstrings: self.charstrings.widened(),
            fd_array: self.fd_array.widened(),
            private: self.private.widened(),
            ..self
        }
    }
}

/// The strings a subset writes: those of its source's String INDEX a
/// structure it writes names, renumbered from 391 in the source's order, and
/// any it adds after them.
struct Strings<'a, 'k> {
    /// The source's String INDEX.
    index: Index<'a>,
    /// Each of its strings' place among the kept, or [`Strings::LEFT`].
    places: Vec<u16>,
    /// How many are kept.
    kept: usize,
    /// The kept strings' bytes, in all.
    bytes: u64,
    /// The strings it adds, after the kept: `ROS`'s, where its source's
    /// didn't read or the caller's collection names it, and neither the
    /// kept nor the standard strings hold them.
    added: [&'k [u8]; 2],
    /// How many it adds.
    added_len: usize,
}

impl<'a, 'k> Strings<'a, 'k> {
    /// A string the subset leaves out.
    const LEFT: u16 = u16::MAX;

    /// The source's strings, none yet kept, its table charged.
    fn new(font: &Font<'a>, budget: &mut Budget) -> Result<Strings<'a, 'k>, Error> {
        let index = *font.strings();
        let count = index.len();
        budget.charge_work(count as u64)?;
        budget.charge_working(count * size_of::<u16>())?;
        let mut places = Vec::with_capacity(count);
        places.resize(count, Strings::LEFT);
        Ok(Strings {
            index,
            places,
            kept: 0,
            bytes: 0,
            added: [&[]; 2],
            added_len: 0,
        })
    }

    /// Whether `sid` names a string a subset can write: one of the standard
    /// strings, or of the source's String INDEX, and no further than
    /// [`Sid::MAX`].
    fn names(&self, sid: Sid) -> bool {
        sid <= Sid::MAX
            && sid
                .string_index()
                .is_none_or(|i| usize::from(i) < self.index.len())
    }

    /// Keeps the string `sid` names, where it's one of the source's.
    fn keep(&mut self, sid: Sid) {
        if let Some(place) = sid
            .string_index()
            .and_then(|i| self.places.get_mut(usize::from(i)))
        {
            *place = 0;
        }
    }

    /// Numbers the kept strings in the source's order.
    fn number(&mut self) {
        let mut next = 0;
        for (i, place) in self.places.iter_mut().enumerate() {
            if *place != Strings::LEFT {
                *place = next;
                next += 1;
                let len = self.index.get(i).map_or(0, <[u8]>::len);
                self.bytes += len as u64;
            }
        }
        self.kept = usize::from(next);
    }

    /// The SID of `string` in the subset: a standard string's, or a kept
    /// one's, of the same bytes, found by a scan of the standard strings and
    /// the source's, a unit of work a string; or else one added after the
    /// kept.
    fn find_or_add(&mut self, string: &'k [u8], budget: &mut Budget) -> Result<Sid, Error> {
        budget.charge_work(u64::from(Sid::STANDARD_STRINGS) + self.places.len() as u64)?;
        let mut standard = (0..Sid::STANDARD_STRINGS).map(Sid::new);
        if let Some(sid) = standard.find(|sid| sid.standard() == Some(string)) {
            return Ok(sid);
        }
        for (i, &place) in self.places.iter().enumerate() {
            if place != Strings::LEFT && self.index.get(i) == Some(string) {
                return Ok(Sid::new(Sid::STANDARD_STRINGS + place));
            }
        }
        if let Some(found) = self.added[..self.added_len]
            .iter()
            .position(|s| *s == string)
        {
            return Ok(Sid::new(Sid::STANDARD_STRINGS + (self.kept + found) as u16));
        }
        // At most two, the two of a CIDFont's `ROS`.
        let place = self.kept + self.added_len;
        if let Some(slot) = self.added.get_mut(self.added_len) {
            *slot = string;
            self.added_len += 1;
        }
        Ok(Sid::new(Sid::STANDARD_STRINGS + place as u16))
    }

    /// `sid`'s SID in the subset, where it names a string the subset keeps.
    fn sid(&self, sid: Sid) -> Option<u16> {
        match sid.string_index() {
            None => Some(sid.get()),
            Some(i) => match self.places.get(usize::from(i)) {
                Some(&place) if place != Strings::LEFT => Some(Sid::STANDARD_STRINGS + place),
                _ => None,
            },
        }
    }

    /// How many strings the subset's String INDEX holds.
    fn count(&self) -> usize {
        self.kept + self.added_len
    }

    /// The strings' bytes, in all.
    fn data(&self) -> u64 {
        let added: usize = self.added[..self.added_len].iter().map(|s| s.len()).sum();
        self.bytes + added as u64
    }

    /// The strings, in the subset's order.
    fn iter(&self) -> impl Iterator<Item = &[u8]> + Clone + '_ {
        let kept = (self.places.iter().enumerate())
            .filter(|&(_, &place)| place != Strings::LEFT)
            .map(|(i, _)| self.index.get(i).unwrap_or_default());
        kept.chain(self.added[..self.added_len].iter().copied())
    }
}

/// How a subset writes a CIDFont's `ROS`: its source's registry and ordering,
/// as the subset's SIDs, and its supplement's token; or, where the source's
/// didn't read, `Adobe`, `Identity` and 0; or, keyed by CIDs, the caller's
/// collection.
#[derive(Clone, Copy, Debug)]
struct Ros<'a> {
    /// The registry's SID in the subset.
    registry: u16,
    /// The ordering's.
    ordering: u16,
    /// The supplement: its token as the source writes it, or an integer.
    supplement: Operand<'a>,
}

/// A Private DICT a subset writes, and the Local Subr INDEX after it.
#[derive(Debug)]
struct PrivatePlan<'p, 'a> {
    /// The source's DICT.
    dict: &'p Dict<'a>,
    /// Its index in the source, whose Local Subrs it keeps.
    fd: usize,
    /// Its Local Subr INDEX's size in the subset; `None` where it keeps no
    /// local subroutine.
    local: Option<u64>,
    /// Its length in the subset, its `Subrs` offset's own width solved.
    len: u64,
    /// Its `Subrs` offset, its own length, where it has a Local Subr INDEX.
    subrs: Offset,
}

impl<'p, 'a> PrivatePlan<'p, 'a> {
    /// The Private DICT `dict` and its Local Subrs, its `Subrs` offset, its
    /// own length (its Local Subr INDEX follows it), solved by widening from
    /// one byte: at most three passes, as its length grows with it.
    fn new(dict: &'p Dict<'a>, fd: usize, local: Option<u64>) -> PrivatePlan<'p, 'a> {
        let mut plan = PrivatePlan {
            dict,
            fd,
            local,
            len: 0,
            subrs: Offset::NARROW,
        };
        loop {
            plan.len = count(|out| plan.write(out));
            let subrs = plan.subrs.at(plan.len);
            if subrs.width == plan.subrs.width {
                plan.subrs = subrs;
                return plan;
            }
            plan.subrs = subrs;
        }
    }

    /// Writes the DICT: its source's entries as they are, but `Subrs`,
    /// written for its Local Subr INDEX, and left out where it keeps none.
    fn write(&self, out: &mut impl Out) {
        for (operator, span) in self.dict.spans() {
            match operator {
                Operator::Subrs => {
                    if self.local.is_some() {
                        write::entry(out, [self.subrs.operand()], Operator::Subrs);
                    }
                }
                _ => out.put(span),
            }
        }
    }

    /// Its bytes and its Local Subr INDEX's.
    fn size(&self) -> u64 {
        self.len + self.local.unwrap_or(0)
    }
}

/// A Font DICT a subset writes.
#[derive(Debug)]
struct FontDictPlan<'p, 'a> {
    /// Its index in the source.
    source: usize,
    /// The source's DICT; `None` for the one a name-keyed font keyed by CIDs
    /// is written with, which holds its Private DICT alone.
    dict: Option<&'p Dict<'a>>,
    /// Its Private DICT's place among the subset's, where it has one.
    private: Option<usize>,
    /// Its `Private` offset's width.
    width: u8,
}

impl FontDictPlan<'_, '_> {
    /// How many entries it holds in the source: the one Font DICT of a
    /// name-keyed font keyed by CIDs, its `Private`.
    fn entries(&self) -> u64 {
        self.dict.map_or(1, |dict| dict.kept() as u64)
    }
}

/// What a subset of a font writes, and where: the plan its layout and its
/// bytes are made from.
struct Plan<'p, 'a> {
    /// The font.
    font: &'p Font<'a>,
    /// The glyphs kept: each one's source GID, by its GID in the subset.
    glyphs: &'p [u16],
    /// The programs, renumbered.
    programs: &'p Renumbered<'a>,
    /// The CIDs, where the subset is keyed by them.
    by_cid: Option<ByCid<'p>>,
    /// The strings.
    strings: Strings<'a, 'p>,
    /// A CIDFont's `ROS`.
    ros: Option<Ros<'a>>,
    /// Keyed by CIDs, the `CIDCount` written anew, where the source's
    /// doesn't count every CID; `None` where the source's entry, or its
    /// having none, stands.
    cid_count: Option<i32>,
    /// The charset: a predefined one, or the form of its own.
    charset: Result<PredefinedCharset, (CharsetForm, u64)>,
    /// A name-keyed font's encoding: a predefined one, or the form of its
    /// own, whose table is `codes`.
    encoding: Option<Result<PredefinedEncoding, (EncodingForm, u64)>>,
    /// A custom encoding's codes and supplements.
    codes: EncodingTable,
    /// A CIDFont's Font DICTs, those its kept glyphs take, in source order;
    /// or the one a name-keyed font keyed by CIDs is written with.
    font_dicts: Vec<FontDictPlan<'p, 'a>>,
    /// Each source Font DICT's index in the subset.
    fds: [u8; 256],
    /// A CIDFont's FDSelect's form and size.
    fd_select: (FdSelectForm, u64),
    /// The Private DICTs, in order: a name-keyed font's, or each kept Font
    /// DICT's.
    privates: Vec<PrivatePlan<'p, 'a>>,
    /// The DICT entries a layout's pass counts, a unit each.
    entries: u64,
}

impl<'p, 'a> Plan<'p, 'a> {
    /// What a subset of `font` keeping `glyphs` writes, keyed as its source
    /// or `by_cid`.
    fn new(
        font: &'p Font<'a>,
        glyphs: &'p [u16],
        programs: &'p Renumbered<'a>,
        by_cid: Option<ByCid<'p>>,
        budget: &mut Budget,
    ) -> Result<Plan<'p, 'a>, Error> {
        let cid = font.is_cid();
        let n = glyphs.len() as u64;
        let mut strings = Strings::new(font, budget)?;

        // Each glyph's name: a SID a subset can write, or a CID. Keyed by
        // CIDs, the caller's, which need no name.
        if by_cid.is_none() {
            budget.charge_work(n)?;
            for &gid in glyphs {
                let named = match cid {
                    true => font.charset().cid(gid).is_some(),
                    false => {
                        let sid = font.charset().sid(gid).filter(|&sid| strings.names(sid));
                        sid.map(|sid| strings.keep(sid)).is_some()
                    }
                };
                if !named {
                    return Err(Error::Unkeyed { glyph: gid });
                }
            }
        }

        // The Font DICTs the glyphs take, in source order; or the one a
        // name-keyed font keyed by CIDs is written with.
        let mut fds = [0_u8; 256];
        let mut font_dicts = Vec::new();
        if cid {
            budget.charge_work(n)?;
            let mut taken = [false; 256];
            for &gid in glyphs {
                taken[usize::from(font.fd_index(gid).unwrap_or(0))] = true;
            }
            let kept = taken.iter().filter(|&&taken| taken).count();
            budget.charge_working(kept * size_of::<FontDictPlan<'p, 'a>>())?;
            font_dicts.reserve_exact(kept);
            for (fd, _) in taken.iter().enumerate().filter(|&(_, &taken)| taken) {
                let Some(dict) = font.font_dict(fd) else {
                    continue;
                };
                // At most 256, an FDSelect's Card8's.
                fds[fd] = font_dicts.len() as u8;
                font_dicts.push(FontDictPlan {
                    source: fd,
                    dict: Some(dict),
                    private: None,
                    width: 1,
                });
            }
        } else if by_cid.is_some() {
            budget.charge_working(size_of::<FontDictPlan<'p, 'a>>())?;
            font_dicts.reserve_exact(1);
            font_dicts.push(FontDictPlan {
                source: 0,
                dict: None,
                private: None,
                width: 1,
            });
        }

        // The strings the DICTs name: each SID entry's, kept where it names
        // one, and `ROS`'s, the source's under its own keying.
        let mut dicts = font_dicts.iter().filter_map(|fd| fd.dict);
        for dict in iter::once(font.top_dict()).chain(&mut dicts) {
            for (operator, _) in dict.spans() {
                if operator.operands() == Operands::Sid
                    && let Some(sid) = dict.sid(operator)
                    && strings.names(sid)
                {
                    strings.keep(sid);
                }
            }
        }
        let ros = font
            .ros()
            .filter(|ros| by_cid.is_none() && strings.names(ros.registry))
            .filter(|ros| strings.names(ros.ordering));
        if let Some(ros) = ros {
            strings.keep(ros.registry);
            strings.keep(ros.ordering);
        }
        strings.number();
        let ros = match (cid, ros, by_cid) {
            (_, _, Some(ByCid { collection, .. })) => Some(Ros {
                registry: strings.find_or_add(collection.registry, budget)?.get(),
                ordering: strings.find_or_add(collection.ordering, budget)?.get(),
                supplement: Operand::Int(collection.supplement),
            }),
            (false, _, None) => None,
            (true, Some(ros), None) => Some(Ros {
                registry: strings.sid(ros.registry).unwrap_or(0),
                ordering: strings.sid(ros.ordering).unwrap_or(0),
                supplement: match font.top_dict().tokens(Operator::Ros).nth(2) {
                    Some(token) => Operand::Token(token),
                    None => Operand::Int(0),
                },
            }),
            (true, None, None) => Some(Ros {
                registry: strings.find_or_add(ADOBE, budget)?.get(),
                ordering: strings.find_or_add(IDENTITY, budget)?.get(),
                supplement: Operand::Int(0),
            }),
        };

        // The Private DICTs: a name-keyed font's, or each Font DICT's.
        let mut privates = Vec::new();
        let count = match cid {
            true => font_dicts.len(),
            false => 1,
        };
        budget.charge_working(count * size_of::<PrivatePlan<'p, 'a>>())?;
        privates.reserve_exact(count);
        if cid {
            for font_dict in &mut font_dicts {
                // A Font DICT without a Private DICT is written without one.
                if (font_dict.dict).is_none_or(|dict| dict.get(Operator::Private).is_none()) {
                    continue;
                }
                if let Some(private) = font.private(font_dict.source) {
                    font_dict.private = Some(privates.len());
                    let (fd, local) = (font_dict.source, programs.local_size(font_dict.source));
                    privates.push(PrivatePlan::new(private.dict(), fd, local));
                }
            }
        } else if (by_cid.is_some() || font.top_dict().get(Operator::Private).is_some())
            && let Some(private) = font.private(0)
        {
            // Keyed by CIDs, its one Font DICT holds it, and a font without
            // one gives one of no bytes, a CIDFont's Font DICT naming the
            // Private DICT §18 requires.
            privates.push(PrivatePlan::new(private.dict(), 0, programs.local_size(0)));
            if let Some(font_dict) = font_dicts.first_mut() {
                font_dict.private = Some(0);
            }
        }

        let mut plan = Plan {
            font,
            glyphs,
            programs,
            by_cid,
            strings,
            ros,
            cid_count: None,
            charset: Ok(PredefinedCharset::IsoAdobe),
            encoding: None,
            codes: EncodingTable::default(),
            font_dicts,
            fds,
            fd_select: (FdSelectForm::Format0, 0),
            privates,
            entries: 0,
        };
        plan.cid_count = plan.cid_count();
        plan.charset = plan.charset(budget)?;
        if !plan.cid() {
            plan.encoding = Some(plan.encoding(budget)?);
        }
        if plan.cid() {
            budget.charge_work(n)?;
            plan.fd_select = write::fd_select_form(plan.fd_iter());
        }
        // The Top DICT's entries and those the subset adds (one under its
        // source's keying, `ROS` or `charset`; and keyed by CIDs, `ROS`,
        // `charset`, `CIDCount`, `FDArray` and `FDSelect` at most), and the
        // Font DICTs'.
        let dicts = plan.font_dicts.iter().map(FontDictPlan::entries);
        let added = match by_cid {
            Some(_) => 5,
            None => 1,
        };
        plan.entries = added + font.top_dict().kept() as u64 + dicts.sum::<u64>();
        Ok(plan)
    }

    /// Whether the subset is a CIDFont's.
    fn cid(&self) -> bool {
        self.font.is_cid() || self.by_cid.is_some()
    }

    /// Each glyph's name in the subset from GID 1: its SID, as the subset
    /// numbers its strings, or its CID, the source's or the caller's.
    fn keys(&self) -> impl Iterator<Item = u16> + Clone + '_ {
        let charset = self.font.charset();
        let (cid, by_cid) = (self.font.is_cid(), self.by_cid);
        self.glyphs
            .iter()
            .skip(1)
            .map(move |&gid| match (by_cid, cid) {
                (Some(by_cid), _) => by_cid.cids.cid(gid),
                (None, true) => charset.cid(gid).unwrap_or(0),
                (None, false) => (charset.sid(gid))
                    .and_then(|sid| self.strings.sid(sid))
                    .unwrap_or(0),
            })
    }

    /// Keyed by CIDs, the `CIDCount` the subset writes anew: none where the
    /// source's counts every CID written, its entry, or the default, 8,720,
    /// where it has none (a name-keyed font has none); else the largest CID
    /// and one. A CIDFont's entry that isn't an integer counts none.
    fn cid_count(&self) -> Option<i32> {
        let by_cid = self.by_cid?;
        // In the order of their CIDs: the last is the largest.
        let largest = by_cid.cids.cid(*self.glyphs.last()?);
        let top = self.font.top_dict();
        let count = match top.get(Operator::CidCount) {
            Some(_) if self.font.is_cid() => top.integer(Operator::CidCount),
            _ => Some(CID_COUNT),
        };
        let counts = count.is_some_and(|count| i32::from(largest) < count);
        (!counts).then_some(i32::from(largest) + 1)
    }

    /// Each glyph's Font DICT in the subset, from GID 0.
    fn fd_iter(&self) -> impl Iterator<Item = u8> + Clone + '_ {
        (self.glyphs.iter()).map(|&gid| self.fds[usize::from(self.font.fd_index(gid).unwrap_or(0))])
    }

    /// The charset: a predefined one where a name-keyed font's glyphs are
    /// its first, in order (§13), or else the smallest of the three formats.
    fn charset(
        &self,
        budget: &mut Budget,
    ) -> Result<Result<PredefinedCharset, (CharsetForm, u64)>, Error> {
        let n = self.glyphs.len();
        if !self.cid() {
            for predefined in CHARSETS {
                if n > usize::from(predefined.glyph_count()) {
                    continue;
                }
                budget.charge_work(n as u64)?;
                let named = (self.keys().zip(1..))
                    .all(|(key, gid)| predefined.sid(gid).map(Sid::get) == Some(key));
                if named {
                    return Ok(Ok(predefined));
                }
            }
        }
        budget.charge_work(3 * n as u64)?;
        Ok(Err(write::charset_form(self.keys())))
    }

    /// A name-keyed font's encoding: its predefined one, or one of its own
    /// written from the codes its read gave each glyph kept.
    fn encoding(
        &mut self,
        budget: &mut Budget,
    ) -> Result<Result<PredefinedEncoding, (EncodingForm, u64)>, Error> {
        let Some(encoding) = self.font.encoding() else {
            return Ok(Ok(PredefinedEncoding::Standard));
        };
        // A predefined encoding finds a glyph by its name, so it stays
        // where each code finds the glyph it found in the source: unless a
        // glyph kept shares its name with an earlier glyph left out, which
        // the subset's code would find in its place.
        if let EncodingFormat::Predefined(predefined) = encoding.format() {
            budget.charge_work(self.glyphs.len() as u64)?;
            if !self.glyphs.iter().any(|&gid| self.moved(gid)) {
                return Ok(Ok(predefined));
            }
        }
        // Each code's glyph in the subset, and the lowest code of each of
        // glyphs 1 to 256.
        budget.charge_work(2 * 256)?;
        let glyph = |code: u8| -> Option<usize> {
            let gid = encoding.gid(code)?;
            self.glyphs.binary_search(&gid).ok().filter(|&new| new > 0)
        };
        let mut lowest = [None; ENCODING_CODES + 1];
        for code in 0..=u8::MAX {
            if let Some(new) = glyph(code)
                && let Some(slot) = lowest.get_mut(new)
                && slot.is_none()
            {
                *slot = Some(code);
            }
        }
        // The main table: glyphs from 1 while each has a code, its lowest,
        // while a form holds them.
        let mut table = EncodingTable::default();
        let mut coded = 0;
        while coded + 1 < self.glyphs.len()
            && let Some(Some(code)) = lowest.get(coded + 1)
            && table.code(*code)
        {
            coded += 1;
        }
        // 256 are every code, each glyph's one, which format 1 alone holds
        // (format 0's nCodes is a Card8): where the first 255 and a
        // supplement for the last glyph's code are smaller, and its name
        // finds it, that code is a supplement instead.
        if coded == ENCODING_CODES
            && let Some(last) = table.pop()
        {
            let split = table.form().1 + 4;
            table.code(last);
            if split < table.form().1 && self.supplement_sid(coded, budget)?.is_some() {
                table.pop();
                coded -= 1;
            }
        }
        // Every other code, a supplement for its glyph by its name, where the
        // name finds it.
        for code in 0..=u8::MAX {
            let Some(new) = glyph(code) else {
                continue;
            };
            if new <= coded && lowest[new] == Some(code) {
                continue;
            }
            let Some(sid) = self.supplement_sid(new, budget)? else {
                continue;
            };
            // Never refused: 255 supplements, nSups' Card8, are as many as
            // the codes a font's read leaves for them. Its main table's
            // first code it gives glyph 1, so where glyph 1 is kept, that's
            // its code here, in the main table, and else a code of no glyph
            // kept: so 255 codes at the most are left; a font of no main
            // code gives no more than its 255 supplements, and a
            // predefined encoding codes fewer glyphs.
            let added = table.supplement(code, sid);
            debug_assert!(added, "a 256th supplement, code {code}");
        }
        let (form, size) = table.form();
        self.codes = table;
        Ok(Err((form, size)))
    }

    /// The subset's SID of glyph `new`'s name, by which a supplement finds
    /// it: `None` where an earlier glyph of the subset shares the name, as
    /// a supplement would find that one ([`Plan::first_of_name`]).
    fn supplement_sid(&self, new: usize, budget: &mut Budget) -> Result<Option<u16>, Error> {
        let Some(&gid) = self.glyphs.get(new) else {
            return Ok(None);
        };
        let Some(sid) = self.font.charset().sid(gid) else {
            return Ok(None);
        };
        if !self.first_of_name(new, sid, budget)? {
            return Ok(None);
        }
        Ok(Some(self.strings.sid(sid).unwrap_or(0)))
    }

    /// Whether glyph `gid`, kept, shares its name with an earlier glyph that
    /// isn't: a name the subset finds it by where the source found another.
    fn moved(&self, gid: u16) -> bool {
        let charset = self.font.charset();
        let first = charset.sid(gid).and_then(|sid| charset.sid_to_gid(sid));
        first.is_some_and(|first| first != gid && self.glyphs.binary_search(&first).is_err())
    }

    /// Whether the subset's glyph `new`, named `sid`, is the first of the
    /// subset's of that name, which a supplement of it finds: so where the
    /// source's first of the name is it, and where that's left out and no
    /// glyph kept before it shares it, a unit of work a glyph looked at.
    fn first_of_name(&self, new: usize, sid: Sid, budget: &mut Budget) -> Result<bool, Error> {
        let charset = self.font.charset();
        let gid = self.glyphs[new];
        match charset.sid_to_gid(sid) {
            Some(first) if first == gid => Ok(true),
            Some(first) if self.glyphs.binary_search(&first).is_ok() => Ok(false),
            _ => {
                budget.charge_work(new as u64)?;
                let earlier = self.glyphs[..new].iter();
                Ok(!earlier
                    .copied()
                    .any(|other| charset.sid(other) == Some(sid)))
            }
        }
    }

    /// Lays the subset out: its structures' sizes, and its offsets at the
    /// least widths that hold them, found by widening every one from a byte
    /// until a pass widens none. Each pass charges a unit of work for each
    /// DICT entry.
    ///
    /// It ends: an offset's width is 1, 2, 3 or 5, and a pass that doesn't
    /// end widens one, so there are at most three passes for each offset,
    /// the Top DICT's six and a Private offset for each Font DICT, and one
    /// more. It finds the least: each offset is a place, a sum of sizes that
    /// grow with the widths, so the places never fall, nor the widths they
    /// need; so each pass's widths are no wider than any widths that hold
    /// their places, and the last pass's, which hold theirs, are each the
    /// least that holds its offset.
    fn lay_out(&mut self, budget: &mut Budget) -> Result<Places, Error> {
        let mut places = Places::NARROW;
        loop {
            budget.charge_work(self.entries)?;
            let placed = self.place(&places);
            let mut widened = false;
            let mut private = placed.privates;
            for font_dict in &mut self.font_dicts {
                if let Some(i) = font_dict.private {
                    let width = font_dict.width.max(write::offset_width(private));
                    widened |= width != font_dict.width;
                    font_dict.width = width;
                    private += self.privates.get(i).map_or(0, PrivatePlan::size);
                }
            }
            let next = placed.widened();
            if !widened && next == placed {
                return Ok(placed);
            }
            places = next;
        }
    }

    /// Where each structure is with the offsets' widths `places` and the
    /// Font DICTs' give: each offset at its place, at its width.
    fn place(&self, places: &Places) -> Places {
        let font = self.font;
        let top = count(|out| self.top(out, places));
        let mut at = 4
            + write::index_size(1, font.name().len() as u64)
            + write::index_size(1, top)
            + write::index_size(self.strings.count(), self.strings.data())
            + self.programs.global_size();
        let mut placed = *places;
        if let Some(Err((_, size))) = self.encoding {
            placed.encoding.value = at;
            at += size;
        }
        if let Err((_, size)) = self.charset {
            placed.charset.value = at;
            at += size;
        }
        if self.cid() {
            placed.fd_select.value = at;
            at += self.fd_select.1;
        }
        placed.charstrings.value = at;
        at += self.programs.charstrings_size();
        if self.cid() {
            placed.fd_array.value = at;
            let data: u64 = (self.font_dicts.iter())
                .map(|fd| count(|out| self.font_dict(out, fd, 0)))
                .sum();
            at += write::index_size(self.font_dicts.len(), data);
        }
        placed.privates = at;
        if !self.cid() && !self.privates.is_empty() {
            placed.private.value = at;
        }
        let privates: u64 = self.privates.iter().map(PrivatePlan::size).sum();
        placed.total = at + privates;
        placed
    }

    /// Writes the Top DICT: `ROS` first, a CIDFont's; then the source's
    /// entries in its order, each copied but an offset and a SID, written for
    /// the subset, and an offset to a structure the subset doesn't write,
    /// left out; keyed by CIDs, a name-keyed font's `Encoding` and
    /// `Private` left out (its one Font DICT holds the Private), the
    /// entries a cache keys a font's glyphs by left out, and `CIDCount`
    /// written anew where the source's doesn't count every CID; then the
    /// entries the subset needs and the source hadn't, in [`Operator`]'s
    /// order.
    fn top(&self, out: &mut impl Out, places: &Places) {
        let top = self.font.top_dict();
        let cid = self.cid();
        if let Some(ros) = self.ros {
            let operands = [
                Operand::Int(i32::from(ros.registry)),
                Operand::Int(i32::from(ros.ordering)),
                ros.supplement,
            ];
            write::entry(out, operands, Operator::Ros);
        }
        for (operator, span) in top.spans() {
            match operator {
                // A synthetic font read by its own entries, as PDFium reads
                // it, is written as the font those entries make.
                Operator::Ros | Operator::Subrs | Operator::SyntheticBase => {}
                Operator::Charset => self.charset_entry(out, places),
                Operator::Encoding => self.encoding_entry(out, places),
                Operator::CharStrings => {
                    write::entry(out, [places.charstrings.operand()], operator);
                }
                Operator::Private => {
                    if !cid && let Some(private) = self.privates.first() {
                        let size = Operand::Int(int(private.len));
                        write::entry(out, [size, places.private.operand()], operator);
                    }
                }
                Operator::FdArray if cid => {
                    write::entry(out, [places.fd_array.operand()], operator);
                }
                Operator::FdSelect if cid => {
                    write::entry(out, [places.fd_select.operand()], operator);
                }
                Operator::FdArray | Operator::FdSelect => {}
                Operator::UniqueId | Operator::Xuid | Operator::UidBase
                    if self.by_cid.is_some() => {}
                Operator::CidCount => match self.cid_count {
                    Some(count) => write::entry(out, [Operand::Int(count)], operator),
                    None => out.put(span),
                },
                _ if operator.operands() == Operands::Sid => self.sid_entry(out, top, operator),
                _ => out.put(span),
            }
        }
        if top.get(Operator::Charset).is_none() {
            self.charset_entry(out, places);
        }
        if top.get(Operator::Encoding).is_none() {
            self.encoding_entry(out, places);
        }
        if top.get(Operator::CidCount).is_none()
            && let Some(count) = self.cid_count
        {
            write::entry(out, [Operand::Int(count)], Operator::CidCount);
        }
        if cid && top.get(Operator::FdArray).is_none() {
            write::entry(out, [places.fd_array.operand()], Operator::FdArray);
        }
        if cid && top.get(Operator::FdSelect).is_none() {
            write::entry(out, [places.fd_select.operand()], Operator::FdSelect);
        }
    }

    /// Writes the `charset` entry: a predefined charset's ID, ISOAdobe's 0
    /// too, though a Top DICT without the entry implies it (Table 9), as a
    /// reader that wants the entry (fontTools 4.69.1's) reads the font only
    /// with it, for two bytes; or the subset's charset's offset.
    fn charset_entry(&self, out: &mut impl Out, places: &Places) {
        match self.charset {
            Ok(predefined) => {
                let id = Operand::Int(i32::from(predefined.id()));
                write::entry(out, [id], Operator::Charset);
            }
            Err(_) => write::entry(out, [places.charset.operand()], Operator::Charset),
        }
    }

    /// Writes a name-keyed font's `Encoding` entry: a predefined encoding's
    /// ID, but the Standard Encoding's, 0, the default, which is no entry; or
    /// the subset's encoding's offset. A CIDFont has none.
    fn encoding_entry(&self, out: &mut impl Out, places: &Places) {
        match self.encoding {
            None | Some(Ok(PredefinedEncoding::Standard)) => {}
            Some(Ok(predefined)) => {
                let id = Operand::Int(i32::from(predefined.id()));
                write::entry(out, [id], Operator::Encoding);
            }
            Some(Err(_)) => write::entry(out, [places.encoding.operand()], Operator::Encoding),
        }
    }

    /// Writes `dict`'s `operator` entry, of a SID, for the subset's string;
    /// none where it names no string a subset can write.
    fn sid_entry(&self, out: &mut impl Out, dict: &Dict<'_>, operator: Operator) {
        if let Some(sid) = dict.sid(operator)
            && self.strings.names(sid)
            && let Some(sid) = self.strings.sid(sid)
        {
            write::entry(out, [Operand::Int(i32::from(sid))], operator);
        }
    }

    /// Writes Font DICT `fd`: the source's entries in its order, each copied
    /// but a SID, written for the subset, and `Private`, written for the
    /// subset's Private DICT at `at`; an offset to a structure a Font
    /// DICT names none of, left out, and keyed by CIDs, the entries a cache
    /// keys a font's glyphs by. The one a name-keyed font keyed by CIDs is
    /// written with holds its `Private` alone.
    fn font_dict(&self, out: &mut impl Out, fd: &FontDictPlan<'_, '_>, at: u64) {
        let private = |out: &mut _| {
            if let Some(plan) = fd.private.and_then(|i| self.privates.get(i)) {
                let size = Operand::Int(int(plan.len));
                let at = Offset {
                    value: at,
                    width: fd.width,
                };
                write::entry(out, [size, at.operand()], Operator::Private);
            }
        };
        let Some(dict) = fd.dict else {
            private(out);
            return;
        };
        for (operator, span) in dict.spans() {
            match operator {
                Operator::Private => private(out),
                Operator::Charset
                | Operator::Encoding
                | Operator::CharStrings
                | Operator::FdArray
                | Operator::FdSelect
                | Operator::Ros
                | Operator::Subrs => {}
                Operator::UniqueId | Operator::Xuid | Operator::UidBase
                    if self.by_cid.is_some() => {}
                _ if operator.operands() == Operands::Sid => {
                    self.sid_entry(out, dict, operator);
                }
                _ => out.put(span),
            }
        }
    }

    /// Writes the subset as `places` lays it out.
    fn emit(&self, out: &mut Vec<u8>, places: &Places) {
        let font = self.font;
        // The header: version 1.0, of 4 bytes, and the offset size the
        // subset's length needs.
        out.extend_from_slice(&[1, 0, 4, write::off_size(places.total)]);
        let name = font.name();
        index(out, iter::once(name));
        let top = count(|out| self.top(out, places));
        write::index_head(out, 1, top, iter::once(top as usize));
        self.top(out, places);
        index(out, self.strings.iter());
        self.programs.write_global(out);
        if let Some(Err((form, _))) = self.encoding {
            self.codes.write(out, form);
        }
        if let Err((form, _)) = self.charset {
            write::charset(out, form, self.keys());
        }
        if self.cid() {
            write::fd_select(out, self.fd_select.0, self.fd_iter());
        }
        self.programs.write_glyphs(out, font, self.glyphs);
        if self.cid() {
            let lengths =
                (self.font_dicts.iter()).map(|fd| count(|out| self.font_dict(out, fd, 0)));
            let data = lengths.clone().sum();
            let fds = self.font_dicts.len() as u16;
            write::index_head(out, fds, data, lengths.map(|len| len as usize));
            let mut private = places.privates;
            for font_dict in &self.font_dicts {
                self.font_dict(out, font_dict, private);
                if let Some(plan) = font_dict.private.and_then(|i| self.privates.get(i)) {
                    private += plan.size();
                }
            }
        }
        for private in &self.privates {
            private.write(out);
            self.programs.write_local(out, private.fd);
        }
    }
}

/// Writes an INDEX of `objects` (§5): its head, then the objects. Each object
/// count is a Card16's, as the layout held it.
fn index<'b>(out: &mut Vec<u8>, objects: impl Iterator<Item = &'b [u8]> + Clone) {
    let count = objects.clone().count() as u16;
    let data = objects.clone().map(|object| object.len() as u64).sum();
    write::index_head(out, count, data, objects.clone().map(<[u8]>::len));
    for object in objects {
        out.extend_from_slice(object);
    }
}
