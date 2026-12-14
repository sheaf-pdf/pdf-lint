//! A glyphless Type 0 `/Identity-H` font for invisible, searchable text
//! (ISO 32000-2, 9.7, 9.8, 9.9 and 9.10.3).
//!
//! [`GlyphlessFont`] builds a self-contained Type 0 composite font backed by a
//! minimal two-glyph TrueType program (an empty `.notdef` at GID 0 and a
//! single `[0, 0, 500, 1000]` bounding-box glyph at GID 1, both 500 units wide
//! in a 1000-unit em square with `Ascent = 1000` and `Descent = 0`). The GID 1
//! outline is never painted in text rendering mode `3 Tr`
//! (`TextMode::Invisible`), while ensuring PDF readers compute full-height
//! character selection boxes on upright and rotated pages. Every non-zero
//! 16-bit CID maps through `/CIDToGIDMap` to GID 1 so no rendered character
//! code ever references `.notdef` (GID 0), while `/DW 500` gives every
//! character a uniform half-em advance that a caller scales with `Tz` to match
//! arbitrary word boxes.
//!
//! - **Basic Multilingual Plane (`U+0001..=U+D7FF`, `U+E000..=U+FFFE`):**
//!   each scalar value is encoded as its own big-endian 2-byte CID. The
//!   `/ToUnicode` CMap lists 248 `bfrange` mappings across `<= 100`-entry
//!   blocks that never cross high-byte boundaries (`<XX00> <XXFF> <XX00>`),
//!   avoiding both high-byte-crossing rejections and `> 100`-entry CMap block
//!   drops in downstream PDF readers.
//! - **Supplementary planes (`U+10000..=U+10FFFF`):** when constructed via
//!   [`GlyphlessFont::for_texts`] or [`GlyphlessFont::with_supplementary`],
//!   distinct supplementary scalar values are assigned deterministic CIDs in
//!   the otherwise unused `0xD800..=0xDFFF` range (up to [`MAX_SUPPLEMENTARY`]
//!   = 2,048 distinct code points per font) and mapped to their UTF-16BE
//!   surrogate pairs via `<= 100`-entry `beginbfchar` blocks. Each
//!   supplementary character therefore remains a single 2-byte character code
//!   with one 500-unit advance and decodes cleanly without lone surrogates.
//!
//! Because BMP-only fonts produce identical objects every time,
//! [`GlyphlessFont::res`] caches the canonical BMP resource in memory so
//! content-addressed resource deduplication writes it once per document across
//! any number of pages.

use std::collections::BTreeSet;
use std::fmt::{self, Write as _};
use std::sync::OnceLock;

use pdf_content_streams::Res;
use pdf_objects::object::Stream;
use pdf_objects::{Dict, Object, dict};

use crate::Font;

/// Default horizontal advance width of every glyph in [`GlyphlessFont`], in
/// glyph units (thousandths of an em): 500, matching `/DW 500`.
pub const DEFAULT_WIDTH: u16 = 500;

/// Canonical `/BaseFont` and `/FontName` of a glyphless font.
pub const BASE_FONT: &str = "GlyphLessFont";

/// Maximum distinct supplementary-plane (`U+10000..=U+10FFFF`) scalar values
/// mapped into the `0xD800..=0xDFFF` CID slots of one [`GlyphlessFont`].
pub const MAX_SUPPLEMENTARY: usize = 0x0800;

/// First CID allocated to supplementary-plane characters.
const SUPPLEMENTARY_START: u16 = 0xD800;

/// Replacement CID emitted by [`GlyphlessFont::encode`] for characters with no
/// mapping (NUL, U+FFFF, or an unregistered supplementary scalar value).
const REPLACEMENT_CID: u16 = 0xFFFD;

/// Maximum entries per `beginbfrange` / `beginbfchar` block in `/ToUnicode`
/// (Adobe CMap specification limit honored by readers).
const CMAP_BLOCK: usize = 100;

/// `/Flags` in the font descriptor: FixedPitch (bit 1) | Symbolic (bit 3).
const DESCRIPTOR_FLAGS: i64 = (1 << 0) | (1 << 2);

/// Start of the `/ToUnicode` CMap stream.
const CMAP_HEAD: &str = "/CIDInit /ProcSet findresource begin
12 dict begin
begincmap
/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def
/CMapName /Adobe-Identity-UCS def
/CMapType 2 def
1 begincodespacerange
<0000> <FFFF>
endcodespacerange
";

/// End of the `/ToUnicode` CMap stream.
const CMAP_TAIL: &str = "endcmap
CMapName currentdict /CMap defineresource pop
end
end
";

