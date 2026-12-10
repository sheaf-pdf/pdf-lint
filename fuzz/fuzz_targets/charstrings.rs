//! cff-font's charstring analysis keeps its promises on any input: a font
//! set read from any bytes and its first font's glyphs analysed, from a GID
//! the input chooses, under the default caps and under caps the input
//! chooses, the same whatever hears its faults, its faults no more than its
//! work, its memory given back and its budget met exactly, and the closure of
//! the glyphs analysed made and released so; and the input cut into a
//! glyph's charstrings and subroutines and built as a font, each glyph
//! analysed so, the closure of every glyph made and released, and the
//! analysis the same with its subroutines' summaries as without them. And a
//! glyph's drawing keeps its promises on both: its path told by the rules a
//! path may rest on (every line and curve in a subpath, each closed once,
//! the calls no more than the work), the same whatever hears its faults, at
//! the work it took and under any caps, holding no memory, the glyph the
//! analysis's, and its lines and curves what each operator's pattern draws.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = cff_font::fuzz::charstrings(data);
    let _ = cff_font::fuzz::programs(data);
    let _ = cff_font::fuzz::outlines(data);
});
