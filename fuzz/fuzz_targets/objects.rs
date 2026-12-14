//! The parser's promises, on any input, read as a value or an indirect
//! object as the input's first bytes choose, by ISO 32000-2's rules and by
//! PDFium's, the two read alike up to where they first part, and as a
//! window of a file cut where they choose, which is short or reads as the
//! whole input does;
//! what it read's references, walked with a stack of their own, as a
//! recursive walk gives them; and the writer's on what it read: written,
//! it reads back as the same value; written through a toy encryptor,
//! undone, it's what it wrote plainly; and written through a renumbering
//! the input's first bytes give, it reads back as the value renumbered in
//! memory; and put in an overlay over a map that holds it, what's put is
//! read back as put, new numbers are past the map's, and the map is
//! untouched; and its dictionaries read through every one of pdf-objects'
//! accessors under both rules, each reference in them given a kind of
//! object the input's first bytes pick (a chain past the references
//! followed, a loop as long, damaged, behind a password among them): the
//! same answer whatever the sink, what's reached through those references
//! at most, and a loop none and told, however long. And the same input as
//! a text string: decoded by ISO 32000-2's rules and PDFium's, and encoded
//! and read back.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdf_objects::fuzz::parse(data);
    pdf_objects::fuzz::texts(data);
});