/// A glyphless Type 0 `/Identity-H` font resource for invisible, searchable
/// text layers.
///
/// Construct a canonical BMP font with [`GlyphlessFont::new`] (or
/// [`Default::default`]), or scan the text to be encoded with
/// [`GlyphlessFont::for_texts`] so supplementary-plane Unicode characters
/// (`U+10000..=U+10FFFF`) receive single-CID UTF-16BE `/ToUnicode` mappings.
///
/// Its `Debug` implementation reports only the count of supplementary
/// characters mapped, never any character values from document text.
///
/// ```
/// use pdf_fonts::GlyphlessFont;
///
/// let font = GlyphlessFont::for_texts(["Hello", "😀"]);
/// assert_eq!(font.supplementary_count(), 1);
/// let codes = font.encode("Hi😀");
/// assert_eq!(codes.len(), 6);
/// let res = font.res();
/// assert_eq!(res, GlyphlessFont::for_texts(["😀"]).res());
/// ```
#[derive(Clone, Default, PartialEq, Eq, Hash)]
pub struct GlyphlessFont {
    /// Sorted, deduplicated supplementary scalar values (`> U+FFFF`), at most
    /// [`MAX_SUPPLEMENTARY`]. Entry `i` is assigned CID `0xD800 + i`.
    supplementary: Vec<char>,
}

impl fmt::Debug for GlyphlessFont {
    /// Reports only the supplementary character count, never text characters.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GlyphlessFont")
            .field("supplementary_count", &self.supplementary.len())
            .finish()
    }
}

impl GlyphlessFont {
    /// Canonical glyphless font covering every valid Basic Multilingual Plane
    /// scalar value (`U+0001..=U+D7FF`, `U+E000..=U+FFFE`).
    #[must_use]
    pub const fn new() -> GlyphlessFont {
        GlyphlessFont {
            supplementary: Vec::new(),
        }
    }

