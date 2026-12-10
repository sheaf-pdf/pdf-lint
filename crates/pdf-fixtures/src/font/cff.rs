//! OpenType programs whose outlines are a `CFF ` table, made of a [`TrueType`]'s parts by
//! a small writer of Adobe's Technical Notes #5176 (the Compact Font Format) and #5177
//! (Type 2 charstrings): each glyph's contours drawn by lines from point to point, its
//! advance its charstring's width, and the program's other tables its own as
//! [`TrueType::tables`] writes them, but for a `maxp` of version 0.5 and a `post` of
//! version 3.0, and no `glyf`, `loca` or hinting table.
//!
//! The table is laid out in the order of #5176's §2 (Table 1), each structure right
//! after the one before, with no byte between or after: the header; the Name, Top
//! DICT, String and Global Subr INDEXes; the charset, of format 0; a CIDFont's
//! FDSelect, of format 3; the CharStrings INDEX; a CIDFont's Font DICT INDEX; and each
//! Private DICT, its Local Subr INDEX after it where it has one. A DICT writes an
//! offset in the five-byte form (Table 3), whatever its value, so a DICT's size doesn't
//! hang on where things are, and every other number in its least form; an INDEX's
//! offsets are of the least size that holds its last.

use std::collections::BTreeMap;

use super::{Glyph, OTTO, Post, TrueType, names_table, os2_table, sfnt};

/// How [`TrueType::cff_tables`] writes a program's `CFF ` table: what its glyphs are
/// named by, and whether they call subroutines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cff {
    /// What the program's glyphs are named by: names, or a CIDFont's CIDs.
    pub keying: CffKeying,
    /// Whether its glyphs call subroutines: each run of lines a contour draws, after
    /// the move to its first point, a local subroutine of its Font DICT's, one for each
    /// run of other lines, and each glyph's program ending in a call of the program's
    /// one global subroutine, an `endchar`. Else each glyph's program draws its lines
    /// and ends itself, and the program has no subroutine.
    pub subrs: bool,
}

/// What the glyphs of a [`Cff`] program are named by.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CffKeying {
    /// A name-keyed font: glyph g past `.notdef` named `g` and its number (`g1`, `g2`,
    /// ...), by a string of the font's own; one Private DICT; the Standard Encoding.
    Names,
    /// A CIDFont of Adobe-Identity-0 (§18), whose charset gives glyph g past `.notdef`
    /// the CID 2g + 1, never its GID, and whose `CIDCount` is twice its glyphs.
    Cids {
        /// How many Font DICTs it has, one at the least: glyph g takes Font DICT
        /// ⌊g / 8⌋ mod `font_dicts`, by an FDSelect of format 3 of a range each run.
        font_dicts: u8,
        /// Whether its `FontMatrix`, where it has one, is in each Font DICT and not in
        /// its Top DICT.
        matrix_in_font_dicts: bool,
    },
}

/// A contour: its points, each on the curve, each its x and its y in the program's
/// units, a composite's component's moved by its offset.
type Contour = Vec<(i32, i32)>;

/// The arguments a Type 2 charstring's stack holds at once (#5177, Appendix B).
const ARGUMENTS: usize = 48;

/// The Type 2 charstring operators the writer writes (#5177, Appendix A).
const VMOVETO: u8 = 4;
/// See [`VMOVETO`].
const RLINETO: u8 = 5;
/// See [`VMOVETO`].
const HLINETO: u8 = 6;
/// See [`VMOVETO`].
const VLINETO: u8 = 7;
/// See [`VMOVETO`].
const CALLSUBR: u8 = 10;
/// See [`VMOVETO`].
const RETURN: u8 = 11;
/// See [`VMOVETO`].
const ENDCHAR: u8 = 14;
/// See [`VMOVETO`].
const RMOVETO: u8 = 21;
/// See [`VMOVETO`].
const HMOVETO: u8 = 22;
/// See [`VMOVETO`].
const CALLGSUBR: u8 = 29;

/// Where the structures a DICT gives the offset of are in the table.
#[derive(Debug, Default)]
struct Places {
    /// The charset.
    charset: usize,
    /// A CIDFont's FDSelect.
    fd_select: usize,
    /// The CharStrings INDEX.
    charstrings: usize,
    /// A CIDFont's Font DICT INDEX.
    fd_array: usize,
    /// Each Private DICT, a name-keyed font's one.
    privates: Vec<usize>,
}

impl TrueType {
    /// Its tables as an OpenType program whose outlines are a `CFF ` table written as
    /// `cff` says, each with its tag, in order of their tags: `CFF `, its `OS/2` where
    /// it has one, `cmap`, `head`, `hhea`, `hmtx`, a `maxp` of version 0.5, `name`
    /// where it has names, and a `post` of version 3.0, which names no glyph. Each is
    /// [`TrueType::tables`]'s but `CFF `, `maxp` and `post`; it has no `glyf`, `loca`,
    /// `cvt `, `fpgm` or `prep`.
    ///
    /// Its glyphs are drawn by lines alone: a box, a contour of points on the curve and
    /// a composite's components' contours, moved by their offsets (its own outline, as
    /// a CFF glyph has no components); an empty glyph is an `endchar`. Each contour is a
    /// move to its first point from the last point of the contour before (from 0,0 for
    /// the first), then its lines, each one `hlineto`, `vlineto` or `rlineto` draws,
    /// the last back to the first left to the path's close. Each glyph's width is its
    /// advance as its `hmtx` gives it, its Private DICT's `defaultWidthX` where that's
    /// its Font DICT's glyphs' most common advance, and else its `nominalWidthX`, the
    /// next most common, and the number its charstring gives. Its name, the Name
    /// INDEX's one, is its `name` 6; its `FontBBox` is its glyphs' boxes' union; and
    /// where its units per em aren't 1000, its `FontMatrix` is 1 / units per em (cut to
    /// 17 significant digits where that doesn't end), 0, 0, the same, 0, 0, in its Top
    /// DICT, or in each Font DICT where [`CffKeying::Cids`] says.
    ///
    /// # Panics
    ///
    /// Where it has a glyph with a point off the curve, a curve the writer doesn't
    /// draw, raw glyph data, which it can't, or a composite of a glyph it hasn't or
    /// nested past 16 deep; where it has no glyph, or names no `name` 6; where a step
    /// between two points, or a width, is past what a charstring's numbers hold, ±32,767;
    /// where its glyphs are more than its names' SIDs or its CIDs, 2g + 1, reach; and
    /// for a CIDFont of no Font DICT.
    pub fn cff_tables(&self, cff: Cff) -> Vec<([u8; 4], Vec<u8>)> {
        let mut maxp = 0x0000_5000u32.to_be_bytes().to_vec();
        maxp.extend((self.glyphs.len() as u16).to_be_bytes());
        let post = Post {
            names: false,
            ..self.post
        };
        let mut tables = vec![
            (*b"CFF ", self.cff_table(cff)),
            (*b"cmap", self.cmap_table()),
            (*b"head", self.head(false)),
            (*b"hhea", self.hhea()),
            (*b"hmtx", self.hmtx()),
            (*b"maxp", maxp),
            (*b"post", self.post_table(post)),
        ];
        if let Some(os2) = &self.os2 {
            tables.push((*b"OS/2", os2_table(os2)));
        }
        if !self.names.is_empty() {
            let names: Vec<(u16, &str)> = self.names.iter().map(|(i, n)| (*i, &**n)).collect();
            tables.push((*b"name", names_table(&names)));
        }
        tables.sort_by_key(|t| t.0);
        tables
    }

