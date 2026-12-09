//! The strings a CFF font names things by: a [`Sid`], and the format's 391
//! standard strings, the first SIDs.

/// A string ID: the number a CFF font names a string by, such as a glyph's
/// name, the font's full name or its notice.
///
/// Technical Note #5176 gives the first 391 SIDs, 0 to 390, to its standard
/// strings (Appendix A), which every font shares and none stores: `.notdef`,
/// `space`, `A`, ... `Semibold`. A SID past them names a string of the font's
/// own, which its String INDEX holds at the SID less 391 (§10).
///
/// Table 2 has a SID in 0 to 64,999 ([`Sid::MAX`]), the SIDs from 65,000 on
/// being left to an implementation's own use (§10). A `Sid` is any `u16`
/// nonetheless, as a font's bytes may hold any: what's made of one past
/// [`Sid::MAX`] is for the reader of the font to say.
///
/// ```
/// use cff_font::Sid;
///
/// assert_eq!(Sid::new(34).standard(), Some(b"A".as_slice()));
/// assert_eq!(Sid::new(34).string_index(), None);
/// assert_eq!(Sid::new(400).standard(), None);
/// assert_eq!(Sid::new(400).string_index(), Some(9));
/// ```
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Sid(u16);

impl Sid {
    /// SID 0, `.notdef`, the name of a font's first glyph, and the SID a
    /// predefined encoding gives a code it doesn't encode. It's `Sid`'s
    /// [`Default`].
    pub const NOTDEF: Sid = Sid(0);

    /// How many standard strings there are, 391: SIDs 0 to 390 name them, and
    /// SID 391 is the first a font's String INDEX holds.
    pub const STANDARD_STRINGS: u16 = 391;

    /// The largest SID Technical Note #5176 gives a string, 64,999 (Table 2):
    /// the SIDs past it are left to an implementation's own use (§10).
    pub const MAX: Sid = Sid(64_999);

    /// The SID numbered `value`, any `u16`.
    #[must_use]
    pub const fn new(value: u16) -> Sid {
        Sid(value)
    }

    /// The SID's number.
    #[must_use]
    pub const fn get(self) -> u16 {
        self.0
    }

    /// The standard string the SID names, for SIDs 0 to 390, as Technical Note
    /// #5176's Appendix A gives them: ASCII, with no space. `None` for a SID
    /// past them, whose string is the font's own ([`Sid::string_index`]).
    ///
    /// The strings are bytes, as a font's own are, which needn't be UTF-8.
    #[must_use]
    pub const fn standard(self) -> Option<&'static [u8]> {
        if self.0 < Sid::STANDARD_STRINGS {
            Some(STANDARD[self.0 as usize])
        } else {
            None
        }
    }

    /// Where a font's String INDEX holds the SID's string, for a SID past the
    /// standard strings: the SID less 391, so SID 391 is the String INDEX's
    /// first string (§10). `None` for a standard string's SID
    /// ([`Sid::standard`]).
    ///
    /// It answers for every SID past 390, [`Sid::MAX`] or not.
    #[must_use]
    pub const fn string_index(self) -> Option<u16> {
        self.0.checked_sub(Sid::STANDARD_STRINGS)
    }
}

impl From<u16> for Sid {
    fn from(value: u16) -> Sid {
        Sid(value)
    }
}

impl From<Sid> for u16 {
    fn from(sid: Sid) -> u16 {
        sid.0
    }
}

/// The standard strings by SID, the rows' strings: the SIDs are the rows'
/// places, held at compile time, so only the strings are kept at run time.
static STANDARD: [&[u8]; Sid::STANDARD_STRINGS as usize] = strings(&STANDARD_ROWS);

