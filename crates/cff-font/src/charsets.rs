//! The three charsets Technical Note #5176 predefines, which name a font's
//! glyphs by SID without the font storing them.

use crate::Sid;
use crate::strings::is_standard;

/// One of the three charsets Technical Note #5176 predefines (§13, Table 22;
/// Appendix C). A font's Top DICT names one by its ID, where an offset to a
/// charset of the font's own would be, and a font without a `charset`
/// operator has ISOAdobe, ID 0.
///
/// A charset names a font's glyphs by SID, in GID order. GID 0 is always
/// `.notdef`, which no charset lists, and a predefined charset names the
/// glyphs from GID 1 on: ISOAdobe 228 of them, Expert 165 and ExpertSubset 86.
///
/// A font may use a predefined charset if the charset's first glyphs, as many
/// as the font has, are exactly the font's (§13): a font may have fewer glyphs
/// than the charset names, but not more, as no SID names a glyph past the
/// charset's last. [`sid`](PredefinedCharset::sid) and
/// [`gid`](PredefinedCharset::gid) answer for the charset whole: a reader of a
/// font holds their answers to the font's own glyph count, and says what it
/// makes of a font with more glyphs than its charset names, which departs from
/// the format. A CIDFont may not use a predefined charset.
///
/// ```
/// use cff_font::{PredefinedCharset, Sid};
///
/// let expert = PredefinedCharset::from_id(1).unwrap();
/// assert_eq!(expert, PredefinedCharset::Expert);
/// assert_eq!(expert.glyph_count(), 166);
///
/// // GID 0 is `.notdef`; GID 2 is SID 229, `exclamsmall`, and back.
/// assert_eq!(expert.sid(0), Some(Sid::NOTDEF));
/// let sid = expert.sid(2).unwrap();
/// assert_eq!(sid.standard(), Some(b"exclamsmall".as_slice()));
/// assert_eq!(expert.gid(sid), Some(2));
///
/// // Past its last glyph, and a SID it doesn't name (34, `A`): none.
/// assert_eq!(expert.sid(166), None);
/// assert_eq!(expert.gid(Sid::new(34)), None);
/// ```
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PredefinedCharset {
    /// ISOAdobe, ID 0: SIDs 1 to 228 in order, `space` to `zcaron`, so each
    /// glyph's GID is its SID; 229 glyphs with `.notdef`.
    IsoAdobe,
    /// Expert, ID 1: 165 SIDs, from `space` to `Ydieresissmall`, most of them
    /// the expert set's small capitals, old-style figures, superiors and
    /// inferiors; 166 glyphs with `.notdef`.
    Expert,
    /// ExpertSubset, ID 2: 86 of Expert's SIDs, from `space` to
    /// `commainferior`; 87 glyphs with `.notdef`.
    ExpertSubset,
}

impl PredefinedCharset {
    /// The charset a predefined ID names, the operand a font's Top DICT gives
    /// its `charset` operator in place of an offset (Table 22): 0 is ISOAdobe,
    /// 1 Expert and 2 ExpertSubset. `None` for any other number, an offset to
    /// a charset of the font's own.
    #[must_use]
    pub const fn from_id(id: usize) -> Option<PredefinedCharset> {
        match id {
            0 => Some(PredefinedCharset::IsoAdobe),
            1 => Some(PredefinedCharset::Expert),
            2 => Some(PredefinedCharset::ExpertSubset),
            _ => None,
        }
    }

    /// The charset's ID (Table 22): 0, 1 or 2.
    #[must_use]
    pub const fn id(self) -> u8 {
        match self {
            PredefinedCharset::IsoAdobe => 0,
            PredefinedCharset::Expert => 1,
            PredefinedCharset::ExpertSubset => 2,
        }
    }

    /// How many glyphs the charset names, `.notdef` included: 229 for
    /// ISOAdobe, 166 for Expert, 87 for ExpertSubset. A font that uses it may
    /// have fewer, but not more (§13).
    #[must_use]
    pub const fn glyph_count(self) -> u16 {
        self.sids().len() as u16 + 1
    }