    /// Builds a glyphless font covering the BMP plus every distinct
    /// supplementary-plane (`U+10000..=U+10FFFF`) scalar value occurring in
    /// `texts`, ordered deterministically by Unicode scalar value (up to
    /// [`MAX_SUPPLEMENTARY`]).
    ///
    /// When `texts` contain no supplementary-plane characters, returns the
    /// canonical BMP font whose [`res`](Self::res) matches
    /// [`GlyphlessFont::new`].
    #[must_use]
    pub fn for_texts<'a>(texts: impl IntoIterator<Item = &'a str>) -> GlyphlessFont {
        Self::with_supplementary(texts.into_iter().flat_map(str::chars))
    }

    /// Builds a glyphless font covering the BMP plus every distinct
    /// supplementary-plane (`> U+FFFF`) scalar value yielded by `chars`,
    /// ordered deterministically (up to [`MAX_SUPPLEMENTARY`]). BMP characters
    /// in `chars` are ignored since they are always mapped.
    #[must_use]
    pub fn with_supplementary(chars: impl IntoIterator<Item = char>) -> GlyphlessFont {
        let mut set = BTreeSet::new();
        for ch in chars {
            if ch as u32 > 0xFFFF {
                set.insert(ch);
            }
        }
        let supplementary = set.into_iter().take(MAX_SUPPLEMENTARY).collect();
        GlyphlessFont { supplementary }
    }

    /// Whether this font carries custom supplementary-plane CID mappings.
    #[must_use]
    pub fn has_supplementary(&self) -> bool {
        !self.supplementary.is_empty()
    }

    /// Number of supplementary-plane (`> U+FFFF`) characters mapped in this
    /// font.
    #[must_use]
    pub fn supplementary_count(&self) -> usize {
        self.supplementary.len()
    }

    /// Returns the 16-bit CID for `ch`, or `None` if `ch` is `'\0'`,
    /// `'\u{FFFF}'`, or a supplementary-plane character not registered in this
    /// font.
    #[must_use]
    pub fn cid(&self, ch: char) -> Option<u16> {
        let cp = ch as u32;
        if cp == 0 || cp == 0xFFFF {
            return None;
        }
        if let Ok(bmp) = u16::try_from(cp) {
            // `char` never holds UTF-16 surrogates 0xD800..=0xDFFF.
            return Some(bmp);
        }
        let idx = self.supplementary.binary_search(&ch).ok()?;
        Some(SUPPLEMENTARY_START + idx as u16)
    }

    /// Encodes `text` as big-endian 2-byte `/Identity-H` character codes for
    /// this font.
    ///
    /// Every valid BMP scalar value (except `'\0'` and `'\u{FFFF}'`) and every
    /// registered supplementary character encodes to its exact 2-byte CID. Any
    /// unmapped character (`'\0'`, `'\u{FFFF}'`, or an unregistered
    /// supplementary character) is encoded as `U+FFFD` (`0xFFFD`) so no code
    /// ever emits CID 0 (`.notdef`) or a lone surrogate.
    #[must_use]
    pub fn encode(&self, text: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(text.len().saturating_mul(2));
        for ch in text.chars() {
            let cid = self.cid(ch).unwrap_or(REPLACEMENT_CID);
            out.extend_from_slice(&cid.to_be_bytes());
        }
        out
    }

    /// Builds the six PDF objects making up this Type 0 font, with placeholder
    /// indirect references `(1, 0)..=(5, 0)` ready for [`Res::of`]:
    ///
    /// 0. Type 0 font dictionary (`/Subtype /Type0`, `/Encoding /Identity-H`,
    ///    `/BaseFont /GlyphLessFont`).
    /// 1. Descendant `/CIDFontType2` dictionary (`/DW 500`, `/CIDToGIDMap`).
    /// 2. `/FontDescriptor` (`/FontBBox [0 0 1000 1000]`, `/Ascent 1000`,
    ///    `/Descent 0`, `/Flags 5`, `/FontFile2`).
    /// 3. `/FontFile2` stream holding the minimal 2-glyph TrueType program.
    /// 4. `/ToUnicode` CMap stream with `<= 100`-entry blocks and no high-byte
    ///    boundary crossings.
    /// 5. `/CIDToGIDMap` stream mapping CID 0 to GID 0 and every CID
    ///    `1..=65535` to GID 1 (non-`.notdef` glyph).
    ///
    /// Streams are unfiltered; callers writing to a PDF file deflate them as
    /// part of writing.
    #[must_use]
    pub fn objects(&self) -> Vec<Object> {
        let name = Object::name(BASE_FONT);
        let type0 = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("Type0"),
            "BaseFont" => name.clone(),
            "Encoding" => Object::name("Identity-H"),
            "DescendantFonts" => vec![Object::reference(1)],
            "ToUnicode" => Object::reference(4),
        };
        let cid_font = dict! {
            "Type" => Object::name("Font"),
            "Subtype" => Object::name("CIDFontType2"),
            "BaseFont" => name.clone(),
            "CIDSystemInfo" => dict! {
                "Registry" => Object::text("Adobe"),
                "Ordering" => Object::text("Identity"),
                "Supplement" => 0,
            },
            "FontDescriptor" => Object::reference(2),
            "DW" => i64::from(DEFAULT_WIDTH),
            "CIDToGIDMap" => Object::reference(5),
        };
        let descriptor = dict! {
            "Type" => Object::name("FontDescriptor"),
            "FontName" => name,
            "Flags" => DESCRIPTOR_FLAGS,
            "FontBBox" => vec![
                Object::from(0),
                Object::from(0),
                Object::from(1000),
                Object::from(1000),
            ],
            "ItalicAngle" => 0,
            "Ascent" => 1000,
            "Descent" => 0,
            "CapHeight" => 1000,
            "StemV" => 80,
            "FontFile2" => Object::reference(3),
        };
        let ttf = Self::program_bytes();
        let font_file = Stream::new(dict! { "Length1" => ttf.len() as i64 }, ttf.to_vec());
        let to_unicode = Stream::new(Dict::new(), build_to_unicode(&self.supplementary));
        let cid_to_gid = Stream::new(Dict::new(), cid_to_gid_map().to_vec());
        vec![
            Object::from(type0),
            Object::from(cid_font),
            Object::from(descriptor),
            Object::from(font_file),
            Object::from(to_unicode),
            Object::from(cid_to_gid),
        ]
    }

    /// Returns this font as a content-addressed [`Res`] ready for
    /// [`ContentWriter::font`](pdf_content_streams::ContentWriter::font) and
    /// [`Res::object_in`].
    ///
    /// For the canonical BMP-only font (no supplementary mappings), returns a
    /// cached clone so repeated calls allocate nothing and compare in `O(1)`.
    #[must_use]
    pub fn res(&self) -> Res {
        if self.supplementary.is_empty() {
            static CANONICAL: OnceLock<Res> = OnceLock::new();
            return CANONICAL
                .get_or_init(|| {
                    Res::of(GlyphlessFont::new().objects())
                        .expect("glyphless font streams are held in memory")
                })
                .clone();
        }
        Res::of(self.objects()).expect("glyphless font streams are held in memory")
    }

    /// Returns the deterministic bytes of the minimal embedded TrueType
    /// program (empty `.notdef` at GID 0 and `[0, 0, 500, 1000]` box glyph at
    /// GID 1, `unitsPerEm = 1000`, `ascender = 1000`, `descender = 0`).
    #[must_use]
    pub fn program_bytes() -> &'static [u8] {
        static PROGRAM: OnceLock<Vec<u8>> = OnceLock::new();
        PROGRAM.get_or_init(build_minimal_ttf)
    }

    /// Returns `true` if `base_font` (a font's `/BaseFont` name bytes, with an
    /// optional 6-uppercase-letter `ABCDEF+` subset prefix stripped) matches a
    /// known glyphless invisible-text font (`GlyphLessFont` or `Occulta`,
    /// matched ASCII case-insensitively).
    #[must_use]
    pub fn is_known_base_font(base_font: &[u8]) -> bool {
        let stripped = strip_subset_prefix(base_font);
        stripped.eq_ignore_ascii_case(b"GlyphLessFont") || stripped.eq_ignore_ascii_case(b"Occulta")
    }

    /// Returns `true` if `font`'s `/BaseFont` matches a known glyphless font
    /// ([`GlyphlessFont::is_known_base_font`]).
    #[must_use]
    pub fn is_glyphless(font: &Font) -> bool {
        font.base_font().is_some_and(Self::is_known_base_font)
    }
}

