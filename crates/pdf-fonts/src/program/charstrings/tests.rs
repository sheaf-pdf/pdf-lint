//! What a CFF program's glyphs are drawn by: the adapter from cff-font's path to a
//! read-fonts sink, each rule a DICT's numbers are read by, what reading them is
//! charged, and what bounds a drawing.

use cff_font::charstring::Fixed as Bits;
use pdf_objects::limits::{Bounds, Budget};
use skrifa::raw::ps::charstring::CommandSink;

use super::super::keys::Keys;
use super::super::{Drawn, Face, OutlineOutcome, Points, PsRun, mul_fix, unit};
use super::*;
use crate::fixture::{cff_program, cff_with, cid_cff_with, cs, heavy_cff_program};
use crate::limits::{Caps, OUTLINE_COMMANDS};
use crate::type1::Refusal;

/// A sink that keeps what it's told, a line each.
#[derive(Debug, Default)]
struct Said(Vec<String>);

impl CommandSink for Said {
    fn move_to(&mut self, x: Fixed, y: Fixed) {
        self.0.push(format!("move {x} {y}"));
    }

    fn line_to(&mut self, x: Fixed, y: Fixed) {
        self.0.push(format!("line {x} {y}"));
    }

    fn curve_to(&mut self, cx0: Fixed, cy0: Fixed, cx1: Fixed, cy1: Fixed, x: Fixed, y: Fixed) {
        self.0
            .push(format!("curve {cx0} {cy0} {cx1} {cy1} {x} {y}"));
    }

    fn close(&mut self) {
        self.0.push("close".to_owned());
    }

    fn hint_mask(&mut self, mask: &[u8]) {
        self.0.push(format!("hint mask {mask:?}"));
    }

    fn counter_mask(&mut self, mask: &[u8]) {
        self.0.push(format!("counter mask {mask:?}"));
    }
}

/// A point of whole units.
fn point(x: i32, y: i32) -> Point {
    Point::new(Bits::from_bits(x << 16), Bits::from_bits(y << 16))
}

/// A DICT's integer operand, of three bytes (Technical Note #5176, Table 3).
fn int(value: i16) -> Vec<u8> {
    [&[28][..], &value.to_be_bytes()].concat()
}

/// A DICT's real number operand, as its digits are written (Table 5).
fn real(number: &str) -> Vec<u8> {
    let nibble = |c: char| match c {
        '.' => 0xa,
        '-' => 0xe,
        digit => digit.to_digit(10).unwrap() as u8,
    };
    let mut nibbles: Vec<u8> = number.chars().map(nibble).collect();
    nibbles.resize(nibbles.len() + 2 - nibbles.len() % 2, 0xf);
    let bytes = nibbles.as_chunks::<2>().0.iter().map(|n| n[0] << 4 | n[1]);
    std::iter::once(30).chain(bytes).collect()
}

/// A `FontMatrix` entry of these numbers.
fn matrix(numbers: &[&str]) -> Vec<u8> {
    let operands: Vec<u8> = numbers.iter().flat_map(|number| real(number)).collect();
    [operands, vec![12, FONT_MATRIX]].concat()
}

/// A glyph of a move to (10, 20) and two lines, by 30 across and by 40 up.
fn lines() -> Vec<u8> {
    [
        cs(&[10, 20]),
        vec![21],
        cs(&[30, 0]),
        vec![5],
        cs(&[0, 40]),
        vec![5, 14],
    ]
    .concat()
}

/// The keys of the bare CFF `program`.
fn keys(program: &[u8]) -> Keys {
    let keys = Keys::read(program, true, true, &mut Budget::default());
    keys.expect("the program reads")
}

/// A bare CFF of four glyphs, the third [`lines`] and the others empty, whose Top
/// DICT's first entries are `first`, with its keys.
fn read(first: &[u8]) -> (Vec<u8>, Keys) {
    let glyphs = [vec![14], vec![14], lines(), vec![14]];
    let program = cff_with(&glyphs, &[1, 34, 72], &[], first, 1);
    let keys = keys(&program);
    (program, keys)
}

