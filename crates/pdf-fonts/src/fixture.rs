//! Font programs built by hand, for the tests and the fuzz seeds: what a program
//! needs of each format and no more.

/// A TrueType program of 1000 units an em, its glyphs, each an outline's
/// box, as FreeType loads it unscaled:
///
/// | glyph | for | outline | advance |
/// |---|---|---|---|
/// | 0 | `.notdef` | a box, 50..450 × 0..700 | 500 |
/// | 1 | `A` | a triangle, 0..600 × 0..750 | 600 |
/// | 2 | `g` | 20..480 × -200..500, an off-curve point at 250,560 | 500 |
/// | 3 | space | empty | 250 |
/// | 4 | `B` | 100..400 × 0..300, its left side bearing 50, so drawn at 50..350 | 450 |
/// | 5 | `C` | glyph 1 moved by 100,50: 100..700 × 50..800 | 700 |
///
/// Its `cmap` (3,1) maps `A`, `B`, `C`, `g` and the space; its `head`'s box
/// is 0..700 × -200..800 and its `hhea` ascender and descender 800 and
/// -200; it names no glyph (`post` 3).
pub fn truetype_program() -> Vec<u8> {
    sfnt(&mut truetype_tables())
}

/// [`truetype_program`]'s tables, each with its tag, in order of their tags.
pub fn truetype_tables() -> Vec<([u8; 4], Vec<u8>)> {
    let rect = |x0: i16, y0: i16, x1: i16, y1: i16| {
        vec![
            (x0, y0, true),
            (x1, y0, true),
            (x1, y1, true),
            (x0, y1, true),
        ]
    };
    let glyphs = [
        simple_glyph(&rect(50, 0, 450, 700)),
        simple_glyph(&[(0, 0, true), (300, 750, true), (600, 0, true)]),
        simple_glyph(&[
            (20, -200, true),
            (480, -200, true),
            (480, 500, true),
            (250, 560, false),
            (20, 500, true),
        ]),
        Vec::new(),
        simple_glyph(&rect(100, 0, 400, 300)),
        // A composite: glyph 1, its offsets words and x and y.
        [
            &be(&[-1i16, 100, 50, 700, 800])[..],
            &be(&[0x0003, 1, 100, 50]),
        ]
        .concat(),
    ];
    let metrics: [(i16, i16); 6] = [
        (500, 50),
        (600, 0),
        (500, 20),
        (250, 0),
        (450, 50),
        (700, 100),
    ];
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for glyph in &glyphs {
        loca.extend((glyf.len() as u32).to_be_bytes());
        glyf.extend(glyph);
        glyf.resize(glyf.len().next_multiple_of(4), 0);
    }
    loca.extend((glyf.len() as u32).to_be_bytes());
    let maxp = [
        &0x0001_0000u32.to_be_bytes()[..],
        &be(&[6, 5, 1, 3, 1, 2, 0, 0, 0, 0, 0, 0, 1, 1]),
    ]
    .concat();
    let hmtx: Vec<u8> = metrics.iter().flat_map(|&(w, lsb)| be(&[w, lsb])).collect();
    vec![
        (
            *b"cmap",
            cmap(&[(0x20, 3), (0x41, 1), (0x42, 4), (0x43, 5), (0x67, 2)]),
        ),
        (*b"glyf", glyf),
        (*b"head", head()),
        (*b"hhea", hhea(6)),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"post", post_3()),
    ]
}

/// A `head` of 1000 units an em, its box 0..700 × -200..800.
fn head() -> Vec<u8> {
    [
        &0x0001_0000u32.to_be_bytes()[..],
        &0x0001_0000u32.to_be_bytes(),
        &0u32.to_be_bytes(),
        &0x5F0F_3CF5u32.to_be_bytes(),
        &be(&[0, 1000]),
        &[0; 16],
        &be(&[0, -200, 700, 800, 0, 8, 2, 1, 0]),
    ]
    .concat()
}

/// An `hhea`, its ascender and descender 800 and -200, for `metrics` glyphs' metrics.
fn hhea(metrics: i16) -> Vec<u8> {
    [
        &0x0001_0000u32.to_be_bytes()[..],
        &be(&[
            800, -200, 0, 700, 0, 0, 700, 1, 0, 0, 0, 0, 0, 0, 0, metrics,
        ]),
    ]
    .concat()
}

/// A `post` of version 3, that names no glyph.
fn post_3() -> Vec<u8> {
    [&0x0003_0000u32.to_be_bytes()[..], &[0; 28]].concat()
}

/// A `post` of version 2 naming glyphs 0 to 3, by their numbers in the standard Macintosh
/// order: `.notdef`, the space, `g` and `A`.
fn post_2() -> Vec<u8> {
    [
        &0x0002_0000u32.to_be_bytes()[..],
        &[0; 28],
        &be(&[4, 0, 3, 74, 36]),
    ]
    .concat()
}

/// What an OpenType program built by hand is told by: whether its `post` names its
/// glyphs, the other way about from its CFF, or names none, and whether it has its
/// `cmap`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OpenType {
    pub post_names: bool,
    pub cmap: bool,
}

/// An OpenType program of [`cff_program`]'s glyphs, by its charset's names (`post` 3
/// where `post_names` is false, as most have) and its standard encoding, its `cmap` (3,1)
/// mapping only `A`.
pub fn opentype_program(of: OpenType) -> Vec<u8> {
    opentype(cff_program(), of)
}

/// An OpenType program of [`cid_cff_program`]'s glyphs, as [`opentype_program`].
pub fn opentype_cid_program(of: OpenType) -> Vec<u8> {
    opentype(cid_cff_program(), of)
}

/// An `OTTO` SFNT of `cff`, a CFF of four glyphs, its advances 500.
pub fn opentype(cff: Vec<u8>, of: OpenType) -> Vec<u8> {
    let maxp = [&0x0000_5000u32.to_be_bytes()[..], &be(&[4])].concat();
    let hmtx = [500i16, 0].repeat(4);
    let post = match of.post_names {
        true => post_2(),
        false => post_3(),
    };
    let mut tables = vec![
        (*b"CFF ", cff),
        (*b"head", head()),
        (*b"hhea", hhea(4)),
        (*b"hmtx", be(&hmtx)),
        (*b"maxp", maxp),
        (*b"post", post),
    ];
    if of.cmap {
        tables.push((*b"cmap", cmap(&[(0x41, 2)])));
    }
    sfnt_tagged(*b"OTTO", &mut tables)
}

/// An `OTTO` SFNT of `cff`, a `CFF ` table of `glyphs` glyphs, and around it what an
/// OpenType program whose outlines are CFF's needs and no more: a `head` of `units`
/// units an em, an `hhea` and `hmtx` giving each glyph an advance of its own, from a
/// quarter of an em to the whole of one, a `maxp` of version 0.5 counting them, a
/// `post` of version 3, a `cmap` (3,1) mapping the printable ASCII characters, from the
/// space, to glyphs 1 to 95, whatever the program holds, and, where `fs_type` is some,
/// an `OS/2` of version 0 of that licence.
#[cfg(feature = "embed")]
pub fn opentype_around(cff: Vec<u8>, glyphs: u16, units: u16, fs_type: Option<u16>) -> Vec<u8> {
    let mut head = head();
    head[18..20].copy_from_slice(&units.to_be_bytes());
    let maxp = [&0x0000_5000u32.to_be_bytes()[..], &glyphs.to_be_bytes()].concat();
    let advance = |glyph: u16| {
        let thousandths = 250 + (u32::from(glyph) * 89) % 751;
        (thousandths * u32::from(units) / 1000) as i16
    };
    let hmtx: Vec<i16> = (0..glyphs).flat_map(|g| [advance(g), 0]).collect();
    let printable: Vec<(u16, u16)> = (0x20..0x7F).zip(1..).collect();
    let mut tables = vec![
        (*b"CFF ", cff),
        (*b"cmap", cmap(&printable)),
        (*b"head", head),
        // The metrics' count a word, past 32,767 as its bits are.
        (*b"hhea", hhea(glyphs as i16)),
        (*b"hmtx", be(&hmtx)),
        (*b"maxp", maxp),
        (*b"post", post_3()),
    ];
    if let Some(fs_type) = fs_type {
        // Its version, average width, weight, width and licence; then nothing but
        // its typographic and Windows heights.
        let mut os2 = be(&[0, 500, 400, 5, fs_type as i16]);
        os2.resize(68, 0);
        os2.extend(be(&[800, -200, 0, 800, 200]));
        tables.push((*b"OS/2", os2));
    }
    sfnt_tagged(*b"OTTO", &mut tables)
}

/// Big-endian 16-bit numbers.
fn be(values: &[i16]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_be_bytes()).collect()
}

