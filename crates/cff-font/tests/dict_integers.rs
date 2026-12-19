//! A DICT integer of each of Technical Note #5176's Table 3 forms, read back
//! through the public API alone: written as a Top DICT's `UniqueID` in a
//! font set, it reads back through [`FontSet::read`], [`FontSet::font`] and
//! [`Dict::integer`](cff_font::dict::Dict::integer) as Table 3's formula
//! gives it, and the reader ends where the operand does, the entries after
//! it read as written, with no fault. Every value of the one-, two- and
//! three-byte forms, and the five-byte form's ends and a spread between.
//! The crate's own tests hold the tokenizer to every byte pattern of every
//! form, each written by the DICT writer and read back
//! (`write::tests::every_dict_integer_reads_back_in_each_form`).

use cff_font::dict::{Number, Operator};
use cff_font::{Budget, Fault, FontSet, Limits, Place};

/// Where [`font_with`] lays out its structures for an operand of `operand`
/// bytes: the Top DICT, at 18, the operand, its operator and 13 bytes more;
/// the String and Global Subr INDEXes, 4 bytes, after it; then the charset,
/// 5 bytes, the CharStrings INDEX, 10, and the Private DICT, 3. Gives the
/// Top DICT's length and the three offsets.
fn layout(operand: usize) -> (u8, [u16; 3]) {
    let dict = operand + 14;
    let charset = 18 + dict + 4;
    let at = |offset: usize| u16::try_from(offset).unwrap();
    let dict = u8::try_from(dict).unwrap();
    (dict, [at(charset), at(charset + 5), at(charset + 15)])
}

/// The README's font `Tiny` (its glyphs `.notdef`, `A` and `B`, each an
/// `endchar`, and its Private DICT's `defaultWidthX` 500), whose Top DICT
/// begins with a `UniqueID` (13) of `operand`'s bytes, one of Table 3's
/// forms; its other entries, the charset, the CharStrings INDEX and the
/// Private DICT, are offsets in the three-byte form laid out for the
/// operand's length ([`layout`]).
fn font_with(operand: &[u8]) -> Vec<u8> {
    let (dict, [charset, charstrings, private]) = layout(operand.len());
    let [charset, charstrings, private] = [charset, charstrings, private].map(u16::to_be_bytes);
    [
        // The header: version 1.0, of 4 bytes, offsets of 1 byte.
        &[1, 0, 4, 1][..],
        // The Name INDEX: one name.
        &[0, 1, 1, 1, 5, b'T', b'i', b'n', b'y'],
        // The Top DICT INDEX: one DICT.
        &[0, 1, 1, 1, 1 + dict],
        // The Top DICT: the UniqueID, then the charset, the CharStrings
        // INDEX and the Private DICT, of 3 bytes (`142`), each at its offset.
        operand,
        &[13],
        &[28, charset[0], charset[1], 15],
        &[28, charstrings[0], charstrings[1], 17],
        &[142, 28, private[0], private[1], 18],
        // The String INDEX and the Global Subr INDEX, empty.
        &[0, 0, 0, 0],
        // The charset, format 0: glyphs 1 and 2 are SIDs 34 and 35.
        &[0, 0, 34, 0, 35],
        // The CharStrings INDEX: each glyph an `endchar`.
        &[0, 3, 1, 1, 2, 3, 4, 14, 14, 14],
        // The Private DICT: defaultWidthX, 500.
        &[248, 136, 20],
    ]
    .concat()
}

