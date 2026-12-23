//! The two encodings Technical Note #5176 predefines, which give a font's
//! codes their glyphs' SIDs without the font storing them.

use crate::Sid;
use crate::strings::is_standard;

/// One of the two encodings Technical Note #5176 predefines (§12, Table 16;
/// Appendix B). A font's Top DICT names one by its ID, where an offset to an
/// encoding of the font's own would be, and a font without an `Encoding`
/// operator has the Standard Encoding, ID 0. A CIDFont has no encoding.
///
/// An encoding gives a font's glyphs their 1-byte codes. A predefined one
/// gives each code a SID, where a font's own gives a code a GID, as a
/// predefined encoding serves a font whatever its charset (§12, Note 4): the
/// glyph a code names is the one the font's charset names by the code's SID.
/// A font need not have every glyph the encoding names, but each glyph it has
/// is encoded as the encoding has it. A code the encoding doesn't encode
/// has [`Sid::NOTDEF`].
///
/// The Standard Encoding is also how a Type 2 charstring's deprecated `seac`
/// form of `endchar` names the glyphs it's built of: by their Standard
/// Encoding codes, whatever the font's own encoding (Technical Note #5177,
/// Appendix C).
///
/// ```
/// use cff_font::{PredefinedEncoding, Sid};
///
/// let standard = PredefinedEncoding::from_id(0).unwrap();
/// assert_eq!(standard, PredefinedEncoding::Standard);
/// assert_eq!(standard.sid(65).standard(), Some(b"A".as_slice()));
/// assert_eq!(standard.sid(9), Sid::NOTDEF);
///
/// let expert = PredefinedEncoding::Expert;
/// assert_eq!(expert.sid(33).standard(), Some(b"exclamsmall".as_slice()));
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PredefinedEncoding {
    /// The Standard Encoding, ID 0, Adobe's standard Latin encoding: 149 of
    /// the 256 codes encoded.
    Standard,
    /// The Expert Encoding, ID 1, for the expert set's glyphs: 165 of the 256
    /// codes encoded, the SIDs the Expert charset names.
    Expert,
}

impl PredefinedEncoding {
    /// The encoding a predefined ID names, the operand a font's Top DICT
    /// gives its `Encoding` operator in place of an offset (Table 16): 0 is
    /// the Standard Encoding, 1 the Expert Encoding. `None` for any other
    /// number, an offset to an encoding of the font's own.
    #[must_use]
    pub const fn from_id(id: usize) -> Option<PredefinedEncoding> {
        match id {
            0 => Some(PredefinedEncoding::Standard),
            1 => Some(PredefinedEncoding::Expert),
            _ => None,
        }
    }

    /// The encoding's ID (Table 16): 0 or 1.
    #[must_use]
    pub const fn id(self) -> u8 {
        match self {
            PredefinedEncoding::Standard => 0,
            PredefinedEncoding::Expert => 1,
        }
    }

    /// The SID the encoding gives `code`: a standard string's, and
    /// [`Sid::NOTDEF`] where the code isn't encoded.
    #[must_use]
    pub const fn sid(self, code: u8) -> Sid {
        let sids = match self {
            PredefinedEncoding::Standard => &STANDARD,
            PredefinedEncoding::Expert => &EXPERT,
        };
        Sid::new(sids[code as usize])
    }
}

static STANDARD: [u16; 256] = sids(&STANDARD_ROWS);
static EXPERT: [u16; 256] = sids(&EXPERT_ROWS);

/// An encoding's SIDs, its rows' second column, by code.
const fn sids(rows: &[(u8, u16, &[u8]); 256]) -> [u16; 256] {
    let mut sids = [0; 256];
    let mut i = 0;
    while i < 256 {
        sids[i] = rows[i].1;
        i += 1;
    }
    sids
}

// Each row's code is its place, 0 to 255 in order, so a lookup is by index;
// each row's name is its SID's standard string, byte for byte, so a SID typed
// wrong fails the build; and the Standard Encoding encodes 149 codes, the
// Expert Encoding 165.
const _: () = {
    held(&STANDARD_ROWS, &STANDARD, 149);
    held(&EXPERT_ROWS, &EXPERT, 165);
};

