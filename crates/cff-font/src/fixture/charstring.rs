//! Type 2 charstrings written for the tests and the seeds (Technical Note
//! #5177): a number in each of §3.2's forms or in the one the note's
//! encoders pick, an operator's bytes, and programs of them, each token's
//! place given back; and fonts of programs, name-keyed or CID-keyed, with
//! local and global subroutines, laid down by the font builder.

use alloc::vec;
use alloc::vec::Vec;

use super::{Cid, Font, FontDict, Set, charset_0, entry, fd_select_0, real};
use crate::charstring::Operator;
use crate::dict;

/// One of §3.2's forms of a number.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    /// One byte, 32 to 246: -107 to 107.
    Byte,
    /// Two bytes, 247 to 254 first: ±108 to ±1131.
    Two,
    /// Three, 28 first: a 16-bit integer.
    Short,
    /// Five, 255 first: 16.16 fixed point.
    #[cfg(test)]
    Fixed,
}

/// A token of a program to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum T {
    /// An integer, in the shortest form that holds it ([`shortest`]).
    N(i32),
    /// An integer in the form given.
    #[cfg(test)]
    In(i32, Form),
    /// A number of the 255 form, its 16.16 bits.
    Bits(i32),
    /// An operator.
    Op(Operator),
    /// Bytes as they are: a mask, or a reserved code.
    Raw(Vec<u8>),
}

/// A program written as the note writes one, its words between spaces: a
/// number (one with a point a 16.16 number of the 255 form, each other an
/// integer in its shortest form), an operator by its name, and `#` before
/// bytes in hex as they are, a mask's or a reserved code.
///
/// # Panics
///
/// Where a word is none of them: a fixture is written in them.
pub(crate) fn tokens(text: &str) -> Vec<T> {
    let token = |word: &str| {
        if let Some(digits) = word.strip_prefix('#') {
            let byte = |i| u8::from_str_radix(&digits[i..i + 2], 16).expect("hex digits");
            T::Raw((0..digits.len()).step_by(2).map(byte).collect())
        } else if let Ok(n) = word.parse::<i32>() {
            T::N(n)
        } else if let Ok(n) = word.parse::<f64>() {
            T::Bits((n * 65_536.0) as i32)
        } else {
            let coded = |code| [Operator::from_byte(code), Operator::from_escaped(code)];
            let mut operators = (0..=u8::MAX).flat_map(coded).flatten();
            let named = operators.find(|operator| operator.name() == word);
            T::Op(named.unwrap_or_else(|| panic!("no operator {word}")))
        }
    };
    text.split_whitespace().map(token).collect()
}

/// `value` in `form`.
///
/// # Panics
///
/// Where `form` doesn't hold `value`: a test asks for a form that can.
pub(crate) fn number(value: i32, form: Form) -> Vec<u8> {
    match form {
        Form::Byte => {
            assert!((-107..=107).contains(&value), "{value} isn't one byte");
            vec![(value + 139) as u8]
        }
        Form::Two => {
            let magnitude = value.unsigned_abs();
            assert!((108..=1131).contains(&magnitude), "{value} isn't two bytes");
            let n = magnitude - 108;
            let first = if value > 0 { 247 } else { 251 } + (n >> 8) as u8;
            vec![first, n as u8]
        }
        Form::Short => {
            let n = i16::try_from(value).expect("a 16-bit integer");
            let [high, low] = n.to_be_bytes();
            vec![28, high, low]
        }
        #[cfg(test)]
        Form::Fixed => {
            let n = i16::try_from(value).expect("a 16-bit integer part");
            fixed(i32::from(n) << 16)
        }
    }
}

/// The 255 form of the 16.16 `bits`.
pub(crate) fn fixed(bits: i32) -> Vec<u8> {
    let mut out = vec![255];
    out.extend(bits.to_be_bytes());
    out
}

/// `value` in the shortest form that holds it, as the note's encoders write
/// a number: one byte, two, or three; past a 16-bit integer, the 255 form of
/// its low 16 bits as the integer part.
pub(crate) fn shortest(value: i32) -> Vec<u8> {
    match value.unsigned_abs() {
        0..=107 => number(value, Form::Byte),
        108..=1131 => number(value, Form::Two),
        _ => match i16::try_from(value) {
            Ok(_) => number(value, Form::Short),
            Err(_) => fixed(value << 16),
        },
    }
}

/// `operator`'s bytes: its code, after the escape for an escaped one.
pub(crate) fn op(operator: Operator) -> Vec<u8> {
    match operator.is_escaped() {
        true => vec![12, operator.code()],
        false => vec![operator.code()],
    }
}

/// The bytes of `token`.
fn bytes(token: &T) -> Vec<u8> {
    match token {
        T::N(value) => shortest(*value),
        #[cfg(test)]
        T::In(value, form) => number(*value, *form),
        T::Bits(bits) => fixed(*bits),
        T::Op(operator) => op(*operator),
        T::Raw(bytes) => bytes.clone(),
    }
}

/// The program of `tokens`.
pub(crate) fn program(tokens: &[T]) -> Vec<u8> {
    tokens.iter().flat_map(bytes).collect()
}

/// Where each of `tokens` begins in their program, and one more: where it
/// ends.
#[cfg(test)]
pub(crate) fn places(tokens: &[T]) -> Vec<usize> {
    let mut at = 0;
    let mut out = vec![0];
    for token in tokens {
        at += bytes(token).len();
        out.push(at);
    }
    out
}