/// `program`'s charstrings, read by cff-font within its default limits.
fn charstrings(program: &[u8]) -> Charstrings {
    let mut read = cff_font::Budget::new(cff_font::Limits::DEFAULT);
    let set = cff_font::FontSet::read(program, &mut read, &mut ()).unwrap();
    let font = (set.font_as(0, cff_font::Reading::Pdfium, &mut read, &mut ())).unwrap();
    Charstrings::of(&font, &mut read).unwrap()
}

/// What glyph `gid` of `keys`' program `cff` tells a sink, within `fuel` and `most`
/// commands: what it was told, or how the drawing ended.
fn told(
    keys: &Keys,
    cff: &[u8],
    gid: u32,
    fuel: usize,
    most: usize,
) -> Result<Vec<String>, &'static str> {
    let made = |_, _| Said::default();
    match keys.charstrings().run(cff, gid, 1000, fuel, most, made) {
        PsRun::Ok { sink, .. } => Ok(sink.0),
        PsRun::Missing => Err("missing"),
        PsRun::Malformed => Err("malformed"),
        PsRun::OverBudget { .. } => Err("over budget"),
    }
}

/// The adapter tells a sink each of a path's commands as it comes, a point's bits as
/// they are: a move, though nothing is drawn from it, which the sink holds by its own
/// rule; a close for each; and neither kind of mask.
#[test]
fn a_path_is_told_as_it_is_drawn_but_its_masks() {
    let mut sink = Said::default();
    let mut path = Told {
        sink: &mut sink,
        left: usize::MAX,
        over: false,
    };
    path.move_to(point(1, 2));
    path.hint_mask(&[0x80]);
    path.line_to(point(3, 2));
    path.counter_mask(&[0x80]);
    path.curve_to(point(4, 5), point(6, 7), point(8, 9));
    path.close();
    path.move_to(Point::new(
        Bits::from_bits(0x8000),
        Bits::from_bits(-0x18000),
    ));
    path.close();
    assert!(!path.over);
    assert_eq!(
        sink.0,
        [
            "move 1 2",
            "line 3 2",
            "curve 4 5 6 7 8 9",
            "close",
            "move 0.5 -1.5",
            "close",
        ]
    );
}

/// A coordinate's whole units are FreeType's: the product of it and a 64th,
/// as `mul_fix` rounds one, shifted down by 10. Held at every bit around
/// each whole unit's edge and its rounding's, of every unit near zero and
/// at the ends and of units spread between, and at the ends themselves.
#[test]
fn a_coordinate_s_whole_units_are_its_64th_rounded_and_cut_down() {
    let units = (-600..=600_i64)
        .chain((-0x8000..0x8000).step_by(61))
        .chain([-0x8000, -0x7FFF, 0x7FFE, 0x7FFF]);
    let mut held = 0;
    for bits in units
        .flat_map(|unit| (-70..=70).map(move |by| (unit << 16) + by))
        .chain([i64::from(i32::MIN), i64::from(i32::MAX)])
        .filter_map(|bits| i32::try_from(bits).ok())
    {
        let whole = (mul_fix(i64::from(bits), 0x400) >> 10) as i32;
        assert_eq!(unit(Fixed::from_bits(bits)), whole, "{bits:#x}");
        held += 1;
    }
    assert!(held > 300_000, "{held}");
    assert_eq!(unit(Fixed::from_bits(31)), 0);
    assert_eq!(unit(Fixed::from_bits(0xFFE0)), 1);
    assert_eq!(unit(Fixed::from_bits(-0xFFDF)), -1);
    assert_eq!(unit(Fixed::from_bits(-0xFFE0)), -1);
    assert_eq!(unit(Fixed::from_bits(-0x1_0020)), -2);
}

/// A point of a font with neither a matrix nor a scale is placed where a
/// scale of one places it: the box of the same points is the same.
#[test]
fn a_point_no_matrix_or_scale_places_is_where_a_scale_of_one_places_it() {
    let ends = [
        i32::MIN,
        i32::MIN + 31,
        -0x1_0020,
        -33,
        -1,
        0,
        31,
        32,
        0xFFE0,
        i32::MAX,
    ];
    for (i, &x) in ends.iter().enumerate() {
        let (mut plain, mut scaled) = (Points::default(), Points::default());
        scaled.scale = Some(0x1_0000);
        assert_eq!((plain.bbox(), scaled.bbox()), ([0; 4], [0; 4]));
        for &y in &ends[i..] {
            for points in [&mut plain, &mut scaled] {
                points.line_to(Fixed::from_bits(x), Fixed::from_bits(y));
                points.curve_to(
                    Fixed::from_bits(y),
                    Fixed::from_bits(x),
                    Fixed::from_bits(x / 3),
                    Fixed::from_bits(y / 7),
                    Fixed::from_bits(y),
                    Fixed::from_bits(y),
                );
            }
            assert_eq!(plain.bbox(), scaled.bbox(), "{x:#x} {y:#x}");
        }
    }
}

