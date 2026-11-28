//! The code words of the two codings, transcribed once, by hand, from
//! ITU-T T.4's Tables 2, 3a, 3b and 4 and its clause 4.1.2, and read again
//! against T.6's Tables 1 to 3, which print the same words. Each row is as
//! the Recommendation prints it: the run length and the code word's digits,
//! the first digit the first bit sent. Every table the coders use is built
//! from these by `const fn` (the `tables` module), which also checks them
//! when the crate is compiled.

/// A code word: its bits, right-aligned, the first to be sent the highest,
/// and how many there are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Code {
    pub(crate) bits: u16,
    pub(crate) len: u8,
}

/// The longest code word, in bits: black's make-up codes from 512 to 1728
/// (T.4, Table 3a).
pub(crate) const MAX_LEN: u32 = 13;

/// The code word whose digits are `digits`, as a table prints it. In a
/// constant, anything but `0` and `1`, no digit, or more than
/// [`MAX_LEN`] of them stops the build.
pub(crate) const fn code(digits: &[u8]) -> Code {
    assert!(!digits.is_empty(), "a code word without a digit");
    assert!(
        digits.len() <= MAX_LEN as usize,
        "a code word longer than 13 bits"
    );
    let mut bits = 0u16;
    let mut i = 0;
    while i < digits.len() {
        bits = match digits[i] {
            b'0' => bits << 1,
            b'1' => bits << 1 | 1,
            _ => panic!("a code word's digit that isn't 0 or 1"),
        };
        i += 1;
    }
    Code {
        bits,
        len: digits.len() as u8,
    }
}

/// White's terminating codes, for runs of 0 to 63 (T.4, Table 2; T.6,
/// Table 2).
pub(crate) const WHITE_TERMINATING: &[(u16, &[u8])] = &[
    (0, b"00110101"),
    (1, b"000111"),
    (2, b"0111"),
    (3, b"1000"),
    (4, b"1011"),
    (5, b"1100"),
    (6, b"1110"),
    (7, b"1111"),
    (8, b"10011"),
    (9, b"10100"),
    (10, b"00111"),
    (11, b"01000"),
    (12, b"001000"),
    (13, b"000011"),
    (14, b"110100"),
    (15, b"110101"),
    (16, b"101010"),
    (17, b"101011"),
    (18, b"0100111"),
    (19, b"0001100"),
    (20, b"0001000"),
    (21, b"0010111"),
    (22, b"0000011"),
    (23, b"0000100"),
    (24, b"0101000"),
    (25, b"0101011"),
    (26, b"0010011"),
    (27, b"0100100"),
    (28, b"0011000"),
    (29, b"00000010"),
    (30, b"00000011"),
    (31, b"00011010"),
    (32, b"00011011"),
    (33, b"00010010"),
    (34, b"00010011"),
    (35, b"00010100"),
    (36, b"00010101"),
    (37, b"00010110"),
    (38, b"00010111"),
    (39, b"00101000"),
    (40, b"00101001"),
    (41, b"00101010"),
    (42, b"00101011"),
    (43, b"00101100"),
    (44, b"00101101"),
    (45, b"00000100"),
    (46, b"00000101"),
    (47, b"00001010"),
    (48, b"00001011"),
    (49, b"01010010"),
    (50, b"01010011"),
    (51, b"01010100"),
    (52, b"01010101"),
    (53, b"00100100"),
    (54, b"00100101"),
    (55, b"01011000"),
    (56, b"01011001"),
    (57, b"01011010"),
    (58, b"01011011"),
    (59, b"01001010"),
    (60, b"01001011"),
    (61, b"00110010"),
    (62, b"00110011"),
    (63, b"00110100"),
];