/// A simple glyph of one contour through `points`, each its x, its y and
/// whether it's on the curve, its coordinates each a word.
fn simple_glyph(points: &[(i16, i16, bool)]) -> Vec<u8> {
    let xs = points.iter().map(|p| p.0);
    let ys = points.iter().map(|p| p.1);
    let bbox = [
        xs.clone().min(),
        ys.clone().min(),
        xs.clone().max(),
        ys.clone().max(),
    ]
    .map(Option::unwrap_or_default);
    let mut glyph = be(&[
        1,
        bbox[0],
        bbox[1],
        bbox[2],
        bbox[3],
        points.len() as i16 - 1,
        0,
    ]);
    glyph.extend(points.iter().map(|p| u8::from(p.2)));
    let mut last = (0, 0);
    let mut x = Vec::new();
    let mut y = Vec::new();
    for &(px, py, _) in points {
        x.push(px - last.0);
        y.push(py - last.1);
        last = (px, py);
    }
    glyph.extend(be(&x));
    glyph.extend(be(&y));
    glyph
}

/// A `cmap` of one (3,1) subtable of format 4 mapping each code point to
/// its glyph, a segment each.
fn cmap(map: &[(u16, u16)]) -> Vec<u8> {
    let segments = map.len() + 1;
    let ends: Vec<u16> = map.iter().map(|m| m.0).chain([0xFFFF]).collect();
    let deltas: Vec<u16> = map
        .iter()
        .map(|m| m.1.wrapping_sub(m.0))
        .chain([1])
        .collect();
    let mut table: Vec<u8> = Vec::new();
    let length = 16 + segments * 8;
    for v in [4, length as u16, 0, (segments * 2) as u16, 0, 0, 0] {
        table.extend(v.to_be_bytes());
    }
    for v in ends.iter().chain([&0]).chain(&ends).chain(&deltas) {
        table.extend(v.to_be_bytes());
    }
    table.extend(vec![0; segments * 2]);
    [&[0, 0, 0, 1, 0, 3, 0, 1, 0, 0, 0, 12][..], &table].concat()
}

/// A TrueType SFNT of `tables`, in order of their tags.
pub fn sfnt(tables: &mut [([u8; 4], Vec<u8>)]) -> Vec<u8> {
    sfnt_tagged(0x0001_0000u32.to_be_bytes(), tables)
}

/// An SFNT of `tables`, in order of their tags, its format's tag `tag`.
fn sfnt_tagged(tag: [u8; 4], tables: &mut [([u8; 4], Vec<u8>)]) -> Vec<u8> {
    tables.sort_by_key(|t| t.0);
    let n = tables.len() as u16;
    let mut out = [&tag[..], &be(&[n as i16, 0, 0, 0])].concat();
    let mut offset = 12 + 16 * tables.len();
    let mut data = Vec::new();
    for (tag, table) in tables.iter() {
        out.extend(tag);
        out.extend(0u32.to_be_bytes());
        out.extend((offset as u32).to_be_bytes());
        out.extend((table.len() as u32).to_be_bytes());
        data.extend(table);
        data.resize(data.len().next_multiple_of(4), 0);
        offset = 12 + 16 * tables.len() + data.len();
    }
    out.extend(data);
    out
}

/// A bare CFF program (`/FontFile3 /Type1C`) of 1000 units an em, its
/// glyphs `.notdef` and the space empty, `A` and `g` [`truetype_program`]'s
/// outlines (its `g`'s off-curve point two control points of a curve, at
/// 380,560 and 250,560), by its charset's names, in the standard
/// encoding; its `FontBBox` 0..600 × -200..750.
pub fn cff_program() -> Vec<u8> {
    cff(&[vec![14], vec![14], cff_a(), cff_g()], &[1, 34, 72], &[])
}

/// A CFF dictionary's real number, as its digits are written.
fn real(number: &str) -> Vec<u8> {
    let nibble = |c: char| match c {
        '.' => 0xa,
        '-' => 0xe,
        digit => digit.to_digit(10).unwrap() as u8,
    };
    let mut nibbles: Vec<u8> = number.chars().map(nibble).collect();
    nibbles.push(0xf);
    nibbles.push(0xf);
    let bytes = nibbles.as_chunks::<2>().0.iter().map(|n| n[0] << 4 | n[1]);
    std::iter::once(30).chain(bytes).collect()
}

/// A CFF glyph's charstring: `A`, [`truetype_program`]'s outline.
fn cff_a() -> Vec<u8> {
    [
        cs(&[0, 0]),
        vec![21],
        cs(&[300, 750]),
        vec![5],
        cs(&[300, -750]),
        vec![5, 14],
    ]
    .concat()
}

/// A CFF glyph's charstring: `g`, [`truetype_program`]'s outline.
fn cff_g() -> Vec<u8> {
    [
        cs(&[20, -200]),
        vec![21],
        cs(&[460, 0]),
        vec![5],
        cs(&[0, 700]),
        vec![5],
        cs(&[-100, 60, -130, 0, -130, -60]),
        vec![8, 14],
    ]
    .concat()
}

/// A CID-keyed CFF (`/FontFile3 /CIDFontType0C`) of 1000 units an em: glyph 0 `.notdef`,
/// empty, glyph 1 `A` and glyph 2 `g`, its charset giving both CID 5; glyph 3 `A` as
/// CID 7.
pub fn cid_cff_program() -> Vec<u8> {
    cid_cff_with(None, None)
}

/// [`cid_cff_program`] with a `/FontMatrix` of these numbers in its top dictionary and
/// in its font dictionary.
pub fn cid_cff_with(top_matrix: Option<[&str; 6]>, font_matrix: Option<[&str; 6]>) -> Vec<u8> {
    let index = |items: &[Vec<u8>]| -> Vec<u8> {
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        out.push(4);
        let mut at = 1u32;
        for item in items.iter().map(|i| i.len() as u32).chain([0]) {
            out.extend(at.to_be_bytes());
            at += item;
        }
        out.extend(items.concat());
        out
    };
    let int = |v: usize| [&[29u8][..], &(v as i32).to_be_bytes()].concat();
    let header = [1u8, 0, 4, 4];
    let names = index(&[b"Fix".to_vec()]);
    let strings = index(&[b"Adobe".to_vec(), b"Identity".to_vec()]);
    let globals = vec![0u8, 0];
    let charset: Vec<u8> = [0u8, 0, 5, 0, 5, 0, 7].to_vec();
    let fd_select: Vec<u8> = vec![0, 0, 0, 0, 0];
    let glyphs = index(&[vec![14], cff_a(), cff_g(), cff_a()]);
    let private = [cs(&[0]), vec![21]].concat();
    let matrix = |numbers: Option<[&str; 6]>| match numbers {
        Some(numbers) => [numbers.map(real).concat(), vec![12, 7]].concat(),
        None => Vec::new(),
    };
    let font_dict = |private_at: usize| {
        [
            matrix(font_matrix),
            int(private.len()),
            int(private_at),
            vec![18],
        ]
        .concat()
    };
    let top = |charset_at: usize, select_at: usize, glyphs_at: usize, array_at: usize| {
        [
            int(391),
            int(392),
            int(0),
            vec![12, 30],
            matrix(top_matrix),
            int(charset_at),
            vec![15],
            int(select_at),
            vec![12, 37],
            int(glyphs_at),
            vec![17],
            int(array_at),
            vec![12, 36],
        ]
        .concat()
    };
    let top_len = index(&[top(0, 0, 0, 0)]).len();
    let charset_at = header.len() + names.len() + top_len + strings.len() + globals.len();
    let select_at = charset_at + charset.len();
    let glyphs_at = select_at + fd_select.len();
    let private_at = glyphs_at + glyphs.len();
    let array_at = private_at + private.len();
    [
        &header[..],
        &names,
        &index(&[top(charset_at, select_at, glyphs_at, array_at)]),
        &strings,
        &globals,
        &charset,
        &fd_select,
        &glyphs,
        &private,
        &index(&[font_dict(private_at)]),
    ]
    .concat()
}

/// A bare CFF whose `A` calls its first subroutine, each of whose
/// `levels` calls the next eight times, the last drawing a line: at ten,
/// its work past any glyph's fuel.
pub fn heavy_cff_program(levels: i32) -> Vec<u8> {
    let leaf = [cs(&[10, 10]), vec![5, 11]].concat();
    let a = [cs(&[0, 0]), vec![21], cs(&[-107]), vec![10, 14]].concat();
    nested_cff(levels, leaf, a)
}