/// The adapter tells no more commands than it may: the first `left` are told, the
/// rest aren't, and the drawing is over.
#[test]
fn a_path_is_told_to_its_most_commands() {
    for (left, over) in [(5, false), (4, false), (3, true), (0, true)] {
        let mut sink = Said::default();
        let mut path = Told {
            sink: &mut sink,
            left,
            over: false,
        };
        path.move_to(point(0, 0));
        path.line_to(point(1, 0));
        path.curve_to(point(1, 1), point(2, 1), point(2, 2));
        path.close();
        assert_eq!((path.over, sink.0.len()), (over, left.min(4)), "{left}");
    }
}

/// A glyph is told to a sink as its charstring draws it, a close for its subpath; one
/// past the program's glyphs is missing.
#[test]
fn a_glyph_is_told_to_a_sink() {
    let (program, keys) = read(&[]);
    let drawn = told(&keys, &program, 2, 1 << 14, OUTLINE_COMMANDS);
    let lines = ["move 10 20", "line 40 20", "line 40 60", "close"];
    assert_eq!(drawn.unwrap(), lines);
    let empty = told(&keys, &program, 1, 1 << 14, OUTLINE_COMMANDS);
    assert_eq!(empty, Ok(Vec::new()));
    assert_eq!(keys.charstrings().glyphs(), 4);
    for past in [4, 1 << 16, u32::MAX] {
        let drawn = told(&keys, &program, past, 1 << 14, OUTLINE_COMMANDS);
        assert_eq!(drawn, Err("missing"), "{past}");
    }
    // The fixture every other test draws: its `A`.
    let program = cff_program();
    let drawn = told(&self::keys(&program), &program, 2, 1 << 14, usize::MAX);
    let lines = ["move 0 0", "line 300 750", "line 600 0", "close"];
    assert_eq!(drawn.unwrap(), lines);
}

/// An outline keeps no more than its most commands: a glyph of four is drawn within
/// four and is over its budget within three, whatever its fuel; and a face's outline
/// of it is past its budget so, where its box, which keeps none, is drawn. A face's
/// most is its constants' ([`Caps`]), the crate's own unless they're set small.
#[test]
fn an_outline_past_its_most_commands_is_over_its_budget() {
    let (program, keys) = read(&[]);
    let within = told(&keys, &program, 2, usize::MAX, 4);
    assert_eq!(within.map(|told| told.len()), Ok(4));
    assert_eq!(told(&keys, &program, 2, usize::MAX, 3), Err("over budget"));
    assert_eq!(OUTLINE_COMMANDS, 1 << 20);
    assert_eq!(Caps::DEFAULT.outline_commands, OUTLINE_COMMANDS);
    let open = |caps: &Caps| {
        let mut budget = Budget::default();
        let face = Face::open(program.clone(), b"Fix", caps, &mut budget);
        face.expect("the program opens")
    };
    let face = open(&Caps::DEFAULT);
    assert_eq!(face.commands, OUTLINE_COMMANDS);
    let mut verbs = Vec::new();
    let (outcome, _) = face.outline_gid_cached(2, None, &mut verbs);
    assert_eq!((outcome, verbs.len()), (OutlineOutcome::Drawn, 4));
    let face = open(&Caps {
        outline_commands: 3,
        ..Caps::DEFAULT
    });
    assert_eq!(face.commands, 3);
    let mut verbs = Vec::new();
    let (outcome, _) = face.outline_gid_cached(2, None, &mut verbs);
    assert_eq!(outcome, OutlineOutcome::BudgetExceeded);
    assert!(verbs.is_empty());
    let view = face.view().expect("a view");
    assert!(matches!(face.draw(&view, 2), (Drawn::Box(_), _)));
}

