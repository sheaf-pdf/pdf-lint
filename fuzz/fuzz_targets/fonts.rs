//! Fonts, on any bytes: scanned as a Type 1 program, holding no more than it was
//! given, and under other caps the same or refused; its words read as glyphs' and
//! fonts' names, and its first bytes as codes in each encoding; written as text in
//! each standard 14 font, its codes reading back as it or a character with no code
//! refused where it is; split into a font's parts and read as one, a program among
//! them, every accessor of every code, the budget never rising, the same whatever the
//! sink, the same twice, doing no more under smaller caps, and failing only as it's
//! made to; read as a page's content, the strings it shows in those fonts and in
//! forms, the same twice and over fonts kept, and less under smaller caps and a
//! smaller budget; read as a file, each font in it the same; and read as a CFF
//! program, bare and in an OpenType font, its keys (its glyphs' names, its encoding,
//! a CIDFont's CIDs and an accented character's components) what cff-font reads, each
//! glyph one the program has, the same within less or refused for the budget, and
//! refused a unit of work or a byte of memory short; and its first glyphs drawn by
//! cff-font, each by its box and by its outline, costing no more than its fuel, an
//! outline holding no more than the path commands it may keep, the same twice, and
//! within a small fuel and fewer commands the same or past them. Built with fuzz/'s
//! `predefined-cmaps`, a predefined CMap is read from pdf-fonts' bundle; without it,
//! as pdf-lint's binary is built, as one the build hasn't.

#![no_main]

use pdf_fonts::fuzz::{cff_keys, fonts, names, over, shown, type1, written};
use pdf_structure::read::Reading;
use pdf_structure::fuzz::options;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    type1(data);
    names(data);
    written(data);
    fonts(data);
    shown(data);
    if let Ok(reading) = Reading::open(data, &options()) {
        over(&reading, reading.ids());
    }
    cff_keys(data);
});