/// A table's strings, its rows' second column.
const fn strings<const N: usize>(rows: &[(u16, &'static [u8]); N]) -> [&'static [u8]; N] {
    let mut strings: [&[u8]; N] = [&[]; N];
    let mut i = 0;
    while i < N {
        strings[i] = rows[i].1;
        i += 1;
    }
    strings
}

/// The standard strings, Technical Note #5176's Appendix A, typed as it prints
/// them: each SID with its string, in SID order.
const STANDARD_ROWS: [(u16, &[u8]); Sid::STANDARD_STRINGS as usize] = [
    (0, b".notdef"),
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
    (319, b"questiondownsmall"),
    (320, b"oneeighth"),
    (321, b"threeeighths"),
    (322, b"fiveeighths"),
    (323, b"seveneighths"),
    (324, b"onethird"),
    (325, b"twothirds"),
    (326, b"zerosuperior"),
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
    (379, b"001.000"),
    (380, b"001.001"),
    (381, b"001.002"),
    (382, b"001.003"),
    (383, b"Black"),
    (384, b"Bold"),
    (385, b"Book"),
    (386, b"Light"),
    (387, b"Medium"),
    (388, b"Regular"),
    (389, b"Roman"),
    (390, b"Semibold"),
];

/// Whether `name` is SID `sid`'s standard string, byte for byte: what a table
/// typed with its names, a predefined charset's or encoding's, holds each of
/// its rows to at compile time.
pub(crate) const fn is_standard(sid: u16, name: &[u8]) -> bool {
    let Some(standard) = Sid::new(sid).standard() else {
        return false;
    };
    if standard.len() != name.len() {
        return false;
    }
    let mut i = 0;
    while i < name.len() {
        if standard[i] != name[i] {
            return false;
        }
        i += 1;
    }
    true
}

// Each row's SID is its index, so that a row typed out of place, or one left
// out, fails the build: `Sid::standard` looks a string up by its index.
const _: () = {
    let mut i = 0;
    while i < STANDARD_ROWS.len() {
        assert!(
            STANDARD_ROWS[i].0 as usize == i,
            "a standard string's SID isn't its index"
        );
        i += 1;
    }
};

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use super::*;

    #[test]
    fn every_standard_string_is_printable_ascii_without_a_space() {
        for (sid, string) in STANDARD_ROWS {
            assert!(!string.is_empty(), "SID {sid} is empty");
            assert!(
                string.iter().all(|byte| (0x21..=0x7e).contains(byte)),
                "SID {sid}: {string:?}"
            );
        }
    }

    #[test]
    fn the_standard_strings_are_distinct() {
        let distinct: BTreeSet<&[u8]> = STANDARD.iter().copied().collect();
        assert_eq!(distinct.len(), 391);
    }

    #[test]
    fn a_sid_is_a_standard_string_or_the_string_indexs_and_not_both() {
        for n in 0..=u16::MAX {
            let sid = Sid::new(n);
            if n < 391 {
                assert_eq!(sid.standard(), Some(STANDARD_ROWS[usize::from(n)].1));
                assert_eq!(sid.string_index(), None, "SID {n}");
            } else {
                assert_eq!(sid.standard(), None, "SID {n}");
                assert_eq!(sid.string_index(), Some(n - 391));
                assert_eq!(
                    sid.string_index().map(|index| Sid::new(index + 391)),
                    Some(sid)
                );
            }
        }
    }

    #[test]
    fn the_appendix_spot_values() {
        let spots: [(u16, &[u8]); 12] = [
            (0, b".notdef"),
            (1, b"space"),
            (34, b"A"),
            (66, b"a"),
            (149, b"germandbls"),
            (228, b"zcaron"),
            (229, b"exclamsmall"),
            (299, b"Zsmall"),
            (379, b"001.000"),
            (382, b"001.003"),
            (383, b"Black"),
            (390, b"Semibold"),
        ];
        for (sid, string) in spots {
            assert_eq!(Sid::new(sid).standard(), Some(string), "SID {sid}");
        }
        assert_eq!(Sid::NOTDEF.standard(), Some(b".notdef".as_slice()));
        assert_eq!(Sid::new(391).standard(), None);
        assert_eq!(Sid::new(391).string_index(), Some(0));
        assert_eq!(Sid::new(u16::MAX).string_index(), Some(65_144));
    }

    #[test]
    fn the_range_table_2_gives() {
        assert_eq!(Sid::MAX.get(), 64_999);
        assert_eq!(Sid::MAX.standard(), None);
        assert_eq!(Sid::MAX.string_index(), Some(64_608));
        assert_eq!(Sid::STANDARD_STRINGS, 391);
        assert_eq!(usize::from(Sid::STANDARD_STRINGS), STANDARD.len());
    }

    #[test]
    fn a_name_is_its_sids_standard_string_and_no_others() {
        assert!(is_standard(0, b".notdef"));
        assert!(is_standard(34, b"A"));
        assert!(is_standard(390, b"Semibold"));
        assert!(!is_standard(34, b"B"));
        assert!(!is_standard(34, b"AA"));
        assert!(!is_standard(34, b""));
        assert!(!is_standard(390, b"Semibol"));
        assert!(!is_standard(391, b"Semibold"));
        assert!(!is_standard(u16::MAX, b""));
    }

    #[test]
    fn a_sid_is_its_number_both_ways() {
        for n in [0, 1, 390, 391, 64_999, 65_000, u16::MAX] {
            assert_eq!(Sid::new(n).get(), n);
            assert_eq!(Sid::from(n), Sid::new(n));
            assert_eq!(u16::from(Sid::new(n)), n);
        }
        assert_eq!(Sid::default(), Sid::NOTDEF);
        assert_eq!(Sid::NOTDEF.get(), 0);
        assert!(Sid::new(34) < Sid::new(391));
    }
}