/// A drawing's fuel is cff-font's work and it holds no working memory: a glyph of
/// six bytes that calls a subroutine of four costs a unit a byte, a unit for the call
/// and one for the glyph; a unit short it's over its budget, all its fuel spent.
#[test]
fn a_drawing_costs_its_bytes_its_calls_and_its_glyph() {
    let limits = draw_limits(12);
    assert_eq!((limits.work, limits.working), (12, 0));
    assert_eq!(draw_limits(usize::MAX).work, usize::MAX as u64);
    let program = heavy_cff_program(1);
    let keys = keys(&program);
    let run = |fuel: usize| {
        let made = |_, _| Said::default();
        (keys.charstrings()).run(&program, 2, 1000, fuel, usize::MAX, made)
    };
    assert!(matches!(run(12), PsRun::Ok { spent: 12, .. }));
    assert!(matches!(run(usize::MAX), PsRun::Ok { spent: 12, .. }));
    // Its bytes and its glyph, the call's unit short.
    assert!(matches!(run(11), PsRun::OverBudget { spent: 11 }));
    assert!(matches!(run(0), PsRun::OverBudget { spent: 0 }));
}

/// The Top DICT's numbers: the last `FontMatrix` is kept, normalized, of two; and its
/// first six numbers of seven. One of five has no program read, as PDFium loads none
/// of it. The last `FontBBox` is kept, all 0 where there's none.
#[test]
fn the_top_dict_s_matrix_and_box_are_its_last() {
    let half = ["0.0005", "0", "0", "0.0005", "0", "0"];
    let double = ["0.002", "0", "0", "0.002", "0", "0"];
    let units = |first: &[u8]| read(first).1.charstrings().units();
    assert_eq!(units(&[]), None);
    assert_eq!(units(&matrix(&half)), Some(2000));
    assert_eq!(units(&matrix(&double)), Some(500));
    assert_eq!(units(&[matrix(&half), matrix(&double)].concat()), Some(500));
    assert_eq!(
        units(&[matrix(&double), matrix(&half)].concat()),
        Some(2000)
    );
    let seven = ["0.0005", "0", "0", "0.0005", "0", "0", "0"];
    assert_eq!(units(&matrix(&seven)), Some(2000));
    let glyphs = [vec![14], vec![14], lines(), vec![14]];
    let five = cff_with(&glyphs, &[1, 34, 72], &[], &matrix(&half[..5]), 1);
    assert!(Keys::read(&five, true, true, &mut Budget::default()).is_err());
    // An entry before it whose number has two points.
    let pointed = [vec![30, 0xa, 0xaf, 12, 9], matrix(&double)].concat();
    assert_eq!(units(&pointed), Some(500));
    // A matrix sheared is kept as it's normalized: its units its y scale's.
    let sheared = ["0.001", "0", "0.0005", "0.002", "0", "0"];
    let (_, keys) = read(&matrix(&sheared));
    let top = keys.charstrings().top.expect("a matrix");
    assert_eq!(top.scale, 500);
    assert_eq!(top.matrix.yy, Fixed::ONE);
    assert_eq!(top.matrix.xx, Fixed::from_bits(0x8000));
    // The fixture's own box comes after `first`, so it's the last.
    let first_box = [int(1), int(2), int(3), int(4), vec![5]].concat();
    let (_, keys) = read(&first_box);
    let sides = [0, -200, 600, 750].map(Fixed::from_i32);
    assert_eq!(keys.charstrings().bbox(), sides);
    let none = charstrings(&cid_cff_with(None, None));
    assert_eq!(none.bbox(), [Fixed::ZERO; 4]);
}