    /// The program: [`TrueType::cff_tables`] in an SFNT tagged [`OTTO`].
    ///
    /// # Panics
    ///
    /// As [`TrueType::cff_tables`] does.
    pub fn build_cff(&self, cff: Cff) -> Vec<u8> {
        sfnt(OTTO, &self.cff_tables(cff))
    }

    /// Its `CFF ` table, written as `cff` says.
    fn cff_table(&self, cff: Cff) -> Vec<u8> {
        let n = self.glyphs.len();
        assert!(n > 0, "a CFF program has a glyph at the least, .notdef");
        let (font_dicts, in_font_dicts) = match cff.keying {
            CffKeying::Names => {
                // SIDs 391 on, to the 64,999 Table 2 gives a string.
                assert!(
                    n <= 64_610,
                    "{n} glyphs, more than a name-keyed font's SIDs name"
                );
                (1, false)
            }
            CffKeying::Cids {
                font_dicts,
                matrix_in_font_dicts,
            } => {
                assert!(font_dicts > 0, "a CIDFont has a Font DICT at the least");
                assert!(n <= 32_768, "{n} glyphs, past where CID 2g + 1 is a Card16");
                (usize::from(font_dicts), matrix_in_font_dicts)
            }
        };
        let cid = matches!(cff.keying, CffKeying::Cids { .. });
        let fd_of = |g: usize| (g / 8) % font_dicts;
        let Some((_, name)) = self.names.iter().find(|(id, _)| *id == 6) else {
            panic!("a CFF program's name is its name 6, and it names none");
        };

        // Each glyph's contours and advance, and each Font DICT's widths.
        let contours: Vec<Vec<Contour>> = self
            .glyphs
            .iter()
            .map(|(glyph, _)| {
                let mut contours = Vec::new();
                self.contours(glyph, (0, 0), 0, &mut contours);
                contours
            })
            .collect();
        let advances: Vec<i32> = (0..n).map(|g| self.advance(g)).collect();
        let widths: Vec<(i32, i32)> = (0..font_dicts)
            .map(|fd| widths((0..n).filter(|&g| fd_of(g) == fd).map(|g| advances[g])))
            .collect();

        // Each Font DICT's local subroutines: each run of lines its glyphs draw, once,
        // in the order they're first drawn.
        let mut local: Vec<BTreeMap<Vec<u8>, usize>> = vec![BTreeMap::new(); font_dicts];
        let mut local_order: Vec<Vec<Vec<u8>>> = vec![Vec::new(); font_dicts];
        if cff.subrs {
            for (g, glyph) in contours.iter().enumerate() {
                let fd = fd_of(g);
                for contour in glyph {
                    let lines = lines(contour);
                    if !lines.is_empty() && !local[fd].contains_key(&lines) {
                        local[fd].insert(lines.clone(), local_order[fd].len());
                        local_order[fd].push(lines);
                    }
                }
            }
        }
        let globals: Vec<Vec<u8>> = if cff.subrs {
            vec![vec![ENDCHAR]]
        } else {
            vec![]
        };

        let programs: Vec<Vec<u8>> = contours
            .iter()
            .enumerate()
            .map(|(g, glyph)| {
                let fd = fd_of(g);
                let (default, nominal) = widths[fd];
                let mut width = (advances[g] != default).then(|| advances[g] - nominal);
                let mut program = Vec::new();
                let mut at = (0, 0);
                for contour in glyph {
                    let (x, y) = contour[0];
                    moveto(width.take(), x - at.0, y - at.1, &mut program);
                    let lines = lines(contour);
                    match local[fd].get(&lines) {
                        Some(&i) => {
                            number(i as i32 - bias(local_order[fd].len()), &mut program);
                            program.push(CALLSUBR);
                        }
                        None => program.extend(lines),
                    }
                    at = contour[contour.len() - 1];
                }
                if let Some(width) = width {
                    number(width, &mut program);
                }
                if cff.subrs {
                    number(-bias(globals.len()), &mut program);
                    program.push(CALLGSUBR);
                } else {
                    program.push(ENDCHAR);
                }
                program
            })
            .collect();

        // The strings: a name-keyed font's glyph names, a CIDFont's registry and
        // ordering.
        let strings: Vec<Vec<u8>> = match cid {
            false => (1..n).map(|g| format!("g{g}").into_bytes()).collect(),
            true => vec![b"Adobe".to_vec(), b"Identity".to_vec()],
        };
        let mut charset = vec![0];
        for g in 1..n {
            let name = if cid { 2 * g + 1 } else { 390 + g };
            charset.extend((name as u16).to_be_bytes());
        }
        let mut fd_select = Vec::new();
        if cid {
            let mut ranges: Vec<(u16, u8)> = Vec::new();
            for g in 0..n {
                let fd = fd_of(g) as u8;
                if ranges.last().is_none_or(|r| r.1 != fd) {
                    ranges.push((g as u16, fd));
                }
            }
            fd_select.push(3);
            fd_select.extend((ranges.len() as u16).to_be_bytes());
            for (first, fd) in ranges {
                fd_select.extend(first.to_be_bytes());
                fd_select.push(fd);
            }
            fd_select.extend((n as u16).to_be_bytes());
        }

        // Each Private DICT, its Local Subr INDEX right after it.
        let mut privates = Vec::with_capacity(font_dicts);
        let mut subr_indexes = Vec::with_capacity(font_dicts);
        for fd in 0..font_dicts {
            let (default, nominal) = widths[fd];
            let mut private = Vec::new();
            if default != 0 {
                dict_number(default, &mut private);
                private.push(20);
            }
            if nominal != 0 {
                dict_number(nominal, &mut private);
                private.push(21);
            }
            let subrs = &local_order[fd];
            if !subrs.is_empty() {
                // The offset's five bytes and the operator's one: the INDEX after it.
                offset(private.len() + 6, &mut private);
                private.push(19);
                let bodies: Vec<Vec<u8>> = subrs
                    .iter()
                    .map(|lines| [&lines[..], &[RETURN]].concat())
                    .collect();
                subr_indexes.push(index(&bodies));
            } else {
                subr_indexes.push(Vec::new());
            }
            privates.push(private);
        }

        let matrix = matrix(self.units_per_em);
        let bbox = self
            .glyphs
            .iter()
            .filter_map(|(g, _)| self.bbox(g, 0))
            .reduce(|a, b| {
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[2].max(b[2]),
                    a[3].max(b[3]),
                ]
            })
            .unwrap_or_default();
        let top = |places: &Places| {
            let mut top = Vec::new();
            if cid {
                // ROS first (§18): Adobe-Identity-0, by the String INDEX's two.
                for v in [391, 392, 0] {
                    dict_number(v, &mut top);
                }
                top.extend([12, 30]);
                dict_number(2 * n as i32, &mut top);
                top.extend([12, 34]);
            }
            for v in bbox {
                dict_number(i32::from(v), &mut top);
            }
            top.push(5);
            if !in_font_dicts && let Some(matrix) = &matrix {
                top.extend(matrix);
            }
            offset(places.charset, &mut top);
            top.push(15);
            if cid {
                offset(places.fd_select, &mut top);
                top.extend([12, 37]);
            }
            offset(places.charstrings, &mut top);
            top.push(17);
            if cid {
                offset(places.fd_array, &mut top);
                top.extend([12, 36]);
            } else {
                dict_number(privates[0].len() as i32, &mut top);
                offset(places.privates[0], &mut top);
                top.push(18);
            }
            top
        };
        let font_dict_index = |places: &Places| {
            let dicts: Vec<Vec<u8>> = (0..font_dicts)
                .map(|fd| {
                    let mut dict = Vec::new();
                    if in_font_dicts && let Some(matrix) = &matrix {
                        dict.extend(matrix);
                    }
                    dict_number(privates[fd].len() as i32, &mut dict);
                    offset(places.privates[fd], &mut dict);
                    dict.push(18);
                    dict
                })
                .collect();
            index(&dicts)
        };