    /// The SID the charset names glyph `gid` by: [`Sid::NOTDEF`] for GID 0,
    /// and `None` from [`glyph_count`](PredefinedCharset::glyph_count) on.
    #[must_use]
    pub const fn sid(self, gid: u16) -> Option<Sid> {
        if gid == 0 {
            return Some(Sid::NOTDEF);
        }
        let sids = self.sids();
        let index = gid as usize - 1;
        if index < sids.len() {
            Some(Sid::new(sids[index]))
        } else {
            None
        }
    }

    /// The glyph the charset names by `sid`: GID 0 for [`Sid::NOTDEF`], and
    /// `None` for a SID the charset doesn't name. It's looked up in a table
    /// made with the charset, not searched for.
    #[must_use]
    pub const fn gid(self, sid: Sid) -> Option<u16> {
        let gids = self.gids();
        let index = sid.get() as usize;
        if index < gids.len() && gids[index] != NO_GLYPH {
            Some(gids[index])
        } else {
            None
        }
    }

    /// The SIDs of the charset's glyphs from GID 1 on, in GID order.
    const fn sids(self) -> &'static [u16] {
        match self {
            PredefinedCharset::IsoAdobe => &ISO_ADOBE,
            PredefinedCharset::Expert => &EXPERT,
            PredefinedCharset::ExpertSubset => &EXPERT_SUBSET,
        }
    }

    /// The GID of each standard string's SID, [`NO_GLYPH`] where the charset
    /// doesn't name it.
    const fn gids(self) -> &'static [u16; STANDARD] {
        match self {
            PredefinedCharset::IsoAdobe => &ISO_ADOBE_GIDS,
            PredefinedCharset::Expert => &EXPERT_GIDS,
            PredefinedCharset::ExpertSubset => &EXPERT_SUBSET_GIDS,
        }
    }
}

/// How many standard strings there are, the length of an inverse table: every
/// SID a predefined charset names is a standard string's.
const STANDARD: usize = Sid::STANDARD_STRINGS as usize;

/// An inverse table's "no glyph". It can't be 0, which is `.notdef`'s GID.
const NO_GLYPH: u16 = u16::MAX;

static ISO_ADOBE: [u16; 228] = sids(&ISO_ADOBE_ROWS);
static EXPERT: [u16; 165] = sids(&EXPERT_ROWS);
static EXPERT_SUBSET: [u16; 86] = sids(&EXPERT_SUBSET_ROWS);

static ISO_ADOBE_GIDS: [u16; STANDARD] = gids(&ISO_ADOBE_ROWS);
static EXPERT_GIDS: [u16; STANDARD] = gids(&EXPERT_ROWS);
static EXPERT_SUBSET_GIDS: [u16; STANDARD] = gids(&EXPERT_SUBSET_ROWS);

/// A charset's SIDs, its rows' first column.
const fn sids<const N: usize>(rows: &[(u16, &[u8]); N]) -> [u16; N] {
    let mut sids = [0; N];
    let mut i = 0;
    while i < N {
        sids[i] = rows[i].0;
        i += 1;
    }
    sids
}

/// A charset's inverse: each standard string's GID, `.notdef`'s 0 and
/// [`NO_GLYPH`] for a SID the charset doesn't name.
const fn gids<const N: usize>(rows: &[(u16, &[u8]); N]) -> [u16; STANDARD] {
    let mut gids = [NO_GLYPH; STANDARD];
    gids[0] = 0;
    let mut i = 0;
    while i < N {
        gids[rows[i].0 as usize] = (i + 1) as u16;
        i += 1;
    }
    gids
}