/// Where a DICT's last entry of an operator starts: its first operand, whatever the
/// operands' forms; none where it has no such entry or its bytes aren't operands and
/// operators.
#[test]
fn a_dict_s_last_entry_is_found_by_its_tokens() {
    let entry = matrix(&["0.001", "0", "0", "0.001", "0", "0"]);
    let other = [int(7), vec![139, 247, 0, 29, 0, 0, 0, 1], vec![5]].concat();
    assert_eq!(last_entry(&entry, FONT_MATRIX), Some(0));
    assert_eq!(last_entry(&other, FONT_MATRIX), None);
    assert_eq!(last_entry(&[], FONT_MATRIX), None);
    let both = [&other[..], &entry, &other, &entry, &other].concat();
    let last = 2 * other.len() + entry.len();
    assert_eq!(last_entry(&both, FONT_MATRIX), Some(last));
    // An operand that holds the operator's bytes isn't it.
    let within = [vec![29, 12, 7, 12, 7], vec![12, 8]].concat();
    assert_eq!(last_entry(&within, FONT_MATRIX), None);
    // The operator alone: an entry of no operand, where it stands.
    assert_eq!(last_entry(&[139, 5, 12, 7], FONT_MATRIX), Some(2));
    // A reserved byte, and an operand, an escape or a real number cut short.
    let cuts: [&[u8]; 7] = [
        &[31],
        &[255],
        &[28, 0],
        &[29, 0, 0, 0],
        &[12],
        &[30, 0x12],
        &[247],
    ];
    for cut in cuts {
        let bytes = [&entry[..], cut].concat();
        assert_eq!(last_entry(&bytes, FONT_MATRIX), None, "{cut:?}");
    }
}

/// A Font DICT reads where each of its entries does and it has a `Private`; its
/// `FontMatrix` is kept as written, not normalized.
#[test]
fn a_font_dict_reads_whole_or_not_at_all() {
    let private = [int(0), int(0), vec![18]].concat();
    assert_eq!(font_dict(&private), (true, None));
    let double = matrix(&["0.002", "0", "0", "0.002", "0", "0"]);
    let (reads, kept) = font_dict(&[&double[..], &private].concat());
    let kept = kept.expect("a matrix");
    assert!(reads);
    assert_eq!((kept.scale, kept.matrix.yy), (1000, Fixed::from_i32(2)));
    assert_ne!(kept, kept.normalize());
    // No `Private`; and an entry that doesn't read: a number its end cuts short, and
    // an operator of a font of variations, which a CFF has none of.
    assert_eq!(font_dict(&double), (false, Some(kept)));
    assert_eq!(font_dict(&[]), (false, None));
    for unread in [&[28, 0][..], &[139, 23]] {
        let bytes = [&double[..], &private, unread].concat();
        assert_eq!(font_dict(&bytes), (false, None), "{unread:?}");
    }
}

/// A Private DICT's widths are cut down to whole numbers, toward less; a default
/// width that isn't written is none, where a nominal one is 0; and the last of an
/// operator is kept.
#[test]
fn a_private_dict_s_widths_are_whole() {
    let entry = |number: &str, operator: u8| [real(number), vec![operator]].concat();
    assert_eq!(widths(&[]), (None, Fixed::ZERO));
    let real = widths(&[entry("300.75", 20), entry("100.5", 21)].concat());
    assert_eq!(real, (Some(Fixed::from_i32(300)), Fixed::from_i32(100)));
    let negative = widths(&[entry("-300.25", 20), entry("-0.5", 21)].concat());
    assert_eq!(negative, (Some(Fixed::from_i32(-301)), Fixed::from_i32(-1)));
    assert_eq!(widths(&entry("0", 20)), (Some(Fixed::ZERO), Fixed::ZERO));
    let twice = widths(&[entry("1", 21), entry("2", 21)].concat());
    assert_eq!(twice, (None, Fixed::from_i32(2)));
}

/// A CIDFont's glyph is placed by its Font DICT's matrix with the Top DICT's, and
/// its width is its Private DICT's; one whose Font DICT doesn't read is malformed,
/// its box unknown.
#[test]
fn a_cid_font_s_glyph_takes_its_font_dict_s_numbers() {
    let double = ["0.002", "0", "0", "0.002", "0", "0"];
    let program = cid_cff_with(None, Some(double));
    let mut drawn = charstrings(&program);
    assert_eq!(drawn.numbers.len(), 1);
    let numbers = drawn.numbers[0];
    assert!(numbers.reads);
    assert_eq!(numbers.matrix.map(|m| m.scale), Some(1000));
    assert_eq!(numbers.default_width, None);
    assert_eq!(numbers.nominal_width, Fixed::ZERO);
    let mut placed = None;
    let made = |matrix, scale| {
        placed = Some((matrix, scale));
        Said::default()
    };
    let run = drawn.run(&program, 1, 1000, 1 << 14, usize::MAX, made);
    assert!(matches!(
        run,
        PsRun::Ok {
            raw_width: None,
            ..
        }
    ));
    // Normalized, it's the identity, so no matrix; and its units are half the
    // font's, so a point is scaled by two.
    assert_eq!(placed, Some((None, Some(0x20000))));
    drawn.numbers[0].reads = false;
    let made = |_, _| Said::default();
    let run = drawn.run(&program, 1, 1000, 1 << 14, usize::MAX, made);
    assert!(matches!(run, PsRun::Malformed));
}