/// [`heavy_cff_program`] whose last level moves nowhere and whose `A` draws one
/// line once they've run: its operations can pass read-fonts' bound with few
/// points and a box to tell. At six levels, about 210,000 operations; at seven,
/// 1.68 million.
pub fn moving_cff_program(levels: i32) -> Vec<u8> {
    let leaf = [cs(&[0, 0]), vec![21, 11]].concat();
    let a = [
        cs(&[0, 0]),
        vec![21],
        cs(&[-107]),
        vec![10],
        cs(&[10, 10]),
        vec![5, 14],
    ]
    .concat();
    nested_cff(levels, leaf, a)
}

/// A bare CFF whose `A` is `moves` of a `hmoveto` in a row, then its end: `2 * moves + 1`
/// operations, with no subroutine.
pub fn long_cff_program(moves: usize) -> Vec<u8> {
    let a = [[139, 22].repeat(moves), vec![14]].concat();
    cff(&[vec![14], vec![14], a], &[1, 34], &[])
}

/// A bare CFF of `a`, as its `A`, and `levels` subroutines, each calling the next
/// eight times, the last `leaf`.
fn nested_cff(levels: i32, leaf: Vec<u8>, a: Vec<u8>) -> Vec<u8> {
    let subrs: Vec<Vec<u8>> = (0..levels)
        .map(|k| match k + 1 == levels {
            true => leaf.clone(),
            false => [cs(&[k + 1 - 107]), vec![10]]
                .concat()
                .repeat(8)
                .into_iter()
                .chain([11])
                .collect(),
        })
        .collect();
    cff(&[vec![14], vec![14], a], &[1, 34], &subrs)
}

/// A TrueType program whose glyph 0 is a composite of glyph 1 fifty
/// times, glyph 1 of glyph 2 fifty times, and so on to glyph 6, a
/// triangle: 50⁶ glyphs drawn for one.
pub fn composite_bomb_program() -> Vec<u8> {
    let component = |glyph: i16| be(&[0x0023, glyph, 0, 0]);
    let mut glyphs: Vec<Vec<u8>> = (1..7)
        .map(|next| {
            let mut glyph = be(&[-1, 0, 0, 600, 750]);
            for _ in 0..49 {
                glyph.extend(component(next));
            }
            // The last component, without MORE_COMPONENTS.
            glyph.extend(be(&[0x0003, next, 0, 0]));
            glyph
        })
        .collect();
    glyphs.push(simple_glyph(&[
        (0, 0, true),
        (300, 750, true),
        (600, 0, true),
    ]));
    composite_font(&glyphs)
}

/// A TrueType program whose glyph 0 is a composite of glyph 1 `groups` times, of
/// glyph 2 `leaves` times and of glyph 3 `empties` times; glyph 1 is of glyph 2 fifty
/// times, glyph 2 a triangle, glyph 3 empty. So `51 * groups + leaves` components
/// that aren't empty, nested, in few bytes.
pub fn composite_of_program(groups: usize, leaves: usize, empties: usize) -> Vec<u8> {
    let of = |glyph: i16, times: usize| {
        let mut components = be(&[0x0023, glyph, 0, 0]).repeat(times);
        components.extend(be(&[0x0003, 2, 0, 0]));
        components
    };
    let mut root = be(&[-1, 0, 0, 600, 750]);
    root.extend(be(&[0x0023, 1, 0, 0]).repeat(groups));
    root.extend(be(&[0x0023, 3, 0, 0]).repeat(empties));
    // The last component, without MORE_COMPONENTS, is one of the leaves.
    root.extend(of(2, leaves - 1));
    let mut group = be(&[-1, 0, 0, 600, 750]);
    group.extend(of(2, 49));
    let triangle = simple_glyph(&[(0, 0, true), (300, 750, true), (600, 0, true)]);
    composite_font(&[root, group, triangle, Vec::new()])
}

/// A TrueType program of `glyphs`, as they're given.
fn composite_font(glyphs: &[Vec<u8>]) -> Vec<u8> {
    let count = glyphs.len() as i16;
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for glyph in glyphs {
        loca.extend((glyf.len() as u32).to_be_bytes());
        glyf.extend(glyph);
        glyf.resize(glyf.len().next_multiple_of(4), 0);
    }
    loca.extend((glyf.len() as u32).to_be_bytes());
    let head = [
        &0x0001_0000u32.to_be_bytes()[..],
        &0x0001_0000u32.to_be_bytes(),
        &0u32.to_be_bytes(),
        &0x5F0F_3CF5u32.to_be_bytes(),
        &be(&[0, 1000]),
        &[0; 16],
        &be(&[0, 0, 600, 750, 0, 8, 2, 1, 0]),
    ]
    .concat();
    let hhea = [
        &0x0001_0000u32.to_be_bytes()[..],
        &be(&[800, -200, 0, 600, 0, 0, 600, 1, 0, 0, 0, 0, 0, 0, 0, count]),
    ]
    .concat();
    let maxp = [
        &0x0001_0000u32.to_be_bytes()[..],
        &be(&[count, 3, 1, 3, 1, 2, 0, 0, 0, 0, 0, 0, 50, 7]),
    ]
    .concat();
    let hmtx = be(&[600, 0].repeat(glyphs.len()));
    sfnt(&mut [
        (*b"glyf", glyf),
        (*b"head", head),
        (*b"hhea", hhea),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
    ])
}

/// A CFF of `charstrings`, `sids` its glyphs' names after `.notdef`, and
/// `subrs` its local subroutines.
fn cff(charstrings: &[Vec<u8>], sids: &[u16], subrs: &[Vec<u8>]) -> Vec<u8> {
    cff_with(charstrings, sids, subrs, &[], 1)
}

/// A bare CFF of `charstrings`, named by `sids`, its Private DICT's local subroutines
/// `subrs`: its Top DICT's first entries `first`, then its box and where its charset,
/// charstrings and Private DICT are; and `fonts` fonts in its set, each that one, named
/// `Fix`.
pub fn cff_with(
    charstrings: &[Vec<u8>],
    sids: &[u16],
    subrs: &[Vec<u8>],
    first: &[u8],
    fonts: usize,
) -> Vec<u8> {
    let index = |items: &[Vec<u8>]| -> Vec<u8> {
        if items.is_empty() {
            return vec![0, 0];
        }
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        out.push(4);
        let mut at = 1u32;
        for item in items.iter().map(|i| i.len() as u32).chain([0]) {
            out.extend(at.to_be_bytes());
            at += item;
        }
        out.extend(items.concat());
        out
    };
    // Operands of five bytes each, so the dictionary's size doesn't depend
    // on them.
    let int = |v: i32| [&[29u8][..], &v.to_be_bytes()].concat();
    let private = match subrs.is_empty() {
        true => [cs(&[0]), vec![21]].concat(),
        // Its subroutines just after it, 8 bytes on.
        false => [int(8), vec![19], cs(&[0]), vec![21]].concat(),
    };
    // Its box, then where its charset, charstrings and private dictionary
    // are.
    let top = |charset: usize, charstrings: usize, private_at: usize| {
        let at = |v: usize| int(v as i32);
        let small = |v: i16| [&[28u8][..], &v.to_be_bytes()].concat();
        let bbox = [small(0), small(-200), small(600), small(750), vec![5]].concat();
        let private = [int(private.len() as i32), at(private_at), vec![18]].concat();
        [
            first.to_vec(),
            bbox,
            at(charset),
            vec![15],
            at(charstrings),
            vec![17],
            private,
        ]
        .concat()
    };
    let header = [1u8, 0, 4, 4];
    let names = index(&vec![b"Fix".to_vec(); fonts]);
    let top_at = header.len() + names.len();
    let tops = index(&vec![top(0, 0, 0); fonts]).len();
    let after_top = top_at + tops + index(&[]).len() + index(&[]).len();
    let charset: Vec<u8> = [
        &[0u8][..],
        &sids
            .iter()
            .flat_map(|s| s.to_be_bytes())
            .collect::<Vec<_>>(),
    ]
    .concat();
    let charstrings_at = after_top + charset.len();
    let glyphs = index(charstrings);
    let private_at = charstrings_at + glyphs.len();
    let top = top(after_top, charstrings_at, private_at);
    [
        &header[..],
        &names,
        &index(&vec![top; fonts]),
        &index(&[]),
        &index(&[]),
        &charset,
        &glyphs,
        &private,
        &index(subrs),
    ]
    .concat()
}