// Each row's name is its SID's standard string, byte for byte, so a SID typed
// wrong fails the build; .notdef is GID 0 and in no row; and each glyph's SID
// leads back to that glyph by the inverse, so no SID is named twice and no
// lookup answers another glyph than the one that names it. The arrays' types
// hold the counts: 228, 165 and 86 rows.
const _: () = {
    held(&ISO_ADOBE_ROWS, &ISO_ADOBE, &ISO_ADOBE_GIDS);
    held(&EXPERT_ROWS, &EXPERT, &EXPERT_GIDS);
    held(&EXPERT_SUBSET_ROWS, &EXPERT_SUBSET, &EXPERT_SUBSET_GIDS);
};

/// The compile-time check of one charset's rows, SIDs and inverse.
const fn held(rows: &[(u16, &[u8])], sids: &[u16], gids: &[u16; STANDARD]) {
    assert!(gids[0] == 0, ".notdef isn't GID 0");
    assert!(rows.len() == sids.len(), "a charset's SIDs aren't its rows");
    let mut i = 0;
    while i < rows.len() {
        let (sid, name) = rows[i];
        assert!(sid != 0, ".notdef is listed in a charset");
        assert!(
            is_standard(sid, name),
            "a charset's name isn't its SID's standard string"
        );
        assert!(sids[i] == sid, "a charset's SID isn't its row's");
        assert!(
            gids[sid as usize] as usize == i + 1,
            "a glyph's SID doesn't lead back to it"
        );
        i += 1;
    }
    let mut named = 0;
    let mut sid = 0;
    while sid < STANDARD {
        if gids[sid] != NO_GLYPH {
            named += 1;
        }
        sid += 1;
    }
    assert!(
        named == rows.len() + 1,
        "an inverse names a glyph no row has"
    );
}