/// A bare CIDFont of two glyphs and `fonts` Font DICTs, each naming the one Private
/// DICT, of `private` bytes, a `defaultWidthX` of 0 over and over and at last of 300;
/// glyph 1, of the last Font DICT, [`lines`].
fn sharing(fonts: usize, private: usize) -> Vec<u8> {
    let last = [int(300), vec![20]].concat();
    let private_dict = [[139, 20].repeat((private - last.len()) / 2), last].concat();
    assert_eq!(private_dict.len(), private);
    sharing_dict(fonts, &private_dict)
}

/// A bare CIDFont of two glyphs and `fonts` Font DICTs, each naming the one Private
/// DICT, of the bytes `private_dict`; glyph 1, of the last Font DICT, [`lines`].
fn sharing_dict(fonts: usize, private_dict: &[u8]) -> Vec<u8> {
    let private = private_dict.len();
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
    let long = |v: usize| [&[29u8][..], &(v as i32).to_be_bytes()].concat();
    let header = [1u8, 0, 4, 4];
    let names = index(&[b"Fix".to_vec()]);
    let strings = index(&[b"Adobe".to_vec(), b"Identity".to_vec()]);
    let globals = vec![0u8, 0];
    let charset = vec![0u8, 0, 1];
    let select = vec![0u8, 0, (fonts - 1) as u8];
    let glyphs = index(&[vec![14], lines()]);
    let font_dict = |at: usize| [long(private), long(at), vec![18]].concat();
    let top = |charset_at: usize, select_at: usize, glyphs_at: usize, array_at: usize| {
        [
            long(391),
            long(392),
            long(0),
            vec![12, 30],
            long(charset_at),
            vec![15],
            long(select_at),
            vec![12, 37],
            long(glyphs_at),
            vec![17],
            long(array_at),
            vec![12, 36],
        ]
        .concat()
    };
    let top_len = index(&[top(0, 0, 0, 0)]).len();
    let charset_at = header.len() + names.len() + top_len + strings.len() + globals.len();
    let select_at = charset_at + charset.len();
    let glyphs_at = select_at + select.len();
    let private_at = glyphs_at + glyphs.len();
    let array_at = private_at + private;
    [
        &header[..],
        &names,
        &index(&[top(charset_at, select_at, glyphs_at, array_at)]),
        &strings,
        &globals,
        &charset,
        &select,
        &glyphs,
        private_dict,
        &index(&vec![font_dict(private_at); fonts]),
    ]
    .concat()
}

/// A Private DICT that many Font DICTs name is read for its widths once: 256 Font
/// DICTs of one Private DICT of 64 KiB open within the work one Font DICT of it
/// takes and a few units a Font DICT more, each of them given its widths; and a
/// unit of work short, the program is capped.
#[test]
fn a_private_dict_many_font_dicts_name_is_read_once() {
    const PRIVATE: usize = 1 << 16;
    let work = |fonts: usize| {
        let program = sharing(fonts, PRIVATE);
        let mut budget = Budget::default();
        let keys = Keys::read(&program, true, true, &mut budget);
        let keys = keys.expect("the program reads");
        let numbers = &keys.charstrings().numbers;
        assert_eq!(numbers.len(), fonts);
        let width = Some(Fixed::from_i32(300));
        assert!(numbers.iter().all(|n| n.reads && n.default_width == width));
        let made = |_, _| Said::default();
        let run = (keys.charstrings()).run(&program, 1, 1000, 1 << 14, usize::MAX, made);
        assert!(matches!(run, PsRun::Ok { raw_width, .. } if raw_width == width));
        (program, budget.work_used())
    };
    let (_, one) = work(1);
    let (program, many) = work(256);
    // A Private DICT read once a Font DICT would be 255 times 64 KiB more.
    assert!(one >= PRIVATE as u64);
    assert!(many - one < 255 * 64, "{one} {many}");
    let mut just = Bounds::DEFAULT.with_work(many).budget();
    assert!(Keys::read(&program, true, true, &mut just).is_ok());
    let mut short = Bounds::DEFAULT.with_work(many - 1).budget();
    let refused = Keys::read(&program, true, true, &mut short).err();
    assert!(matches!(refused, Some(Refusal::Capped)));
    assert_eq!(short.work_remaining(), 0);
}

