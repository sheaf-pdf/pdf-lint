//! The names an SFNT's `post` gives its glyphs, all of them read in one pass.

use skrifa::raw::tables::post::{DEFAULT_GLYPH_NAMES, Post};
use skrifa::raw::types::Version16Dot16;

/// The glyphs of the first `glyphs` that `post` names, each with its name, in order: what
/// read-fonts' `Post::glyph_name` gives of each, which is none for a glyph past the
/// table's, and for a string that's cut short or isn't ASCII.
///
/// `glyph_name` finds a string by going through those before it, and `glyph_names`
/// from the nearest of 16 places it keeps, so either costs the table's length squared
/// where the glyphs name its strings out of order. Here where each string starts is
/// found first, once, and each glyph's is then looked up, so the whole costs the
/// table's length and its names'.
pub(super) fn of(post: &Post<'_>, glyphs: u32) -> Vec<(u32, Vec<u8>)> {
    // `glyph_name` takes a glyph's number in 16 bits, and the last of them names none.
    let glyphs = glyphs.min(u32::from(u16::MAX));
    let standard = |index: usize| DEFAULT_GLYPH_NAMES.get(index).map(|name| name.as_bytes());
    match post.version() {
        Version16Dot16::VERSION_1_0 => (0..glyphs)
            .map_while(|gid| Some((gid, standard(gid as usize)?.to_vec())))
            .collect(),
        Version16Dot16::VERSION_2_0 => {
            let indexes = post.glyph_name_index().unwrap_or_default();
            let strings = Strings::of(post);
            let name = |index: usize| match index.checked_sub(DEFAULT_GLYPH_NAMES.len()) {
                None => standard(index),
                Some(index) => strings.get(index),
            };
            (0..glyphs)
                .zip(indexes)
                .filter_map(|(gid, index)| Some((gid, name(index.get().into())?.to_vec())))
                .collect()
        }
        _ => Vec::new(),
    }
}

/// A version 2 `post`'s strings: each a byte, its length, and as many after it.
struct Strings<'a> {
    data: &'a [u8],
    /// Where each starts, at its length.
    starts: Vec<usize>,
}

impl<'a> Strings<'a> {
    fn of(post: &Post<'a>) -> Strings<'a> {
        let data = post.offset_data().as_bytes();
        let data = data.get(post.string_data_byte_range()).unwrap_or_default();
        let (mut starts, mut at) = (Vec::new(), 0);
        // A glyph's index is 16 bits, so none names a string past these.
        while let Some(&len) = data.get(at)
            && starts.len() <= usize::from(u16::MAX)
        {
            starts.push(at);
            at += 1 + usize::from(len);
        }
        Strings { data, starts }
    }

    fn get(&self, index: usize) -> Option<&'a [u8]> {
        let (len, rest) = self.data.get(*self.starts.get(index)?..)?.split_first()?;
        rest.get(..usize::from(*len)).filter(|name| name.is_ascii())
    }
}

#[cfg(test)]
mod tests {
    use skrifa::raw::types::GlyphId16;
    use skrifa::raw::{FontData, FontRead};

    use super::*;

    /// A `post` of `version` whose glyphs are named by `indexes`, over `strings`.
    fn post(version: u32, indexes: &[u16], strings: &[u8]) -> Vec<u8> {
        let mut table = version.to_be_bytes().to_vec();
        table.extend([0; 28]);
        table.extend((indexes.len() as u16).to_be_bytes());
        table.extend(indexes.iter().flat_map(|index| index.to_be_bytes()));
        table.extend(strings);
        table
    }

    fn strings<'a>(names: impl IntoIterator<Item = &'a [u8]>) -> Vec<u8> {
        let each = |name: &'a [u8]| [&[name.len() as u8][..], name].concat();
        names.into_iter().flat_map(each).collect()
    }

    /// Each table's names are those read-fonts gives, asked a glyph at a time.
    #[test]
    fn names_are_read_fonts_own() {
        let four = strings([&b"one"[..], b"", b"caf\xe9", b"four"]);
        let every: Vec<u16> = (0..270).collect();
        let backwards: Vec<u16> = (0..270).rev().collect();
        let mixed = [261, 0, 258, 257, 259, 261, 260, 262, 65535, 258];
        let mut tables = Vec::new();
        for version in [
            0x0001_0000,
            0x0002_0000,
            0x0002_5000,
            0x0003_0000,
            0x0004_0000,
        ] {
            for indexes in [&every[..], &backwards, &mixed, &[]] {
                // Whole, without strings, and cut at every byte of the last two.
                for cut in [0, four.len()]
                    .into_iter()
                    .chain(four.len() - 9..four.len())
                {
                    tables.push(post(version, indexes, &four[..cut]));
                }
            }
        }
        // Cut in its indexes, and before its count.
        let whole = post(0x0002_0000, &mixed, &four);
        tables.extend([33, 40].map(|cut| whole[..cut].to_vec()));
        let mut named = 0;
        for table in &tables {
            let Ok(table) = Post::read(FontData::new(table)) else {
                continue;
            };
            for glyphs in [0, 3, 10, 300, 1_000] {
                let expected: Vec<_> = (0..glyphs)
                    .filter_map(|gid| {
                        let name = table.glyph_name(GlyphId16::new(gid as u16))?;
                        Some((gid, name.as_bytes().to_vec()))
                    })
                    .collect();
                named += expected.len();
                assert_eq!(of(&table, glyphs), expected, "{glyphs} glyphs");
            }
        }
        assert!(named > 1000, "{named}: the tables name glyphs");
    }

    /// As many glyphs as there can be, each named by a string far from the last one's:
    /// read a glyph at a time, over two thousand million strings gone through.
    #[test]
    fn names_out_of_order_are_read_in_one_pass() {
        let count = 65_535 - DEFAULT_GLYPH_NAMES.len();
        let names: Vec<String> = (0..count).map(|n| format!("g{n}")).collect();
        let strings = strings(names.iter().map(String::as_bytes));
        // 40,503 shares no factor with the count, so each string is named once.
        let string = |gid: usize| gid * 40_503 % count;
        let indexes: Vec<u16> = (0..count)
            .map(|gid| (string(gid) + DEFAULT_GLYPH_NAMES.len()) as u16)
            .collect();
        let table = post(0x0002_0000, &indexes, &strings);
        let read = of(&Post::read(FontData::new(&table)).unwrap(), 65_535);
        assert_eq!(read.len(), count);
        for (gid, name) in read {
            assert_eq!(name, names[string(gid as usize)].as_bytes(), "{gid}");
        }
    }
}