        // The layout: each structure's size first, every offset in a DICT being of
        // five bytes whatever it is, then each one's place.
        let names = index(&[name.clone().into_bytes()]);
        let strings = index(&strings);
        let globals = index(&globals);
        let charstrings = index(&programs);
        let mut places = Places {
            privates: vec![0; font_dicts],
            ..Places::default()
        };
        let top_size = index(&[top(&places)]).len();
        let fd_array_size = if cid {
            font_dict_index(&places).len()
        } else {
            0
        };
        let mut at = 4 + names.len() + top_size + strings.len() + globals.len();
        places.charset = at;
        at += charset.len();
        places.fd_select = at;
        at += fd_select.len();
        places.charstrings = at;
        at += charstrings.len();
        places.fd_array = at;
        at += fd_array_size;
        for fd in 0..font_dicts {
            places.privates[fd] = at;
            at += privates[fd].len() + subr_indexes[fd].len();
        }
        let tops = index(&[top(&places)]);
        let fd_array = if cid {
            font_dict_index(&places)
        } else {
            Vec::new()
        };
        assert_eq!((tops.len(), fd_array.len()), (top_size, fd_array_size));

        // Major 1, minor 0, a header of 4 bytes, and the size of an offset that
        // reaches the table's end.
        let mut table = vec![1, 0, 4, offset_size(at)];
        for part in [
            names,
            tops,
            strings,
            globals,
            charset,
            fd_select,
            charstrings,
            fd_array,
        ] {
            table.extend(part);
        }
        for (private, subrs) in privates.into_iter().zip(subr_indexes) {
            table.extend(private);
            table.extend(subrs);
        }
        assert_eq!(table.len(), at);
        table
    }

    /// `glyph`'s contours, moved by `by`, added to `out`: a composite's its components',
    /// `depth` deep, each moved by its offset too.
    fn contours(&self, glyph: &Glyph, by: (i32, i32), depth: u8, out: &mut Vec<Contour>) {
        let moved = |x: i16, y: i16| (i32::from(x) + by.0, i32::from(y) + by.1);
        match glyph {
            Glyph::Empty => {}
            &Glyph::Box(x0, y0, x1, y1) => {
                out.push(vec![
                    moved(x0, y0),
                    moved(x0, y1),
                    moved(x1, y1),
                    moved(x1, y0),
                ]);
            }
            Glyph::Points(points) => {
                if let Some(&(x, y, _)) = points.iter().find(|p| !p.2) {
                    panic!("a point off the curve, at {x},{y}: the CFF writer draws lines alone");
                }
                if !points.is_empty() {
                    out.push(points.iter().map(|&(x, y, _)| moved(x, y)).collect());
                }
            }
            Glyph::Composite(components) => {
                assert!(depth < 16, "a composite nested past 16 deep");
                for &(component, dx, dy) in components {
                    let Some((glyph, _)) = self.glyphs.get(usize::from(component)) else {
                        panic!("a composite of glyph {component}, which the program hasn't");
                    };
                    let by = (by.0 + i32::from(dx), by.1 + i32::from(dy));
                    self.contours(glyph, by, depth + 1, out);
                }
            }
            Glyph::Raw(_) => {
                panic!("raw glyph data: the CFF writer draws outlines, not glyf's bytes")
            }
        }
    }

    /// Glyph `g`'s advance as its `hmtx` gives it: its own, or, past its long metrics,
    /// the last of them.
    fn advance(&self, g: usize) -> i32 {
        let last = usize::from(self.long()).saturating_sub(1);
        i32::from(self.glyphs[g.min(last)].1)
    }
}