/// Strips a PDF 6-uppercase-letter subset tag (`ABCDEF+`, ISO 32000-2 §9.6.4)
/// from `base_font` if present.
fn strip_subset_prefix(base_font: &[u8]) -> &[u8] {
    if base_font.len() > 7
        && base_font[6] == b'+'
        && base_font[..6].iter().all(u8::is_ascii_uppercase)
    {
        &base_font[7..]
    } else {
        base_font
    }
}

/// Shared `/CIDToGIDMap` stream bytes: 65,536 big-endian `u16` entries mapping
/// CID 0 to GID 0 (`.notdef`) and CIDs `1..=65535` to GID 1 (empty glyph).
fn cid_to_gid_map() -> &'static [u8] {
    static MAP: OnceLock<Vec<u8>> = OnceLock::new();
    MAP.get_or_init(|| {
        let mut map = Vec::with_capacity(65_536 * 2);
        // CID 0 -> GID 0 (.notdef)
        map.extend_from_slice(&0u16.to_be_bytes());
        // CID 1..=65535 -> GID 1 (empty non-.notdef glyph)
        for _ in 1..=u16::MAX {
            map.extend_from_slice(&1u16.to_be_bytes());
        }
        map
    })
}

/// Builds the `/ToUnicode` CMap stream:
/// - 248 single-high-byte `bfrange` mappings covering `0x0001..=0xD7FF` and
///   `0xE000..=0xFFFE`, split into blocks of at most 100 entries;
/// - Optional `bfchar` entries mapping `0xD800 + i` to each supplementary
///   character's UTF-16BE surrogate pair, split into blocks of at most 100.
fn build_to_unicode(supplementary: &[char]) -> Vec<u8> {
    let mut ranges: Vec<(u16, u16)> = Vec::with_capacity(248);
    // 0x0001..=0x00FF (skip CID 0)
    ranges.push((0x0001, 0x00FF));
    // 0x0100..=0xD7FF (each range stays within one high byte)
    for hi in 0x01u16..=0xD7u16 {
        let base = hi << 8;
        ranges.push((base, base | 0x00FF));
    }
    // Skip 0xD800..=0xDFFF (reserved for supplementary bfchar mappings)
    // 0xE000..=0xFEFF
    for hi in 0xE0u16..=0xFEu16 {
        let base = hi << 8;
        ranges.push((base, base | 0x00FF));
    }
    // 0xFF00..=0xFFFE (skip noncharacter U+FFFF)
    ranges.push((0xFF00, 0xFFFE));

    let mut cmap = String::with_capacity(6400 + supplementary.len() * 20);
    cmap.push_str(CMAP_HEAD);
    for chunk in ranges.chunks(CMAP_BLOCK) {
        let _ = writeln!(cmap, "{} beginbfrange", chunk.len());
        for &(lo, hi) in chunk {
            let _ = writeln!(cmap, "<{lo:04X}> <{hi:04X}> <{lo:04X}>");
        }
        cmap.push_str("endbfrange\n");
    }
    if !supplementary.is_empty() {
        for (block_idx, chunk) in supplementary.chunks(CMAP_BLOCK).enumerate() {
            let _ = writeln!(cmap, "{} beginbfchar", chunk.len());
            let base = SUPPLEMENTARY_START + (block_idx * CMAP_BLOCK) as u16;
            for (offset, &ch) in chunk.iter().enumerate() {
                let cid = base + offset as u16;
                let mut pair = [0u16; 2];
                let units = ch.encode_utf16(&mut pair);
                let _ = write!(cmap, "<{cid:04X}> <");
                for &unit in &*units {
                    let _ = write!(cmap, "{unit:04X}");
                }
                cmap.push_str(">\n");
            }
            cmap.push_str("endbfchar\n");
        }
    }
    cmap.push_str(CMAP_TAIL);
    cmap.into_bytes()
}

/// Builds a deterministic minimal OpenType/TrueType SFNT with 2 glyphs:
/// - GID 0: `.notdef` (advance 500, lsb 0, empty outline)
/// - GID 1: `[0, 0, 500, 1000]` box glyph (advance 500, lsb 0)
///
/// Tables are written in strictly ascending tag order (`glyf`, `head`, `hhea`,
/// `hmtx`, `loca`, `maxp`, `name`, `post`) with valid per-table checksums and
/// `head.checkSumAdjustment` (ISO 32000-2 §9.9.1; no `cmap` or `OS/2` needed
/// in a CIDFontType2 program).
fn build_minimal_ttf() -> Vec<u8> {
    let glyf = ttf_glyf();
    let loca = ttf_loca(glyf.len());
    let tables: [([u8; 4], Vec<u8>); 8] = [
        (*b"glyf", glyf),
        (*b"head", ttf_head()),
        (*b"hhea", ttf_hhea()),
        (*b"hmtx", ttf_hmtx()),
        (*b"loca", loca),
        (*b"maxp", ttf_maxp()),
        (*b"name", ttf_name()),
        (*b"post", ttf_post()),
    ];
    assemble_sfnt(&tables)
}

