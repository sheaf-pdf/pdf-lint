//! A walk over a BER encoding (X.690) before anything parses it, so that what
//! does recurses no deeper, and reads again no oftener, than a real signature
//! has it.

/// How deep a value's indefinite lengths may nest: a parser measures one by
/// reading what it holds, each inside it among that, and once more as it reads
/// each. A real signature nests a few. A number of ours, by the stack and the
/// time (`pdf_objects::limits`, kind 4).
const INDEFINITE: usize = 32;

/// How many constructed values may be open at once.
const OPEN: usize = 4 * INDEFINITE;

/// Whether the first value in `ber` is whole, each value within what holds it,
/// and nests no deeper than [`INDEFINITE`] and [`OPEN`]: read with a stack of
/// its own, each byte once at the most. What follows the value isn't looked
/// at, as a signature's `/Contents` has zeros after it.
pub(crate) fn is_shallow(ber: &[u8]) -> bool {
    // Where each open value ends: none for an indefinite length, which an
    // end-of-contents ends; and beside it the nearest end that's known, which
    // nothing inside runs past.
    let mut open: Vec<(Option<usize>, usize)> = Vec::new();
    let mut indefinite = 0;
    let mut at = 0;
    loop {
        let within = open.last().map_or(ber.len(), |&(_, within)| within);
        match open.last() {
            None if at > 0 => return true,
            Some(&(Some(end), _)) if at == end => {
                open.pop();
                continue;
            }
            Some((None, _)) if ber[at..within].starts_with(&[0, 0]) => {
                at += 2;
                indefinite -= 1;
                open.pop();
                continue;
            }
            _ => {}
        }
        let Some(header) = Header::read(&ber[at..within]) else {
            return false;
        };
        at += header.len;
        match (header.constructed, header.length) {
            (_, Some(length)) if length > within - at => return false,
            (true, Some(length)) => open.push((Some(at + length), at + length)),
            (false, Some(length)) => at += length,
            (true, None) if indefinite < INDEFINITE => {
                indefinite += 1;
                open.push((None, within));
            }
            (_, None) => return false,
        }
        if open.len() > OPEN {
            return false;
        }
    }
}

/// A value's tag and length (X.690, 8.1.2 and 8.1.3).
pub(crate) struct Header {
    pub(crate) constructed: bool,
    /// How many bytes the value has; none for an indefinite length.
    pub(crate) length: Option<usize>,
    /// How many bytes the header itself has.
    pub(crate) len: usize,
}

impl Header {
    /// The header `ber` starts with; none where it's cut off, or has a tag or
    /// a length of more than four bytes.
    pub(crate) fn read(ber: &[u8]) -> Option<Self> {
        let &first = ber.first()?;
        let mut len = 1;
        if first & 0x1F == 0x1F {
            // A high tag number: seven bits a byte, the last without its top
            // one.
            len += 1 + ber[1..].iter().take(4).position(|b| b & 0x80 == 0)?;
        }
        let &short = ber.get(len)?;
        len += 1;
        let length = match short {
            0x00..0x80 => Some(usize::from(short)),
            0x80 => None,
            0x81..=0x84 => {
                let bytes = ber.get(len..len + usize::from(short - 0x80))?;
                len += bytes.len();
                let length = bytes.iter().fold(0, |n: u32, &b| n << 8 | u32::from(b));
                Some(usize::try_from(length).ok()?)
            }
            _ => return None,
        };
        Some(Self {
            constructed: first & 0x20 != 0,
            length,
            len,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `depth` values of indefinite length, each in the one before.
    fn nested(depth: usize) -> Vec<u8> {
        [[0x30, 0x80].repeat(depth), vec![0; 2 * depth]].concat()
    }

    /// As deep as is let, and one deeper; and as many as would exhaust a
    /// parser's stack.
    #[test]
    fn nesting_is_bounded() {
        assert!(is_shallow(&nested(INDEFINITE)));
        assert!(!is_shallow(&nested(INDEFINITE + 1)));
        assert!(!is_shallow(&nested(200_000)));
        let definite =
            |depth| (0..depth).fold(vec![], |inner, _| pdf_fixtures::signed::der(0x30, &inner));
        assert!(is_shallow(&definite(OPEN)));
        assert!(!is_shallow(&definite(OPEN + 1)));
    }

    /// The first value alone is walked, and it's to be whole: cut anywhere it
    /// isn't, nor where a value in it runs past what holds it.
    #[test]
    fn a_value_is_whole() {
        let inner = [0x04, 0x02, 1, 2, 0x24, 0x80, 0x04, 0x01, 3, 0, 0];
        let whole = [&[0x30, 0x80, 0x31, inner.len() as u8], &inner[..], &[0, 0]].concat();
        let padded = [&whole[..], &[0; 9]].concat();
        assert!(is_shallow(&whole) && is_shallow(&padded));
        for cut in 0..whole.len() {
            assert!(!is_shallow(&whole[..cut]), "{cut}");
        }
        for past in [
            // Longer than the value it's in, though not than the bytes.
            &[0x30, 0x03, 0x04, 0x02, 1, 2, 3][..],
            &[0x30, 0x03, 0x04, 0x80, 0, 0],
            // An end-of-contents that begins in one value and ends past it.
            &[0x31, 0x03, 0x30, 0x80, 0, 0, 0],
            // An indefinite length of a primitive value.
            &[0x04, 0x80, 0, 0],
            // A length of five bytes, and a tag of six.
            &[0x04, 0x85, 0, 0, 0, 0, 1, 9],
            &[0x1F, 0x81, 0x81, 0x81, 0x81, 0x01, 0],
        ] {
            assert!(!is_shallow(past), "{past:?}");
        }
        assert!(is_shallow(&[0x1F, 0x81, 0x81, 0x81, 0x01, 0]));
        assert!(is_shallow(&[0x04, 0x84, 0, 0, 0, 1, 9]));
        assert!(!is_shallow(&[]));
    }
}