/// A bare CFF of `glyphs` glyphs, 3 at the least, whose glyph 1 a cut keeps only with
/// its last glyph: glyph 1's charstring is 65,535 bytes and calls local subroutines 0
/// and 1 once each, by numbers of a byte; subroutine 1 calls each of the 216 after it
/// twice; the last glyph calls 0 and 1 a hundred times each; and the glyphs between
/// are empty. Cut whole, or with the last glyph, 0 and 1 are the most called and keep
/// numbers of a byte; cut to glyph 1 without it, the 216 are, 0 and 1 are numbered
/// after them, by two bytes each (Technical Note #5176, §16), and glyph 1 is two bytes
/// past the 65,535 a charstring may be.
#[cfg(all(test, feature = "embed"))]
pub fn renumbered_past_cff(glyphs: u16) -> Vec<u8> {
    let call = |subr: i32| [cs(&[subr - 107]), vec![10]].concat();
    let moved = [cs(&[0, 0]), vec![21]].concat();
    let long = [
        moved.clone(),
        [cs(&[0, 0]), vec![5]].concat().repeat(21_839),
        [cs(&[0, 0, 0, 0]), vec![5]].concat().repeat(2),
        call(0),
        call(1),
        vec![14],
    ]
    .concat();
    assert_eq!(long.len(), 65_535);
    let many = [moved, call(0).repeat(100), call(1).repeat(100), vec![14]].concat();
    let mut charstrings = vec![vec![14], long];
    charstrings.resize(usize::from(glyphs) - 1, vec![14]);
    charstrings.push(many);
    let others: Vec<u8> = (2..218).flat_map(|subr| call(subr).repeat(2)).collect();
    let mut subrs = vec![vec![11], [others, vec![11]].concat()];
    subrs.resize(218, vec![11]);
    let sids: Vec<u16> = (1..glyphs).collect();
    cff_with(&charstrings, &sids, &subrs, &[], 1)
}

/// A bare CFF of `glyphs` glyphs, 4 at the least, in the Standard Encoding, whose glyph
/// 1, `Agrave`, is an accented character (`seac`, Technical Note #5177, Appendix C) of
/// `A` and `grave`, by their codes 0x41 and 0xC1, the accent placed at (-400, 600);
/// and whose last two glyphs are its components, `grave` 140 by 520 and `A` 120 by
/// 510, each a rectangle from its origin, so only the charset's end names them. The
/// glyphs between are empty, each named by a name of its own: the standard strings'
/// in order, then the String INDEX's.
#[cfg(all(test, feature = "programs"))]
pub fn seac_cff_program(glyphs: u16) -> Vec<u8> {
    // Standard strings' SIDs (Technical Note #5176, Appendix A).
    const A: u16 = 34;
    const GRAVE: u16 = 124;
    const AGRAVE: u16 = 174;
    const STANDARD: u16 = 391;
    assert!(glyphs >= 4, "a seac font has its components");
    let index = |items: &[Vec<u8>]| -> Vec<u8> {
        if items.is_empty() {
            return vec![0, 0];
        }
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        out.push(4);
        let mut at = 1u32;
        for item in items.iter().map(|i| i.len() as u32).chain([0]) {
            out.extend(at.to_be_bytes());
            at += item;
        }
        out.extend(items.concat());
        out
    };
    let int = |v: usize| [&[29u8][..], &(v as i32).to_be_bytes()].concat();
    let rectangle = |w: i32, h: i32| [cs(&[0, 0]), vec![21], cs(&[w, 0, 0, h, -w, 0]), vec![5, 14]];
    let fillers: Vec<u16> = (1..=u16::MAX)
        .filter(|sid| ![A, GRAVE, AGRAVE].contains(sid))
        .take(usize::from(glyphs) - 4)
        .collect();
    let strings: Vec<Vec<u8>> = (fillers.iter())
        .filter(|&&sid| sid >= STANDARD)
        .map(|sid| format!("f{sid}").into_bytes())
        .collect();
    let sids = [&[AGRAVE][..], &fillers, &[GRAVE, A]].concat();
    let mut charstrings = vec![vec![14], [cs(&[-400, 600, 0x41, 0xC1]), vec![14]].concat()];
    charstrings.extend(fillers.iter().map(|_| vec![14]));
    charstrings.extend([rectangle(140, 520).concat(), rectangle(120, 510).concat()]);
    let charset: Vec<u8> = std::iter::once(0)
        .chain(sids.iter().flat_map(|sid| sid.to_be_bytes()))
        .collect();
    // nominalWidthX 0.
    let private = [cs(&[0]), vec![21]].concat();
    let top = |charset_at: usize, charstrings_at: usize, private_at: usize| {
        [
            int(charset_at),
            vec![15],
            int(charstrings_at),
            vec![17],
            int(private.len()),
            int(private_at),
            vec![18],
        ]
        .concat()
    };
    let header = [1u8, 0, 4, 4];
    let names = index(&[b"Fix".to_vec()]);
    let strings = index(&strings);
    let globals = index(&[]);
    let charset_at = header.len() + names.len() + index(&[top(0, 0, 0)]).len();
    let charset_at = charset_at + strings.len() + globals.len();
    let charstrings_at = charset_at + charset.len();
    let charstrings = index(&charstrings);
    let private_at = charstrings_at + charstrings.len();
    let top = index(&[top(charset_at, charstrings_at, private_at)]);
    [
        &header[..],
        &names,
        &top,
        &strings,
        &globals,
        &charset,
        &charstrings,
        &private,
    ]
    .concat()
}

/// A Type 1 program (`/FontFile`): clear text, then its private dictionary
/// and charstrings encrypted (`eexec`, `lenIV` 4), its glyphs and box
/// [`cff_program`]'s, `g`'s side bearing 20, in the standard encoding.
pub fn type1_program() -> Vec<u8> {
    type1_of("g")
}

/// [`type1_program`], its `g` by another name.
pub fn type1_of(g: &str) -> Vec<u8> {
    let charstring = |sbw: [i32; 2], ops: Vec<u8>| -> Vec<u8> {
        let plain = [vec![0; 4], cs(&sbw), vec![13], ops, vec![14]].concat();
        encrypt(&plain, 4330)
    };
    let glyphs = [
        (".notdef", charstring([0, 500], Vec::new())),
        ("space", charstring([0, 250], Vec::new())),
        (
            "A",
            charstring(
                [0, 600],
                [
                    cs(&[0, 0]),
                    vec![21],
                    cs(&[300, 750]),
                    vec![5],
                    cs(&[300, -750]),
                    vec![5, 9],
                ]
                .concat(),
            ),
        ),
        (
            g,
            charstring(
                [20, 500],
                [
                    cs(&[0, -200]),
                    vec![21],
                    cs(&[460, 0]),
                    vec![5],
                    cs(&[0, 700]),
                    vec![5],
                    cs(&[-100, 60, -130, 0, -130, -60]),
                    vec![8, 9],
                ]
                .concat(),
            ),
        ),
    ];
    let mut private = b"dup /Private 8 dict dup begin\n\
        /RD{string currentfile exch readstring pop}executeonly def\n\
        /ND{noaccess def}executeonly def\n\
        /NP{noaccess put}executeonly def\n\
        /BlueValues [] def\n/MinFeature {16 16} def\n/password 5839 def\n/lenIV 4 def\n\
        2 index /CharStrings 4 dict dup begin\n"
        .to_vec();
    for (name, data) in glyphs {
        private.extend(format!("/{name} {} RD ", data.len()).bytes());
        private.extend(data);
        private.extend(b" ND\n");
    }
    private.extend(b"end\nend\nreadonly put\nnoaccess put\ndup/FontName get exch definefont pop\nmark currentfile closefile\n");
    let clear = b"%!PS-AdobeFont-1.0: Fix 001.000\n\
        11 dict begin\n/FontName /Fix def\n/PaintType 0 def\n/FontType 1 def\n\
        /FontMatrix [0.001 0 0 0.001 0 0] readonly def\n/Encoding StandardEncoding def\n\
        /FontBBox {0 -200 600 750} readonly def\ncurrentdict end\ncurrentfile eexec\n";
    [
        &clear[..],
        &encrypt(&[&[0u8; 4][..], &private].concat(), 55665),
    ]
    .concat()
}

/// [`type1_program`] with `n` integers in a row in its clear text.
pub fn type1_integers_program(n: usize) -> Vec<u8> {
    let program = type1_program();
    let at = program.windows(4).position(|w| w == b"/Pai").unwrap();
    [&program[..at], "1 ".repeat(n).as_bytes(), &program[at..]].concat()
}

/// A Type 1 program of `clear` in its clear text and glyphs given as their names and
/// plain charstrings, none encrypted (`lenIV` -1), `/Encoding` left to `clear`.
pub fn type1_with<'a>(
    clear: &[u8],
    glyphs: impl IntoIterator<Item = (&'a str, Vec<u8>)>,
) -> Vec<u8> {
    let mut private = b"dup /Private 8 dict dup begin\n/lenIV -1 def\n\
        2 index /CharStrings 4 dict dup begin\n"
        .to_vec();
    for (name, data) in glyphs {
        private.extend(format!("/{name} {} RD ", data.len()).bytes());
        private.extend(data);
        private.extend(b" ND\n");
    }
    private.extend(b"end\nend\n");
    type1_private(clear, &private)
}