/// A Private DICT's `defaultWidthX` and `nominalWidthX` for glyphs of `advances`: the
/// most common, and the most common of the rest, the least of those as common where
/// two are; the rest's the default's where every glyph has it, and 0 for no glyph.
fn widths(advances: impl Iterator<Item = i32>) -> (i32, i32) {
    let mut counts: BTreeMap<i32, usize> = BTreeMap::new();
    for advance in advances {
        *counts.entry(advance).or_default() += 1;
    }
    // The first of the most common in the order of the advances, the least.
    let most = |counts: &BTreeMap<i32, usize>| {
        let top = counts.values().copied().max()?;
        counts.iter().find(|c| *c.1 == top).map(|c| *c.0)
    };
    let Some(default) = most(&counts) else {
        return (0, 0);
    };
    counts.remove(&default);
    (default, most(&counts).unwrap_or(default))
}

/// A move to (`dx`, `dy`) from the current point, `width` its first argument where
/// it's given: `hmoveto` where it's along x (or nowhere), `vmoveto` along y, else
/// `rmoveto`.
fn moveto(width: Option<i32>, dx: i32, dy: i32, out: &mut Vec<u8>) {
    if let Some(width) = width {
        number(width, out);
    }
    match (dx, dy) {
        (dx, 0) => {
            number(dx, out);
            out.push(HMOVETO);
        }
        (0, dy) => {
            number(dy, out);
            out.push(VMOVETO);
        }
        (dx, dy) => {
            number(dx, out);
            number(dy, out);
            out.push(RMOVETO);
        }
    }
}

/// The operators that draw `contour`'s lines from its first point to its last: each
/// run of lines along x and y by turns one `hlineto` or `vlineto` (a line of no length
/// along whichever the run takes next, or y), and each run of the others one
/// `rlineto`, each of [`ARGUMENTS`] numbers at most.
fn lines(contour: &[(i32, i32)]) -> Vec<u8> {
    let steps: Vec<(i32, i32)> = contour
        .windows(2)
        .map(|w| (w[1].0 - w[0].0, w[1].1 - w[0].1))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < steps.len() {
        let (dx, dy) = steps[i];
        let mut run = Vec::new();
        if dx == 0 || dy == 0 {
            let vertical = dx == 0;
            let mut along_y = vertical;
            while let Some(&(dx, dy)) = steps.get(i) {
                match along_y {
                    true if dx == 0 && run.len() < ARGUMENTS => run.push(dy),
                    false if dy == 0 && run.len() < ARGUMENTS => run.push(dx),
                    _ => break,
                }
                along_y = !along_y;
                i += 1;
            }
            for &v in &run {
                number(v, &mut out);
            }
            out.push(if vertical { VLINETO } else { HLINETO });
        } else {
            while let Some(&(dx, dy)) = steps.get(i) {
                if dx == 0 || dy == 0 || run.len() + 2 > ARGUMENTS {
                    break;
                }
                run.extend([dx, dy]);
                i += 1;
            }
            for &v in &run {
                number(v, &mut out);
            }
            out.push(RLINETO);
        }
    }
    out
}

/// The bias a Type 2 charstring calls a Subr INDEX of `count` subroutines with (#5176,
/// §16).
fn bias(count: usize) -> i32 {
    match count {
        0..1240 => 107,
        1240..33_900 => 1131,
        _ => 32_768,
    }
}

/// `v` as a Type 2 charstring's number in its least form (#5177, §3.2): one byte from
/// -107 to 107, two to ±1,131, and three, 28 and an `i16`, to ±32,767.
fn number(v: i32, out: &mut Vec<u8>) {
    match v {
        -107..=107 => out.push((v + 139) as u8),
        108..=1131 => out.extend([((v - 108) >> 8) as u8 + 247, (v - 108) as u8]),
        -1131..=-108 => out.extend([((-v - 108) >> 8) as u8 + 251, (-v - 108) as u8]),
        -32_768..=32_767 => {
            out.push(28);
            out.extend((v as i16).to_be_bytes());
        }
        _ => panic!("{v}, past what a charstring's integer holds"),
    }
}

/// `v` as a DICT's integer in its least form (#5176, Table 3): a charstring's three
/// forms, and 29 and an `i32`.
fn dict_number(v: i32, out: &mut Vec<u8>) {
    match v {
        -32_768..=32_767 => number(v, out),
        _ => {
            out.push(29);
            out.extend(v.to_be_bytes());
        }
    }
}

/// `at`, an offset, as a DICT's integer of five bytes, 29 and an `i32`, whatever it is.
fn offset(at: usize, out: &mut Vec<u8>) {
    let at = i32::try_from(at).expect("an offset a DICT's integer holds");
    out.push(29);
    out.extend(at.to_be_bytes());
}

/// The `FontMatrix` entry of a program of `units_per_em`, its operands and operator:
/// none where they're 1000, the default's.
fn matrix(units_per_em: u16) -> Option<Vec<u8>> {
    if units_per_em == 1000 {
        return None;
    }
    let scale = real(&reciprocal(units_per_em));
    let zero = 139;
    let mut entry = scale.clone();
    entry.extend([zero, zero]);
    entry.extend(scale);
    entry.extend([zero, zero, 12, 7]);
    Some(entry)
}

/// 1 / `units` as decimal digits: exact where they end within 17 significant digits,
/// else those 17.
fn reciprocal(units: u16) -> String {
    let units = u32::from(units);
    if units <= 1 {
        return "1".into();
    }
    let mut digits = String::from("0.");
    let (mut rest, mut significant) = (1, 0);
    while rest != 0 && significant < 17 {
        rest *= 10;
        let digit = rest / units;
        rest %= units;
        if digit != 0 || significant > 0 {
            significant += 1;
        }
        digits.push(char::from(b'0' + digit as u8));
    }
    digits
}