/// Minimal `glyf` table:
/// - GID 0 (`.notdef`): empty (0 bytes, `loca[0..=1] == 0..0`).
/// - GID 1: simple 1-contour 4-point rectangle `[0, 0, 500, 1000]` matching
///   `/DW 500`, `Ascent = 1000`, `Descent = 0`. Never painted in `3 Tr`
///   (`TextMode::Invisible`), while ensuring FreeType/PDFium compute the exact
///   full glyph box `[0, 0, 500, 1000]` instead of collapsing empty outlines to
///   a `0.01`-em sliver (which breaks selection quads and `90°`/`270°` text
///   extraction in PDFium).
fn ttf_glyf() -> Vec<u8> {
    let mut g = Vec::with_capacity(28);
    // Header: numberOfContours = 1, xMin = 0, yMin = 0, xMax = 500, yMax = 1000.
    for v in [1i16, 0, 0, DEFAULT_WIDTH as i16, 1000] {
        g.extend_from_slice(&v.to_be_bytes());
    }
    // endPtsOfContours = [3], instructionLength = 0.
    g.extend_from_slice(&3u16.to_be_bytes());
    g.extend_from_slice(&0u16.to_be_bytes());
    // 4 on-curve points forming `(0, 0) -> (500, 0) -> (500, 1000) -> (0, 1000)`:
    // - pt0: dx=0 (X_IS_SAME), dy=0 (Y_IS_SAME) => 0x01 | 0x10 | 0x20 = 0x31
    // - pt1: dx=+500 (i16),    dy=0 (Y_IS_SAME) => 0x01 | 0x20 = 0x21
    // - pt2: dx=0 (X_IS_SAME), dy=+1000 (i16)   => 0x01 | 0x10 = 0x11
    // - pt3: dx=-500 (i16),    dy=0 (Y_IS_SAME) => 0x01 | 0x20 = 0x21
    g.extend_from_slice(&[0x31, 0x21, 0x11, 0x21]);
    // xCoordinates (delta i16 for pt1 and pt3):
    g.extend_from_slice(&(DEFAULT_WIDTH as i16).to_be_bytes());
    g.extend_from_slice(&(-(DEFAULT_WIDTH as i16)).to_be_bytes());
    // yCoordinates (delta i16 for pt2):
    g.extend_from_slice(&1000i16.to_be_bytes());
    // Pad to 4-byte boundary so short `loca` half-offset is exact.
    g.resize(g.len().next_multiple_of(4), 0);
    g
}

fn ttf_head() -> Vec<u8> {
    let mut head = Vec::with_capacity(54);
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // majorVersion=1, minorVersion=0
    head.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // fontRevision=1.0
    head.extend_from_slice(&0u32.to_be_bytes()); // checkSumAdjustment (filled in assemble_sfnt)
    head.extend_from_slice(&0x5F0F_3CF5u32.to_be_bytes()); // magicNumber
    head.extend_from_slice(&0x0001u16.to_be_bytes()); // flags: baseline at y=0
    head.extend_from_slice(&1000u16.to_be_bytes()); // unitsPerEm = 1000
    head.extend_from_slice(&[0u8; 16]); // created, modified (deterministic epoch)
    for v in [0i16, 0, DEFAULT_WIDTH as i16, 1000] {
        head.extend_from_slice(&v.to_be_bytes()); // xMin, yMin, xMax, yMax
    }
    head.extend_from_slice(&0u16.to_be_bytes()); // macStyle
    head.extend_from_slice(&8u16.to_be_bytes()); // lowestRecPPEM
    head.extend_from_slice(&2i16.to_be_bytes()); // fontDirectionHint
    head.extend_from_slice(&0i16.to_be_bytes()); // indexToLocFormat = 0 (short offsets)
    head.extend_from_slice(&0i16.to_be_bytes()); // glyphDataFormat = 0
    debug_assert_eq!(head.len(), 54);
    head
}

fn ttf_hhea() -> Vec<u8> {
    let mut hhea = Vec::with_capacity(36);
    hhea.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version 1.0
    for v in [
        1000i16, // ascender
        0,       // descender
        0,       // lineGap
    ] {
        hhea.extend_from_slice(&v.to_be_bytes());
    }
    hhea.extend_from_slice(&DEFAULT_WIDTH.to_be_bytes()); // advanceWidthMax
    for v in [
        0i16,                 // minLeftSideBearing
        0,                    // minRightSideBearing
        DEFAULT_WIDTH as i16, // xMaxExtent
        1,                    // caretSlopeRise
        0,                    // caretSlopeRun
        0,                    // caretOffset
        0,
        0,
        0,
        0, // reserved
        0, // metricDataFormat
    ] {
        hhea.extend_from_slice(&v.to_be_bytes());
    }
    hhea.extend_from_slice(&2u16.to_be_bytes()); // numberOfHMetrics = 2
    debug_assert_eq!(hhea.len(), 36);
    hhea
}