/// A Type 1 program of `clear` in its clear text and `private` encrypted after it.
pub fn type1_private(clear: &[u8], private: &[u8]) -> Vec<u8> {
    [
        &b"%!PS-AdobeFont-1.0: Fix 001.000\n11 dict begin\n/FontName /Fix def\n\
           /FontMatrix [0.001 0 0 0.001 0 0] readonly def\n"[..],
        clear,
        b"\ncurrentdict end\ncurrentfile eexec\n",
        &encrypt(&[&[0u8; 4][..], private].concat(), 55665),
    ]
    .concat()
}

/// A Type 1 charstring of a width of 500 that draws nothing.
pub fn type1_empty_glyph() -> Vec<u8> {
    [cs(&[0, 500]), vec![13, 14]].concat()
}

/// A Type 1 program of `n` glyphs, each named by `name`'s number, and an `/Encoding` of
/// `n` names, none of them a glyph's, each of which read-fonts looks for among them all.
pub fn type1_lookups_program(n: usize) -> Vec<u8> {
    let names: Vec<String> = (0..n).map(|g| format!("g{g}")).collect();
    let empty = type1_empty_glyph();
    let clear = format!("/Encoding [{}] def", "/nope ".repeat(n));
    type1_with(
        clear.as_bytes(),
        (names.iter()).map(|name| (name.as_str(), empty.clone())),
    )
}

/// [`type1_program`] whose `/FontBBox` has a number with two signs, `--32768`: a parser
/// that takes both overflows as it makes the number.
pub fn doubled_sign_type1_program() -> Vec<u8> {
    let program = type1_program();
    let bbox = b"/FontBBox {0 -200 600 750}";
    let at = program.windows(bbox.len()).position(|w| w == bbox).unwrap();
    let doubled = b"/FontBBox {5 --32768 989 775}";
    [&program[..at], doubled, &program[at + bbox.len()..]].concat()
}

/// A Type 1 program whose `A` rolls two values by the least shift a 32-bit number holds,
/// `0x80000000`, as a charstring's five-byte number: a parser that negates the shift as
/// it's written overflows.
pub fn rolling_type1_program() -> Vec<u8> {
    let roll = [cs(&[1, 2, 2]), vec![255, 0x80, 0, 0, 0, 12, 30]].concat();
    let a = [cs(&[0, 500]), vec![13], roll, vec![14]].concat();
    type1_with(
        b"/Encoding StandardEncoding def",
        [(".notdef", type1_empty_glyph()), ("A", a)],
    )
}

/// A Type 1 program of `A`, `glyphs` glyphs, `B` and `C`, `A` accented `accents` times
/// over, by `seac`, of `B` and `C`: each time, read-fonts looks each of them up among all
/// the glyphs by their names, to the last.
pub fn type1_accents_program(glyphs: usize, accents: usize) -> Vec<u8> {
    let names: Vec<String> = (0..glyphs).map(|g| format!("g{g}")).collect();
    let empty = type1_empty_glyph();
    let accented = [
        cs(&[0, 500]),
        vec![13],
        [cs(&[0, 0, 0, 66, 67]), vec![12, 6]]
            .concat()
            .repeat(accents),
        vec![14],
    ]
    .concat();
    let rest = names.iter().map(|name| (name.as_str(), empty.clone()));
    let ends = [("B", empty.clone()), ("C", empty.clone())];
    type1_with(
        b"/Encoding StandardEncoding def",
        [(".notdef", empty.clone()), ("A", accented)]
            .into_iter()
            .chain(rest)
            .chain(ends),
    )
}

/// An OpenType program of [`truetype_program`]'s tables but `glyf`, [`cff_program`]
/// its `CFF `, and its `loca` empty, its record's offset past the end of
/// the program and of every other table's.
pub fn loca_past_end_program() -> Vec<u8> {
    let program = truetype_program();
    let at = |at: usize| u32::from_be_bytes(program[at..at + 4].try_into().unwrap()) as usize;
    let records =
        (0..usize::from(u16::from_be_bytes([program[4], program[5]]))).map(|i| 12 + 16 * i);
    let mut tables: Vec<([u8; 4], Vec<u8>)> = records
        .map(|r| {
            let tag: [u8; 4] = program[r..r + 4].try_into().unwrap();
            (tag, program[at(r + 8)..at(r + 8) + at(r + 12)].to_vec())
        })
        .filter(|(tag, _)| tag != b"glyf")
        .map(|(tag, table)| (tag, if &tag == b"loca" { Vec::new() } else { table }))
        .chain([(*b"CFF ", cff_program())])
        .collect();
    let mut out = sfnt_tagged(*b"OTTO", &mut tables);
    let loca = (0..tables.len())
        .map(|i| 12 + 16 * i)
        .find(|&r| &out[r..r + 4] == b"loca")
        .unwrap();
    out[loca + 8..loca + 12].copy_from_slice(&0xFFFF_FF00u32.to_be_bytes());
    out
}

/// `plain` encrypted as Type 1 encrypts it, from `key`.
fn encrypt(plain: &[u8], mut key: u16) -> Vec<u8> {
    plain
        .iter()
        .map(|&p| {
            let c = p ^ (key >> 8) as u8;
            key = (u16::from(c).wrapping_add(key))
                .wrapping_mul(52845)
                .wrapping_add(22719);
            c
        })
        .collect()
}

/// A charstring's numbers, encoded as Type 1 and Type 2 charstrings share:
/// a byte, or two, for -1131 to 1131.
pub fn cs(values: &[i32]) -> Vec<u8> {
    let mut out = Vec::new();
    for &v in values {
        match v {
            -107..=107 => out.push((v + 139) as u8),
            108..=1131 => out.extend([((v - 108) / 256 + 247) as u8, ((v - 108) % 256) as u8]),
            -1131..=-108 => out.extend([((-v - 108) / 256 + 251) as u8, ((-v - 108) % 256) as u8]),
            -32768..=32767 => out.extend([&[28u8][..], &(v as i16).to_be_bytes()].concat()),
            _ => panic!("a fixture's number fits three bytes"),
        }
    }
    out
}

/// A charset as [`keyed_cff`] writes one (Technical Note #5176, §13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharsetForm {
    /// Format 0: each glyph's SID or CID after `.notdef`, as [`KeyedCff::names`] gives them.
    Format0,
    /// Format 1: the names in ranges, each run of names one apart a range, its count a byte.
    Format1,
    /// Format 2: as format 1, its counts two bytes.
    Format2,
    /// A predefined charset by its ID, in place of an offset: 0 ISOAdobe, 1 Expert, 2
    /// ExpertSubset.
    Predefined(u8),
    /// No `charset` operator, so ISOAdobe by its default.
    Absent,
    /// These bytes, where the charset's offset points.
    Raw(Vec<u8>),
}

/// An encoding as [`keyed_cff`] writes one (§12).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EncodingForm {
    /// No `Encoding` operator, so the Standard Encoding by its default.
    Absent,
    /// A predefined encoding by its ID, in place of an offset: 0 Standard, 1 Expert.
    Predefined(u8),
    /// Format 0: these codes, a code a glyph from GID 1, however many glyphs there are.
    Format0(Vec<u8>),
    /// Format 1: these ranges, each its first code and how many codes follow it, for the
    /// glyphs in order from GID 1.
    Format1(Vec<(u8, u8)>),
    /// These bytes, where the encoding's offset points.
    Raw(Vec<u8>),
}

/// A CIDFont's FDSelect as [`keyed_cff`] writes one (§19).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FdSelectForm {
    /// No `FDSelect` operator.
    Absent,
    /// Format 0: every glyph Font DICT 0.
    Format0,
    /// Format 3: these ranges, each its first GID and its Font DICT, then the sentinel,
    /// the glyph count.
    Format3(Vec<(u16, u8)>),
}