/// The compile-time check of one encoding's rows and SIDs.
const fn held(rows: &[(u8, u16, &[u8]); 256], sids: &[u16; 256], encoded: usize) {
    let mut count = 0;
    let mut i = 0;
    while i < 256 {
        let (code, sid, name) = rows[i];
        assert!(code as usize == i, "an encoding's code isn't its place");
        assert!(
            sid < Sid::STANDARD_STRINGS,
            "an encoding's SID isn't a standard string's"
        );
        assert!(
            is_standard(sid, name),
            "an encoding's name isn't its SID's standard string"
        );
        assert!(sids[i] == sid, "an encoding's SID isn't its row's");
        if sid != 0 {
            count += 1;
        }
        i += 1;
    }
    assert!(count == encoded, "an encoding's count of encoded codes");
}

/// The Standard Encoding, Appendix B, typed as printed: each code with its SID
/// and name, every code from 0 to 255, an unencoded one as `.notdef`'s.
const STANDARD_ROWS: [(u8, u16, &[u8]); 256] = [
    (0, 0, b".notdef"),
    (1, 0, b".notdef"),
    (2, 0, b".notdef"),
    (3, 0, b".notdef"),
    (4, 0, b".notdef"),
    (5, 0, b".notdef"),
    (6, 0, b".notdef"),
    (7, 0, b".notdef"),
    (8, 0, b".notdef"),
    (9, 0, b".notdef"),
    (10, 0, b".notdef"),
    (11, 0, b".notdef"),
    (12, 0, b".notdef"),
    (13, 0, b".notdef"),
    (14, 0, b".notdef"),
    (15, 0, b".notdef"),
    (16, 0, b".notdef"),
    (17, 0, b".notdef"),
    (18, 0, b".notdef"),
    (19, 0, b".notdef"),
    (20, 0, b".notdef"),
    (21, 0, b".notdef"),
    (22, 0, b".notdef"),
    (23, 0, b".notdef"),
    (24, 0, b".notdef"),
    (25, 0, b".notdef"),
    (26, 0, b".notdef"),
    (27, 0, b".notdef"),
    (28, 0, b".notdef"),
    (29, 0, b".notdef"),
    (30, 0, b".notdef"),
    (31, 0, b".notdef"),
    (32, 1, b"space"),
    (33, 2, b"exclam"),
    (34, 3, b"quotedbl"),
    (35, 4, b"numbersign"),
    (36, 5, b"dollar"),
    (37, 6, b"percent"),
    (38, 7, b"ampersand"),
    (39, 8, b"quoteright"),
    (40, 9, b"parenleft"),
    (41, 10, b"parenright"),
    (42, 11, b"asterisk"),
    (43, 12, b"plus"),
    (44, 13, b"comma"),
    (45, 14, b"hyphen"),
    (46, 15, b"period"),
    (47, 16, b"slash"),
    (48, 17, b"zero"),
    (49, 18, b"one"),
    (50, 19, b"two"),
    (51, 20, b"three"),
    (52, 21, b"four"),
    (53, 22, b"five"),
    (54, 23, b"six"),
    (55, 24, b"seven"),
    (56, 25, b"eight"),
    (57, 26, b"nine"),
    (58, 27, b"colon"),
    (59, 28, b"semicolon"),
    (60, 29, b"less"),
    (61, 30, b"equal"),
    (62, 31, b"greater"),
    (63, 32, b"question"),
    (64, 33, b"at"),
    (65, 34, b"A"),
    (66, 35, b"B"),
    (67, 36, b"C"),
    (68, 37, b"D"),
    (69, 38, b"E"),
    (70, 39, b"F"),
    (71, 40, b"G"),
    (72, 41, b"H"),
    (73, 42, b"I"),
    (74, 43, b"J"),
    (75, 44, b"K"),
    (76, 45, b"L"),
    (77, 46, b"M"),
    (78, 47, b"N"),
    (79, 48, b"O"),
    (80, 49, b"P"),
    (81, 50, b"Q"),
    (82, 51, b"R"),
    (83, 52, b"S"),
    (84, 53, b"T"),
    (85, 54, b"U"),
    (86, 55, b"V"),
    (87, 56, b"W"),
    (88, 57, b"X"),
    (89, 58, b"Y"),
    (90, 59, b"Z"),
    (91, 60, b"bracketleft"),
    (92, 61, b"backslash"),
    (93, 62, b"bracketright"),
    (94, 63, b"asciicircum"),
    (95, 64, b"underscore"),
    (96, 65, b"quoteleft"),
    (97, 66, b"a"),
    (98, 67, b"b"),
    (99, 68, b"c"),
    (100, 69, b"d"),
    (101, 70, b"e"),
    (102, 71, b"f"),
    (103, 72, b"g"),
    (104, 73, b"h"),
    (105, 74, b"i"),
    (106, 75, b"j"),
    (107, 76, b"k"),
    (108, 77, b"l"),
    (109, 78, b"m"),
    (110, 79, b"n"),
    (111, 80, b"o"),
    (112, 81, b"p"),
    (113, 82, b"q"),
    (114, 83, b"r"),
    (115, 84, b"s"),
    (116, 85, b"t"),
    (117, 86, b"u"),
    (118, 87, b"v"),
    (119, 88, b"w"),
    (120, 89, b"x"),
    (121, 90, b"y"),
    (122, 91, b"z"),
    (123, 92, b"braceleft"),
    (124, 93, b"bar"),
    (125, 94, b"braceright"),
    (126, 95, b"asciitilde"),
    (127, 0, b".notdef"),
    (128, 0, b".notdef"),
    (129, 0, b".notdef"),
    (130, 0, b".notdef"),
    (131, 0, b".notdef"),
    (132, 0, b".notdef"),
    (133, 0, b".notdef"),
    (134, 0, b".notdef"),
    (135, 0, b".notdef"),
    (136, 0, b".notdef"),
    (137, 0, b".notdef"),
    (138, 0, b".notdef"),
    (139, 0, b".notdef"),
    (140, 0, b".notdef"),
    (141, 0, b".notdef"),
    (142, 0, b".notdef"),
    (143, 0, b".notdef"),
    (144, 0, b".notdef"),
    (145, 0, b".notdef"),
    (146, 0, b".notdef"),
    (147, 0, b".notdef"),
    (148, 0, b".notdef"),
    (149, 0, b".notdef"),
    (150, 0, b".notdef"),
    (151, 0, b".notdef"),
    (152, 0, b".notdef"),
    (153, 0, b".notdef"),
    (154, 0, b".notdef"),
    (155, 0, b".notdef"),
    (156, 0, b".notdef"),
    (157, 0, b".notdef"),
    (158, 0, b".notdef"),
    (159, 0, b".notdef"),
    (160, 0, b".notdef"),
    (161, 96, b"exclamdown"),
    (162, 97, b"cent"),
    (163, 98, b"sterling"),
    (164, 99, b"fraction"),
    (165, 100, b"yen"),
    (166, 101, b"florin"),
    (167, 102, b"section"),
    (168, 103, b"currency"),
    (169, 104, b"quotesingle"),
    (170, 105, b"quotedblleft"),
    (171, 106, b"guillemotleft"),
    (172, 107, b"guilsinglleft"),
    (173, 108, b"guilsinglright"),
    (174, 109, b"fi"),
    (175, 110, b"fl"),
    (176, 0, b".notdef"),
    (177, 111, b"endash"),
    (178, 112, b"dagger"),
    (179, 113, b"daggerdbl"),
    (180, 114, b"periodcentered"),
    (181, 0, b".notdef"),
    (182, 115, b"paragraph"),
    (183, 116, b"bullet"),
    (184, 117, b"quotesinglbase"),
    (185, 118, b"quotedblbase"),
    (186, 119, b"quotedblright"),
    (187, 120, b"guillemotright"),
    (188, 121, b"ellipsis"),
    (189, 122, b"perthousand"),
    (190, 0, b".notdef"),
    (191, 123, b"questiondown"),
    (192, 0, b".notdef"),
    (193, 124, b"grave"),
    (194, 125, b"acute"),
    (195, 126, b"circumflex"),
    (196, 127, b"tilde"),
    (197, 128, b"macron"),
    (198, 129, b"breve"),
    (199, 130, b"dotaccent"),
    (200, 131, b"dieresis"),
    (201, 0, b".notdef"),
    (202, 132, b"ring"),
    (203, 133, b"cedilla"),
    (204, 0, b".notdef"),
    (205, 134, b"hungarumlaut"),
    (206, 135, b"ogonek"),
    (207, 136, b"caron"),
    (208, 137, b"emdash"),
    (209, 0, b".notdef"),
    (210, 0, b".notdef"),
    (211, 0, b".notdef"),
    (212, 0, b".notdef"),
    (213, 0, b".notdef"),
    (214, 0, b".notdef"),
    (215, 0, b".notdef"),
    (216, 0, b".notdef"),
    (217, 0, b".notdef"),
    (218, 0, b".notdef"),
    (219, 0, b".notdef"),
    (220, 0, b".notdef"),
    (221, 0, b".notdef"),
    (222, 0, b".notdef"),
    (223, 0, b".notdef"),
    (224, 0, b".notdef"),
    (225, 138, b"AE"),
    (226, 0, b".notdef"),
    (227, 139, b"ordfeminine"),
    (228, 0, b".notdef"),
    (229, 0, b".notdef"),
    (230, 0, b".notdef"),
    (231, 0, b".notdef"),
    (232, 140, b"Lslash"),
    (233, 141, b"Oslash"),
    (234, 142, b"OE"),
    (235, 143, b"ordmasculine"),
    (236, 0, b".notdef"),
    (237, 0, b".notdef"),
    (238, 0, b".notdef"),
    (239, 0, b".notdef"),
    (240, 0, b".notdef"),
    (241, 144, b"ae"),
    (242, 0, b".notdef"),
    (243, 0, b".notdef"),
    (244, 0, b".notdef"),
    (245, 145, b"dotlessi"),
    (246, 0, b".notdef"),
    (247, 0, b".notdef"),
    (248, 146, b"lslash"),
    (249, 147, b"oslash"),
    (250, 148, b"oe"),
    (251, 149, b"germandbls"),
    (252, 0, b".notdef"),
    (253, 0, b".notdef"),
    (254, 0, b".notdef"),
    (255, 0, b".notdef"),
];