/// What the numbers are charged: an entry a Font DICT, with what cff-font's handle
/// holds; and where the work or the memory they take is refused, nothing is held.
#[test]
fn the_numbers_are_charged_an_entry_a_font_dict() {
    let program = sharing(3, 64);
    let open = || {
        let mut read = cff_font::Budget::new(cff_font::Limits::DEFAULT);
        let set = cff_font::FontSet::read(&program, &mut read, &mut ()).unwrap();
        let font = set.font_as(0, cff_font::Reading::Pdfium, &mut read, &mut ());
        (font.unwrap(), read)
    };
    let (font, mut read) = open();
    let (work, held) = (read.work_used(), read.working_used());
    let drawn = Charstrings::of(&font, &mut read).unwrap();
    assert_eq!(drawn.held(), drawn.outlines.held() + 3 * NUMBERS_BYTES);
    assert_eq!(read.working_used(), held + drawn.held());
    let took = read.work_used() - work;
    // The Top DICT three times over, each Font DICT, and the Private DICT once.
    let top = font.top_dict().bytes().len() as u64;
    let font_dicts = 3 * font.font_dict(0).unwrap().bytes().len() as u64;
    assert!(took >= 3 * top + font_dicts + 64);
    // A unit short of the work they take, and a byte short of the memory.
    let (font, mut short) = open();
    let spare = short.work_remaining() - (took - 1);
    short.charge_work(spare).unwrap();
    let refused = Charstrings::of(&font, &mut short);
    assert!(matches!(refused, Err(Error::Exhausted(_))), "{refused:?}");
    assert_eq!(short.working_used(), held);
    let (font, mut short) = open();
    let spare = short.working_remaining() - (drawn.held() - 1);
    short.charge_working(spare).unwrap();
    let refused = Charstrings::of(&font, &mut short);
    assert!(matches!(refused, Err(Error::Exhausted(_))), "{refused:?}");
    assert_eq!(short.working_used(), held + spare);
}

/// What a DICT's reading is charged: its bytes once where it holds a `FontMatrix`'s
/// two bytes at most once, and its bytes for each such pair where it holds more, an
/// operand's bytes that are the pair's among them, so never fewer than read-fonts
/// finds operators.
#[test]
fn a_dict_s_reading_is_charged_its_bytes_for_each_font_matrix_it_could_hold() {
    let entry = matrix(&["0.001", "0", "0", "0.001", "0", "0"]);
    let other = [int(7), vec![139, 247, 0, 29, 0, 0, 0, 1], vec![5]].concat();
    assert_eq!(reading(&[]), 0);
    assert_eq!(reading(&other), other.len() as u64);
    assert_eq!(reading(&entry), entry.len() as u64);
    let both = [&other[..], &entry, &other].concat();
    assert_eq!(reading(&both), both.len() as u64);
    let thrice = [&entry[..], &other, &entry, &entry].concat();
    assert_eq!(reading(&thrice), 3 * thrice.len() as u64);
    // The operator over and over, with no operand.
    let run = [12, FONT_MATRIX].repeat(100);
    assert_eq!(reading(&run), 100 * 200);
    // An operand that holds the operator's bytes, twice, and another operator's
    // escape before a 7.
    let within = [vec![29, 12, 7, 12, 7], vec![12, 8, 7]].concat();
    assert_eq!(reading(&within), 2 * within.len() as u64);
}

/// A DICT of one real number of `number` bytes, then `FontMatrix` `matrices` times
/// over with no operand, then a `defaultWidthX` of 300.
fn matrices_after_a_number(number: usize, matrices: usize) -> Vec<u8> {
    let real = [vec![30], vec![0x11; number - 2], vec![0x1f]].concat();
    let run = [12, FONT_MATRIX].repeat(matrices);
    [real, run, int(300), vec![20]].concat()
}