/// What a bare CFF [`keyed_cff`] builds is keyed by: its glyphs' names, its charset, its
/// encoding, its strings, a CIDFont's `ROS`, FDArray and FDSelect, its `seac` glyphs, and
/// what's cut off its end.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyedCff {
    /// Its glyphs, `.notdef` among them.
    pub glyphs: u16,
    /// The SID or CID of each glyph after `.notdef`, which a charset of format 0, 1 or 2
    /// writes.
    pub names: Vec<u16>,
    /// Its charset.
    pub charset: CharsetForm,
    /// Its encoding.
    pub encoding: EncodingForm,
    /// Its encoding's supplements, each a code and a SID, after a table of format 0 or 1.
    pub supplements: Vec<(u8, u16)>,
    /// Its String INDEX's strings, from SID 391; after `Adobe` and `Identity` where it
    /// has `ROS`, whose registry and ordering they are.
    pub strings: Vec<&'static [u8]>,
    /// Whether its Top DICT has `ROS`, first: Adobe, Identity, 0.
    pub ros: bool,
    /// Whether its Top DICT has `FDArray`, of one Font DICT that has the Private DICT.
    pub fd_array: bool,
    /// Its FDSelect.
    pub fd_select: FdSelectForm,
    /// Its `seac` glyphs, each its GID, its base's code and its accent's in the Standard
    /// Encoding, the accent placed at (-400, 600).
    pub seac: Vec<(u16, u8, u8)>,
    /// Whether it has a Private DICT: its Top DICT's, but a CIDFont's of `ROS` and
    /// `FDArray`, whose Font DICT's it is.
    pub private: bool,
    /// Entries its Top DICT has first, after `ROS` where it has that.
    pub top_first: Vec<u8>,
    /// Its Name INDEX's names, a Top DICT for each, each the same.
    pub fonts: Vec<&'static [u8]>,
    /// The String INDEX's bytes as they're written, in place of [`KeyedCff::strings`]'.
    pub string_index: Option<Vec<u8>>,
    /// How many bytes are cut off its end: its encoding's last, or its charset's where
    /// it has no encoding of its own.
    pub cut: usize,
}

impl KeyedCff {
    /// A name-keyed font of glyphs named by `sids` after `.notdef`, of format 0, in the
    /// Standard Encoding.
    pub fn named(sids: &[u16]) -> KeyedCff {
        KeyedCff {
            glyphs: sids.len() as u16 + 1,
            names: sids.to_vec(),
            charset: CharsetForm::Format0,
            encoding: EncodingForm::Absent,
            supplements: Vec::new(),
            strings: Vec::new(),
            ros: false,
            fd_array: false,
            fd_select: FdSelectForm::Absent,
            seac: Vec::new(),
            private: true,
            top_first: Vec::new(),
            fonts: vec![b"Fix"],
            string_index: None,
            cut: 0,
        }
    }

    /// A CIDFont, Adobe-Identity-0, of glyphs given `cids` after `.notdef` by a charset of
    /// format 0, each in its one Font DICT by an FDSelect of format 0.
    pub fn keyed(cids: &[u16]) -> KeyedCff {
        KeyedCff {
            ros: true,
            fd_array: true,
            fd_select: FdSelectForm::Format0,
            ..KeyedCff::named(cids)
        }
    }
}

/// A bare CFF of 1000 units an em keyed as `keys` says, each glyph `g` a rectangle from
/// its origin, 100 + 20g wide and 500 + 10g tall, so a box says which glyph was drawn;
/// a `seac` glyph its base's rectangle and its accent's moved by (-400, 600), so one box
/// says both: its right edge the base's width, its top 600 and the accent's height. Its
/// structures in the order header, Name INDEX, Top DICT INDEX, String INDEX, Global
/// Subr INDEX, CharStrings INDEX, Private DICT, FDSelect, Font DICT INDEX, charset and
/// encoding, every offset in a DICT five bytes.
pub fn keyed_cff(keys: &KeyedCff) -> Vec<u8> {
    let index = |items: &[Vec<u8>]| -> Vec<u8> {
        if items.is_empty() {
            return vec![0, 0];
        }
        let mut out = (items.len() as u16).to_be_bytes().to_vec();
        out.push(4);
        let mut at = 1u32;
        for item in items.iter().map(|i| i.len() as u32).chain([0]) {
            out.extend(at.to_be_bytes());
            at += item;
        }
        out.extend(items.concat());
        out
    };
    let int = |v: usize| [&[29u8][..], &(v as i32).to_be_bytes()].concat();
    let small = |v: i16| [&[28u8][..], &v.to_be_bytes()].concat();
    let header = [1u8, 0, 4, 4];
    let names = index(&keys.fonts.iter().map(|n| n.to_vec()).collect::<Vec<_>>());
    let mut strings: Vec<Vec<u8>> = Vec::new();
    if keys.ros {
        strings.extend([b"Adobe".to_vec(), b"Identity".to_vec()]);
    }
    strings.extend(keys.strings.iter().map(|s| s.to_vec()));
    let string_index = keys.string_index.clone().unwrap_or_else(|| index(&strings));
    let globals = index(&[]);
    let charstrings: Vec<Vec<u8>> = (0..keys.glyphs)
        .map(|g| match keys.seac.iter().find(|s| s.0 == g) {
            Some(&(_, base, accent)) => {
                [cs(&[-400, 600, base.into(), accent.into()]), vec![14]].concat()
            }
            None => {
                let (w, h) = (100 + 20 * i32::from(g), 500 + 10 * i32::from(g));
                [cs(&[0, 0]), vec![21], cs(&[w, 0, 0, h, -w, 0]), vec![5, 14]].concat()
            }
        })
        .collect();
    let charstrings = index(&charstrings);
    // nominalWidthX 0.
    let private = match keys.private {
        true => [cs(&[0]), vec![21]].concat(),
        false => Vec::new(),
    };
    let fd_select = match &keys.fd_select {
        FdSelectForm::Absent => Vec::new(),
        FdSelectForm::Format0 => [vec![0], vec![0; usize::from(keys.glyphs)]].concat(),
        FdSelectForm::Format3(ranges) => {
            let mut out = vec![3];
            out.extend((ranges.len() as u16).to_be_bytes());
            for &(first, fd) in ranges {
                out.extend(first.to_be_bytes());
                out.push(fd);
            }
            out.extend(keys.glyphs.to_be_bytes());
            out
        }
    };
    // The names in runs, each name one past the one before it.
    let runs = || {
        let mut runs: Vec<(u16, u16)> = Vec::new();
        for &name in &keys.names {
            match runs.last_mut() {
                Some((first, left))
                    if u32::from(*first) + u32::from(*left) + 1 == u32::from(name) =>
                {
                    *left += 1
                }
                _ => runs.push((name, 0)),
            }
        }
        runs
    };
    let charset = match &keys.charset {
        CharsetForm::Format0 => {
            let names = keys.names.iter().flat_map(|n| n.to_be_bytes());
            std::iter::once(0).chain(names).collect()
        }
        CharsetForm::Format1 => {
            let ranges = runs().into_iter();
            let ranges = ranges.flat_map(|(first, left)| {
                let [a, b] = first.to_be_bytes();
                [a, b, left as u8]
            });
            std::iter::once(1).chain(ranges).collect()
        }
        CharsetForm::Format2 => {
            let ranges = runs().into_iter();
            let ranges = ranges.flat_map(|(first, left)| [first.to_be_bytes(), left.to_be_bytes()]);
            std::iter::once(2).chain(ranges.flatten()).collect()
        }
        CharsetForm::Raw(bytes) => bytes.clone(),
        CharsetForm::Predefined(_) | CharsetForm::Absent => Vec::new(),
    };
    let supplemented = |format: u8| match keys.supplements.is_empty() {
        true => format,
        false => format | 0x80,
    };
    let supplements = || {
        let mut out = Vec::new();
        if !keys.supplements.is_empty() {
            out.push(keys.supplements.len() as u8);
            for &(code, sid) in &keys.supplements {
                out.push(code);
                out.extend(sid.to_be_bytes());
            }
        }
        out
    };
    let encoding = match &keys.encoding {
        EncodingForm::Format0(codes) => [
            vec![supplemented(0), codes.len() as u8],
            codes.clone(),
            supplements(),
        ]
        .concat(),
        EncodingForm::Format1(ranges) => {
            let count = ranges.len() as u8;
            let ranges = ranges.iter().flat_map(|&(first, left)| [first, left]);
            [
                vec![supplemented(1), count],
                ranges.collect(),
                supplements(),
            ]
            .concat()
        }
        EncodingForm::Raw(bytes) => bytes.clone(),
        EncodingForm::Predefined(_) | EncodingForm::Absent => Vec::new(),
    };
    let font_dict = |private_at: usize| match keys.private {
        true => [int(private.len()), int(private_at), vec![18]].concat(),
        false => Vec::new(),
    };
    let top_private = keys.private && !(keys.ros && keys.fd_array);
    // Each offset in the order the structures are laid out: CharStrings, Private DICT,
    // FDSelect, Font DICT INDEX, charset, encoding.
    let top = |at: [usize; 6]| {
        let mut top = Vec::new();
        if keys.ros {
            top.extend([int(391), int(392), int(0), vec![12, 30]].concat());
        }
        top.extend(&keys.top_first);
        top.extend([small(0), small(-200), small(1200), small(1300), vec![5]].concat());
        match keys.charset {
            CharsetForm::Predefined(id) => top.extend([int(id.into()), vec![15]].concat()),
            CharsetForm::Absent => {}
            _ => top.extend([int(at[4]), vec![15]].concat()),
        }
        match keys.encoding {
            EncodingForm::Predefined(id) => top.extend([int(id.into()), vec![16]].concat()),
            EncodingForm::Absent => {}
            _ => top.extend([int(at[5]), vec![16]].concat()),
        }
        top.extend([int(at[0]), vec![17]].concat());
        if top_private {
            top.extend([int(private.len()), int(at[1]), vec![18]].concat());
        }
        if keys.fd_select != FdSelectForm::Absent {
            top.extend([int(at[2]), vec![12, 37]].concat());
        }
        if keys.fd_array {
            top.extend([int(at[3]), vec![12, 36]].concat());
        }
        top
    };
    let tops = |at: [usize; 6]| index(&vec![top(at); keys.fonts.len()]);
    let fd_array = |private_at: usize| match keys.fd_array {
        true => index(&[font_dict(private_at)]),
        false => Vec::new(),
    };
    let charstrings_at =
        header.len() + names.len() + tops([0; 6]).len() + string_index.len() + globals.len();
    let private_at = charstrings_at + charstrings.len();
    let fd_select_at = private_at + private.len();
    let fd_array_at = fd_select_at + fd_select.len();
    let charset_at = fd_array_at + fd_array(0).len();
    let encoding_at = charset_at + charset.len();
    let at = [
        charstrings_at,
        private_at,
        fd_select_at,
        fd_array_at,
        charset_at,
        encoding_at,
    ];
    let mut out = [
        &header[..],
        &names,
        &tops(at),
        &string_index,
        &globals,
        &charstrings,
        &private,
        &fd_select,
        &fd_array(private_at),
        &charset,
        &encoding,
    ]
    .concat();
    out.truncate(out.len() - keys.cut);
    out
}

