//! What the crate's messages say: a number's error is one line for a
//! person, and quotes none of what was read. Each `Debug` says where the
//! bytes are, not the bytes (`token`'s, `tokenizer`'s and `decode`'s
//! tests).

extern crate std;

use std::string::ToString;

use crate::decode::{self, NumberError};

/// Each error a number gives is one line of the crate's own words, whatever
/// the bytes read: ESC and a terminal's sequence, CR, LF, `"`, `\`, a
/// right-to-left override, digits past `i64`, and a real an `f64` reads as
/// zero.
#[test]
fn each_message_is_one_line_its_quotes_escaped_and_cut() {
    let word: &[u8] = b"\x1b[2J\r\n\"\\\xE2\x80\xAE1";
    let too_large = [b'9'; 40];
    let mut too_small = std::vec![b'0', b'.'];
    too_small.extend_from_slice(&[b'0'; 400]);
    too_small.push(b'1');
    let read = [
        decode::integer(word),
        decode::integer(&too_large),
        decode::number(&too_small).map(|_| 0),
    ];
    let errors: std::vec::Vec<NumberError> = read.into_iter().filter_map(Result::err).collect();
    assert_eq!(
        errors,
        [
            NumberError::NotANumber,
            NumberError::Overflow,
            NumberError::Underflow
        ]
    );
    for error in errors {
        let words = error.to_string();
        assert!(
            !words.is_empty() && !words.contains(char::is_control),
            "{words:?}"
        );
        assert!(
            words.chars().all(|c| c == ' ' || c.is_ascii_lowercase()),
            "{words}"
        );
    }
}