/// read-fonts reads each `FontMatrix` of a run of them from where the entry before
/// the run ended, so a long number there is read again for each: a DICT of them is
/// charged its bytes for each, before it's read. A Private DICT of a number of 1 KiB
/// and 512 of the operator opens within that work, a unit short of it is capped, and
/// its widths are read as any DICT's; the same DICT of one operator costs its bytes
/// once. One of 128 KiB and 65,536 operators, which would take read-fonts some 2^33
/// steps, is capped within the default bounds before a byte of it is read for its
/// numbers.
#[test]
fn a_dict_of_font_matrices_over_and_over_is_charged_what_reading_it_costs() {
    let open = |private: &[u8], bounds: Bounds| {
        let program = sharing_dict(1, private);
        let mut budget = bounds.budget();
        let keys = Keys::read(&program, true, true, &mut budget);
        (keys, budget.work_used())
    };
    let width = Some(Fixed::from_i32(300));
    let (one, many) = (
        matrices_after_a_number(1 << 10, 1),
        matrices_after_a_number(1 << 10, 512),
    );
    let (keys, once) = open(&one, Bounds::DEFAULT);
    let numbers = keys.expect("the program reads").charstrings().numbers[0];
    assert_eq!(numbers.default_width, width);
    let (keys, work) = open(&many, Bounds::DEFAULT);
    let numbers = keys.expect("the program reads").charstrings().numbers[0];
    assert_eq!(numbers.default_width, width);
    // Each operator past the first is charged the DICT's bytes; the rest of the
    // open is a few units a byte of the program.
    let extra = 511 * many.len() as u64;
    assert!(work >= once + extra, "{once} {work}");
    assert!(
        work < once + extra + 16 * many.len() as u64,
        "{once} {work}"
    );
    assert!(open(&many, Bounds::DEFAULT.with_work(work)).0.is_ok());
    let (refused, spent) = open(&many, Bounds::DEFAULT.with_work(work - 1));
    assert!(matches!(refused, Err(Refusal::Capped)));
    assert_eq!(spent, work - 1);
    // Past the default bounds' work: capped where it's charged, not read.
    let hostile = matrices_after_a_number(1 << 17, 1 << 16);
    assert!(reading(&hostile) > Bounds::DEFAULT.work);
    let (refused, spent) = open(&hostile, Bounds::DEFAULT);
    assert!(matches!(refused, Err(Refusal::Capped)));
    assert_eq!(spent, Bounds::DEFAULT.work);
}

/// The Top DICT's reading is charged the same way, twice over and its bytes once
/// more: one whose first entry is a `FontMatrix` of a number of 1 KiB and five more,
/// then 256 of six numbers each, is charged its bytes for each of them twice, and
/// its last matrix is the one kept.
#[test]
fn a_top_dict_of_font_matrices_is_charged_each_of_them_twice() {
    let first = |matrices: usize| {
        let real = [vec![30], vec![0x11; (1 << 10) - 2], vec![0x1f]].concat();
        let long = [real, [139].repeat(5), vec![12, FONT_MATRIX]].concat();
        let double = matrix(&["0.002", "0", "0", "0.002", "0", "0"]);
        [long, double.repeat(matrices - 1)].concat()
    };
    let open = |first: &[u8]| {
        let glyphs = [vec![14], vec![14], lines(), vec![14]];
        let program = cff_with(&glyphs, &[1, 34, 72], &[], first, 1);
        let mut read = cff_font::Budget::new(cff_font::Limits::DEFAULT);
        let set = cff_font::FontSet::read(&program, &mut read, &mut ()).unwrap();
        let font = set.font_as(0, cff_font::Reading::Pdfium, &mut read, &mut ());
        let font = font.expect("PDFium loads a program of it");
        let work = read.work_used();
        let drawn = Charstrings::of(&font, &mut read).unwrap();
        let top = font.top_dict().bytes().len() as u64;
        (drawn.units(), read.work_used() - work, top)
    };
    let (units, two, top) = open(&first(2));
    assert_eq!(units, Some(500));
    let (units, many, long) = open(&first(256));
    assert_eq!(units, Some(500));
    // Twice the bytes for each matrix, and the bytes once more.
    assert!(two >= 5 * top, "{two} {top}");
    assert!(many >= (2 * 256 + 1) * long, "{many} {long}");
    assert!(many < (2 * 256 + 1) * long + two, "{many} {long} {two}");
}