/// The probes of what a CFF program's charset, encoding and CIDs draw, each by the name
/// of its file among the PDFium oracle's programs, `cff-keys-<probe>`: name-keyed fonts
/// whose codes say how an encoding is read (a code given twice, a supplement over the
/// main table, the Standard Encoding over a name given twice or by a string, codes past
/// the glyphs, none, a supplement of `.notdef`; an encoding of no code a glyph, whose
/// codes are drawn by their glyphs' names: `std-none-latin`, `expert-none-latin`,
/// `enc1-no-ranges-*`), how a name is (a SID past the strings), how a `seac`'s
/// components are found (`seac`, `seac-*`) and what a damaged font is read as
/// (`enc-short`, `charset-short`, `enc-format`, `synthetic`, `two-fonts`, `index-zero`,
/// `no-private`); CIDFonts whose CIDs say how a charset is read (`cid-*`,
/// `charset-long`, `fdselect-*`, `seac-cid`); fonts keyed both ways (`ros-only`,
/// `fdarray-only`); charsets PDFium reads otherwise than the note (`*charset*-past-max`, a
/// range past 65,535; `isoadobe-*`, `expert-167`, `expertsubset-88`, a predefined one
/// short of the glyphs, or not); and OpenType twins of some (`otto-*`), of four glyphs
/// each, with no `cmap`, `-last` with their `CFF ` table last in the file and nothing
/// after it.
pub fn key_programs() -> Vec<(String, Vec<u8>)> {
    // Standard strings' SIDs (Technical Note #5176, Appendix A).
    const A: u16 = 34;
    const B: u16 = 35;
    const C: u16 = 36;
    const D: u16 = 37;
    const E: u16 = 38;
    const GRAVE: u16 = 124;
    const AGRAVE: u16 = 174;
    const ASUPERIOR: u16 = 253;
    const ASMALL: u16 = 274;
    const ZEROOLDSTYLE: u16 = 239;
    const QUOTERIGHT: u16 = 8;
    const QUOTESINGLE: u16 = 104;
    const COPYRIGHT: u16 = 170;
    const AACUTE: u16 = 171;
    const EACUTE: u16 = 207;
    let named = KeyedCff::named;
    let keyed = KeyedCff::keyed;
    let format0 = |codes: &[u8]| EncodingForm::Format0(codes.to_vec());
    let abc = || KeyedCff {
        encoding: format0(&[0x41, 0x42, 0x43]),
        ..named(&[A, B, C])
    };
    let accented = |base: u16, bchar: u8| KeyedCff {
        encoding: format0(&[0x41, 0xC1, 0xC0]),
        seac: vec![(3, bchar, 0xC1)],
        ..named(&[base, GRAVE, AGRAVE])
    };
    let otto = |keys: &KeyedCff| {
        let of = OpenType {
            post_names: false,
            cmap: false,
        };
        opentype(keyed_cff(keys), of)
    };
    let enc0_twice = KeyedCff {
        encoding: format0(&[0x41, 0x41, 0x43]),
        ..named(&[A, B, C])
    };
    let std_twice = named(&[A, B, A]);
    let std_string = KeyedCff {
        strings: vec![b"A"],
        ..named(&[B, 391, C])
    };
    let cid_names = KeyedCff {
        strings: vec![b"A"],
        ..keyed(&[391, 392, 393])
    };
    let no_codes = KeyedCff {
        encoding: format0(&[]),
        ..named(&[A, B, C])
    };
    // Seven glyphs named by a range of four from 65,534, past 65,535, then A and B,
    // then a and b, in format 1 or 2.
    let past_max = |format: u8| {
        let range = |first: u16, left: u16| match format {
            1 => [&first.to_be_bytes()[..], &[left as u8]].concat(),
            _ => [first.to_be_bytes(), left.to_be_bytes()].concat(),
        };
        let ranges = [range(0xFFFE, 3), range(A, 1), range(66, 1)].concat();
        CharsetForm::Raw([vec![format], ranges].concat())
    };
    let predefined = |glyphs: u16, charset: CharsetForm| KeyedCff {
        glyphs,
        charset,
        ..named(&[])
    };
    let probes: Vec<(&'static str, KeyedCff)> = vec![
        ("enc0-twice", enc0_twice.clone()),
        (
            "enc1-overlap",
            KeyedCff {
                charset: CharsetForm::Format1,
                encoding: EncodingForm::Format1(vec![(0x41, 1), (0x42, 1)]),
                ..named(&[A, B, C, D])
            },
        ),
        (
            "sup-main",
            KeyedCff {
                supplements: vec![(0x41, B)],
                ..abc()
            },
        ),
        (
            "sup-new",
            KeyedCff {
                supplements: vec![(0x61, B)],
                ..abc()
            },
        ),
        (
            "sup-sid-twice",
            KeyedCff {
                names: vec![A, C, C],
                supplements: vec![(0x61, C)],
                ..abc()
            },
        ),
        ("std-twice", std_twice.clone()),
        ("std-string", std_string.clone()),
        (
            "expert",
            KeyedCff {
                encoding: EncodingForm::Predefined(1),
                ..named(&[ASUPERIOR, ASMALL, ZEROOLDSTYLE])
            },
        ),
        (
            "past-glyphs",
            KeyedCff {
                encoding: format0(&[0x41, 0x42, 0x43, 0x44]),
                ..named(&[A, B])
            },
        ),
        ("no-codes", no_codes.clone()),
        (
            "sup-twice",
            KeyedCff {
                supplements: vec![(0x61, B), (0x61, C)],
                ..abc()
            },
        ),
        (
            "no-codes-sup",
            KeyedCff {
                encoding: format0(&[]),
                supplements: vec![(0x41, A)],
                ..named(&[A, B, C])
            },
        ),
        (
            "no-codes-padded",
            // Format 0 of no codes, then two bytes past it.
            KeyedCff {
                encoding: EncodingForm::Raw(vec![0, 0, 0, 0]),
                ..named(&[A, B, C])
            },
        ),
        (
            "enc0-fewer",
            KeyedCff {
                encoding: format0(&[0x41]),
                ..named(&[A, B, C])
            },
        ),
        (
            "enc1-no-ranges",
            KeyedCff {
                encoding: EncodingForm::Format1(Vec::new()),
                ..named(&[A, B, C])
            },
        ),
        (
            "enc1-no-ranges-cab",
            KeyedCff {
                encoding: EncodingForm::Format1(Vec::new()),
                ..named(&[C, A, B])
            },
        ),
        (
            "enc1-no-ranges-sup",
            KeyedCff {
                encoding: EncodingForm::Format1(Vec::new()),
                supplements: vec![(0x61, B)],
                ..named(&[A, B, C])
            },
        ),
        (
            "enc1-no-ranges-padded",
            // Format 1 of no ranges, then two bytes past it.
            KeyedCff {
                encoding: EncodingForm::Raw(vec![1, 0, 0, 0]),
                ..named(&[A, B, C])
            },
        ),
        (
            "sup-unknown",
            KeyedCff {
                supplements: vec![(0x61, 100)],
                ..abc()
            },
        ),
        (
            "enc1-past-255",
            KeyedCff {
                charset: CharsetForm::Format2,
                encoding: EncodingForm::Format1(vec![(0xFE, 3), (0x41, 0)]),
                ..named(&[A, B, C, D, E])
            },
        ),
        (
            "enc0-code-zero",
            KeyedCff {
                encoding: format0(&[0x00, 0x42]),
                ..named(&[A, B])
            },
        ),
        (
            "std-none",
            KeyedCff {
                strings: vec![b"g1", b"g2", b"g3"],
                ..named(&[391, 392, 393])
            },
        ),
        (
            "sid-past",
            KeyedCff {
                encoding: format0(&[0x41, 0x42]),
                ..named(&[A, 400])
            },
        ),
        // Predefined encodings that give none of the glyphs a code.
        ("std-none-latin", named(&[AACUTE, EACUTE, COPYRIGHT])),
        (
            "expert-none-latin",
            KeyedCff {
                encoding: EncodingForm::Predefined(1),
                ..named(&[AACUTE, EACUTE, COPYRIGHT])
            },
        ),
        // Names whose Unicode values and Standard Encoding codes part.
        (
            "enc1-no-ranges-quotes",
            KeyedCff {
                encoding: EncodingForm::Format1(Vec::new()),
                ..named(&[QUOTESINGLE, QUOTERIGHT, GRAVE])
            },
        ),
        // A supplement of `.notdef` for a code the main table gave.
        (
            "sup-notdef",
            KeyedCff {
                supplements: vec![(0x41, 0)],
                ..abc()
            },
        ),
        (
            "enc1-sup-notdef",
            KeyedCff {
                encoding: EncodingForm::Format1(vec![(0x41, 0)]),
                supplements: vec![(0x41, 0)],
                ..named(&[A, B, C])
            },
        ),
        ("seac", accented(A, 0x41)),
        (
            "seac-twice",
            KeyedCff {
                encoding: format0(&[0x41, 0xC1, 0xC0, 0x42]),
                ..KeyedCff {
                    names: vec![A, GRAVE, AGRAVE, A],
                    glyphs: 5,
                    ..accented(A, 0x41)
                }
            },
        ),
        ("seac-unencoded", accented(A, 0)),
        (
            "seac-string",
            KeyedCff {
                strings: vec![b"A"],
                ..accented(391, 0x41)
            },
        ),
        ("enc-short", KeyedCff { cut: 2, ..abc() }),
        (
            "charset-short",
            KeyedCff {
                cut: 3,
                ..named(&[A, B, C])
            },
        ),
        (
            "enc-format",
            KeyedCff {
                encoding: EncodingForm::Raw(vec![2, 3, 0x41, 0x42, 0x43]),
                ..abc()
            },
        ),
        (
            "synthetic",
            // SyntheticBase 0.
            KeyedCff {
                top_first: vec![139, 12, 20],
                ..abc()
            },
        ),
        (
            "two-fonts",
            KeyedCff {
                fonts: vec![b"Fix", b"Abc"],
                ..abc()
            },
        ),
        (
            "index-zero",
            // A String INDEX of one string whose first offset is 0.
            KeyedCff {
                string_index: Some(vec![0, 1, 1, 0, 2, b'Z']),
                ..abc()
            },
        ),
        (
            "no-private",
            KeyedCff {
                private: false,
                ..abc()
            },
        ),
        (
            "fdarray-only",
            KeyedCff {
                fd_array: true,
                fd_select: FdSelectForm::Format0,
                ..abc()
            },
        ),
        (
            "ros-only",
            KeyedCff {
                fd_array: false,
                fd_select: FdSelectForm::Absent,
                ..keyed(&[1, 2, 3])
            },
        ),
        (
            "cid-encoding",
            KeyedCff {
                encoding: format0(&[0x41, 0x42, 0x43]),
                ..keyed(&[1, 2, 3])
            },
        ),
        (
            "cid-isoadobe",
            KeyedCff {
                charset: CharsetForm::Predefined(0),
                ..keyed(&[1, 2, 3])
            },
        ),
        (
            "cid-no-charset",
            KeyedCff {
                charset: CharsetForm::Absent,
                ..keyed(&[1, 2, 3])
            },
        ),
        (
            "charset-long",
            // A range of CIDs 10 to 19 for the three glyphs after `.notdef`.
            KeyedCff {
                charset: CharsetForm::Raw(vec![2, 0, 10, 0, 9]),
                ..keyed(&[10, 11, 12])
            },
        ),
        (
            "fdselect-empty",
            KeyedCff {
                charset: CharsetForm::Format2,
                fd_select: FdSelectForm::Format3(vec![(0, 0), (2, 0), (2, 0)]),
                ..keyed(&[1, 2, 3])
            },
        ),
        (
            "fdselect-gap",
            KeyedCff {
                fd_select: FdSelectForm::Format3(vec![(1, 0)]),
                ..keyed(&[1, 2, 3])
            },
        ),
        (
            "seac-cid",
            KeyedCff {
                seac: vec![(5, 0x41, 0xC1)],
                ..keyed(&[A, 0x41, GRAVE, 0xC1, 500])
            },
        ),
        // A range past 65,535, in each format, and in a CIDFont.
        (
            "charset1-past-max",
            KeyedCff {
                glyphs: 7,
                charset: past_max(1),
                ..named(&[])
            },
        ),
        (
            "charset2-past-max",
            KeyedCff {
                glyphs: 7,
                charset: past_max(2),
                ..named(&[])
            },
        ),
        (
            "cid-charset1-past-max",
            KeyedCff {
                glyphs: 7,
                charset: past_max(1),
                ..keyed(&[])
            },
        ),
        // A predefined charset of one glyph fewer than the font's, and of as many.
        ("isoadobe-230", predefined(230, CharsetForm::Absent)),
        ("isoadobe-229", predefined(229, CharsetForm::Absent)),
        (
            "expert-167",
            KeyedCff {
                encoding: EncodingForm::Predefined(1),
                ..predefined(167, CharsetForm::Predefined(1))
            },
        ),
        (
            "expertsubset-88",
            KeyedCff {
                encoding: EncodingForm::Predefined(1),
                ..predefined(88, CharsetForm::Predefined(2))
            },
        ),
        (
            "cid-isoadobe-230",
            KeyedCff {
                glyphs: 230,
                charset: CharsetForm::Absent,
                ..keyed(&[])
            },
        ),
    ];
    let twins = [
        ("otto-enc0-twice", enc0_twice),
        ("otto-std-twice", std_twice),
        ("otto-std-string", std_string),
        ("cid-otto-names", cid_names),
        // Its `CFF ` table ending with its encoding, and other tables after it.
        ("otto-no-codes", no_codes.clone()),
    ];
    let last = cff_last(&otto(&no_codes));
    let lasts = [
        ("otto-no-codes-last", last.clone()),
        ("otto-no-codes-last-padded", [last, vec![0]].concat()),
    ];
    let bare = probes.iter().map(|(name, keys)| (*name, keyed_cff(keys)));
    let twins = twins.iter().map(|(name, keys)| (*name, otto(keys)));
    let file = |(name, program): (&str, Vec<u8>)| (format!("cff-keys-{name}"), program);
    bare.chain(twins).chain(lasts).map(file).collect()
}

/// `otto`, an `OTTO` SFNT, with its `CFF ` table moved to the end of the file, nothing
/// after it, its other tables in their order before it, each from a multiple of four.
fn cff_last(otto: &[u8]) -> Vec<u8> {
    let word = |at: usize| usize::from(u16::from_be_bytes([otto[at], otto[at + 1]]));
    let long = |at: usize| u32::from_be_bytes(otto[at..at + 4].try_into().unwrap()) as usize;
    let tables = word(4);
    let records = (0..tables).map(|t| 12 + 16 * t);
    let cff = |&record: &usize| &otto[record..record + 4] == b"CFF ";
    let (cffs, others): (Vec<usize>, Vec<usize>) = records.partition(cff);
    let mut out = otto[..12 + 16 * tables].to_vec();
    for record in others.into_iter().chain(cffs) {
        out.resize(out.len().next_multiple_of(4), 0);
        let (at, len) = (long(record + 8), long(record + 12));
        let offset = (out.len() as u32).to_be_bytes();
        out[record + 8..record + 12].copy_from_slice(&offset);
        out.extend_from_slice(&otto[at..at + len]);
    }
    out
}