/// `number`, a decimal's digits, a point and a minus, as a DICT's real (#5176, Table 5):
/// 30, then a nibble each, then `f` to end them, and another where that leaves half a
/// byte.
fn real(number: &str) -> Vec<u8> {
    let mut nibbles: Vec<u8> = number
        .bytes()
        .map(|b| match b {
            b'.' => 0xA,
            b'-' => 0xE,
            digit => digit - b'0',
        })
        .collect();
    nibbles.push(0xF);
    if nibbles.len() % 2 == 1 {
        nibbles.push(0xF);
    }
    let mut out = vec![30];
    out.extend(nibbles.chunks(2).map(|n| n[0] << 4 | n[1]));
    out
}

/// An INDEX of `items` (#5176, §5): its count, and where it has any, the size of its
/// offsets, the least that holds the last, its offsets from 1 and its items.
fn index(items: &[Vec<u8>]) -> Vec<u8> {
    let count = u16::try_from(items.len()).expect("an INDEX's count is a Card16");
    let mut out = count.to_be_bytes().to_vec();
    if items.is_empty() {
        return out;
    }
    let size: usize = items.iter().map(Vec::len).sum();
    let width = offset_size(size + 1);
    out.push(width);
    let mut at = 1;
    for len in items.iter().map(Vec::len).chain([0]) {
        out.extend(&(at as u32).to_be_bytes()[4 - usize::from(width)..]);
        at += len;
    }
    for item in items {
        out.extend(item);
    }
    out
}

/// The bytes an offset of `at` needs, 1 to 4.
fn offset_size(at: usize) -> u8 {
    match at {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    }
}

#[cfg(test)]
mod tests {
    use cff_font::dict::{Number, Operator};
    use cff_font::{Budget, Fault, Font, FontSet, Index, Limits, Place};

    use super::*;
    use crate::font::{latin, sample};

    /// Each program the tests read back: `sample` at 1000 and 2048 units an em and
    /// `latin` at 1000, each name-keyed and CID-keyed of two Font DICTs, the matrix of
    /// one at 2048 in its Font DICTs too, each with and without subroutines.
    fn cases() -> Vec<(String, TrueType, Cff)> {
        let mut cases = Vec::new();
        for (name, font) in [
            ("sample-1000", sample(1000)),
            ("sample-2048", sample(2048)),
            ("latin-1000", latin(1000)),
        ] {
            let mut keyings = vec![
                CffKeying::Names,
                CffKeying::Cids {
                    font_dicts: 2,
                    matrix_in_font_dicts: false,
                },
            ];
            if font.units_per_em != 1000 {
                keyings.push(CffKeying::Cids {
                    font_dicts: 2,
                    matrix_in_font_dicts: true,
                });
            }
            for keying in keyings {
                for subrs in [false, true] {
                    let label = format!("{name} {keying:?} subrs {subrs}");
                    cases.push((label, font.clone(), Cff { keying, subrs }));
                }
            }
        }
        cases
    }

    /// The `CFF ` table of `tables`.
    fn cff_of(tables: &[([u8; 4], Vec<u8>)]) -> &[u8] {
        &tables.iter().find(|t| &t.0 == b"CFF ").unwrap().1
    }

    /// The bytes an INDEX of items of `lens` takes: two where it's empty, else its
    /// count, its offsets' size, an offset an item and one more, each of the least size
    /// that holds the last, and its items.
    fn index_size(lens: &[usize]) -> usize {
        if lens.is_empty() {
            return 2;
        }
        let data: usize = lens.iter().sum();
        3 + (lens.len() + 1) * usize::from(offset_size(data + 1)) + data
    }

    /// The lengths of `index`'s items.
    fn lens(index: &Index<'_>) -> Vec<usize> {
        index.iter().map(|item| item.len()).collect()
    }

    /// A DICT's offset operand: an integer.
    fn integer(numbers: &[Number]) -> usize {
        match numbers {
            [Number::Integer(v)] => *v as usize,
            other => panic!("{other:?} for an offset"),
        }
    }