/// The Expert Encoding, Appendix B, typed as printed, as the Standard
/// Encoding is.
const EXPERT_ROWS: [(u8, u16, &[u8]); 256] = [
    (0, 0, b".notdef"),
    (1, 0, b".notdef"),
    (2, 0, b".notdef"),
    (3, 0, b".notdef"),
    (4, 0, b".notdef"),
    (5, 0, b".notdef"),
    (6, 0, b".notdef"),
    (7, 0, b".notdef"),
    (8, 0, b".notdef"),
    (9, 0, b".notdef"),
    (10, 0, b".notdef"),
    (11, 0, b".notdef"),
    (12, 0, b".notdef"),
    (13, 0, b".notdef"),
    (14, 0, b".notdef"),
    (15, 0, b".notdef"),
    (16, 0, b".notdef"),
    (17, 0, b".notdef"),
    (18, 0, b".notdef"),
    (19, 0, b".notdef"),
    (20, 0, b".notdef"),
    (21, 0, b".notdef"),
    (22, 0, b".notdef"),
    (23, 0, b".notdef"),
    (24, 0, b".notdef"),
    (25, 0, b".notdef"),
    (26, 0, b".notdef"),
    (27, 0, b".notdef"),
    (28, 0, b".notdef"),
    (29, 0, b".notdef"),
    (30, 0, b".notdef"),
    (31, 0, b".notdef"),
    (32, 1, b"space"),
    (33, 229, b"exclamsmall"),
    (34, 230, b"Hungarumlautsmall"),
    (35, 0, b".notdef"),
    (36, 231, b"dollaroldstyle"),
    (37, 232, b"dollarsuperior"),
    (38, 233, b"ampersandsmall"),
    (39, 234, b"Acutesmall"),
    (40, 235, b"parenleftsuperior"),
    (41, 236, b"parenrightsuperior"),
    (42, 237, b"twodotenleader"),
    (43, 238, b"onedotenleader"),
    (44, 13, b"comma"),
    (45, 14, b"hyphen"),
    (46, 15, b"period"),
    (47, 99, b"fraction"),
    (48, 239, b"zerooldstyle"),
    (49, 240, b"oneoldstyle"),
    (50, 241, b"twooldstyle"),
    (51, 242, b"threeoldstyle"),
    (52, 243, b"fouroldstyle"),
    (53, 244, b"fiveoldstyle"),
    (54, 245, b"sixoldstyle"),
    (55, 246, b"sevenoldstyle"),
    (56, 247, b"eightoldstyle"),
    (57, 248, b"nineoldstyle"),
    (58, 27, b"colon"),
    (59, 28, b"semicolon"),
    (60, 249, b"commasuperior"),
    (61, 250, b"threequartersemdash"),
    (62, 251, b"periodsuperior"),
    (63, 252, b"questionsmall"),
    (64, 0, b".notdef"),
    (65, 253, b"asuperior"),
    (66, 254, b"bsuperior"),
    (67, 255, b"centsuperior"),
    (68, 256, b"dsuperior"),
    (69, 257, b"esuperior"),
    (70, 0, b".notdef"),
    (71, 0, b".notdef"),
    (72, 0, b".notdef"),
    (73, 258, b"isuperior"),
    (74, 0, b".notdef"),
    (75, 0, b".notdef"),
    (76, 259, b"lsuperior"),
    (77, 260, b"msuperior"),
    (78, 261, b"nsuperior"),
    (79, 262, b"osuperior"),
    (80, 0, b".notdef"),
    (81, 0, b".notdef"),
    (82, 263, b"rsuperior"),
    (83, 264, b"ssuperior"),
    (84, 265, b"tsuperior"),
    (85, 0, b".notdef"),
    (86, 266, b"ff"),
    (87, 109, b"fi"),
    (88, 110, b"fl"),
    (89, 267, b"ffi"),
    (90, 268, b"ffl"),
    (91, 269, b"parenleftinferior"),
    (92, 0, b".notdef"),
    (93, 270, b"parenrightinferior"),
    (94, 271, b"Circumflexsmall"),
    (95, 272, b"hyphensuperior"),
    (96, 273, b"Gravesmall"),
    (97, 274, b"Asmall"),
    (98, 275, b"Bsmall"),
    (99, 276, b"Csmall"),
    (100, 277, b"Dsmall"),
    (101, 278, b"Esmall"),
    (102, 279, b"Fsmall"),
    (103, 280, b"Gsmall"),
    (104, 281, b"Hsmall"),
    (105, 282, b"Ismall"),
    (106, 283, b"Jsmall"),
    (107, 284, b"Ksmall"),
    (108, 285, b"Lsmall"),
    (109, 286, b"Msmall"),
    (110, 287, b"Nsmall"),
    (111, 288, b"Osmall"),
    (112, 289, b"Psmall"),
    (113, 290, b"Qsmall"),
    (114, 291, b"Rsmall"),
    (115, 292, b"Ssmall"),
    (116, 293, b"Tsmall"),
    (117, 294, b"Usmall"),
    (118, 295, b"Vsmall"),
    (119, 296, b"Wsmall"),
    (120, 297, b"Xsmall"),
    (121, 298, b"Ysmall"),
    (122, 299, b"Zsmall"),
    (123, 300, b"colonmonetary"),
    (124, 301, b"onefitted"),
    (125, 302, b"rupiah"),
    (126, 303, b"Tildesmall"),
    (127, 0, b".notdef"),
    (128, 0, b".notdef"),
    (129, 0, b".notdef"),
    (130, 0, b".notdef"),
    (131, 0, b".notdef"),
    (132, 0, b".notdef"),
    (133, 0, b".notdef"),
    (134, 0, b".notdef"),
    (135, 0, b".notdef"),
    (136, 0, b".notdef"),
    (137, 0, b".notdef"),
    (138, 0, b".notdef"),
    (139, 0, b".notdef"),
    (140, 0, b".notdef"),
    (141, 0, b".notdef"),
    (142, 0, b".notdef"),
    (143, 0, b".notdef"),
    (144, 0, b".notdef"),
    (145, 0, b".notdef"),
    (146, 0, b".notdef"),
    (147, 0, b".notdef"),
    (148, 0, b".notdef"),
    (149, 0, b".notdef"),
    (150, 0, b".notdef"),
    (151, 0, b".notdef"),
    (152, 0, b".notdef"),
    (153, 0, b".notdef"),
    (154, 0, b".notdef"),
    (155, 0, b".notdef"),
    (156, 0, b".notdef"),
    (157, 0, b".notdef"),
    (158, 0, b".notdef"),
    (159, 0, b".notdef"),
    (160, 0, b".notdef"),
    (161, 304, b"exclamdownsmall"),
    (162, 305, b"centoldstyle"),
    (163, 306, b"Lslashsmall"),
    (164, 0, b".notdef"),
    (165, 0, b".notdef"),
    (166, 307, b"Scaronsmall"),
    (167, 308, b"Zcaronsmall"),
    (168, 309, b"Dieresissmall"),
    (169, 310, b"Brevesmall"),
    (170, 311, b"Caronsmall"),
    (171, 0, b".notdef"),
    (172, 312, b"Dotaccentsmall"),
    (173, 0, b".notdef"),
    (174, 0, b".notdef"),
    (175, 313, b"Macronsmall"),
    (176, 0, b".notdef"),
    (177, 0, b".notdef"),
    (178, 314, b"figuredash"),
    (179, 315, b"hypheninferior"),
    (180, 0, b".notdef"),
    (181, 0, b".notdef"),
    (182, 316, b"Ogoneksmall"),
    (183, 317, b"Ringsmall"),
    (184, 318, b"Cedillasmall"),
    (185, 0, b".notdef"),
    (186, 0, b".notdef"),
    (187, 0, b".notdef"),
    (188, 158, b"onequarter"),
    (189, 155, b"onehalf"),
    (190, 163, b"threequarters"),
    (191, 319, b"questiondownsmall"),
    (192, 320, b"oneeighth"),
    (193, 321, b"threeeighths"),
    (194, 322, b"fiveeighths"),
    (195, 323, b"seveneighths"),
    (196, 324, b"onethird"),
    (197, 325, b"twothirds"),
    (198, 0, b".notdef"),
    (199, 0, b".notdef"),
    (200, 326, b"zerosuperior"),
    (201, 150, b"onesuperior"),
    (202, 164, b"twosuperior"),
    (203, 169, b"threesuperior"),
    (204, 327, b"foursuperior"),
    (205, 328, b"fivesuperior"),
    (206, 329, b"sixsuperior"),
    (207, 330, b"sevensuperior"),
    (208, 331, b"eightsuperior"),
    (209, 332, b"ninesuperior"),
    (210, 333, b"zeroinferior"),
    (211, 334, b"oneinferior"),
    (212, 335, b"twoinferior"),
    (213, 336, b"threeinferior"),
    (214, 337, b"fourinferior"),
    (215, 338, b"fiveinferior"),
    (216, 339, b"sixinferior"),
    (217, 340, b"seveninferior"),
    (218, 341, b"eightinferior"),
    (219, 342, b"nineinferior"),
    (220, 343, b"centinferior"),
    (221, 344, b"dollarinferior"),
    (222, 345, b"periodinferior"),
    (223, 346, b"commainferior"),
    (224, 347, b"Agravesmall"),
    (225, 348, b"Aacutesmall"),
    (226, 349, b"Acircumflexsmall"),
    (227, 350, b"Atildesmall"),
    (228, 351, b"Adieresissmall"),
    (229, 352, b"Aringsmall"),
    (230, 353, b"AEsmall"),
    (231, 354, b"Ccedillasmall"),
    (232, 355, b"Egravesmall"),
    (233, 356, b"Eacutesmall"),
    (234, 357, b"Ecircumflexsmall"),
    (235, 358, b"Edieresissmall"),
    (236, 359, b"Igravesmall"),
    (237, 360, b"Iacutesmall"),
    (238, 361, b"Icircumflexsmall"),
    (239, 362, b"Idieresissmall"),
    (240, 363, b"Ethsmall"),
    (241, 364, b"Ntildesmall"),
    (242, 365, b"Ogravesmall"),
    (243, 366, b"Oacutesmall"),
    (244, 367, b"Ocircumflexsmall"),
    (245, 368, b"Otildesmall"),
    (246, 369, b"Odieresissmall"),
    (247, 370, b"OEsmall"),
    (248, 371, b"Oslashsmall"),
    (249, 372, b"Ugravesmall"),
    (250, 373, b"Uacutesmall"),
    (251, 374, b"Ucircumflexsmall"),
    (252, 375, b"Udieresissmall"),
    (253, 376, b"Yacutesmall"),
    (254, 377, b"Thornsmall"),
    (255, 378, b"Ydieresissmall"),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;
    use crate::PredefinedCharset;

    const ALL: [PredefinedEncoding; 2] = [PredefinedEncoding::Standard, PredefinedEncoding::Expert];

    /// The SIDs an encoding gives a code, `.notdef`'s left out.
    fn encoded(encoding: PredefinedEncoding) -> BTreeSet<u16> {
        (0..=u8::MAX)
            .map(|code| encoding.sid(code).get())
            .filter(|&sid| sid != 0)
            .collect()
    }

    /// The SIDs a charset names, `.notdef`'s left out.
    fn named(charset: PredefinedCharset) -> BTreeSet<u16> {
        (1..charset.glyph_count())
            .filter_map(|gid| charset.sid(gid))
            .map(Sid::get)
            .collect()
    }

    #[test]
    fn no_encoding_gives_two_codes_one_sid() {
        for (encoding, count) in ALL.into_iter().zip([149, 165]) {
            let codes = (0..=u8::MAX).filter(|&code| encoding.sid(code) != Sid::NOTDEF);
            assert_eq!(codes.count(), count, "{encoding:?}");
            assert_eq!(encoded(encoding).len(), count, "{encoding:?}");
        }
    }

    #[test]
    fn the_expert_encoding_encodes_the_expert_charset_and_no_more() {
        assert_eq!(
            encoded(PredefinedEncoding::Expert),
            named(PredefinedCharset::Expert)
        );
    }

    #[test]
    fn the_standard_encoding_encodes_within_iso_adobe() {
        let iso_adobe = named(PredefinedCharset::IsoAdobe);
        assert!(encoded(PredefinedEncoding::Standard).is_subset(&iso_adobe));
    }

    #[test]
    fn an_id_names_its_encoding_and_no_other_number_does() {
        for encoding in ALL {
            assert_eq!(
                PredefinedEncoding::from_id(usize::from(encoding.id())),
                Some(encoding)
            );
        }
        for id in [2, 3, 255, 256, usize::from(u16::MAX), usize::MAX] {
            assert_eq!(PredefinedEncoding::from_id(id), None, "ID {id}");
        }
        assert_eq!(ALL.map(PredefinedEncoding::id), [0, 1], "Table 16's IDs");
    }

    #[test]
    fn the_appendix_spot_values() {
        use PredefinedEncoding::{Expert, Standard};
        let spots: [(PredefinedEncoding, u8, u16, &[u8]); 14] = [
            (Standard, 0, 0, b".notdef"),
            (Standard, 32, 1, b"space"),
            (Standard, 65, 34, b"A"),
            (Standard, 97, 66, b"a"),
            (Standard, 127, 0, b".notdef"),
            (Standard, 161, 96, b"exclamdown"),
            (Standard, 225, 138, b"AE"),
            (Standard, 251, 149, b"germandbls"),
            (Standard, 255, 0, b".notdef"),
            (Expert, 32, 1, b"space"),
            (Expert, 33, 229, b"exclamsmall"),
            (Expert, 47, 99, b"fraction"),
            (Expert, 201, 150, b"onesuperior"),
            (Expert, 255, 378, b"Ydieresissmall"),
        ];
        for (encoding, code, sid, name) in spots {
            assert_eq!(
                encoding.sid(code),
                Sid::new(sid),
                "{encoding:?} code {code}"
            );
            assert_eq!(Sid::new(sid).standard(), Some(name), "SID {sid}");
        }
    }

    /// The compile-time check holds each row: a row out of its code's
    /// place, the Standard Encoding's code 65 written as 66's, stops it.
    #[test]
    #[should_panic(expected = "an encoding's code isn't its place")]
    fn the_check_of_an_encodings_rows_holds_each_row() {
        let mut rows = STANDARD_ROWS;
        rows[65].0 = 66;
        held(&rows, &STANDARD, 149);
    }
}