/// Black's terminating codes, for runs of 0 to 63 (T.4, Table 2; T.6,
/// Table 2).
pub(crate) const BLACK_TERMINATING: &[(u16, &[u8])] = &[
    (0, b"0000110111"),
    (1, b"010"),
    (2, b"11"),
    (3, b"10"),
    (4, b"011"),
    (5, b"0011"),
    (6, b"0010"),
    (7, b"00011"),
    (8, b"000101"),
    (9, b"000100"),
    (10, b"0000100"),
    (11, b"0000101"),
    (12, b"0000111"),
    (13, b"00000100"),
    (14, b"00000111"),
    (15, b"000011000"),
    (16, b"0000010111"),
    (17, b"0000011000"),
    (18, b"0000001000"),
    (19, b"00001100111"),
    (20, b"00001101000"),
    (21, b"00001101100"),
    (22, b"00000110111"),
    (23, b"00000101000"),
    (24, b"00000010111"),
    (25, b"00000011000"),
    (26, b"000011001010"),
    (27, b"000011001011"),
    (28, b"000011001100"),
    (29, b"000011001101"),
    (30, b"000001101000"),
    (31, b"000001101001"),
    (32, b"000001101010"),
    (33, b"000001101011"),
    (34, b"000011010010"),
    (35, b"000011010011"),
    (36, b"000011010100"),
    (37, b"000011010101"),
    (38, b"000011010110"),
    (39, b"000011010111"),
    (40, b"000001101100"),
    (41, b"000001101101"),
    (42, b"000011011010"),
    (43, b"000011011011"),
    (44, b"000001010100"),
    (45, b"000001010101"),
    (46, b"000001010110"),
    (47, b"000001010111"),
    (48, b"000001100100"),
    (49, b"000001100101"),
    (50, b"000001010010"),
    (51, b"000001010011"),
    (52, b"000000100100"),
    (53, b"000000110111"),
    (54, b"000000111000"),
    (55, b"000000100111"),
    (56, b"000000101000"),
    (57, b"000001011000"),
    (58, b"000001011001"),
    (59, b"000000101011"),
    (60, b"000000101100"),
    (61, b"000001011010"),
    (62, b"000001100110"),
    (63, b"000001100111"),
];

/// White's make-up codes, for runs of 64 to 1728 by 64 (T.4, Table 3a;
/// T.6, Table 3).
pub(crate) const WHITE_MAKE_UP: &[(u16, &[u8])] = &[
    (64, b"11011"),
    (128, b"10010"),
    (192, b"010111"),
    (256, b"0110111"),
    (320, b"00110110"),
    (384, b"00110111"),
    (448, b"01100100"),
    (512, b"01100101"),
    (576, b"01101000"),
    (640, b"01100111"),
    (704, b"011001100"),
    (768, b"011001101"),
    (832, b"011010010"),
    (896, b"011010011"),
    (960, b"011010100"),
    (1024, b"011010101"),
    (1088, b"011010110"),
    (1152, b"011010111"),
    (1216, b"011011000"),
    (1280, b"011011001"),
    (1344, b"011011010"),
    (1408, b"011011011"),
    (1472, b"010011000"),
    (1536, b"010011001"),
    (1600, b"010011010"),
    (1664, b"011000"),
    (1728, b"010011011"),
];

/// Black's make-up codes, for runs of 64 to 1728 by 64 (T.4, Table 3a;
/// T.6, Table 3).
pub(crate) const BLACK_MAKE_UP: &[(u16, &[u8])] = &[
    (64, b"0000001111"),
    (128, b"000011001000"),
    (192, b"000011001001"),
    (256, b"000001011011"),
    (320, b"000000110011"),
    (384, b"000000110100"),
    (448, b"000000110101"),
    (512, b"0000001101100"),
    (576, b"0000001101101"),
    (640, b"0000001001010"),
    (704, b"0000001001011"),
    (768, b"0000001001100"),
    (832, b"0000001001101"),
    (896, b"0000001110010"),
    (960, b"0000001110011"),
    (1024, b"0000001110100"),
    (1088, b"0000001110101"),
    (1152, b"0000001110110"),
    (1216, b"0000001110111"),
    (1280, b"0000001010010"),
    (1344, b"0000001010011"),
    (1408, b"0000001010100"),
    (1472, b"0000001010101"),
    (1536, b"0000001011010"),
    (1600, b"0000001011011"),
    (1664, b"0000001100100"),
    (1728, b"0000001100101"),
];