    /// The table read back: one font, of the glyphs, names, CIDs, Font DICTs, matrix and
    /// widths `font` and `cff` give it, every glyph analysed, and nothing it reads a
    /// fault.
    fn check(label: &str, font: &TrueType, cff: Cff, data: &[u8]) {
        let mut budget = Budget::new(Limits::DEFAULT);
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let set = FontSet::read(data, &mut budget, &mut faults).unwrap();
        assert_eq!(set.font_count(), 1, "{label}");
        let read = set.font(0, &mut budget, &mut faults).unwrap();
        let n = font.glyphs.len();
        assert_eq!(read.name(), b"FixtureSans-Regular", "{label}");
        assert_eq!(read.glyph_count(), n, "{label}");
        let upem = f64::from(font.units_per_em);
        let scale = |matrix: [Number; 6]| {
            let m = matrix.map(Number::to_f64);
            assert_eq!(m[1..3], [0.0; 2], "{label}");
            assert_eq!(m[4..], [0.0; 2], "{label}");
            assert_eq!(m[0], m[3], "{label}");
            m[0]
        };
        match cff.keying {
            CffKeying::Names => {
                assert!(!read.is_cid(), "{label}");
                assert_eq!(read.ros(), None, "{label}");
                assert_eq!(read.fd_count(), 1, "{label}");
                assert_eq!(scale(read.font_matrix()), 1.0 / upem, "{label}");
                assert_eq!(read.glyph_name(0), Some(b".notdef".as_slice()));
                for g in 1..n {
                    let name = format!("g{g}");
                    assert_eq!(read.glyph_name(g as u16), Some(name.as_bytes()), "{label}");
                    let sid = read.charset().sid(g as u16).unwrap();
                    assert_eq!(read.charset().sid_to_gid(sid), Some(g as u16), "{label}");
                }
            }
            CffKeying::Cids {
                font_dicts,
                matrix_in_font_dicts,
            } => {
                assert!(read.is_cid(), "{label}");
                let ros = read.ros().unwrap();
                assert_eq!(read.string(ros.registry), Some(b"Adobe".as_slice()));
                assert_eq!(read.string(ros.ordering), Some(b"Identity".as_slice()));
                assert_eq!(ros.supplement, Number::Integer(0), "{label}");
                let count = read.top_dict().integer(Operator::CidCount);
                assert_eq!(count, Some(2 * n as i32), "{label}");
                assert_eq!(read.fd_count(), usize::from(font_dicts), "{label}");
                // The Top DICT's matrix, or the default where the Font DICTs have it.
                let top = scale(read.font_matrix());
                let in_font_dicts = matrix_in_font_dicts && upem != 1000.0;
                assert_eq!(top, if in_font_dicts { 0.001 } else { 1.0 / upem });
                for fd in 0..read.fd_count() {
                    // The entry as the DICT gives it, not its default.
                    let dict = read.font_dict(fd).unwrap();
                    match dict.get(Operator::FontMatrix) {
                        Some(matrix) => {
                            assert!(in_font_dicts, "{label}");
                            let matrix = <[Number; 6]>::try_from(matrix).unwrap();
                            assert_eq!(scale(matrix), 1.0 / upem, "{label}");
                        }
                        None => assert!(!in_font_dicts, "{label}"),
                    }
                }
                assert_eq!(read.charset().cid(0), Some(0), "{label}");
                for g in 0..n as u16 {
                    let expected = (g / 8) % u16::from(font_dicts);
                    assert_eq!(read.fd_index(g).map(u16::from), Some(expected));
                    if g > 0 {
                        assert_eq!(read.charset().cid(g), Some(2 * g + 1), "{label}");
                        assert_eq!(read.charset().cid_to_gid(2 * g + 1), Some(g));
                        // An even CID but 0 names no glyph.
                        assert_eq!(read.charset().cid_to_gid(2 * g), None, "{label}");
                    }
                }
            }
        }

        // Each glyph analysed, its width its advance; the closure of every glyph
        // keeps every subroutine the program has.
        for g in 0..n as u16 {
            let glyph = read.glyph(g, &mut budget, &mut faults).unwrap();
            let advance = f64::from(font.advance(usize::from(g)));
            assert_eq!(glyph.width().to_f64(), advance, "{label}: glyph {g}");
            assert_eq!((glyph.stems(), glyph.components()), (0, None));
        }
        let all: Vec<u16> = (0..n as u16).collect();
        let closure = read.closure(&all, &mut budget, &mut faults).unwrap();
        assert_eq!(closure.glyphs().count(), n, "{label}");
        assert_eq!(
            closure.global_subrs().count(),
            usize::from(cff.subrs),
            "{label}"
        );
        for fd in 0..read.fd_count() {
            let subrs = read.private(fd).unwrap().local_subrs();
            let count = subrs.map_or(0, |s| s.index().len());
            // Local subroutines where a glyph of the Font DICT draws a line.
            let draws = (0..n as u16).any(|g| {
                let glyph = &font.glyphs[usize::from(g)].0;
                usize::from(read.fd_index(g).unwrap()) == fd && font.bbox(glyph, 0).is_some()
            });
            assert_eq!(cff.subrs && draws, count > 0, "{label}: Font DICT {fd}");
            assert_eq!(
                closure.local_subrs(fd).count(),
                count,
                "{label}: Font DICT {fd}"
            );
        }
        assert!(closure.shared_global_subrs().next().is_none(), "{label}");
        closure.release(&mut budget);
        assert!(faults.is_empty(), "{label}: {faults:?}");

        layout(label, font, cff, &set, &read);
        read.release(&mut budget);
        assert_eq!(budget.working_used(), 0, "{label}");
    }

    /// The table laid out as the writer lays it out: each structure where its DICT
    /// says, of the size its kind and contents make it, right after the one before, and
    /// the last at the table's end.
    fn layout(label: &str, font: &TrueType, cff: Cff, set: &FontSet<'_>, read: &Font<'_>) {
        let n = font.glyphs.len();
        let cid = matches!(cff.keying, CffKeying::Cids { .. });
        let header = set.header();
        assert_eq!((header.major, header.minor, header.header_size), (1, 0, 4));
        assert_eq!(header.offset_size, offset_size(set.data().len()), "{label}");
        assert_eq!(set.names().start(), 4, "{label}");
        let indexes = [
            set.names(),
            set.top_dicts(),
            set.strings(),
            set.global_subrs(),
        ];
        for pair in indexes.windows(2) {
            assert_eq!(pair[0].end(), pair[1].start(), "{label}");
        }
        for index in indexes {
            assert_eq!(index.end() - index.start(), index_size(&lens(index)));
        }
        let strings = if cid { 2 } else { n - 1 };
        assert_eq!(set.strings().len(), strings, "{label}");
        assert_eq!(set.global_subrs().len(), usize::from(cff.subrs), "{label}");

        let top = read.top_dict();
        let mut at = set.global_subrs().end();
        assert_eq!(integer(top.get(Operator::Charset).unwrap()), at, "{label}");
        // Format 0: its format, and a Card16 a glyph past .notdef.
        at += 1 + 2 * (n - 1);
        if cid {
            assert_eq!(integer(top.get(Operator::FdSelect).unwrap()), at, "{label}");
            let font_dicts = read.fd_count();
            let runs =
                (0..n).filter(|&g| g == 0 || (g / 8) % font_dicts != ((g - 1) / 8) % font_dicts);
            // Format 3: its format, a Card16 count, a range of three bytes a run,
            // and the sentinel.
            at += 3 + 3 * runs.count() + 2;
        }
        let charstrings = read.charstrings();
        assert_eq!(integer(top.get(Operator::CharStrings).unwrap()), at);
        assert_eq!(charstrings.start(), at, "{label}");
        assert_eq!(charstrings.end() - at, index_size(&lens(charstrings)));
        at = charstrings.end();
        let mut privates = Vec::new();
        if cid {
            // The Font DICT INDEX: its DICTs, each after the one before, the last
            // ending where an INDEX of their sizes ends.
            assert_eq!(integer(top.get(Operator::FdArray).unwrap()), at, "{label}");
            let dicts: Vec<_> = (0..read.fd_count())
                .map(|fd| read.font_dict(fd).unwrap())
                .collect();
            let sizes: Vec<usize> = dicts.iter().map(|d| d.bytes().len()).collect();
            for pair in dicts.windows(2) {
                let end = pair[0].offset() + pair[0].bytes().len();
                assert_eq!(end, pair[1].offset(), "{label}");
            }
            at += index_size(&sizes);
            let last = dicts[dicts.len() - 1];
            assert_eq!(last.offset() + last.bytes().len(), at, "{label}");
            for dict in dicts {
                privates.push(dict.get(Operator::Private).unwrap());
            }
        } else {
            privates.push(top.get(Operator::Private).unwrap());
        }
        for (fd, operands) in privates.into_iter().enumerate() {
            let [Number::Integer(size), Number::Integer(offset)] = *operands else {
                panic!("{label}: Private's operands {operands:?}");
            };
            let (size, offset) = (size as usize, offset as usize);
            let private = read.private(fd).unwrap();
            assert_eq!((offset, private.dict().offset()), (at, at), "{label}: {fd}");
            assert_eq!(
                private.dict().bytes().len(),
                size,
                "{label}: Private DICT {fd}"
            );
            at += size;
            if let Some(subrs) = private.local_subrs() {
                let index = subrs.index();
                // `Subrs` counts from the Private DICT's first byte: the INDEX after it.
                let from = private.dict().integer(Operator::Subrs);
                assert_eq!(from, Some(size as i32), "{label}: Private DICT {fd}");
                assert_eq!(index.start(), at, "{label}: Private DICT {fd}");
                assert_eq!(index.end() - at, index_size(&lens(index)), "{label}");
                at = index.end();
            }
        }
        assert_eq!(set.data().len(), at, "{label}");
    }