/// ISOAdobe, Appendix C, typed as printed: each glyph's SID and name, from
/// GID 1, in GID order (the Appendix's three columns read down, page by page).
const ISO_ADOBE_ROWS: [(u16, &[u8]); 228] = [
    (1, b"space"),
    (2, b"exclam"),
    (3, b"quotedbl"),
    (4, b"numbersign"),
    (5, b"dollar"),
    (6, b"percent"),
    (7, b"ampersand"),
    (8, b"quoteright"),
    (9, b"parenleft"),
    (10, b"parenright"),
    (11, b"asterisk"),
    (12, b"plus"),
    (13, b"comma"),
    (14, b"hyphen"),
    (15, b"period"),
    (16, b"slash"),
    (17, b"zero"),
    (18, b"one"),
    (19, b"two"),
    (20, b"three"),
    (21, b"four"),
    (22, b"five"),
    (23, b"six"),
    (24, b"seven"),
    (25, b"eight"),
    (26, b"nine"),
    (27, b"colon"),
    (28, b"semicolon"),
    (29, b"less"),
    (30, b"equal"),
    (31, b"greater"),
    (32, b"question"),
    (33, b"at"),
    (34, b"A"),
    (35, b"B"),
    (36, b"C"),
    (37, b"D"),
    (38, b"E"),
    (39, b"F"),
    (40, b"G"),
    (41, b"H"),
    (42, b"I"),
    (43, b"J"),
    (44, b"K"),
    (45, b"L"),
    (46, b"M"),
    (47, b"N"),
    (48, b"O"),
    (49, b"P"),
    (50, b"Q"),
    (51, b"R"),
    (52, b"S"),
    (53, b"T"),
    (54, b"U"),
    (55, b"V"),
    (56, b"W"),
    (57, b"X"),
    (58, b"Y"),
    (59, b"Z"),
    (60, b"bracketleft"),
    (61, b"backslash"),
    (62, b"bracketright"),
    (63, b"asciicircum"),
    (64, b"underscore"),
    (65, b"quoteleft"),
    (66, b"a"),
    (67, b"b"),
    (68, b"c"),
    (69, b"d"),
    (70, b"e"),
    (71, b"f"),
    (72, b"g"),
    (73, b"h"),
    (74, b"i"),
    (75, b"j"),
    (76, b"k"),
    (77, b"l"),
    (78, b"m"),
    (79, b"n"),
    (80, b"o"),
    (81, b"p"),
    (82, b"q"),
    (83, b"r"),
    (84, b"s"),
    (85, b"t"),
    (86, b"u"),
    (87, b"v"),
    (88, b"w"),
    (89, b"x"),
    (90, b"y"),
    (91, b"z"),
    (92, b"braceleft"),
    (93, b"bar"),
    (94, b"braceright"),
    (95, b"asciitilde"),
    (96, b"exclamdown"),
    (97, b"cent"),
    (98, b"sterling"),
    (99, b"fraction"),
    (100, b"yen"),
    (101, b"florin"),
    (102, b"section"),
    (103, b"currency"),
    (104, b"quotesingle"),
    (105, b"quotedblleft"),
    (106, b"guillemotleft"),
    (107, b"guilsinglleft"),
    (108, b"guilsinglright"),
    (109, b"fi"),
    (110, b"fl"),
    (111, b"endash"),
    (112, b"dagger"),
    (113, b"daggerdbl"),
    (114, b"periodcentered"),
    (115, b"paragraph"),
    (116, b"bullet"),
    (117, b"quotesinglbase"),
    (118, b"quotedblbase"),
    (119, b"quotedblright"),
    (120, b"guillemotright"),
    (121, b"ellipsis"),
    (122, b"perthousand"),
    (123, b"questiondown"),
    (124, b"grave"),
    (125, b"acute"),
    (126, b"circumflex"),
    (127, b"tilde"),
    (128, b"macron"),
    (129, b"breve"),
    (130, b"dotaccent"),
    (131, b"dieresis"),
    (132, b"ring"),
    (133, b"cedilla"),
    (134, b"hungarumlaut"),
    (135, b"ogonek"),
    (136, b"caron"),
    (137, b"emdash"),
    (138, b"AE"),
    (139, b"ordfeminine"),
    (140, b"Lslash"),
    (141, b"Oslash"),
    (142, b"OE"),
    (143, b"ordmasculine"),
    (144, b"ae"),
    (145, b"dotlessi"),
    (146, b"lslash"),
    (147, b"oslash"),
    (148, b"oe"),
    (149, b"germandbls"),
    (150, b"onesuperior"),
    (151, b"logicalnot"),
    (152, b"mu"),
    (153, b"trademark"),
    (154, b"Eth"),
    (155, b"onehalf"),
    (156, b"plusminus"),
    (157, b"Thorn"),
    (158, b"onequarter"),
    (159, b"divide"),
    (160, b"brokenbar"),
    (161, b"degree"),
    (162, b"thorn"),
    (163, b"threequarters"),
    (164, b"twosuperior"),
    (165, b"registered"),
    (166, b"minus"),
    (167, b"eth"),
    (168, b"multiply"),
    (169, b"threesuperior"),
    (170, b"copyright"),
    (171, b"Aacute"),
    (172, b"Acircumflex"),
    (173, b"Adieresis"),
    (174, b"Agrave"),
    (175, b"Aring"),
    (176, b"Atilde"),
    (177, b"Ccedilla"),
    (178, b"Eacute"),
    (179, b"Ecircumflex"),
    (180, b"Edieresis"),
    (181, b"Egrave"),
    (182, b"Iacute"),
    (183, b"Icircumflex"),
    (184, b"Idieresis"),
    (185, b"Igrave"),
    (186, b"Ntilde"),
    (187, b"Oacute"),
    (188, b"Ocircumflex"),
    (189, b"Odieresis"),
    (190, b"Ograve"),
    (191, b"Otilde"),
    (192, b"Scaron"),
    (193, b"Uacute"),
    (194, b"Ucircumflex"),
    (195, b"Udieresis"),
    (196, b"Ugrave"),
    (197, b"Yacute"),
    (198, b"Ydieresis"),
    (199, b"Zcaron"),
    (200, b"aacute"),
    (201, b"acircumflex"),
    (202, b"adieresis"),
    (203, b"agrave"),
    (204, b"aring"),
    (205, b"atilde"),
    (206, b"ccedilla"),
    (207, b"eacute"),
    (208, b"ecircumflex"),
    (209, b"edieresis"),
    (210, b"egrave"),
    (211, b"iacute"),
    (212, b"icircumflex"),
    (213, b"idieresis"),
    (214, b"igrave"),
    (215, b"ntilde"),
    (216, b"oacute"),
    (217, b"ocircumflex"),
    (218, b"odieresis"),
    (219, b"ograve"),
    (220, b"otilde"),
    (221, b"scaron"),
    (222, b"uacute"),
    (223, b"ucircumflex"),
    (224, b"udieresis"),
    (225, b"ugrave"),
    (226, b"yacute"),
    (227, b"ydieresis"),
    (228, b"zcaron"),
];

