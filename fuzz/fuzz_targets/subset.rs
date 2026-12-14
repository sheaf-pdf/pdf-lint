//! cff-font's subsetter keeps its promises on any input: a font read from
//! the input's bytes, as a font set, as a font's shape built, as programs
//! cut and built or as those with a Subr INDEX grown past a thousand
//! subroutines, under caps the input chooses, subset to glyphs the input
//! chooses, keyed by its source's keys, by its GIDs or by CIDs the input
//! draws, under work and output limits the input chooses; refused with
//! nothing written and nothing held, or written within its limits, read
//! back as one font of no fault its source's read didn't give, each glyph
//! named and keyed as asked, the first glyphs' analyses and recordings its
//! source's, its subroutines exactly those its glyphs call, its programs the
//! same under every keying, its own subset itself byte for byte, and at the
//! work, memory and output it took written alike and one short of each
//! refused.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = cff_font::fuzz::subset(data);
});