    /// Each program's tables are the TrueType's own but `CFF `, `maxp` and `post`, with
    /// no `glyf`, `loca` or hinting table; and its `CFF ` table reads back as written.
    #[test]
    fn each_program_reads_back_as_its_truetype_draws() {
        for (label, font, cff) in cases() {
            let tables = font.cff_tables(cff);
            let tags: Vec<&[u8; 4]> = tables.iter().map(|t| &t.0).collect();
            let expected = [
                b"CFF ", b"OS/2", b"cmap", b"head", b"hhea", b"hmtx", b"maxp", b"name", b"post",
            ];
            assert_eq!(tags, expected, "{label}");
            let truetype = font.tables();
            for (tag, table) in &tables {
                let same = truetype.iter().find(|t| t.0 == *tag);
                match tag {
                    b"CFF " => assert!(same.is_none()),
                    b"maxp" => {
                        let count = (font.glyphs.len() as u16).to_be_bytes();
                        assert_eq!(table[..], [0, 0, 0x50, 0, count[0], count[1]]);
                    }
                    b"post" => {
                        let same = &same.unwrap().1;
                        assert_eq!(table[..4], [0, 3, 0, 0], "{label}");
                        assert_eq!(table[4..], same[4..32], "{label}");
                    }
                    // `head` of a short `loca`, which it is for these.
                    _ => assert_eq!(table, &same.unwrap().1, "{label}: {tag:?}"),
                }
            }
            let built = font.build_cff(cff);
            assert_eq!(built, sfnt(OTTO, &tables), "{label}");
            check(&label, &font, cff, cff_of(&tables));
        }
    }

    /// A program's `post` is of version 3.0 even where the TrueType's names its glyphs,
    /// as the `CFF ` table's charset does.
    #[test]
    fn a_post_that_names_glyphs_is_written_of_version_3() {
        let mut font = sample(1000);
        font.post.names = true;
        let tables = font.cff_tables(Cff {
            keying: CffKeying::Names,
            subrs: false,
        });
        let post = &tables.iter().find(|t| &t.0 == b"post").unwrap().1;
        assert_eq!((post[..4].to_vec(), post.len()), (vec![0, 3, 0, 0], 32));
    }

    /// A program of three glyphs past `.notdef`, then 1,500 boxes: glyph 1 a staircase
    /// of 60 lines along x and y by turns, runs of `hlineto` past 48 numbers, then 40
    /// lines along neither, runs of `rlineto` past 24 pairs, of steps of each size a
    /// charstring's number takes; glyph 2 a composite of it and `.notdef`, each moved;
    /// and the boxes each of other lines, a Subr INDEX of more than 1,239 subroutines,
    /// whose bias is 1,131, in a font of one Font DICT.
    fn long_program() -> TrueType {
        let mut long = TrueType::new(1000);
        let (mut x, mut y) = (0i16, 0i16);
        let mut points = vec![(x, y, true)];
        for i in 0..60 {
            match i % 2 {
                0 => x += 20,
                _ => y += 20,
            }
            points.push((x, y, true));
        }
        for i in 0..40i16 {
            let (dx, dy) = match i {
                0..30 => (-(1 + 2 * i), 3 * i * i + 1),
                _ => (7, -((i - 30) * 250 + 1)),
            };
            (x, y) = (x + dx, y + dy);
            points.push((x, y, true));
        }
        long.glyph(Glyph::Points(points), 1300);
        long.glyph(Glyph::Composite(vec![(1, -500, 2000), (0, 3, 4)]), 600);
        for i in 0..1500 {
            long.glyph(Glyph::Box(-20, -900, 1150 + i, 1131), 1131);
        }
        long.map('L', 1);
        long
    }

    /// A charstring's operators, each with how many numbers come before it.
    fn operators(program: &[u8]) -> Vec<(u8, usize)> {
        let (mut out, mut numbers, mut i) = (Vec::new(), 0, 0);
        while let Some(&b) = program.get(i) {
            i += match b {
                28 => 3,
                32..=246 => 1,
                247..=254 => 2,
                255 => 5,
                op => {
                    out.push((op, numbers));
                    numbers = 0;
                    i += 1;
                    continue;
                }
            };
            numbers += 1;
        }
        out
    }