/// The integer Table 3 gives `operand`'s bytes, by its formula for the form
/// its first byte `b0` begins: `b0 - 139` for 32 to 246; `(b0 - 247) * 256 +
/// b1 + 108` for 247 to 250; `-(b0 - 251) * 256 - b1 - 108` for 251 to 254;
/// `b1 << 8 | b2`, of 16 bits, for 28; and `b1 << 24 | b2 << 16 | b3 << 8 |
/// b4`, of 32 bits, for 29.
fn table_3(operand: &[u8]) -> i32 {
    match *operand {
        [b0 @ 32..=246] => i32::from(b0) - 139,
        [b0 @ 247..=250, b1] => (i32::from(b0) - 247) * 256 + i32::from(b1) + 108,
        [b0 @ 251..=254, b1] => -(i32::from(b0) - 251) * 256 - i32::from(b1) - 108,
        [28, b1, b2] => i32::from((u16::from(b1) << 8 | u16::from(b2)) as i16),
        [29, b1, b2, b3, b4] => {
            (u32::from(b1) << 24 | u32::from(b2) << 16 | u32::from(b3) << 8 | u32::from(b4)) as i32
        }
        _ => panic!("{operand:?} is no form of Table 3"),
    }
}

/// The font set [`font_with`] builds of `operand`, read under the default
/// limits, and its font: the read finds no fault; its Top DICT's
/// `UniqueID` is Table 3's integer of the operand; and the entries after it
/// read as written, so the reader ended where the operand does.
fn reads_back(operand: &[u8]) {
    let value = table_3(operand);
    let data = font_with(operand);
    let (_, [charset, charstrings, private]) = layout(operand.len());
    let mut budget = Budget::new(Limits::DEFAULT);
    let mut fault: Option<(Place, Fault)> = None;
    let set = FontSet::read(&data, &mut budget, &mut fault).unwrap();
    let font = set.font(0, &mut budget, &mut fault).unwrap();
    assert_eq!(fault, None, "{operand:?}");
    let top = font.top_dict();
    assert_eq!(
        top.get(Operator::UniqueId),
        Some(&[Number::Integer(value)][..])
    );
    assert_eq!(top.integer(Operator::UniqueId), Some(value), "{operand:?}");
    let offset = |at: u16| Number::Integer(i32::from(at));
    assert_eq!(top.get(Operator::Charset), Some(&[offset(charset)][..]));
    assert_eq!(
        top.get(Operator::CharStrings),
        Some(&[offset(charstrings)][..])
    );
    let private = [Number::Integer(3), offset(private)];
    assert_eq!(top.get(Operator::Private), Some(&private[..]));
    assert_eq!(font.glyph_count(), 3);
    font.release(&mut budget);
    assert_eq!(budget.working_used(), 0);
}

/// Every value of the one-, two- and three-byte forms reads back, and the
/// five-byte form's at its ends and at a spread of 65,551 values between.
#[test]
fn every_short_dict_integer_and_a_spread_of_long_ones_read_back() {
    for b0 in 32..=246 {
        reads_back(&[b0]);
    }
    for b0 in 247..=254 {
        for b1 in 0..=255 {
            reads_back(&[b0, b1]);
        }
    }
    for value in i16::MIN..=i16::MAX {
        let [b1, b2] = value.to_be_bytes();
        reads_back(&[28, b1, b2]);
    }
    let mut value = i32::MIN;
    loop {
        let [b1, b2, b3, b4] = value.to_be_bytes();
        reads_back(&[29, b1, b2, b3, b4]);
        match value.checked_add(65_521) {
            Some(next) => value = next,
            None => break,
        }
    }
    reads_back(&[29, 0x7f, 0xff, 0xff, 0xff]);
}

/// Table 4's examples, typed from the note, by [`table_3`].
#[test]
fn table_3_gives_table_4s_examples() {
    let examples: [(&[u8], i32); 9] = [
        (&[0x8b], 0),
        (&[0xef], 100),
        (&[0x27], -100),
        (&[0xfa, 0x7c], 1000),
        (&[0xfe, 0x7c], -1000),
        (&[0x1c, 0x27, 0x10], 10_000),
        (&[0x1c, 0xd8, 0xf0], -10_000),
        (&[0x1d, 0x00, 0x01, 0x86, 0xa0], 100_000),
        (&[0x1d, 0xff, 0xfe, 0x79, 0x60], -100_000),
    ];
    for (operand, value) in examples {
        assert_eq!(table_3(operand), value);
    }
}