/// Expert, Appendix C, typed as printed, as ISOAdobe is.
const EXPERT_ROWS: [(u16, &[u8]); 165] = [
    (1, b"space"),
    (229, b"exclamsmall"),
    (230, b"Hungarumlautsmall"),
    (231, b"dollaroldstyle"),
    (232, b"dollarsuperior"),
    (233, b"ampersandsmall"),
    (234, b"Acutesmall"),
    (235, b"parenleftsuperior"),
    (236, b"parenrightsuperior"),
    (237, b"twodotenleader"),
    (238, b"onedotenleader"),
    (13, b"comma"),
    (14, b"hyphen"),
    (15, b"period"),
    (99, b"fraction"),
    (239, b"zerooldstyle"),
    (240, b"oneoldstyle"),
    (241, b"twooldstyle"),
    (242, b"threeoldstyle"),
    (243, b"fouroldstyle"),
    (244, b"fiveoldstyle"),
    (245, b"sixoldstyle"),
    (246, b"sevenoldstyle"),
    (247, b"eightoldstyle"),
    (248, b"nineoldstyle"),
    (27, b"colon"),
    (28, b"semicolon"),
    (249, b"commasuperior"),
    (250, b"threequartersemdash"),
    (251, b"periodsuperior"),
    (252, b"questionsmall"),
    (253, b"asuperior"),
    (254, b"bsuperior"),
    (255, b"centsuperior"),
    (256, b"dsuperior"),
    (257, b"esuperior"),
    (258, b"isuperior"),
    (259, b"lsuperior"),
    (260, b"msuperior"),
    (261, b"nsuperior"),
    (262, b"osuperior"),
    (263, b"rsuperior"),
    (264, b"ssuperior"),
    (265, b"tsuperior"),
    (266, b"ff"),
    (109, b"fi"),
    (110, b"fl"),
    (267, b"ffi"),
    (268, b"ffl"),
    (269, b"parenleftinferior"),
    (270, b"parenrightinferior"),
    (271, b"Circumflexsmall"),
    (272, b"hyphensuperior"),
    (273, b"Gravesmall"),
    (274, b"Asmall"),
    (275, b"Bsmall"),
    (276, b"Csmall"),
    (277, b"Dsmall"),
    (278, b"Esmall"),
    (279, b"Fsmall"),
    (280, b"Gsmall"),
    (281, b"Hsmall"),
    (282, b"Ismall"),
    (283, b"Jsmall"),
    (284, b"Ksmall"),
    (285, b"Lsmall"),
    (286, b"Msmall"),
    (287, b"Nsmall"),
    (288, b"Osmall"),
    (289, b"Psmall"),
    (290, b"Qsmall"),
    (291, b"Rsmall"),
    (292, b"Ssmall"),
    (293, b"Tsmall"),
    (294, b"Usmall"),
    (295, b"Vsmall"),
    (296, b"Wsmall"),
    (297, b"Xsmall"),
    (298, b"Ysmall"),
    (299, b"Zsmall"),
    (300, b"colonmonetary"),
    (301, b"onefitted"),
    (302, b"rupiah"),
    (303, b"Tildesmall"),
    (304, b"exclamdownsmall"),
    (305, b"centoldstyle"),
    (306, b"Lslashsmall"),
    (307, b"Scaronsmall"),
    (308, b"Zcaronsmall"),
    (309, b"Dieresissmall"),
    (310, b"Brevesmall"),
    (311, b"Caronsmall"),
    (312, b"Dotaccentsmall"),
    (313, b"Macronsmall"),
    (314, b"figuredash"),
    (315, b"hypheninferior"),
    (316, b"Ogoneksmall"),
    (317, b"Ringsmall"),
    (318, b"Cedillasmall"),
    (158, b"onequarter"),
    (155, b"onehalf"),
    (163, b"threequarters"),
    (319, b"questiondownsmall"),
    (320, b"oneeighth"),
    (321, b"threeeighths"),
    (322, b"fiveeighths"),
    (323, b"seveneighths"),
    (324, b"onethird"),
    (325, b"twothirds"),
    (326, b"zerosuperior"),
    (150, b"onesuperior"),
    (164, b"twosuperior"),
    (169, b"threesuperior"),
    (327, b"foursuperior"),
    (328, b"fivesuperior"),
    (329, b"sixsuperior"),
    (330, b"sevensuperior"),
    (331, b"eightsuperior"),
    (332, b"ninesuperior"),
    (333, b"zeroinferior"),
    (334, b"oneinferior"),
    (335, b"twoinferior"),
    (336, b"threeinferior"),
    (337, b"fourinferior"),
    (338, b"fiveinferior"),
    (339, b"sixinferior"),
    (340, b"seveninferior"),
    (341, b"eightinferior"),
    (342, b"nineinferior"),
    (343, b"centinferior"),
    (344, b"dollarinferior"),
    (345, b"periodinferior"),
    (346, b"commainferior"),
    (347, b"Agravesmall"),
    (348, b"Aacutesmall"),
    (349, b"Acircumflexsmall"),
    (350, b"Atildesmall"),
    (351, b"Adieresissmall"),
    (352, b"Aringsmall"),
    (353, b"AEsmall"),
    (354, b"Ccedillasmall"),
    (355, b"Egravesmall"),
    (356, b"Eacutesmall"),
    (357, b"Ecircumflexsmall"),
    (358, b"Edieresissmall"),
    (359, b"Igravesmall"),
    (360, b"Iacutesmall"),
    (361, b"Icircumflexsmall"),
    (362, b"Idieresissmall"),
    (363, b"Ethsmall"),
    (364, b"Ntildesmall"),
    (365, b"Ogravesmall"),
    (366, b"Oacutesmall"),
    (367, b"Ocircumflexsmall"),
    (368, b"Otildesmall"),
    (369, b"Odieresissmall"),
    (370, b"OEsmall"),
    (371, b"Oslashsmall"),
    (372, b"Ugravesmall"),
    (373, b"Uacutesmall"),
    (374, b"Ucircumflexsmall"),
    (375, b"Udieresissmall"),
    (376, b"Yacutesmall"),
    (377, b"Thornsmall"),
    (378, b"Ydieresissmall"),
];