/// The make-up codes both colours share, for runs of 1792 to 2560 by 64
/// (T.4, Table 3b; T.6, Table 3). A run of 2560 or more is coded as the
/// code for 2560 as many times as it holds 2560, then the rest (T.4, the
/// note to Table 3b).
pub(crate) const SHARED_MAKE_UP: &[(u16, &[u8])] = &[
    (1792, b"00000001000"),
    (1856, b"00000001100"),
    (1920, b"00000001101"),
    (1984, b"000000010010"),
    (2048, b"000000010011"),
    (2112, b"000000010100"),
    (2176, b"000000010101"),
    (2240, b"000000010110"),
    (2304, b"000000010111"),
    (2368, b"000000011100"),
    (2432, b"000000011101"),
    (2496, b"000000011110"),
    (2560, b"000000011111"),
];

/// How a two-dimensional row codes its next change, `a1`, against the row
/// above (T.4, 4.2.1.3.2; T.6, 2.2.3).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    /// Pass, `P`: the row has no change before the one under `b2`, the
    /// second change ahead in the row above, and coding goes on from under
    /// `b2`.
    Pass,
    /// Horizontal, `H`: the next two runs follow, each as its run code.
    Horizontal,
    /// Vertical: `a1` is this many pixels right of `b1`, from 3 left (-3)
    /// to 3 right. Table 4's `V(0)` is 0, `VR(n)` is `n` and `VL(n)` is
    /// `-n`.
    Vertical(i8),
}

/// The mode codes (T.4, Table 4; T.6, Table 1), in the table's order. The
/// horizontal mode's code is followed by two run codes (Table 4, Note 1).
pub(crate) const MODES: &[(Mode, &[u8])] = &[
    (Mode::Pass, b"0001"),
    (Mode::Horizontal, b"001"),
    (Mode::Vertical(0), b"1"),
    (Mode::Vertical(1), b"011"),
    (Mode::Vertical(2), b"000011"),
    (Mode::Vertical(3), b"0000011"),
    (Mode::Vertical(-1), b"010"),
    (Mode::Vertical(-2), b"000010"),
    (Mode::Vertical(-3), b"0000010"),
];

/// What begins an extension in a two-dimensional row, where a mode code
/// would be; three bits after it say which (T.4, Table 4; T.6, Table 1).
pub(crate) const EXTENSION_2D: &[u8] = b"0000001";

/// What begins an extension in a one-dimensional row, where a run code
/// would be; three bits after it say which (T.4, Table 4).
pub(crate) const EXTENSION_1D: &[u8] = b"000000001";

/// The end-of-line code (T.4, 4.1.2; also in Table 3a, for both colours).
pub(crate) const END_OF_LINE: &[u8] = b"000000000001";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_word_keeps_its_leading_zeros() {
        assert_eq!(code(b"0001"), Code { bits: 1, len: 4 });
        assert_eq!(code(b"1"), Code { bits: 1, len: 1 });
        assert_eq!(code(b"0000000"), Code { bits: 0, len: 7 });
        let longest = code(b"1111111111111");
        assert_eq!((longest.bits, longest.len), (0x1fff, 13));
    }

    #[test]
    #[should_panic(expected = "a code word without a digit")]
    fn a_code_word_has_a_digit() {
        let _ = code(b"");
    }

    #[test]
    #[should_panic(expected = "a code word's digit that isn't 0 or 1")]
    fn a_code_words_digits_are_0_and_1() {
        let _ = code(b"0120");
    }

    #[test]
    #[should_panic(expected = "a code word longer than 13 bits")]
    fn a_code_word_is_at_most_13_bits() {
        let _ = code(b"00000000000001");
    }
}