    /// Programs of other Font DICT counts, of a glyph alone, and of
    /// [`long_program`]'s glyphs, read back as written.
    #[test]
    fn other_shapes_read_back_as_written() {
        let long = long_program();
        for (label, font) in [("a glyph alone", TrueType::new(2048)), ("long", long)] {
            for keying in [
                CffKeying::Names,
                CffKeying::Cids {
                    font_dicts: 1,
                    matrix_in_font_dicts: true,
                },
                CffKeying::Cids {
                    font_dicts: 255,
                    matrix_in_font_dicts: false,
                },
            ] {
                for subrs in [false, true] {
                    let cff = Cff { keying, subrs };
                    let label = format!("{label} {keying:?} subrs {subrs}");
                    check(&label, &font, cff, cff_of(&font.cff_tables(cff)));
                }
            }
        }
    }

    /// The writer's operators and numbers: each run of lines split where a
    /// charstring's stack is full, each move by its least operator, each number in its
    /// least form, and a Subr INDEX's bias by its count.
    #[test]
    fn the_writer_draws_by_the_least_operators() {
        let long = long_program();
        let mut contours = Vec::new();
        long.contours(&long.glyphs[1].0, (0, 0), 0, &mut contours);
        let ops = [(HLINETO, 48), (HLINETO, 12), (RLINETO, 48), (RLINETO, 32)];
        assert_eq!(operators(&lines(&contours[0])), ops);
        // A box from its lower left: up, across and down.
        let square = [(5, 6), (5, 9), (8, 9), (8, 6)];
        assert_eq!(operators(&lines(&square)), [(VLINETO, 3)]);
        assert_eq!(lines(&square), [142, 142, 136, VLINETO]);
        // Along x first, a line of no length taken as the run's next, then along
        // neither.
        let steps = [(0, 0), (4, 0), (4, 0), (9, 0), (9, 9), (12, 13)];
        assert_eq!(operators(&lines(&steps)), [(HLINETO, 4), (RLINETO, 2)]);

        let moved = |width, dx, dy| {
            let mut out = Vec::new();
            moveto(width, dx, dy, &mut out);
            operators(&out)
        };
        assert_eq!(moved(None, 10, 0), [(HMOVETO, 1)]);
        assert_eq!(moved(None, 0, 0), [(HMOVETO, 1)]);
        assert_eq!(moved(Some(-50), 0, -900), [(VMOVETO, 2)]);
        assert_eq!(moved(Some(3), 2, 1), [(RMOVETO, 3)]);

        let numbers = [
            (0, vec![139]),
            (107, vec![246]),
            (-107, vec![32]),
            (108, vec![247, 0]),
            (1131, vec![250, 255]),
            (-108, vec![251, 0]),
            (-1131, vec![254, 255]),
            (1132, vec![28, 4, 108]),
            (-32_768, vec![28, 0x80, 0]),
        ];
        for (v, bytes) in numbers {
            let mut out = Vec::new();
            number(v, &mut out);
            assert_eq!(out, bytes, "{v}");
            let mut dict = Vec::new();
            dict_number(v, &mut dict);
            assert_eq!(dict, bytes, "{v}");
        }
        let mut dict = Vec::new();
        dict_number(32_768, &mut dict);
        assert_eq!(dict, [29, 0, 0, 0x80, 0]);
        assert_eq!(
            (bias(1239), bias(1240), bias(33_899), bias(33_900)),
            (107, 1131, 1131, 32_768)
        );

        // The long program's subroutines: `.notdef`'s lines, glyph 1's (which glyph
        // 2 calls too) and each box's, biased 1,131.
        let cff = Cff {
            keying: CffKeying::Names,
            subrs: true,
        };
        let tables = long.cff_tables(cff);
        let mut budget = Budget::new(Limits::DEFAULT);
        let set = FontSet::read(cff_of(&tables), &mut budget, ()).unwrap();
        let read = set.font(0, &mut budget, ()).unwrap();
        let subrs = read.private(0).unwrap().local_subrs().unwrap();
        assert_eq!((subrs.index().len(), subrs.bias()), (1502, 1131));
    }

    /// The matrix's scale for other units per em: exact where its decimal ends, cut
    /// to 17 significant digits where it doesn't.
    #[test]
    fn the_matrix_is_the_reciprocal_of_the_units() {
        assert_eq!(reciprocal(2048), "0.00048828125");
        assert_eq!(reciprocal(16), "0.0625");
        assert_eq!(reciprocal(1000), "0.001");
        assert_eq!(reciprocal(3), "0.33333333333333333");
        assert_eq!(reciprocal(16_384), "0.00006103515625");
        assert_eq!(matrix(1000), None);
        assert_eq!(real("0.0625"), [30, 0x0A, 0x06, 0x25, 0xFF]);
        assert_eq!(real("-1.5"), [30, 0xE1, 0xA5, 0xFF]);
        let set = |units: u16| {
            let font = TrueType::new(units);
            let cff = Cff {
                keying: CffKeying::Names,
                subrs: false,
            };
            let data = font.cff_tables(cff).remove(0).1;
            let mut budget = Budget::new(Limits::DEFAULT);
            let read = FontSet::read(&data, &mut budget, ()).unwrap();
            let font = read.font(0, &mut budget, ()).unwrap();
            font.font_matrix()[0].to_string()
        };
        assert_eq!(set(3000), "0.00033333333333333333");
        assert_eq!(set(16_384), "0.00006103515625");
    }

    /// The writer draws lines alone: a point off the curve is refused.
    #[test]
    #[should_panic(expected = "a point off the curve, at 250,700")]
    fn a_point_off_the_curve_panics() {
        let mut font = TrueType::new(1000);
        let curve = vec![(0, 0, true), (250, 700, false), (500, 0, true)];
        font.glyph(Glyph::Points(curve), 500);
        font.build_cff(Cff {
            keying: CffKeying::Names,
            subrs: false,
        });
    }

    /// Raw glyph data has no outline the writer can draw.
    #[test]
    #[should_panic(expected = "raw glyph data")]
    fn raw_glyph_data_panics() {
        let mut font = TrueType::new(1000);
        font.glyph(Glyph::Raw(vec![0, 1, 2, 3]), 500);
        font.build_cff(Cff {
            keying: CffKeying::Cids {
                font_dicts: 1,
                matrix_in_font_dicts: false,
            },
            subrs: true,
        });
    }
}