/// ExpertSubset, Appendix C, typed as printed, as ISOAdobe is.
const EXPERT_SUBSET_ROWS: [(u16, &[u8]); 86] = [
    (1, b"space"),
    (231, b"dollaroldstyle"),
    (232, b"dollarsuperior"),
    (235, b"parenleftsuperior"),
    (236, b"parenrightsuperior"),
    (237, b"twodotenleader"),
    (238, b"onedotenleader"),
    (13, b"comma"),
    (14, b"hyphen"),
    (15, b"period"),
    (99, b"fraction"),
    (239, b"zerooldstyle"),
    (240, b"oneoldstyle"),
    (241, b"twooldstyle"),
    (242, b"threeoldstyle"),
    (243, b"fouroldstyle"),
    (244, b"fiveoldstyle"),
    (245, b"sixoldstyle"),
    (246, b"sevenoldstyle"),
    (247, b"eightoldstyle"),
    (248, b"nineoldstyle"),
    (27, b"colon"),
    (28, b"semicolon"),
    (249, b"commasuperior"),
    (250, b"threequartersemdash"),
    (251, b"periodsuperior"),
    (253, b"asuperior"),
    (254, b"bsuperior"),
    (255, b"centsuperior"),
    (256, b"dsuperior"),
    (257, b"esuperior"),
    (258, b"isuperior"),
    (259, b"lsuperior"),
    (260, b"msuperior"),
    (261, b"nsuperior"),
    (262, b"osuperior"),
    (263, b"rsuperior"),
    (264, b"ssuperior"),
    (265, b"tsuperior"),
    (266, b"ff"),
    (109, b"fi"),
    (110, b"fl"),
    (267, b"ffi"),
    (268, b"ffl"),
    (269, b"parenleftinferior"),
    (270, b"parenrightinferior"),
    (272, b"hyphensuperior"),
    (300, b"colonmonetary"),
    (301, b"onefitted"),
    (302, b"rupiah"),
    (305, b"centoldstyle"),
    (314, b"figuredash"),
    (315, b"hypheninferior"),
    (158, b"onequarter"),
    (155, b"onehalf"),
    (163, b"threequarters"),
    (320, b"oneeighth"),
    (321, b"threeeighths"),
    (322, b"fiveeighths"),
    (323, b"seveneighths"),
    (324, b"onethird"),
    (325, b"twothirds"),
    (326, b"zerosuperior"),
    (150, b"onesuperior"),
    (164, b"twosuperior"),
    (169, b"threesuperior"),
    (327, b"foursuperior"),
    (328, b"fivesuperior"),
    (329, b"sixsuperior"),
    (330, b"sevensuperior"),
    (331, b"eightsuperior"),
    (332, b"ninesuperior"),
    (333, b"zeroinferior"),
    (334, b"oneinferior"),
    (335, b"twoinferior"),
    (336, b"threeinferior"),
    (337, b"fourinferior"),
    (338, b"fiveinferior"),
    (339, b"sixinferior"),
    (340, b"seveninferior"),
    (341, b"eightinferior"),
    (342, b"nineinferior"),
    (343, b"centinferior"),
    (344, b"dollarinferior"),
    (345, b"periodinferior"),
    (346, b"commainferior"),
];

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    const ALL: [PredefinedCharset; 3] = [
        PredefinedCharset::IsoAdobe,
        PredefinedCharset::Expert,
        PredefinedCharset::ExpertSubset,
    ];

    fn rows(charset: PredefinedCharset) -> &'static [(u16, &'static [u8])] {
        match charset {
            PredefinedCharset::IsoAdobe => &ISO_ADOBE_ROWS,
            PredefinedCharset::Expert => &EXPERT_ROWS,
            PredefinedCharset::ExpertSubset => &EXPERT_SUBSET_ROWS,
        }
    }

    fn named(charset: PredefinedCharset) -> BTreeSet<u16> {
        rows(charset).iter().map(|(sid, _)| *sid).collect()
    }

    #[test]
    fn no_charset_names_a_sid_twice() {
        for charset in ALL {
            assert_eq!(named(charset).len(), rows(charset).len(), "{charset:?}");
            assert!(!named(charset).contains(&0), "{charset:?} lists .notdef");
        }
    }

    #[test]
    fn iso_adobe_is_sids_1_to_228_in_order() {
        let sids: std::vec::Vec<u16> = ISO_ADOBE.to_vec();
        assert_eq!(sids, (1..=228).collect::<std::vec::Vec<u16>>());
    }

    #[test]
    fn expert_subset_is_within_expert() {
        let expert = named(PredefinedCharset::Expert);
        let subset = named(PredefinedCharset::ExpertSubset);
        assert!(subset.is_subset(&expert));
        assert_eq!(expert.len() - subset.len(), 165 - 86);
    }

    #[test]
    fn sid_and_gid_round_trip_for_every_number() {
        for charset in ALL {
            let count = charset.glyph_count();
            let mut found = 0;
            for n in 0..=u16::MAX {
                match charset.sid(n) {
                    Some(sid) => {
                        assert!(n < count, "{charset:?} GID {n}");
                        assert_eq!(charset.gid(sid), Some(n), "{charset:?} GID {n}");
                    }
                    None => assert!(n >= count, "{charset:?} GID {n}"),
                }
                if let Some(gid) = charset.gid(Sid::new(n)) {
                    assert_eq!(charset.sid(gid), Some(Sid::new(n)), "{charset:?} SID {n}");
                    found += 1;
                }
            }
            assert_eq!(found, count, "{charset:?}");
        }
    }

    #[test]
    fn an_id_names_its_charset_and_no_other_number_does() {
        for charset in ALL {
            assert_eq!(
                PredefinedCharset::from_id(usize::from(charset.id())),
                Some(charset)
            );
        }
        for id in [3, 4, 17, 391, usize::from(u16::MAX), usize::MAX] {
            assert_eq!(PredefinedCharset::from_id(id), None, "ID {id}");
        }
        assert_eq!(ALL.map(PredefinedCharset::id), [0, 1, 2], "Table 22's IDs");
    }

    #[test]
    fn the_appendix_spot_values() {
        use PredefinedCharset::{Expert, ExpertSubset, IsoAdobe};
        assert_eq!(ALL.map(PredefinedCharset::glyph_count), [229, 166, 87]);
        let spots: [(PredefinedCharset, u16, u16, &[u8]); 12] = [
            (IsoAdobe, 1, 1, b"space"),
            (IsoAdobe, 34, 34, b"A"),
            (IsoAdobe, 228, 228, b"zcaron"),
            (Expert, 1, 1, b"space"),
            (Expert, 2, 229, b"exclamsmall"),
            (Expert, 3, 230, b"Hungarumlautsmall"),
            (Expert, 4, 231, b"dollaroldstyle"),
            (Expert, 12, 13, b"comma"),
            (Expert, 165, 378, b"Ydieresissmall"),
            (ExpertSubset, 2, 231, b"dollaroldstyle"),
            (ExpertSubset, 11, 99, b"fraction"),
            (ExpertSubset, 86, 346, b"commainferior"),
        ];
        for (charset, gid, sid, name) in spots {
            assert_eq!(
                charset.sid(gid),
                Some(Sid::new(sid)),
                "{charset:?} GID {gid}"
            );
            assert_eq!(
                charset.gid(Sid::new(sid)),
                Some(gid),
                "{charset:?} SID {sid}"
            );
            assert_eq!(Sid::new(sid).standard(), Some(name), "SID {sid}");
        }
        for charset in ALL {
            assert_eq!(charset.sid(0), Some(Sid::NOTDEF));
            assert_eq!(charset.gid(Sid::NOTDEF), Some(0));
            assert_eq!(charset.sid(charset.glyph_count()), None);
            assert_eq!(charset.sid(u16::MAX), None);
            assert_eq!(charset.gid(Sid::new(391)), None);
            assert_eq!(charset.gid(Sid::new(u16::MAX)), None);
        }
        // Standard strings a charset doesn't name.
        assert_eq!(IsoAdobe.gid(Sid::new(229)), None);
        assert_eq!(Expert.gid(Sid::new(34)), None);
        assert_eq!(ExpertSubset.gid(Sid::new(229)), None);
    }

    /// The compile-time check holds each row: a row whose name isn't its
    /// SID's standard string, the fifth of ISOAdobe's here, stops it.
    #[test]
    #[should_panic(expected = "a charset's name isn't its SID's standard string")]
    fn the_check_of_a_charsets_rows_holds_each_row() {
        let mut rows = ISO_ADOBE_ROWS;
        rows[4].1 = b"dollar.alt";
        held(&rows, &ISO_ADOBE, &ISO_ADOBE_GIDS);
    }
}