/// A name-keyed font, the default's shape, of the charstrings `glyphs`, the
/// local subroutines `local` and the global subroutines `global`; its
/// Private DICT the default's, `defaultWidthX` 300, with `nominalWidthX`
/// 120.
pub(crate) fn font(glyphs: Vec<Vec<u8>>, local: Vec<Vec<u8>>, global: Vec<Vec<u8>>) -> Font {
    let default = Font::default();
    let nominal = entry(&[120], dict::Operator::NominalWidthX);
    Font {
        charstrings: glyphs,
        subrs: local,
        set: Set {
            global_subrs: global,
            ..default.set.clone()
        },
        private: [default.private.clone(), vec![nominal]].concat(),
        ..default
    }
}

/// A CIDFont of the charstrings `glyphs`, CIDs 0 to their count less one,
/// and two Font DICTs, each with the local subroutines `local`, glyph `i`
/// taking Font DICT `i % 2`; and the global subroutines `global`. The first
/// Font DICT's Private DICT gives `defaultWidthX` 500, and the second's
/// `defaultWidthX` 250.5 and `nominalWidthX` -20.25, reals.
pub(crate) fn cid_font(glyphs: Vec<Vec<u8>>, local: Vec<Vec<u8>>, global: Vec<Vec<u8>>) -> Font {
    let count = u16::try_from(glyphs.len()).expect("a font of 65,535 glyphs at the most");
    let cids: Vec<u16> = (1..count).collect();
    let fds: Vec<u8> = (0..count).map(|gid| (gid % 2) as u8).collect();
    let widths = [
        vec![entry(&[500], dict::Operator::DefaultWidthX)],
        vec![
            [real("250.5"), super::op(dict::Operator::DefaultWidthX)].concat(),
            [real("-20.25"), super::op(dict::Operator::NominalWidthX)].concat(),
        ],
    ];
    let font_dict = |name: i32| FontDict {
        entries: vec![entry(&[name], dict::Operator::FontName)],
        ..FontDict::of(widths[usize::from(name == 394)].clone(), local.clone())
    };
    let cid = Font::cid();
    Font {
        set: Set {
            global_subrs: global,
            ..cid.set.clone()
        },
        top: vec![
            entry(&[391, 392, 0], dict::Operator::Ros),
            entry(&[i32::from(count)], dict::Operator::CidCount),
        ],
        charstrings: glyphs,
        charset: Some(charset_0(&cids)),
        cid: Some(Cid {
            fd_array_entry: true,
            font_dicts: vec![font_dict(393), font_dict(394)],
            fd_select: Some(fd_select_0(&fds)),
        }),
        ..cid
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use T::{Bits, In, N, Op, Raw};

    /// §3.2's forms at their ends, and the note's encoders' choice.
    #[test]
    fn numbers_are_written_in_each_form() {
        assert_eq!(number(-107, Form::Byte), [32]);
        assert_eq!(number(107, Form::Byte), [246]);
        assert_eq!(number(108, Form::Two), [247, 0]);
        assert_eq!(number(1131, Form::Two), [250, 255]);
        assert_eq!(number(-108, Form::Two), [251, 0]);
        assert_eq!(number(-1131, Form::Two), [254, 255]);
        assert_eq!(number(-32_768, Form::Short), [28, 0x80, 0]);
        assert_eq!(number(5, Form::Fixed), [255, 0, 5, 0, 0]);
        assert_eq!(shortest(0), [139]);
        assert_eq!(shortest(500), number(500, Form::Two));
        assert_eq!(shortest(2000), number(2000, Form::Short));
        assert_eq!(shortest(40_000), fixed(40_000 << 16));
    }

    #[test]
    fn a_programs_tokens_are_placed() {
        let tokens = [
            N(1),
            In(1, Form::Short),
            Bits(0x8000),
            Op(Operator::Add),
            Raw(vec![0xF0]),
            Op(Operator::Endchar),
        ];
        assert_eq!(
            program(&tokens),
            [140, 28, 0, 1, 255, 0, 0, 0x80, 0, 12, 10, 0xF0, 14]
        );
        assert_eq!(places(&tokens), [0, 1, 4, 9, 11, 12, 13]);
    }

    /// A CIDFont of five glyphs takes its Font DICTs in turn, each with the
    /// local subrs.
    #[test]
    fn a_cid_fonts_glyphs_take_its_font_dicts_in_turn() {
        use crate::{Budget, FontSet};
        let built = cid_font(vec![vec![14]; 5], vec![vec![11]], vec![vec![11]]).build();
        let mut faults: Vec<_> = Vec::new();
        let mut budget = Budget::default();
        let set = FontSet::read(&built.data, &mut budget, &mut faults).unwrap();
        let font = set.font(0, &mut budget, &mut faults).unwrap();
        assert_eq!(faults, []);
        assert_eq!(font.glyph_count(), 5);
        let fds: Vec<_> = (0..5).map(|gid| font.fd_index(gid).unwrap()).collect();
        assert_eq!(fds, [0, 1, 0, 1, 0]);
        for fd in 0..2 {
            let local = font.private(fd).unwrap().local_subrs().unwrap();
            assert_eq!(local.index().len(), 1);
        }
        assert_eq!(font.global_subrs().index().len(), 1);
    }
}
