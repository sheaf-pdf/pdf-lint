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
    type1_encrypted("/Encoding StandardEncoding def", "0 -200 600 750", &glyphs)
}

/// A Type 1 program made as [`type1_program`] is: `encoding` and its `/FontBBox`, `bbox`,
/// in its clear text, and `glyphs`, each its name and its charstring, encrypted
/// (`lenIV` 4), in its private dictionary, which is encrypted too.
fn type1_encrypted(encoding: &str, bbox: &str, glyphs: &[(&str, Vec<u8>)]) -> Vec<u8> {
    let mut private = format!(
        "dup /Private 8 dict dup begin\n\
         /RD{{string currentfile exch readstring pop}}executeonly def\n\
         /ND{{noaccess def}}executeonly def\n\
         /NP{{noaccess put}}executeonly def\n\
         /BlueValues [] def\n/MinFeature {{16 16}} def\n/password 5839 def\n/lenIV 4 def\n\
         2 index /CharStrings {} dict dup begin\n",
        glyphs.len()
    )
    .into_bytes();
    for (name, data) in glyphs {
        private.extend(format!("/{name} {} RD ", data.len()).bytes());
        private.extend(data);
        private.extend(b" ND\n");
    }
    private.extend(b"end\nend\nreadonly put\nnoaccess put\ndup/FontName get exch definefont pop\nmark currentfile closefile\n");
    let clear = format!(
        "%!PS-AdobeFont-1.0: Fix 001.000\n\
         11 dict begin\n/FontName /Fix def\n/PaintType 0 def\n/FontType 1 def\n\
         /FontMatrix [0.001 0 0 0.001 0 0] readonly def\n{encoding}\n\
         /FontBBox {{{bbox}}} readonly def\ncurrentdict end\ncurrentfile eexec\n"
    );
    [
        clear.as_bytes(),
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

/// The glyphs of [`pdf_doc_type1_program`] and [`pdf_doc_truetype_program`] after
/// `.notdef`, glyph 1 the first, each by its name and the code point it's for: what a
/// code of PDFDocEncoding may draw, by its name in PDFium's table of the encoding, by
/// the code point that table's name or the code's character stands for, or by the code
/// itself.
#[cfg(test)]
pub const PDF_DOC_GLYPHS: [(&str, u16); 12] = [
    ("uni0009", 0x09),
    ("uni000A", 0x0a),
    ("uni000D", 0x0d),
    ("breve", 0x02d8),
    ("bullet", 0x2022),
    ("uni00A0", 0xa0),
    ("Euro", 0x20ac),
    ("exclamdown", 0xa1),
    ("copyright", 0xa9),
    ("guillemotleft", 0xab),
    ("uni00AD", 0xad),
    ("ydieresis", 0xff),
];

/// Glyph `glyph`'s box in [`pdf_doc_type1_program`] and [`pdf_doc_truetype_program`],
/// left, bottom, right and top: each glyph's its own, `.notdef`'s (glyph 0) among them,
/// so a box says which glyph a code draws.
#[cfg(test)]
pub fn pdf_doc_box(glyph: usize) -> [i16; 4] {
    let g = glyph as i16;
    [10 * g, 0, 10 * g + 300, 100 + 40 * g]
}

/// A Type 1 program of 1000 units an em, as [`type1_program`] is made: `.notdef` and
/// [`PDF_DOC_GLYPHS`], each a box ([`pdf_doc_box`]) and 500 wide, its own encoding giving
/// each glyph the code PDFDocEncoding has it at (a control code its own, 0x18 the breve,
/// 0x80 the bullet, 0xA0 the Euro), the no-break space none.
#[cfg(test)]
pub fn pdf_doc_type1_program() -> Vec<u8> {
    let boxed = |glyph: usize| {
        let [x0, y0, x1, y1] = pdf_doc_box(glyph).map(i32::from);
        let (w, h) = (x1 - x0, y1 - y0);
        let ops = [
            cs(&[x0, y0]),
            vec![21],
            cs(&[w, 0]),
            vec![5],
            cs(&[0, h]),
            vec![5],
            cs(&[-w, 0]),
            vec![5, 9],
        ];
        let plain = [vec![0; 4], cs(&[0, 500]), vec![13], ops.concat(), vec![14]].concat();
        encrypt(&plain, 4330)
    };
    // Each glyph's code, the no-break space's none: 0xA0 is the Euro's.
    let codes = [
        Some(0x09),
        Some(0x0a),
        Some(0x0d),
        Some(0x18),
        Some(0x80),
        None,
        Some(0xa0),
        Some(0xa1),
        Some(0xa9),
        Some(0xab),
        Some(0xad),
        Some(0xff),
    ];
    let mut encoding =
        String::from("/Encoding 256 array\n0 1 255 {1 index exch /.notdef put} for\n");
    for ((name, _), code) in PDF_DOC_GLYPHS.iter().zip(codes) {
        if let Some(code) = code {
            encoding.push_str(&format!("dup {code} /{name} put\n"));
        }
    }
    encoding.push_str("readonly def");
    let glyphs: Vec<(&str, Vec<u8>)> = std::iter::once((".notdef", boxed(0)))
        .chain((PDF_DOC_GLYPHS.iter().enumerate()).map(|(i, &(name, _))| (name, boxed(i + 1))))
        .collect();
    type1_encrypted(&encoding, "0 0 420 580", &glyphs)
}

/// A TrueType program of 1000 units an em: `.notdef` and [`PDF_DOC_GLYPHS`], each a box
/// ([`pdf_doc_box`]) and 500 wide, its `cmap` (3,1) mapping each glyph's code point to
/// it, and naming no glyph (`post` 3).
#[cfg(test)]
pub fn pdf_doc_truetype_program() -> Vec<u8> {
    let glyphs = PDF_DOC_GLYPHS.len() + 1;
    let mut glyf = Vec::new();
    let mut loca = Vec::new();
    for glyph in 0..glyphs {
        let [x0, y0, x1, y1] = pdf_doc_box(glyph);
        loca.extend((glyf.len() as u32).to_be_bytes());
        glyf.extend(simple_glyph(&[
            (x0, y0, true),
            (x1, y0, true),
            (x1, y1, true),
            (x0, y1, true),
        ]));
        glyf.resize(glyf.len().next_multiple_of(4), 0);
    }
    loca.extend((glyf.len() as u32).to_be_bytes());
    let mut points: Vec<(u16, u16)> = (PDF_DOC_GLYPHS.iter().zip(1..))
        .map(|(&(_, point), glyph)| (point, glyph))
        .collect();
    points.sort();
    let maxp = [
        &0x0001_0000u32.to_be_bytes()[..],
        &be(&[glyphs as i16, 4, 1, 0, 0, 2, 0, 0, 0, 0, 0, 0, 0, 0]),
    ]
    .concat();
    let hmtx: Vec<u8> = (0..glyphs)
        .flat_map(|glyph| be(&[500, pdf_doc_box(glyph)[0]]))
        .collect();
    sfnt(&mut [
        (*b"cmap", cmap(&points)),
        (*b"glyf", glyf),
        (*b"head", head()),
        (*b"hhea", hhea(glyphs as i16)),
        (*b"hmtx", hmtx),
        (*b"loca", loca),
        (*b"maxp", maxp),
        (*b"post", post_3()),
    ])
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

/// A Type 2 charstring from its text (Technical Note #5177), as the draw probes write
/// one: a whole number as the shortest operand that holds it, a number with a point as
/// a 16.16 operand (255), `~N` the 16.16 operand of the bits N, an operator by its
/// name, `#HH` the byte HH, and `N*[ ... ]` what it holds N times over.
pub fn t2(text: &str) -> Vec<u8> {
    fn run(words: &[&str], out: &mut Vec<u8>) {
        let mut at = 0;
        while at < words.len() {
            let word = words[at];
            at += 1;
            if let Some(times) = word.strip_suffix("*[") {
                let (from, mut open) = (at, 1);
                while open > 0 {
                    open += usize::from(words[at].ends_with("*["));
                    open -= usize::from(words[at] == "]");
                    at += 1;
                }
                for _ in 0..times.parse::<usize>().expect("a count") {
                    run(&words[from..at - 1], out);
                }
                continue;
            }
            let operator: &[u8] = match word {
                "hstem" => &[1],
                "vstem" => &[3],
                "vmoveto" => &[4],
                "rlineto" => &[5],
                "hlineto" => &[6],
                "vlineto" => &[7],
                "rrcurveto" => &[8],
                "callsubr" => &[10],
                "return" => &[11],
                "endchar" => &[14],
                "hstemhm" => &[18],
                "hintmask" => &[19],
                "cntrmask" => &[20],
                "rmoveto" => &[21],
                "hmoveto" => &[22],
                "vstemhm" => &[23],
                "rcurveline" => &[24],
                "rlinecurve" => &[25],
                "vvcurveto" => &[26],
                "hhcurveto" => &[27],
                "callgsubr" => &[29],
                "vhcurveto" => &[30],
                "hvcurveto" => &[31],
                "dotsection" => &[12, 0],
                "and" => &[12, 3],
                "or" => &[12, 4],
                "not" => &[12, 5],
                "abs" => &[12, 9],
                "add" => &[12, 10],
                "sub" => &[12, 11],
                "div" => &[12, 12],
                "neg" => &[12, 14],
                "eq" => &[12, 15],
                "drop" => &[12, 18],
                "put" => &[12, 20],
                "get" => &[12, 21],
                "ifelse" => &[12, 22],
                "random" => &[12, 23],
                "mul" => &[12, 24],
                "sqrt" => &[12, 26],
                "dup" => &[12, 27],
                "exch" => &[12, 28],
                "index" => &[12, 29],
                "roll" => &[12, 30],
                "hflex" => &[12, 34],
                "flex" => &[12, 35],
                "hflex1" => &[12, 36],
                "flex1" => &[12, 37],
                _ => &[],
            };
            let fixed = |bits: i32| [&[255u8][..], &bits.to_be_bytes()].concat();
            if !operator.is_empty() {
                out.extend(operator);
            } else if let Some(byte) = word.strip_prefix('#') {
                out.push(u8::from_str_radix(byte, 16).expect("a byte"));
            } else if let Some(bits) = word.strip_prefix('~') {
                out.extend(fixed(bits.parse().expect("a 16.16 number's bits")));
            } else if word.contains('.') {
                let bits = word.parse::<f64>().expect("a number") * 65536.0;
                assert!(bits.fract() == 0.0, "{word} is no 16.16 number");
                out.extend(fixed(bits as i32));
            } else {
                out.extend(cs(&[word.parse().expect("a number or an operator")]));
            }
        }
    }
    let words: Vec<&str> = text.split_whitespace().collect();
    let mut out = Vec::new();
    run(&words, &mut out);
    out
}

/// A draw probe's Private DICT: its entries as written, and its Local Subrs, whose
/// INDEX follows it.
#[derive(Debug, Clone, Default)]
pub struct DrawPrivate {
    /// Its entries, the Subrs offset aside.
    pub entries: Vec<u8>,
    /// Its Local Subrs.
    pub subrs: Vec<Vec<u8>>,
}

impl DrawPrivate {
    /// One of `widths`, defaultWidthX and nominalWidthX as written, or of a
    /// nominalWidthX of 0 alone, and of the subroutines `subrs` ([`t2`]).
    fn of(widths: Option<(&str, &str)>, subrs: &[&str]) -> Self {
        let number = |text: &str| match text.contains('.') {
            true => real(text),
            false => t2(text),
        };
        let entries = match widths {
            Some((default, nominal)) => {
                [number(default), vec![20], number(nominal), vec![21]].concat()
            }
            None => vec![139, 21],
        };
        let subrs = subrs.iter().map(|s| t2(s)).collect();
        Self { entries, subrs }
    }
}

/// A draw probe's bare CFF, as [`draw_cff`] writes it.
#[derive(Debug, Clone, Default)]
pub struct DrawCff {
    /// Every glyph's charstring, `.notdef`'s first.
    pub glyphs: Vec<Vec<u8>>,
    /// Each glyph's SID after `.notdef`, a CIDFont's its CID.
    pub names: Vec<u16>,
    /// The Global Subrs.
    pub globals: Vec<Vec<u8>>,
    /// The Top DICT's first entries, after a CIDFont's ROS.
    pub top: Vec<u8>,
    /// Its FontBBox entry, for the one of 0, -200, 1200 and 1300.
    pub bbox: Option<Vec<u8>>,
    /// The Top DICT's Private DICT.
    pub private: Option<DrawPrivate>,
    /// Whether it's a CIDFont, by a ROS of Adobe-Identity-0.
    pub ros: bool,
    /// The FDArray: each Font DICT's first entries and its Private DICT.
    pub fonts: Vec<(Vec<u8>, DrawPrivate)>,
    /// An FDSelect of format 0: each glyph's Font DICT.
    pub select: Vec<u8>,
}

/// A bare CFF of 1000 units an em whose glyphs draw as `font` says: its structures in
/// the order header, Name INDEX, Top DICT INDEX, String INDEX, Global Subr INDEX,
/// CharStrings INDEX, the Top DICT's Private DICT and its Local Subrs, FDSelect, each
/// Font DICT's Private DICT and its Local Subrs, Font DICT INDEX and a charset of
/// format 0; the Standard Encoding; every offset in a DICT five bytes.
pub fn draw_cff(font: &DrawCff) -> Vec<u8> {
    #[derive(Default)]
    struct At {
        charstrings: usize,
        private: usize,
        select: usize,
        fonts: Vec<usize>,
        fdarray: usize,
        charset: usize,
    }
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
    // A Private DICT, its Subrs offset its own length; and with its Local Subrs.
    let dict = |private: &DrawPrivate| match private.subrs.is_empty() {
        true => private.entries.clone(),
        false => {
            let subrs = int(private.entries.len() + 6);
            [&private.entries[..], &subrs, &[19]].concat()
        }
    };
    let whole = |private: &DrawPrivate| match private.subrs.is_empty() {
        true => dict(private),
        false => [dict(private), index(&private.subrs)].concat(),
    };
    let strings = match font.ros {
        true => index(&[b"Adobe".to_vec(), b"Identity".to_vec()]),
        false => index(&[]),
    };
    let select = match font.select.is_empty() {
        true => Vec::new(),
        false => [&[0u8][..], &font.select].concat(),
    };
    let names = font.names.iter().flat_map(|name| name.to_be_bytes());
    let charset: Vec<u8> = std::iter::once(0).chain(names).collect();
    let bbox = font
        .bbox
        .clone()
        .unwrap_or_else(|| [small(0), small(-200), small(1200), small(1300), vec![5]].concat());
    let lay = |at: &At| -> Vec<Vec<u8>> {
        let mut top = Vec::new();
        if font.ros {
            top.extend([int(391), int(392), int(0), vec![12, 30]].concat());
        }
        top.extend([&font.top[..], &bbox].concat());
        top.extend([int(at.charset), vec![15], int(at.charstrings), vec![17]].concat());
        if let Some(private) = &font.private {
            top.extend([int(dict(private).len()), int(at.private), vec![18]].concat());
        }
        if !select.is_empty() {
            top.extend([int(at.select), vec![12, 37]].concat());
        }
        if !font.fonts.is_empty() {
            top.extend([int(at.fdarray), vec![12, 36]].concat());
        }
        let dicts: Vec<Vec<u8>> = (font.fonts.iter().zip(&at.fonts))
            .map(|((first, private), &place)| {
                let private = [int(dict(private).len()), int(place), vec![18]].concat();
                [&first[..], &private].concat()
            })
            .collect();
        let mut parts = vec![
            vec![1, 0, 4, 4],
            index(&[b"Fix".to_vec()]),
            index(&[top]),
            strings.clone(),
            index(&font.globals),
            index(&font.glyphs),
            font.private.as_ref().map(whole).unwrap_or_default(),
            select.clone(),
        ];
        parts.extend(font.fonts.iter().map(|(_, private)| whole(private)));
        parts.push(match font.fonts.is_empty() {
            true => Vec::new(),
            false => index(&dicts),
        });
        parts.push(charset.clone());
        parts
    };
    // No length depends on an offset: laid out once for where each part begins.
    let count = font.fonts.len();
    let unplaced = At {
        fonts: vec![0; count],
        ..At::default()
    };
    let starts: Vec<usize> = (lay(&unplaced).iter())
        .scan(0, |at, part| {
            let here = *at;
            *at += part.len();
            Some(here)
        })
        .collect();
    let at = At {
        charstrings: starts[5],
        private: starts[6],
        select: starts[7],
        fonts: starts[8..8 + count].to_vec(),
        fdarray: starts[8 + count],
        charset: starts[9 + count],
    };
    lay(&at).concat()
}

/// The glyph every name-keyed draw probe ends with: a square, so a glyph that fails
/// shows beside one that draws.
const DRAW_SQUARE: &str = "0 0 rmoveto 200 0 rlineto 0 200 rlineto -200 0 rlineto endchar";

/// The code a name-keyed draw probe's glyph `place` after `.notdef` is drawn by: `A`
/// to `Z`, then `a` to `z`, the Standard Encoding's codes of its name.
pub fn draw_code(place: usize) -> u8 {
    match place {
        0..26 => b'A' + place as u8,
        26..52 => b'a' + (place - 26) as u8,
        _ => panic!("a draw probe has 52 glyphs at the most"),
    }
}

/// A name-keyed draw probe: `.notdef` of no point, the glyphs `glyphs` named `A` to
/// `Z` then `a` to `z`, and a square after them.
fn draw_lettered(glyphs: &[Vec<u8>], font: DrawCff) -> Vec<u8> {
    let all = [&[t2("endchar")][..], glyphs, &[t2(DRAW_SQUARE)]].concat();
    // The Standard Strings' SIDs of `A` (34) and of `a` (66).
    let names = (0..=glyphs.len()).map(|place| match draw_code(place) {
        upper @ b'A'..=b'Z' => 34 + u16::from(upper - b'A'),
        lower => 66 + u16::from(lower - b'a'),
    });
    draw_cff(&DrawCff {
        glyphs: all,
        names: names.collect(),
        ..font
    })
}

/// A draw probe of one program for the glyphs of one question: each glyph a label and
/// its charstring's text ([`t2`]).
#[derive(Debug, Clone, Default)]
struct DrawFamily {
    name: &'static str,
    glyphs: Vec<(&'static str, &'static str)>,
    /// The Local Subrs and the Global Subrs, as texts.
    subrs: Vec<&'static str>,
    globals: Vec<&'static str>,
    /// defaultWidthX and nominalWidthX, as written; a nominalWidthX of 0 alone
    /// without.
    widths: Option<(&'static str, &'static str)>,
    /// The Top DICT's FontMatrix entries, each its numbers as written.
    matrices: Vec<Vec<&'static str>>,
    /// The Top DICT's FontBBox's numbers, for the four every other probe has.
    bbox: Option<Vec<i16>>,
}

/// A draw probe: its name, `cff-draw-` aside, its program, and what each of its glyphs
/// after `.notdef` is, the square aside.
#[derive(Debug, Clone)]
pub struct DrawProbe {
    /// Its name, `cff-draw-` aside.
    pub name: String,
    /// The program.
    pub program: Vec<u8>,
    /// Each glyph after `.notdef`, by what it's of, the square aside: what the tests
    /// that draw name a glyph by (with `programs`), which the fuzz body, taking the
    /// program alone, doesn't read.
    #[cfg_attr(not(all(test, feature = "programs")), allow(dead_code))]
    pub glyphs: Vec<String>,
}

/// Operators of a draw probe, each with the counts of arguments it's given.
pub type DrawCounts = Vec<(&'static str, Vec<usize>)>;

/// The operators whose every count of arguments a draw probe draws
/// (`counts-<group>`), each with its counts: a glyph `<operator> of <count>` moves
/// to (-2, -2), draws a line to the origin, and gives the operator the arguments 2,
/// 4, 8 and on, so its box's right and top say which arguments it drew by.
pub fn draw_counts() -> Vec<(&'static str, DrawCounts)> {
    let all = |operators: &[&'static str]| -> DrawCounts {
        (operators.iter().map(|&o| (o, (0..15).collect()))).collect()
    };
    vec![
        ("counts-lines", all(&["rlineto", "hlineto", "vlineto"])),
        (
            "counts-curves",
            all(&["rrcurveto", "hhcurveto", "vvcurveto"]),
        ),
        (
            "counts-turns",
            all(&["hvcurveto", "vhcurveto", "rcurveline"]),
        ),
        (
            "counts-flexes",
            vec![
                ("rlinecurve", (0..15).collect()),
                ("flex", vec![11, 12, 13, 14]),
                ("hflex", vec![6, 7, 8, 9]),
                ("hflex1", vec![8, 9, 10, 11]),
                ("flex1", vec![10, 11, 12, 13]),
            ],
        ),
    ]
}

/// The movetos a draw probe gives every count of arguments (`counts-moves`), after a
/// subpath: a glyph `<operator> of <count>` draws lines to (1, 0) and (1, 1), gives
/// the operator the arguments 4, 8, 16 and on, and draws a line of one unit across
/// and one up, so its box's right and top, less 2, say which arguments moved it.
pub fn draw_moves() -> DrawCounts {
    (["rmoveto", "hmoveto", "vmoveto"].iter())
        .map(|&operator| (operator, (0..7).collect()))
        .collect()
}

/// The probes of how a CFF program's charstrings draw, and what its DICTs' numbers
/// do to them. Most are one program for the glyphs of one question, each glyph
/// built so that each way of reading it draws another box: the path operators
/// (`operators`, `path`, `flex`), counts of arguments no pattern takes (`arguments`,
/// `counts-*`), the width before a glyph's first operator (`widths`), the stack and
/// the numbers (`stack`, `numbers`, `arithmetic`), subroutines (`subrs`, `no-subrs`,
/// `nesting`, `bias`), stems and masks (`hints`), operators the note reserves
/// (`reserved`) and accented characters (`seac`, and `seac-cid` in a CIDFont of two
/// Font DICTs). The others are a question a font: a charstring's length
/// (`length-*`), how many numbers and operators one runs (`operations-*`), a
/// FontMatrix (`matrix-*`), real widths (`widths-*`), a FontBBox of another count
/// than four (`bbox-*`), and a font with an FDArray and no ROS whose Font DICT
/// differs from its Top DICT's Private DICT (`fdarray-only`).
pub fn draw_probes() -> Vec<DrawProbe> {
    let texts = |texts: &[&str]| -> Vec<Vec<u8>> { texts.iter().map(|t| t2(t)).collect() };
    let mut probes: Vec<DrawProbe> = (draw_families().iter())
        .map(|family| {
            let number = |text: &&str| match text.contains('.') {
                true => real(text),
                false => t2(text),
            };
            let matrix = |numbers: &Vec<&str>| {
                let numbers: Vec<u8> = numbers.iter().flat_map(number).collect();
                [&numbers[..], &[12, 7]].concat()
            };
            let bbox = family.bbox.as_ref().map(|numbers| {
                let numbers = numbers
                    .iter()
                    .flat_map(|n| [&[28u8][..], &n.to_be_bytes()].concat());
                numbers.chain([5]).collect()
            });
            let glyphs: Vec<Vec<u8>> = family.glyphs.iter().map(|g| t2(g.1)).collect();
            let font = DrawCff {
                globals: texts(&family.globals),
                top: family.matrices.iter().flat_map(matrix).collect(),
                bbox,
                private: Some(DrawPrivate::of(family.widths, &family.subrs)),
                ..DrawCff::default()
            };
            DrawProbe {
                name: family.name.to_string(),
                program: draw_lettered(&glyphs, font),
                glyphs: family.glyphs.iter().map(|g| g.0.to_string()).collect(),
            }
        })
        .collect();
    let plain = || DrawCff {
        private: Some(DrawPrivate::of(None, &[])),
        ..DrawCff::default()
    };
    // Every count of arguments of a path operator, and of a later moveto.
    let powers = |count: usize, first: u32| -> String {
        let numbers = (0..count as u32).map(|i| (1 << (i + first)).to_string());
        numbers.collect::<Vec<_>>().join(" ")
    };
    for (name, operators) in draw_counts() {
        let counts = (operators.iter()).flat_map(|(o, counts)| counts.iter().map(move |c| (o, *c)));
        let (glyphs, labels) = counts
            .map(|(operator, count)| {
                let arguments = powers(count, 1);
                let text = format!("-2 -2 rmoveto 2 2 rlineto {arguments} {operator} endchar");
                (t2(&text), format!("{operator} of {count}"))
            })
            .unzip::<_, _, Vec<_>, Vec<_>>();
        probes.push(DrawProbe {
            name: name.to_string(),
            program: draw_lettered(&glyphs, plain()),
            glyphs: labels,
        });
    }
    let moves = draw_moves();
    let counts = (moves.iter()).flat_map(|(o, counts)| counts.iter().map(move |c| (o, *c)));
    let (glyphs, labels) = counts
        .map(|(operator, count)| {
            let (arguments, after) = (powers(count, 2), "1 0 rlineto 0 1 rlineto");
            let text = format!("0 0 rmoveto {after} {arguments} {operator} {after} endchar");
            (t2(&text), format!("{operator} of {count}"))
        })
        .unzip::<_, _, Vec<_>, Vec<_>>();
    probes.push(DrawProbe {
        name: "counts-moves".to_string(),
        program: draw_lettered(&glyphs, plain()),
        glyphs: labels,
    });
    // A charstring of 65,535 bytes, the most the note says one has, and of one more:
    // a moveto, `dotsection`s to its length (a second moveto where that's odd), and
    // two lines.
    for (length, label) in [(65_535, "65,535"), (65_536, "65,536")] {
        let (mut head, tail) = (t2("0 0 rmoveto"), t2("100 0 rlineto 0 200 rlineto endchar"));
        if (length - head.len() - tail.len()) % 2 == 1 {
            head.extend(t2("0 0 rmoveto"));
        }
        let pad = [12, 0].repeat((length - head.len() - tail.len()) / 2);
        let glyph = [head, pad, tail].concat();
        assert_eq!(glyph.len(), length);
        probes.push(DrawProbe {
            name: format!("length-{length}"),
            program: draw_lettered(&[glyph], plain()),
            glyphs: vec![format!("a charstring of {label} bytes")],
        });
    }
    // A glyph of 19,999,999 numbers and operators, and of one more, each of them a
    // byte but the `dotsection`s. Local Subr 0 is four movetos of nowhere and its
    // `return`, 9 of them, and 11 with its call's two; each of the six after it calls
    // the one before ten times: 113, 1,133, 11,333, 113,333, 1,133,333 and 11,333,333
    // a call. The glyph's own moveto, lines and `endchar` are 10.
    let subrs: Vec<String> = std::iter::once("4*[ 0 hmoveto ] return".to_string())
        .chain((0..6).map(|before| format!("10*[ {} callsubr ] return", before - 107)))
        .collect();
    let subrs: Vec<&str> = subrs.iter().map(String::as_str).collect();
    for (pad, label) in [(9, "19,999,999"), (10, "20,000,000")] {
        let calls = [(6, 1), (5, 7), (4, 6), (3, 4), (2, 7), (0, 5)]
            .map(|(subr, times)| format!("{times}*[ {} callsubr ]", subr - 107))
            .join(" ");
        let lines = "100 0 rlineto 0 200 rlineto endchar";
        let glyph = t2(&format!("0 0 rmoveto {calls} {pad}*[ dotsection ] {lines}"));
        let font = DrawCff {
            private: Some(DrawPrivate::of(None, &subrs)),
            ..DrawCff::default()
        };
        probes.push(DrawProbe {
            name: format!("operations-{}", label.replace(',', "")),
            program: draw_lettered(&[glyph], font),
            glyphs: vec![format!("{label} numbers and operators")],
        });
    }
    // A CIDFont of two Font DICTs, the first's Local Subr 0 wide and the second's
    // tall: CIDs 34 and 35 a base and an accent of the second, 500 their accented
    // character and 8 a glyph of the first, and 7 the square.
    let private = |subr: &str| DrawPrivate::of(None, &[subr]);
    probes.push(DrawProbe {
        name: "seac-cid".to_string(),
        program: draw_cff(&DrawCff {
            glyphs: texts(&[
                "endchar",
                "0 0 rmoveto -107 callsubr endchar",
                "0 0 rmoveto 50 0 rlineto 0 50 rlineto endchar",
                "0 0 65 66 endchar",
                "0 0 rmoveto -107 callsubr endchar",
                DRAW_SQUARE,
            ]),
            names: vec![34, 35, 500, 8, 7],
            ros: true,
            fonts: vec![
                (Vec::new(), private("300 0 rlineto 0 100 rlineto return")),
                (Vec::new(), private("100 0 rlineto 0 300 rlineto return")),
            ],
            select: vec![0, 1, 1, 0, 0, 0],
            ..DrawCff::default()
        }),
        glyphs: [
            "a base of the second Font DICT",
            "an accent of the second Font DICT",
            "their accented character in the first",
            "a glyph of the first Font DICT",
        ]
        .map(str::to_string)
        .to_vec(),
    });
    // An FDArray and an FDSelect and no ROS: the Top DICT's Private DICT has a default
    // width of 300, a nominal one of 100 and a wide Local Subr 0; the Font DICT's 600,
    // 400 and a tall one, under a FontMatrix of 0.0005.
    let wide = &["300 0 rlineto 0 100 rlineto return"];
    let tall = &["100 0 rlineto 0 300 rlineto return"];
    let matrix = [
        real("0.0005"),
        t2("0 0"),
        real("0.0005"),
        t2("0 0"),
        vec![12, 7],
    ]
    .concat();
    let glyphs = texts(&[
        "50 0 0 rmoveto -107 callsubr endchar",
        "0 0 rmoveto -107 callsubr endchar",
    ]);
    let font = DrawCff {
        private: Some(DrawPrivate::of(Some(("300", "100")), wide)),
        fonts: vec![(matrix, DrawPrivate::of(Some(("600", "400")), tall))],
        select: vec![0, 0, 0, 0],
        ..DrawCff::default()
    };
    probes.push(DrawProbe {
        name: "fdarray-only".to_string(),
        program: draw_lettered(&glyphs, font),
        glyphs: ["a width of 50", "no width"].map(str::to_string).to_vec(),
    });
    probes
}

/// [`draw_probes`]' programs, each by the name of its file among the PDFium oracle's
/// programs, `cff-draw-<probe>`.
pub fn draw_programs() -> Vec<(String, Vec<u8>)> {
    (draw_probes().into_iter())
        .map(|probe| (format!("cff-draw-{}", probe.name), probe.program))
        .collect()
}

/// The open probes' programs, by their file names: bare CFFs that ask whether a
/// program opens at all. One for each kind of damage PDFium, as of chromium/8152,
/// draws past and cff-font refuses; two of a Private DICT's arrays longer than a
/// Type 1 font's may be; and those of the rules cff-font's reading as PDFium reads
/// refuses a font by, which PDFium loads no program of.
///
/// A name-keyed one has `.notdef` and three glyphs, `A`, `B` and `C`, each a
/// rectangle of its own size from its origin. A CIDFont's glyphs, their CIDs their
/// GIDs, each call their Font DICT's first Local Subr, a rectangle 400 tall and as
/// wide as its Font DICT says: 100 for the first, 300 for the second and 200 for any
/// other.
#[cfg(all(test, feature = "programs"))]
pub fn open_programs() -> Vec<(String, Vec<u8>)> {
    // An INDEX of four-byte offsets, as the builders write each: where its offset
    // `i` is written, the offset, and where the INDEX ends.
    fn offset_at(at: usize, i: usize) -> usize {
        at + 3 + 4 * i
    }
    fn word(program: &[u8], at: usize) -> u32 {
        u32::from_be_bytes([
            program[at],
            program[at + 1],
            program[at + 2],
            program[at + 3],
        ])
    }
    fn put(program: &mut [u8], at: usize, value: u32) {
        program[at..at + 4].copy_from_slice(&value.to_be_bytes());
    }
    fn end(program: &[u8], at: usize) -> usize {
        match usize::from(u16::from_be_bytes([program[at], program[at + 1]])) {
            0 => at + 2,
            count => offset_at(at, count + 1) + word(program, offset_at(at, count)) as usize - 1,
        }
    }
    // Where the Top DICT INDEX ends, the CharStrings INDEX begins, and it ends:
    // after the header, the Name INDEX, the Top DICT INDEX, the String INDEX and
    // the Global Subr INDEX.
    fn places(program: &[u8]) -> (usize, usize, usize) {
        let top_end = end(program, end(program, 4));
        let charstrings = end(program, end(program, top_end));
        (top_end, charstrings, end(program, charstrings))
    }
    // Where a CIDFont's Font DICT INDEX is: its Top DICT's last entry's operand.
    fn fd_array(program: &[u8]) -> usize {
        word(program, places(program).0 - 6) as usize
    }
    // Where Font DICT `fd`'s last entry, its Private's, has its size and its
    // offset written.
    fn private_of(program: &[u8], fd: usize) -> (usize, usize) {
        let at = fd_array(program);
        let count = usize::from(u16::from_be_bytes([program[at], program[at + 1]]));
        let item_end = offset_at(at, count + 1) + word(program, offset_at(at, fd + 1)) as usize - 1;
        (item_end - 10, item_end - 5)
    }

    let named = || keyed_cff(&KeyedCff::named(&[34, 35, 36]));
    let rect = |w: i32, h: i32| {
        let back = -w;
        t2(&format!(
            "0 0 rmoveto {w} 0 rlineto 0 {h} rlineto {back} 0 rlineto endchar"
        ))
    };
    // A name-keyed font whose Private DICT is a nominalWidthX of 0, then `entries`.
    let private = |entries: &[u8], subrs: &[Vec<u8>], glyphs: [Vec<u8>; 3]| {
        let [a, b, c] = glyphs;
        draw_cff(&DrawCff {
            glyphs: vec![t2("endchar"), a, b, c],
            names: vec![34, 35, 36],
            private: Some(DrawPrivate {
                entries: [&[139, 21][..], entries].concat(),
                subrs: subrs.to_vec(),
            }),
            ..DrawCff::default()
        })
    };
    let rects = || [rect(120, 510), rect(140, 520), rect(160, 530)];
    let mark = |w: i32| {
        let back = -w;
        t2(&format!(
            "0 0 rmoveto {w} 0 rlineto 0 400 rlineto {back} 0 rlineto return"
        ))
    };
    let call = |subr: i32| t2(&format!("{} callsubr endchar", subr - 107));
    let fd = |w: i32| {
        let private = DrawPrivate {
            entries: vec![139, 21],
            subrs: vec![mark(w)],
        };
        (Vec::new(), private)
    };
    let cid = |glyphs: u16, fonts: Vec<(Vec<u8>, DrawPrivate)>, select: &[u8]| {
        draw_cff(&DrawCff {
            glyphs: vec![call(0); usize::from(glyphs)],
            names: (1..glyphs).collect(),
            ros: true,
            fonts,
            select: select.to_vec(),
            ..DrawCff::default()
        })
    };
    let many = || {
        let mut fonts = vec![fd(100), fd(300)];
        fonts.resize(257, fd(200));
        fonts
    };
    let alternate = [0, 1, 0, 1, 0, 1];
    let mut programs: Vec<(&str, Vec<u8>)> = Vec::new();

    // A CharStrings INDEX of no glyph.
    let mut program = named();
    let (_, charstrings, _) = places(&program);
    program[charstrings..charstrings + 2].copy_from_slice(&[0, 0]);
    programs.push(("no-glyphs", program));
    // A CharStrings INDEX whose third offset is one less than its second: glyph 1
    // would end before it begins.
    let mut program = named();
    let (_, charstrings, _) = places(&program);
    let second = word(&program, offset_at(charstrings, 1));
    put(&mut program, offset_at(charstrings, 2), second - 1);
    programs.push(("charstrings-back", program));
    // A String INDEX of three strings no entry names, whose third offset is less
    // than its second.
    let strings = [&[0, 3, 1, 1, 8, 2, 30][..], &[b'x'; 29]].concat();
    let program = keyed_cff(&KeyedCff {
        string_index: Some(strings),
        ..KeyedCff::named(&[34, 35, 36])
    });
    programs.push(("strings-back", program));
    // A Local Subr INDEX whose third offset is one less than its second, each
    // glyph a call of one of its three subrs.
    let subrs = [mark(100), mark(200), mark(300)];
    let mut program = private(&[], &subrs, [call(0), call(1), call(2)]);
    let (_, _, private_at) = places(&program);
    // The Private DICT: its nominalWidthX, and its Subrs entry of six bytes.
    let local = private_at + 2 + 6;
    let second = word(&program, offset_at(local, 1));
    put(&mut program, offset_at(local, 2), second - 1);
    programs.push(("subrs-back", program));
    // A glyph whose Font DICT is past the font's two, by an FDSelect of format 0.
    let program = cid(6, vec![fd(100), fd(300)], &[0, 1, 2, 1, 0, 1]);
    programs.push(("fdselect-font-dict", program));
    // An FDSelect of format 3 whose sentinel, 4, is short of the font's ten
    // glyphs: its ranges give glyphs 0 and 1 the first Font DICT and 2 and 3 the
    // second. Written over one of format 0, which is as long.
    let mut program = cid(10, vec![fd(100), fd(300)], &[0; 10]);
    let (_, _, select) = places(&program);
    program[select..select + 11].copy_from_slice(&[3, 0, 2, 0, 0, 0, 0, 2, 1, 0, 4]);
    programs.push(("fdselect-ranges", program));
    // A Font DICT INDEX of no Font DICT.
    let mut program = cid(6, vec![fd(100)], &[0; 6]);
    let at = fd_array(&program);
    program[at..at + 2].copy_from_slice(&[0, 0]);
    programs.push(("no-font-dicts", program));
    // 257 Font DICTs: sound; Font DICT 200's Private DICT's offset past the data;
    // its size past the data; its Private DICT's `Subrs` with no operand; and its
    // `FontName` with no operand.
    programs.push(("font-dicts-257", cid(6, many(), &alternate)));
    let mut program = cid(6, many(), &alternate);
    let (_, offset) = private_of(&program, 200);
    put(&mut program, offset, 1_000_000);
    programs.push(("font-dicts-257-private", program));
    let mut program = cid(6, many(), &alternate);
    let (size, _) = private_of(&program, 200);
    put(&mut program, size, 1_000_000);
    programs.push(("font-dicts-257-size", program));
    let mut fonts = many();
    fonts[200].1 = DrawPrivate {
        entries: vec![139, 21, 19],
        subrs: Vec::new(),
    };
    programs.push(("font-dicts-257-subrs", cid(6, fonts, &alternate)));
    let mut fonts = many();
    fonts[200].0 = vec![12, 38];
    programs.push(("font-dicts-257-operands", cid(6, fonts, &alternate)));

    // A Private DICT's arrays past a Type 1 font's lengths: `BlueValues` of 16
    // numbers, and `StemSnapH` of 13.
    let blues = [&[149; 16][..], &[6]].concat();
    programs.push(("blues-16", private(&blues, &[], rects())));
    let snap = [&[149; 13][..], &[12, 12]].concat();
    programs.push(("stemsnap-13", private(&snap, &[], rects())));

    // What PDFium loads no program of. A Private DICT's `StdHW` with no operand.
    programs.push(("operands", private(&[10], &[], rects())));
    // A Font DICT's `FontName` with no operand, a Font DICT no glyph takes.
    let fonts = vec![fd(100), (vec![12, 38], fd(300).1)];
    programs.push(("font-dict-operands", cid(6, fonts, &[0; 6])));
    // A Private DICT whose last byte is an escape.
    programs.push(("escape", private(&[12], &[], rects())));
    // A header whose offSize is 5.
    let mut program = named();
    program[3] = 5;
    programs.push(("offsize-5", program));
    // A CIDFont of one Font DICT and no FDSelect.
    programs.push(("no-fdselect", cid(6, vec![fd(100)], &[])));
    // A Private DICT whose `Subrs` has no operand, which either reading refuses.
    programs.push(("subrs-operands", private(&[19], &[], rects())));

    (programs.into_iter())
        .map(|(name, program)| (format!("cff-open-{name}"), program))
        .collect()
}

/// Which DICT of its program an operand-count probe's entries are first in.
#[cfg(all(test, feature = "programs"))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TakesDict {
    /// A name-keyed font's Top DICT.
    Top,
    /// A CIDFont's one Font DICT.
    Font,
    /// A name-keyed font's Private DICT.
    Private,
}

#[cfg(all(test, feature = "programs"))]
impl TakesDict {
    /// Each kind.
    pub const ALL: [TakesDict; 3] = [TakesDict::Top, TakesDict::Font, TakesDict::Private];

    /// Its word in a probe's name.
    pub fn word(self) -> &'static str {
        match self {
            TakesDict::Top => "top",
            TakesDict::Font => "font",
            TakesDict::Private => "private",
        }
    }
}

/// A probe of how many operands PDFium reads a DICT's operators with: a sound font
/// but for the entries its DICT has first, each a count of operands, every one the
/// number 1, and an operator.
#[cfg(all(test, feature = "programs"))]
#[derive(Debug, Clone)]
pub struct TakesProbe {
    /// Its file's name among the PDFium oracle's programs, `cff-takes-<dict>-...`.
    pub name: String,
    /// The DICT its entries are first in.
    pub dict: TakesDict,
    /// Each entry: its operator's code, the second byte's after 0x0c for one of two
    /// bytes, and how many operands it has.
    pub entries: Vec<(u16, usize)>,
    /// Whether PDFium is said to load a program of it: where it doesn't, its one
    /// entry is an operand short of what [`takes`] says.
    pub loads: bool,
    /// The bare CFF.
    pub program: Vec<u8>,
}

/// Every operator a DICT's entry may be probed with: each of one byte but the
/// escape, and each of two bytes to 12 38, the last Technical Note #5176 gives
/// (Tables 9, 10 and 23).
#[cfg(all(test, feature = "programs"))]
pub fn takes_operators() -> impl Iterator<Item = u16> {
    (0..=21).filter(|&code| code != 12).chain(0x0c00..=0x0c26)
}

/// The fewest operands PDFium, as of chromium/8152, is said to read the operator
/// `code` with in a DICT of `dict`, which the probes' recorded answers are held to
/// (`each_operand_count_is_pdfium_s`): a font whose DICT has an entry of fewer has no
/// program loaded. 0 where it reads the operator with none. None where no count of
/// operands says: `Subrs` in a Private DICT, read for its Local Subr INDEX, and the
/// operator 12 24, of which PDFium loads no program whatever its operands.
#[cfg(all(test, feature = "programs"))]
pub fn takes(dict: TakesDict, code: u16) -> Option<usize> {
    Some(match (dict, code) {
        (TakesDict::Private, 19) | (TakesDict::Top | TakesDict::Font, 0x0c18) => return None,
        (TakesDict::Private, 10 | 11 | 20 | 21 | 0x0c09..=0x0c0b | 0x0c0e..=0x0c13) => 1,
        (TakesDict::Private, _) => 0,
        // FontBBox, FontMatrix, Private and ROS.
        (_, 5) => 4,
        (_, 0x0c07) => 6,
        (_, 18) => 2,
        (_, 0x0c1e) => 3,
        (_, 0..=4 | 13 | 15..=17) => 1,
        (_, 0x0c00..=0x0c06 | 0x0c08 | 0x0c14 | 0x0c15 | 0x0c1f..=0x0c26) => 1,
        _ => 0,
    })
}

/// The operand-count probes. For each kind of DICT, one for each operator PDFium
/// reads with an operand at the least, its entry an operand short
/// (`cff-takes-<dict>-<code>-<operands>`, the code four hex digits), which PDFium
/// loads no program of; and one whose DICT has an entry of every operator, each of
/// just the operands [`takes`] says, none where it says 0 (`cff-takes-<dict>-all`),
/// which it loads. So an operator's count is neither less nor more than PDFium's.
///
/// The one of every operator leaves out those no count says of, and in a Top DICT
/// `ROS`, which makes a CIDFont of a font that has no Font DICT.
///
/// A name-keyed probe has `.notdef` and three glyphs, `A`, `B` and `C`, each a
/// rectangle of its own size; a CIDFont six glyphs, each a rectangle its Font
/// DICT's first Local Subr draws.
#[cfg(all(test, feature = "programs"))]
pub fn takes_probes() -> Vec<TakesProbe> {
    let entry = |code: u16, operands: usize| {
        let operator = match code.to_be_bytes() {
            [0, byte] => vec![byte],
            bytes => bytes.to_vec(),
        };
        [vec![140; operands], operator].concat()
    };
    let rect = |w: i32, h: i32| {
        let back = -w;
        t2(&format!(
            "0 0 rmoveto {w} 0 rlineto 0 {h} rlineto {back} 0 rlineto endchar"
        ))
    };
    let program = |dict: TakesDict, entries: &[(u16, usize)]| {
        let first: Vec<u8> = (entries.iter())
            .flat_map(|&(code, operands)| entry(code, operands))
            .collect();
        match dict {
            TakesDict::Top => keyed_cff(&KeyedCff {
                top_first: first,
                ..KeyedCff::named(&[34, 35, 36])
            }),
            // Then its nominalWidthX of 0.
            TakesDict::Private => draw_cff(&DrawCff {
                glyphs: vec![
                    t2("endchar"),
                    rect(120, 510),
                    rect(140, 520),
                    rect(160, 530),
                ],
                names: vec![34, 35, 36],
                private: Some(DrawPrivate {
                    entries: [&first[..], &[139, 21]].concat(),
                    subrs: Vec::new(),
                }),
                ..DrawCff::default()
            }),
            TakesDict::Font => {
                let private = DrawPrivate {
                    entries: vec![139, 21],
                    subrs: vec![t2(
                        "0 0 rmoveto 100 0 rlineto 0 400 rlineto -100 0 rlineto return",
                    )],
                };
                draw_cff(&DrawCff {
                    glyphs: vec![t2("-107 callsubr endchar"); 6],
                    names: (1..6).collect(),
                    ros: true,
                    fonts: vec![(first, private)],
                    select: vec![0; 6],
                    ..DrawCff::default()
                })
            }
        }
    };
    let mut probes = Vec::new();
    for dict in TakesDict::ALL {
        let mut all = Vec::new();
        for code in takes_operators() {
            let Some(takes) = takes(dict, code) else {
                continue;
            };
            if takes > 0 {
                let entries = vec![(code, takes - 1)];
                probes.push(TakesProbe {
                    name: format!("cff-takes-{}-{code:04x}-{}", dict.word(), takes - 1),
                    dict,
                    program: program(dict, &entries),
                    entries,
                    loads: false,
                });
            }
            if (dict, code) != (TakesDict::Top, 0x0c1e) {
                all.push((code, takes));
            }
        }
        probes.push(TakesProbe {
            name: format!("cff-takes-{}-all", dict.word()),
            dict,
            program: program(dict, &all),
            entries: all,
            loads: true,
        });
    }
    probes
}

/// The draw probes of one program for the glyphs of one question.
fn draw_families() -> Vec<DrawFamily> {
    vec![
        DrawFamily {
            name: "operators",
            glyphs: vec![
                (
                    "rmoveto and rlineto",
                    "100 200 rmoveto 300 0 rlineto 0 400 rlineto endchar",
                ),
                ("hmoveto", "100 hmoveto 0 300 rlineto 200 0 rlineto endchar"),
                ("vmoveto", "100 vmoveto 300 0 rlineto 0 200 rlineto endchar"),
                ("hlineto", "0 0 rmoveto 100 200 300 hlineto endchar"),
                ("vlineto", "0 0 rmoveto 100 200 300 vlineto endchar"),
                (
                    "rrcurveto of two curves",
                    "0 0 rmoveto 100 200 300 0 0 400 50 0 0 60 70 0 rrcurveto endchar",
                ),
                (
                    "hhcurveto with dy1",
                    "0 0 rmoveto 50 100 200 300 400 hhcurveto endchar",
                ),
                (
                    "vvcurveto with dx1",
                    "0 0 rmoveto 50 100 200 300 400 vvcurveto endchar",
                ),
                (
                    "hvcurveto of nine",
                    "0 0 rmoveto 100 200 300 400 50 60 70 80 90 hvcurveto endchar",
                ),
                (
                    "vhcurveto of nine",
                    "0 0 rmoveto 100 200 300 400 50 60 70 80 90 vhcurveto endchar",
                ),
                (
                    "hvcurveto of five",
                    "0 0 rmoveto 100 200 300 400 50 hvcurveto endchar",
                ),
                (
                    "vhcurveto of five",
                    "0 0 rmoveto 100 200 300 400 50 vhcurveto endchar",
                ),
                (
                    "rcurveline",
                    "0 0 rmoveto 100 0 0 100 100 0 50 60 rcurveline endchar",
                ),
                (
                    "rlinecurve",
                    "0 0 rmoveto 50 60 100 0 0 100 100 0 rlinecurve endchar",
                ),
                (
                    "a second subpath",
                    "0 0 rmoveto 100 0 rlineto 0 100 rlineto 300 300 rmoveto 50 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "a curve's control points",
                    "0 0 rmoveto 0 300 300 0 0 -300 rrcurveto endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "path",
            glyphs: vec![
                (
                    "a line before any moveto",
                    "100 0 rlineto 0 200 rlineto endchar",
                ),
                ("a moveto alone", "300 400 rmoveto endchar"),
                (
                    "a moveto last",
                    "0 0 rmoveto 100 0 rlineto 0 100 rlineto 700 800 rmoveto endchar",
                ),
                ("a line of no length", "100 100 rmoveto 0 0 rlineto endchar"),
                (
                    "an hlineto of no length",
                    "100 100 rmoveto 0 hlineto endchar",
                ),
                (
                    "a line of no length after a mask",
                    "10 20 hstemhm 100 100 rmoveto hintmask #80 0 0 rlineto endchar",
                ),
                (
                    "a line of no length after a line and a mask",
                    "10 20 hstemhm 100 100 rmoveto 50 0 rlineto hintmask #80 0 0 rlineto 0 0 rlineto endchar",
                ),
                (
                    "a curve of no length",
                    "100 100 rmoveto 0 0 0 0 0 0 rrcurveto endchar",
                ),
                ("no endchar", "0 0 rmoveto 100 0 rlineto 0 200 rlineto"),
                (
                    "a line after endchar",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar 0 700 rlineto",
                ),
                (
                    "endchar in a subroutine",
                    "0 0 rmoveto 100 0 rlineto -107 callsubr 0 700 rlineto endchar",
                ),
                ("a charstring of no byte", ""),
                (
                    "a number cut by the end",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto #1C #00",
                ),
                (
                    "a number and one cut by the end",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 #1C #00",
                ),
                (
                    "two numbers and an escape cut by the end",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 #0C",
                ),
                (
                    "a number cut by its subroutine's end",
                    "0 0 rmoveto 100 0 rlineto 0 -106 callsubr rlineto endchar",
                ),
            ],
            subrs: vec!["0 200 rlineto endchar", "#1C #01"],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "arguments",
            glyphs: vec![
                (
                    "rlineto of five",
                    "0 0 rmoveto 100 0 0 200 300 rlineto endchar",
                ),
                (
                    "rlineto of one",
                    "0 0 rmoveto 100 rlineto 0 300 rlineto endchar",
                ),
                (
                    "a first rmoveto of one",
                    "100 rmoveto 50 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "a later rmoveto of three",
                    "0 0 rmoveto 100 0 rlineto 0 100 rlineto 700 300 400 rmoveto 50 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "a later hmoveto of two",
                    "0 0 rmoveto 10 0 rlineto 0 10 rlineto 300 400 hmoveto 50 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "a later rmoveto of none",
                    "0 0 rmoveto 100 0 rlineto 0 100 rlineto rmoveto 50 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "rrcurveto of seven",
                    "0 0 rmoveto 100 0 0 200 300 0 400 rrcurveto endchar",
                ),
                (
                    "rrcurveto of five",
                    "0 0 rmoveto 100 0 0 200 300 rrcurveto 0 50 rlineto endchar",
                ),
                (
                    "what rrcurveto leaves",
                    "0 0 rmoveto 100 0 0 200 300 0 400 rrcurveto 0 500 rlineto endchar",
                ),
                (
                    "hhcurveto of six",
                    "0 0 rmoveto 50 100 200 300 400 500 hhcurveto endchar",
                ),
                (
                    "hhcurveto of seven",
                    "0 0 rmoveto 1 2 50 100 200 300 400 hhcurveto endchar",
                ),
                (
                    "hhcurveto of one",
                    "0 0 rmoveto 100 0 rlineto 50 hhcurveto 0 200 rlineto endchar",
                ),
                (
                    "hhcurveto of three",
                    "0 0 rmoveto 100 0 rlineto 50 60 70 hhcurveto 0 200 rlineto endchar",
                ),
                (
                    "hvcurveto of six",
                    "0 0 rmoveto 1 2 100 200 300 400 hvcurveto endchar",
                ),
                (
                    "hvcurveto of seven",
                    "0 0 rmoveto 1 2 100 200 300 400 50 hvcurveto endchar",
                ),
                (
                    "vhcurveto of seven",
                    "0 0 rmoveto 1 2 100 200 300 400 50 vhcurveto endchar",
                ),
                (
                    "rcurveline of six",
                    "0 0 rmoveto 100 0 0 100 100 0 rcurveline endchar",
                ),
                ("rcurveline of two", "0 0 rmoveto 50 60 rcurveline endchar"),
                (
                    "rcurveline of nine",
                    "0 0 rmoveto 100 0 0 100 100 0 50 60 70 rcurveline endchar",
                ),
                (
                    "rlinecurve of six",
                    "0 0 rmoveto 100 0 0 100 100 0 rlinecurve endchar",
                ),
                (
                    "rlinecurve of nine",
                    "0 0 rmoveto 50 60 100 0 0 100 100 0 70 rlinecurve endchar",
                ),
                (
                    "flex of twelve",
                    "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 -50 flex 0 300 rlineto endchar",
                ),
                (
                    "flex of eleven",
                    "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 flex 0 300 rlineto endchar",
                ),
                (
                    "hflex of eight",
                    "0 0 rmoveto 10 20 80 30 30 20 10 500 hflex endchar",
                ),
                (
                    "a later endchar of one",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 endchar",
                ),
                (
                    "a later endchar of two",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 endchar",
                ),
                (
                    "a later endchar of three",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 7 endchar",
                ),
                (
                    "one number and no endchar",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5",
                ),
                (
                    "two numbers and no endchar",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6",
                ),
                (
                    "three numbers and no endchar",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto 5 6 7",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "widths",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "rmoveto of three",
                    "400 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "hstem of three",
                    "400 10 20 hstem 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "vmoveto of two",
                    "400 0 vmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "hmoveto of two",
                    "400 0 hmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                ("endchar of one", "400 endchar"),
                ("endchar alone", "endchar"),
                (
                    "hintmask first, of three",
                    "400 10 20 hintmask #80 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "cntrmask first, of three",
                    "400 10 20 cntrmask #80 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "hstemhm of three, then a mask",
                    "400 10 20 hstemhm 30 40 hintmask #C0 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width in a subroutine",
                    "-107 callsubr 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width computed",
                    "300 100 add 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width below 0",
                    "-250 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width and a half",
                    "200.5 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width and a quarter",
                    "200.25 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width below 0 and a half",
                    "-150.5 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "the second stems of three",
                    "10 20 hstem 400 30 40 vstem 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "stems of four then of three",
                    "10 20 30 40 hstem 400 1 2 vstem 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a width before dotsection",
                    "400 dotsection 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a second width",
                    "400 0 0 rmoveto 100 0 rlineto 0 200 rlineto 77 300 300 rmoveto 10 0 rlineto 0 10 rlineto endchar",
                ),
                (
                    "rmoveto of four",
                    "5 6 100 200 rmoveto 300 0 rlineto 0 300 rlineto endchar",
                ),
                (
                    "rmoveto of five",
                    "5 6 7 100 200 rmoveto 300 0 rlineto 0 300 rlineto endchar",
                ),
                (
                    "hmoveto of three",
                    "5 6 100 hmoveto 0 300 rlineto 200 0 rlineto endchar",
                ),
                (
                    "vmoveto of three",
                    "5 6 100 vmoveto 300 0 rlineto 0 200 rlineto endchar",
                ),
                ("a first endchar of two", "5 6 endchar"),
                ("a first endchar of three", "5 6 7 endchar"),
                (
                    "a first rlineto of three",
                    "400 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "hstem of one",
                    "400 hstem 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
            ],
            subrs: vec!["400 0 0 rmoveto return"],
            widths: Some(("300", "100")),
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "stack",
            glyphs: vec![
                ("48 arguments", "0 0 rmoveto 48*[ 10 ] hhcurveto endchar"),
                ("49 arguments", "0 0 rmoveto 5 48*[ 10 ] hhcurveto endchar"),
                (
                    "a 49th dropped at once",
                    "0 0 rmoveto 48*[ 10 ] 5 drop hhcurveto endchar",
                ),
                (
                    "dup of the 48th",
                    "0 0 rmoveto 48*[ 10 ] dup drop hhcurveto endchar",
                ),
                (
                    "drop of none",
                    "0 0 rmoveto 100 0 rlineto drop 0 300 rlineto endchar",
                ),
                (
                    "add of one",
                    "0 0 rmoveto 100 0 rlineto 300 add 0 exch rlineto endchar",
                ),
                (
                    "rlineto of none",
                    "0 0 rmoveto rlineto 100 0 rlineto 0 300 rlineto endchar",
                ),
                (
                    "a first rmoveto of none",
                    "rmoveto 100 0 rlineto 0 300 rlineto endchar",
                ),
                (
                    "callsubr of none",
                    "0 0 rmoveto 100 0 rlineto callsubr 0 300 rlineto endchar",
                ),
                (
                    "index below 0",
                    "0 0 rmoveto 100 0 300 -1 index rlineto endchar",
                ),
                (
                    "index of 0",
                    "0 0 rmoveto 100 0 300 0 index rlineto endchar",
                ),
                (
                    "index past the stack",
                    "0 0 rmoveto 100 0 300 7 index rlineto endchar",
                ),
                (
                    "roll by more than its count",
                    "0 0 rmoveto 0 300 50 0 3 4 roll rlineto endchar",
                ),
                (
                    "roll by less than 0",
                    "0 0 rmoveto 0 300 50 0 3 -1 roll rlineto endchar",
                ),
                (
                    "roll of more than the stack",
                    "0 0 rmoveto 0 300 50 0 9 1 roll rlineto endchar",
                ),
                (
                    "roll of none",
                    "0 0 rmoveto 100 300 0 1 roll rlineto endchar",
                ),
                (
                    "roll of fewer than none",
                    "0 0 rmoveto 100 300 -1 1 roll rlineto endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "numbers",
            glyphs: vec![
                (
                    "fractions",
                    "0 0 rmoveto 100.75 0 rlineto 0 200.75 rlineto endchar",
                ),
                (
                    "fractions below 0",
                    "0 0 rmoveto -100.75 0 rlineto 0 -200.75 rlineto endchar",
                ),
                (
                    "128 lines of a 128th",
                    "0 0 rmoveto 128*[ 0.0078125 0 rlineto ] 0 100 rlineto endchar",
                ),
                (
                    "32 65,536ths below a unit",
                    "0 0 rmoveto ~6619104 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "33 65,536ths below a unit",
                    "0 0 rmoveto ~6619103 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "a 128th below a unit",
                    "0 0 rmoveto 100.9921875 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "31 65,536ths below a unit below 0",
                    "-5 0 rmoveto ~-65567 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "32 65,536ths below a unit below 0",
                    "-5 0 rmoveto ~-65568 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "a sum past 32,767",
                    "0 0 rmoveto 32000 0 rlineto 1000 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "a sum below -32,768",
                    "0 0 rmoveto -32000 0 rlineto -1000 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "32,767",
                    "0 0 rmoveto 32767 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "add past 32,767",
                    "0 0 rmoveto 32000 1000 add 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "sub below -32,768",
                    "0 0 rmoveto -32000 1000 sub 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "mul past 32,767",
                    "0 0 rmoveto 300 300 mul 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div past 32,767",
                    "0 0 rmoveto 30000 0.25 div 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "neg of -32,768",
                    "0 0 rmoveto -32768 neg 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "abs of -32,768",
                    "0 0 rmoveto -32768 abs 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div by 0",
                    "0 0 rmoveto 300 0 div 32767 sub 30000 mul 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div of less than 0 by 0",
                    "0 0 rmoveto -300 0 div 32767 add 30000 mul 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div of 0 by 0",
                    "0 0 rmoveto 0 0 div 32767 sub 30000 mul 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "random",
                    "0 0 rmoveto 100 0 rlineto random 0 eq 300 mul 400 rlineto endchar",
                ),
                (
                    "random against 1",
                    "0 0 rmoveto 100 0 rlineto 0 400 300 random 1 ifelse rlineto endchar",
                ),
                (
                    "get before put",
                    "0 0 rmoveto 100 0 rlineto 5 get 400 rlineto endchar",
                ),
                (
                    "put and get at 31",
                    "0 0 rmoveto 100 0 rlineto 300 31 put 31 get 400 rlineto endchar",
                ),
                (
                    "put and get at 32",
                    "0 0 rmoveto 100 0 rlineto 300 32 put 32 get 400 rlineto endchar",
                ),
                (
                    "get at -1",
                    "0 0 rmoveto 100 0 rlineto -1 get 400 rlineto endchar",
                ),
                (
                    "sqrt of -900",
                    "0 0 rmoveto 100 0 rlineto -900 sqrt 400 rlineto endchar",
                ),
                (
                    "sqrt of 2",
                    "0 0 rmoveto 2 sqrt 1 sub ~1 div 27000 sub 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "sqrt of 3",
                    "0 0 rmoveto 3 sqrt 1.5 sub ~1 div 15000 sub 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "sqrt of a half",
                    "0 0 rmoveto 0.5 sqrt 0.5 sub ~1 div 13000 sub 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div of two thirds",
                    "0 0 rmoveto 2 3 div 30000 mul 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div of half a 65,536th",
                    "0 0 rmoveto ~1 2 div 1 30000 div div 1 30000 div div 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "div of half a 65,536th below 0",
                    "0 0 rmoveto ~-1 2 div 1 30000 div div 1 30000 div div 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "mul to half a 65,536th",
                    "0 0 rmoveto 0.5 ~1 mul 1 30000 div div 1 30000 div div 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "mul to half a 65,536th below 0",
                    "0 0 rmoveto -0.5 ~1 mul 1 30000 div div 1 30000 div div 0 rlineto 0 100 rlineto endchar",
                ),
                (
                    "eq of 3 and 3 as 16.16",
                    "0 0 rmoveto 3 3.0 eq 100 mul 50 add 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "not and and of a half",
                    "0 0 rmoveto 0.5 not 100 mul 50 add 0.5 0.5 and 100 mul 50 add rlineto endchar",
                ),
                (
                    "ifelse of equals",
                    "0 0 rmoveto 100 400 3 3 ifelse 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "index by 1 as 16.16",
                    "0 0 rmoveto 100 0 300 1.0 index rlineto endchar",
                ),
                (
                    "index by 1 computed",
                    "0 0 rmoveto 100 0 300 0 1 add index rlineto endchar",
                ),
                (
                    "roll of 3 computed",
                    "0 0 rmoveto 0 300 50 0 2 1 add 1 roll rlineto endchar",
                ),
                (
                    "roll by 1 and a half",
                    "0 0 rmoveto 0 300 50 0 3 1.5 roll rlineto endchar",
                ),
                (
                    "put at 5 computed",
                    "0 0 rmoveto 100 0 rlineto 300 2 3 add put 5 get 400 rlineto endchar",
                ),
                (
                    "get at 5 as 16.16",
                    "0 0 rmoveto 100 0 rlineto 300 5 put 5.0 get 400 rlineto endchar",
                ),
                (
                    "put at 32 alone",
                    "0 0 rmoveto 100 0 rlineto 300 32 put 0 400 rlineto endchar",
                ),
                (
                    "put at -1 alone",
                    "0 0 rmoveto 100 0 rlineto 300 -1 put 0 400 rlineto endchar",
                ),
                (
                    "get at 32 over a number",
                    "0 0 rmoveto 100 0 rlineto 0 32 get 400 rlineto endchar",
                ),
                (
                    "get at -1 over a number",
                    "0 0 rmoveto 100 0 rlineto 0 -1 get 400 rlineto endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "arithmetic",
            glyphs: vec![
                (
                    "abs, neg, add, sub",
                    "0 0 rmoveto -100 abs 0 rlineto 0 -200 neg rlineto 50 25 add 0 rlineto 0 80 30 sub rlineto endchar",
                ),
                (
                    "div, mul",
                    "0 0 rmoveto 300 4 div 0 rlineto 0 25 6 mul rlineto endchar",
                ),
                (
                    "sqrt",
                    "0 0 rmoveto 900 sqrt 0 rlineto 0 2 sqrt 100 mul rlineto endchar",
                ),
                (
                    "exch, drop, dup, index, roll",
                    "0 0 rmoveto 100 200 exch 999 drop rlineto 50 dup rlineto 10 20 30 2 index rlineto 0 10 0 0 3 1 roll rlineto endchar",
                ),
                (
                    "or, eq, not, ifelse, and",
                    "0 0 rmoveto 1 0 or 100 mul 3 3 eq 200 mul rlineto 0 not 50 mul 300 400 1 2 ifelse rlineto 7 0 and 9000 mul 10 rlineto endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "subrs",
            glyphs: vec![
                ("callsubr", "0 0 rmoveto -107 callsubr endchar"),
                ("callgsubr", "0 0 rmoveto -107 callgsubr endchar"),
                (
                    "an index past the subroutines",
                    "0 0 rmoveto 100 0 rlineto 5 callsubr 0 300 rlineto endchar",
                ),
                (
                    "an index below 0",
                    "0 0 rmoveto 100 0 rlineto -108 callsubr 0 300 rlineto endchar",
                ),
                (
                    "a global index past the subroutines",
                    "0 0 rmoveto 100 0 rlineto 5 callgsubr 0 300 rlineto endchar",
                ),
                (
                    "an index of three bytes",
                    "0 0 rmoveto #1C #FF #95 callsubr endchar",
                ),
                (
                    "an index computed",
                    "0 0 rmoveto -108 1 add callsubr endchar",
                ),
                (
                    "a global index computed",
                    "0 0 rmoveto -108 1 add callgsubr endchar",
                ),
                (
                    "an index duplicated",
                    "0 0 rmoveto -107 dup drop callsubr endchar",
                ),
                (
                    "an index put and got",
                    "0 0 rmoveto -107 0 put 0 get callsubr endchar",
                ),
                (
                    "a whole index as 16.16",
                    "0 0 rmoveto -107.0 callsubr endchar",
                ),
                (
                    "index 0 and a quarter",
                    "0 0 rmoveto -106.75 callsubr endchar",
                ),
                ("index 0 and a half", "0 0 rmoveto -106.5 callsubr endchar"),
                (
                    "index 0 and three quarters",
                    "0 0 rmoveto -106.25 callsubr endchar",
                ),
                (
                    "return in the glyph",
                    "0 0 rmoveto 100 0 rlineto 0 200 rlineto return 0 700 rlineto endchar",
                ),
                (
                    "a subroutine with no return",
                    "0 0 rmoveto 100 0 rlineto -104 callsubr 0 700 rlineto endchar",
                ),
                (
                    "no endchar after a subroutine with no return",
                    "0 0 rmoveto 100 0 rlineto -104 callsubr",
                ),
                (
                    "a subroutine that calls itself",
                    "0 0 rmoveto -103 callsubr endchar",
                ),
                (
                    "div by 0 for an index",
                    "0 0 rmoveto 300 0 div callsubr endchar",
                ),
                (
                    "get before put for an index",
                    "0 0 rmoveto 5 get callsubr endchar",
                ),
                (
                    "sqrt of -900 for an index",
                    "0 0 rmoveto -900 sqrt callsubr endchar",
                ),
                ("subroutine 107", "0 0 rmoveto 0 callsubr endchar"),
                (
                    "an index rolled",
                    "0 0 rmoveto -107 50 0 3 2 roll callsubr endchar",
                ),
                (
                    "an index as 16.16 rolled",
                    "0 0 rmoveto -107.0 50 0 3 2 roll callsubr endchar",
                ),
            ],
            subrs: [
                &[
                    "100 0 rlineto 0 100 rlineto return",
                    "200 0 rlineto 0 200 rlineto return",
                    "300 0 rlineto 0 300 rlineto return",
                    "0 200 rlineto",
                    "10 0 rlineto -103 callsubr return",
                ][..],
                &["return"; 102][..],
                &["300 0 rlineto 0 100 rlineto return"][..],
            ]
            .concat(),
            globals: vec!["400 0 rlineto 0 50 rlineto return"],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "no-subrs",
            glyphs: vec![
                (
                    "callsubr with no Subrs",
                    "0 0 rmoveto 100 0 rlineto -107 callsubr 0 300 rlineto endchar",
                ),
                (
                    "callgsubr with no global subroutine",
                    "0 0 rmoveto 100 0 rlineto -107 callgsubr 0 300 rlineto endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "nesting",
            glyphs: vec![
                ("1 deep", "0 0 rmoveto -91 callsubr endchar"),
                ("10 deep", "0 0 rmoveto -100 callsubr endchar"),
                ("11 deep", "0 0 rmoveto -101 callsubr endchar"),
                ("16 deep", "0 0 rmoveto -106 callsubr endchar"),
                ("17 deep", "0 0 rmoveto -107 callsubr endchar"),
            ],
            subrs: vec![
                "-106 callsubr return",
                "-105 callsubr return",
                "-104 callsubr return",
                "-103 callsubr return",
                "-102 callsubr return",
                "-101 callsubr return",
                "-100 callsubr return",
                "-99 callsubr return",
                "-98 callsubr return",
                "-97 callsubr return",
                "-96 callsubr return",
                "-95 callsubr return",
                "-94 callsubr return",
                "-93 callsubr return",
                "-92 callsubr return",
                "-91 callsubr return",
                "100 0 rlineto 0 200 rlineto return",
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "bias",
            glyphs: vec![
                ("the first of 1,240", "0 0 rmoveto -1131 callsubr endchar"),
                ("the last of 1,240", "0 0 rmoveto 108 callsubr endchar"),
                ("-107 of 1,240", "0 0 rmoveto -107 callsubr endchar"),
                (
                    "the first global of 1,240",
                    "0 0 rmoveto -1131 callgsubr endchar",
                ),
                (
                    "the last global of 1,240",
                    "0 0 rmoveto 108 callgsubr endchar",
                ),
                ("past the last of 1,240", "0 0 rmoveto 109 callsubr endchar"),
            ],
            subrs: [
                &["100 0 rlineto 0 200 rlineto return"][..],
                &["return"; 1238][..],
                &["300 0 rlineto 0 400 rlineto return"][..],
            ]
            .concat(),
            globals: [
                &["200 0 rlineto 0 100 rlineto return"][..],
                &["return"; 1238][..],
                &["400 0 rlineto 0 300 rlineto return"][..],
            ]
            .concat(),
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "hints",
            glyphs: vec![
                (
                    "stems and a hintmask",
                    "10 20 hstemhm 30 40 vstemhm hintmask #C0 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "vstems implied by a hintmask",
                    "10 20 hstemhm 30 40 hintmask #C0 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "vstems implied by a cntrmask",
                    "10 20 hstemhm 30 40 cntrmask #C0 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a cntrmask and a hintmask",
                    "10 20 hstemhm 30 40 vstemhm cntrmask #C0 hintmask #C0 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "hstem and vstem",
                    "10 20 hstem 30 40 vstem 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "dotsection",
                    "0 0 rmoveto 100 0 rlineto dotsection 0 200 rlineto endchar",
                ),
                (
                    "eight stems' mask",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "eight stems and five implied",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 1 2 3 4 5 6 7 8 9 10 hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a mask's bits past its stems",
                    "10 20 hstemhm 30 40 vstemhm hintmask #FF 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a hintmask with no stems",
                    "0 0 rmoveto 100 0 rlineto hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a cntrmask with no stems",
                    "0 0 rmoveto 100 0 rlineto cntrmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a mask cut by the end",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 hstemhm 0 0 rmoveto 100 0 rlineto 0 200 rlineto hintmask #FF",
                ),
                (
                    "a mask cut by a subroutine's end",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 hstemhm 0 0 rmoveto 100 0 rlineto -107 callsubr #FF 0 200 rlineto endchar",
                ),
                (
                    "96 stems",
                    "4*[ 48*[ 1 ] hstemhm ] hintmask 12*[ #FF ] 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "97 stems",
                    "4*[ 48*[ 1 ] hstemhm ] 1 2 vstemhm hintmask 12*[ #FF ] #0E 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "97 stems, the last implied",
                    "4*[ 48*[ 1 ] hstemhm ] 1 2 hintmask 12*[ #FF ] #0E 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "97 stems and no mask",
                    "4*[ 48*[ 1 ] hstem ] 1 2 hstem 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "a later hstemhm of fifteen",
                    "10 20 hstemhm 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 hstemhm hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "fifteen implied by a mask",
                    "10 20 hstemhm 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a stem after the moveto",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hstemhm hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a vstem after the moveto",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 0 0 rmoveto 100 0 rlineto 17 18 vstemhm hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "stems after a moveto alone",
                    "0 hmoveto 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 17 18 hstemhm 100 0 rlineto hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a stem after a hintmask",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm hintmask #FF 17 18 hstemhm hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "a stem after a cntrmask",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm cntrmask #FF 17 18 hstemhm hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "what a late stem's operator leaves",
                    "10 20 hstemhm 0 0 rmoveto 100 0 rlineto 0 200 30 40 hstemhm rlineto 0 300 rlineto endchar",
                ),
                (
                    "two numbers before a hintmask after the moveto",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 0 0 rmoveto 100 0 rlineto 17 18 hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "two numbers before a cntrmask after the moveto",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 0 0 rmoveto 100 0 rlineto 17 18 cntrmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "one number before a hintmask after the moveto",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 0 0 rmoveto 100 0 rlineto 17 hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "two numbers before a second hintmask",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm hintmask #FF 17 18 hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "two numbers before a hintmask after a cntrmask",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm cntrmask #FF 17 18 hintmask 12*[ 1 ] hlineto endchar",
                ),
                (
                    "two numbers before a mask and no stems",
                    "0 0 rmoveto 100 0 rlineto 17 18 hintmask 12*[ 1 ] hlineto endchar",
                ),
            ],
            subrs: vec!["hintmask #FF"],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "reserved",
            glyphs: vec![
                (
                    "operator 0",
                    "0 0 rmoveto 100 0 rlineto 0 200 #00 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 2",
                    "0 0 rmoveto 100 0 rlineto 0 200 #02 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 9",
                    "0 0 rmoveto 100 0 rlineto 0 200 #09 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 13",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0D rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 15",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0F rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 16",
                    "0 0 rmoveto 100 0 rlineto 0 200 #10 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 17",
                    "0 0 rmoveto 100 0 rlineto 0 200 #11 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 0",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #00 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 1",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #01 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 2",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #02 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 6",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #06 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 7",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #07 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 8",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #08 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 13",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #0D rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 16",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #10 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 17",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #11 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 19",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #13 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 25",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #19 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 31",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #1F rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 32",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #20 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 33",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #21 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 38",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #26 rlineto 0 300 rlineto endchar",
                ),
                (
                    "operator 12 255",
                    "0 0 rmoveto 100 0 rlineto 0 200 #0C #FF rlineto 0 300 rlineto endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "flex",
            glyphs: vec![
                (
                    "flex",
                    "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 -50 50 flex endchar",
                ),
                (
                    "flex of a depth of 10,000",
                    "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 -50 10000 flex endchar",
                ),
                (
                    "a flex two units high of a depth of 50",
                    "0 0 rmoveto 10 0 20 2 30 0 30 0 20 -2 10 0 50 flex endchar",
                ),
                ("hflex", "0 0 rmoveto 10 20 80 30 30 20 10 hflex endchar"),
                (
                    "hflex1",
                    "0 0 rmoveto 10 20 20 60 30 30 20 -60 10 hflex1 endchar",
                ),
                (
                    "flex1 across",
                    "0 0 rmoveto 10 50 20 30 30 0 30 0 20 -30 10 flex1 endchar",
                ),
                (
                    "flex1 up",
                    "0 0 rmoveto 50 10 30 20 0 30 0 30 -30 20 10 flex1 endchar",
                ),
                (
                    "flex1 of as far across as up",
                    "0 0 rmoveto 10 50 20 30 30 0 30 0 -10 0 15 flex1 endchar",
                ),
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "seac",
            glyphs: vec![
                (
                    "the base",
                    "600 0 0 rmoveto 100 0 rlineto 0 200 rlineto endchar",
                ),
                (
                    "the accent",
                    "700 0 0 rmoveto 50 0 rlineto 0 50 rlineto endchar",
                ),
                ("endchar of five", "400 300 400 65 66 endchar"),
                ("endchar of four", "300 400 65 66 endchar"),
                ("an accent that is one itself", "600 100 65 67 endchar"),
                ("a base that is one itself", "0 0 67 66 endchar"),
                ("itself its base", "300 400 71 66 endchar"),
                ("in a subroutine", "-107 callsubr"),
                ("after a moveto", "700 800 rmoveto 300 400 65 66 endchar"),
                (
                    "after a subpath",
                    "-500 -500 rmoveto 100 0 rlineto 0 100 rlineto 300 400 65 66 endchar",
                ),
                (
                    "a base of one stem under eight stems",
                    "1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 hstemhm 0 0 76 66 endchar",
                ),
                (
                    "a glyph of one stem, a mask of two bytes",
                    "10 20 hstemhm hintmask #80 #0E 0 0 rmoveto 130 0 rlineto 0 50 rlineto endchar",
                ),
                (
                    "an accent the font has no glyph for",
                    "300 400 65 200 endchar",
                ),
                ("an accent of code 0", "300 400 65 0 endchar"),
                ("endchar of six", "5 400 300 400 65 66 endchar"),
                ("endchar of seven", "5 6 7 300 400 65 66 endchar"),
                ("a code and a half", "300 400 65.5 66 endchar"),
                ("a code computed", "300 400 65 60 6 add endchar"),
                ("a base that begins off the origin", "0 0 84 66 endchar"),
                (
                    "a glyph that begins off the origin",
                    "500 500 rmoveto 10 0 rlineto 0 10 rlineto endchar",
                ),
                (
                    "an accent that begins off the origin",
                    "300 400 65 84 endchar",
                ),
                (
                    "an offset and three quarters",
                    "300.75 400.75 65 66 endchar",
                ),
            ],
            subrs: vec!["300 400 65 66 endchar"],
            widths: Some(("300", "100")),
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-real",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 400 over 100",
                    "400 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300", "100")),
            matrices: vec![vec!["0.0005", "0", "0", "0.0005", "0", "0"]],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-sheared",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 400 over 100",
                    "400 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300", "100")),
            matrices: vec![vec!["0.001", "0", "0.0005", "0.001", "0", "0"]],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-moved",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 400 over 100",
                    "400 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300", "100")),
            matrices: vec![vec!["0.0005", "0", "0", "0.0005", "0.05", "0.1"]],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-five",
            glyphs: vec![("a glyph", "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar")],
            matrices: vec![vec!["0.0005", "0", "0", "0.0005", "0"]],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-seven",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 400 over 100",
                    "400 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300", "100")),
            matrices: vec![vec!["0.0005", "0", "0", "0.0005", "0", "0", "0"]],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-twice",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 400 over 100",
                    "400 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300", "100")),
            matrices: vec![
                vec!["0.0005", "0", "0", "0.0005", "0", "0"],
                vec!["0.002", "0", "0", "0.002", "0", "0"],
            ],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "matrix-flat",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 400 over 100",
                    "400 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300", "100")),
            matrices: vec![vec!["0.001", "0", "0", "0", "0", "0"]],
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "widths-real",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200",
                    "200 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200 and a quarter",
                    "200.25 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200 and a half",
                    "200.5 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200 and three quarters",
                    "200.75 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("300.75", "100.75")),
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "widths-negative",
            glyphs: vec![
                (
                    "no width",
                    "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200",
                    "200 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200 and a quarter",
                    "200.25 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200 and a half",
                    "200.5 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
                (
                    "a width of 200 and three quarters",
                    "200.75 0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar",
                ),
            ],
            widths: Some(("-300.5", "-100.5")),
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "bbox-three",
            glyphs: vec![("a glyph", "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar")],
            bbox: Some(vec![10, -210, 1210]),
            ..DrawFamily::default()
        },
        DrawFamily {
            name: "bbox-five",
            glyphs: vec![("a glyph", "0 0 rmoveto 400 0 rlineto 0 600 rlineto endchar")],
            bbox: Some(vec![10, -210, 1210, 1310, 77]),
            ..DrawFamily::default()
        },
    ]
}