fn ttf_hmtx() -> Vec<u8> {
    let mut hmtx = Vec::with_capacity(8);
    // GID 0 (.notdef) and GID 1 (empty glyph): advance 500, lsb 0.
    for _ in 0..2 {
        hmtx.extend_from_slice(&DEFAULT_WIDTH.to_be_bytes());
        hmtx.extend_from_slice(&0i16.to_be_bytes());
    }
    hmtx
}

fn ttf_loca(glyf_len: usize) -> Vec<u8> {
    // Short format: 3 entries (numGlyphs + 1) of 2-byte half-offsets.
    // GID 0 (`.notdef`) is empty (`0..0`); GID 1 spans `0..glyf_len`.
    let half = (glyf_len / 2) as u16;
    let mut loca = Vec::with_capacity(6);
    loca.extend_from_slice(&0u16.to_be_bytes());
    loca.extend_from_slice(&0u16.to_be_bytes());
    loca.extend_from_slice(&half.to_be_bytes());
    loca
}

fn ttf_maxp() -> Vec<u8> {
    let mut maxp = Vec::with_capacity(32);
    maxp.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // version 1.0
    for v in [
        2u16, // numGlyphs = 2
        4,    // maxPoints
        1,    // maxContours
        0,    // maxCompositePoints
        0,    // maxCompositeContours
        2,    // maxZones
        0,    // maxTwilightPoints
        0,    // maxStorage
        0,    // maxFunctionDefs
        0,    // maxInstructionDefs
        0,    // maxStackElements
        0,    // maxSizeOfInstructions
        0,    // maxComponentElements
        0,    // maxComponentDepth
    ] {
        maxp.extend_from_slice(&v.to_be_bytes());
    }
    debug_assert_eq!(maxp.len(), 32);
    maxp
}

fn ttf_name() -> Vec<u8> {
    let entries: [(u16, &str); 4] = [
        (1, BASE_FONT), // Font Family
        (2, "Regular"), // Font Subfamily
        (4, BASE_FONT), // Full Font Name
        (6, BASE_FONT), // PostScript Name
    ];
    let mut storage = Vec::new();
    let mut records = Vec::with_capacity(entries.len());
    for (name_id, text) in entries {
        let offset = storage.len() as u16;
        let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
        let len = utf16.len() as u16;
        storage.extend_from_slice(&utf16);
        // Platform 3 (Windows), Encoding 1 (Unicode BMP), Language 0x0409 (en-US).
        records.push([3u16, 1, 0x0409, name_id, len, offset]);
    }
    let storage_offset = (6 + 12 * records.len()) as u16;
    let mut table = Vec::with_capacity(usize::from(storage_offset) + storage.len());
    table.extend_from_slice(&0u16.to_be_bytes()); // format 0
    table.extend_from_slice(&(records.len() as u16).to_be_bytes());
    table.extend_from_slice(&storage_offset.to_be_bytes());
    for rec in records {
        for field in rec {
            table.extend_from_slice(&field.to_be_bytes());
        }
    }
    table.extend_from_slice(&storage);
    table
}

fn ttf_post() -> Vec<u8> {
    let mut post = Vec::with_capacity(32);
    post.extend_from_slice(&0x0003_0000u32.to_be_bytes()); // format 3.0 (no glyph names)
    post.extend_from_slice(&0i32.to_be_bytes()); // italicAngle = 0
    post.extend_from_slice(&(-100i16).to_be_bytes()); // underlinePosition
    post.extend_from_slice(&50i16.to_be_bytes()); // underlineThickness
    post.extend_from_slice(&1u32.to_be_bytes()); // isFixedPitch = true
    post.extend_from_slice(&[0u8; 16]); // min/max mem fields
    debug_assert_eq!(post.len(), 32);
    post
}

/// Computes the OpenType 32-bit table checksum over 4-byte padded big-endian
/// words.
fn sfnt_checksum(bytes: &[u8]) -> u32 {
    let (chunks, rem) = bytes.as_chunks::<4>();
    let mut sum = 0u32;
    for &word in chunks {
        sum = sum.wrapping_add(u32::from_be_bytes(word));
    }
    if !rem.is_empty() {
        let mut tail = [0u8; 4];
        tail[..rem.len()].copy_from_slice(rem);
        sum = sum.wrapping_add(u32::from_be_bytes(tail));
    }
    sum
}

/// Packs sorted `(tag, data)` tables into an SFNT binary with accurate per-table
/// checksums and `head.checkSumAdjustment`.
fn assemble_sfnt(tables: &[([u8; 4], Vec<u8>)]) -> Vec<u8> {
    let num_tables = tables.len() as u16;
    let max_pow2 = 1u16 << num_tables.ilog2();
    let search_range = max_pow2 * 16;
    let entry_selector = num_tables.ilog2() as u16;
    let range_shift = num_tables * 16 - search_range;

    let mut out = Vec::new();
    out.extend_from_slice(&0x0001_0000u32.to_be_bytes()); // sfntVersion = TrueType
    for v in [num_tables, search_range, entry_selector, range_shift] {
        out.extend_from_slice(&v.to_be_bytes());
    }

    let mut offset = 12 + 16 * tables.len();
    let mut head_offset = None;
    let mut body = Vec::new();
    for (tag, data) in tables {
        if tag == b"head" {
            head_offset = Some(offset);
        }
        let checksum = sfnt_checksum(data);
        out.extend_from_slice(tag);
        out.extend_from_slice(&checksum.to_be_bytes());
        out.extend_from_slice(&(offset as u32).to_be_bytes());
        out.extend_from_slice(&(data.len() as u32).to_be_bytes());

        body.extend_from_slice(data);
        body.resize(body.len().next_multiple_of(4), 0);
        offset = 12 + 16 * tables.len() + body.len();
    }
    out.extend_from_slice(&body);

    if let Some(at) = head_offset {
        let total = sfnt_checksum(&out);
        let adjust = 0xB1B0_AFBAu32.wrapping_sub(total);
        out[at + 8..at + 12].copy_from_slice(&adjust.to_be_bytes());
    }
    out
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_content_streams::ResBody;
    use pdf_objects::limits::Budget;
    use pdf_objects::{ObjectId, Rules, Unreadable, Why, WithStreams};

    use super::*;
    use crate::Font;

    fn read_glyphless(font: &GlyphlessFont, rules: Rules) -> Font {
        let objects = font.objects();
        let mut map = BTreeMap::new();
        let mut streams = BTreeMap::new();
        for (i, mut obj) in objects.into_iter().enumerate() {
            let id = ObjectId::new(i as u32 + 1, 0);
            obj.renumber(|r| Some(ObjectId::new(r.number + 1, 0)));
            if let Some(stream) = obj.as_stream()
                && let pdf_objects::Data::Bytes(bytes) = &stream.data
            {
                streams.insert(id, bytes.clone());
            }
            map.insert(id, obj);
        }
        let root_dict = map[&ObjectId::new(1, 0)].as_dict().unwrap().clone();
        let reader = WithStreams::new(&map, |id: ObjectId, limit: usize| {
            let bytes = streams
                .get(&id)
                .ok_or_else(|| Unreadable::new(id, Why::Damaged, "missing"))?;
            if bytes.len() > limit {
                return Err(Unreadable::new(id, Why::Limit, "over limit"));
            }
            Ok(bytes.clone())
        });
        let mut faults = Vec::new();
        let mut budget = Budget::default();
        let read = Font::read(reader, &root_dict, rules, &mut budget, &mut faults).unwrap();
        assert!(faults.is_empty(), "unexpected faults: {faults:?}");
        read
    }

    #[test]
    fn ttf_has_valid_sfnt_checksums_and_metrics() {
        let bytes = GlyphlessFont::program_bytes();
        assert_eq!(sfnt_checksum(bytes), 0xB1B0_AFBA);
        assert_eq!(&bytes[..4], &[0x00, 0x01, 0x00, 0x00]);
        assert!(bytes.len() < 512, "minimal ttf too large: {}", bytes.len());

        #[cfg(feature = "embed")]
        {
            // Verify our minimal TrueType SFNT passes every check in embed::Program::open!
            let prog = crate::embed::Program::open(bytes.to_vec(), 0).unwrap();
            assert_eq!(prog.glyph_count(), 2);
            assert_eq!(prog.width(0), 500.0);
            assert_eq!(prog.width(1), 500.0);
            assert_eq!(prog.metrics().ascent, 1000.0);
            assert_eq!(prog.metrics().descent, 0.0);
        }
    }

    #[test]
    fn to_unicode_blocks_stay_within_100_and_never_cross_high_bytes() {
        let extra_chars: Vec<char> = (0..150u32)
            .map(|i| char::from_u32(0x1F600 + i).unwrap())
            .collect();
        let font = GlyphlessFont::with_supplementary(extra_chars);
        let objs = font.objects();
        let stream = objs[4].as_stream().unwrap();
        let pdf_objects::Data::Bytes(bytes) = &stream.data else {
            panic!("expected in-memory ToUnicode bytes");
        };
        let text = std::str::from_utf8(bytes).unwrap();

        let mut in_bfrange = false;
        let mut in_bfchar = false;
        let mut block_entries = 0usize;
        let mut declared = 0usize;
        for line in text.lines() {
            if let Some(n) = line.strip_suffix(" beginbfrange") {
                declared = n.parse().unwrap();
                assert!(
                    (1..=100).contains(&declared),
                    "bad bfrange count {declared}"
                );
                in_bfrange = true;
                block_entries = 0;
            } else if line == "endbfrange" {
                assert_eq!(block_entries, declared);
                in_bfrange = false;
            } else if let Some(n) = line.strip_suffix(" beginbfchar") {
                declared = n.parse().unwrap();
                assert!((1..=100).contains(&declared), "bad bfchar count {declared}");
                in_bfchar = true;
                block_entries = 0;
            } else if line == "endbfchar" {
                assert_eq!(block_entries, declared);
                in_bfchar = false;
            } else if in_bfrange {
                let parts: Vec<&str> = line.split_whitespace().collect();
                assert_eq!(parts.len(), 3, "line: {line}");
                let lo = u16::from_str_radix(&parts[0][1..5], 16).unwrap();
                let hi = u16::from_str_radix(&parts[1][1..5], 16).unwrap();
                assert_eq!(lo >> 8, hi >> 8, "high-byte boundary crossed: {line}");
                assert!(lo <= hi);
                assert!(!(0xD800..=0xDFFF).contains(&lo));
                assert!(!(0xD800..=0xDFFF).contains(&hi));
                assert_ne!(lo, 0x0000);
                assert_ne!(hi, 0xFFFF);
                block_entries += 1;
            } else if in_bfchar {
                block_entries += 1;
            }
        }
        assert!(!in_bfrange && !in_bfchar);
    }

    #[test]
    fn round_trip_through_font_read_bmp_and_supplementary() {
        let sample = "Hello, naïve! 中文 日本語 한국어 שלום مرحبا e\u{0301} 😀 𝄞 𠀀";
        let font = GlyphlessFont::for_texts([sample]);
        assert_eq!(font.supplementary_count(), 3);

        for rules in [Rules::Iso, Rules::Pdfium] {
            let read = read_glyphless(&font, rules);
            assert!(GlyphlessFont::is_glyphless(&read));
            assert_eq!(read.base_font(), Some(&b"GlyphLessFont"[..]));
            assert_eq!(read.metrics().ascent, 1000.0);
            assert_eq!(read.metrics().descent, 0.0);
            assert!(!read.approx().heights);

            let encoded = font.encode(sample);
            assert_eq!(encoded.len(), sample.chars().count() * 2);
            // Every encoded glyph has width 500 and is never CID 0.
            for (_, code) in read.codes(&encoded) {
                assert_ne!(code, 0);
                assert_eq!(read.width(code), 500.0);
            }
            assert_eq!(read.text(&encoded).as_deref(), Some(sample));
        }
    }

    #[test]
    fn canonical_bmp_res_is_cached_and_deterministic() {
        let a = GlyphlessFont::new().res();
        let b = GlyphlessFont::for_texts(["ASCII", "中文", "שלום"]).res();
        assert_eq!(a, b);
        assert_eq!(a.id(), b.id());
        if let (ResBody::Objects(oa), ResBody::Objects(ob)) = (a.body(), b.body()) {
            assert!(std::sync::Arc::ptr_eq(oa, ob));
        } else {
            panic!("expected ResBody::Objects");
        }
        // Determinism of supplementary ordering regardless of input order.
        let s1 = GlyphlessFont::for_texts(["😀", "𝄞"]);
        let s2 = GlyphlessFont::for_texts(["𝄞", "😀", "𝄞"]);
        assert_eq!(s1, s2);
        assert_eq!(s1.res(), s2.res());
    }

    #[test]
    fn known_base_font_matching() {
        assert!(GlyphlessFont::is_known_base_font(b"GlyphLessFont"));
        assert!(GlyphlessFont::is_known_base_font(b"glyphlessfont"));
        assert!(GlyphlessFont::is_known_base_font(b"ABCDEF+GlyphLessFont"));
        assert!(GlyphlessFont::is_known_base_font(b"Occulta"));
        assert!(GlyphlessFont::is_known_base_font(b"XYZABC+Occulta"));
        // Invalid subset tags are not stripped.
        assert!(!GlyphlessFont::is_known_base_font(b"abcde1+GlyphLessFont"));
        assert!(!GlyphlessFont::is_known_base_font(b"Helvetica"));
        assert!(!GlyphlessFont::is_known_base_font(b"ABCDEF+Helvetica"));
    }

    #[test]
    fn debug_is_bounded_and_prints_no_characters() {
        let font = GlyphlessFont::with_supplementary(['😀', '𝄞', '𠀀']);
        let shown = format!("{font:?}");
        crate::hygiene::bounded("GlyphlessFont", &shown);
        assert!(!shown.contains('😀'));
        assert!(!shown.contains('𝄞'));
    }

    #[test]
    fn cid_to_gid_map_avoids_notdef_for_all_nonzero_cids() {
        let map = cid_to_gid_map();
        assert_eq!(map.len(), 65_536 * 2);
        assert_eq!(&map[0..2], &[0, 0]);
        for cid in 1usize..65_536 {
            assert_eq!(&map[cid * 2..cid * 2 + 2], &[0, 1]);
        }
    }
}
