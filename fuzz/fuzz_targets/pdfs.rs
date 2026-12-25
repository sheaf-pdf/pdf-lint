//! A file read through the facade, on any bytes: opened from memory, its
//! version, catalog, document information dictionary, claims and page tree,
//! each page's content joined within its bounds and its operations walked,
//! its fonts and its text, which fails only as its content does, its
//! annotations, each read past one that isn't, its linearization's verdict,
//! holding and judged whole only where it's linearized, its own scripts and
//! their text, its form's fields, each widget's place on a page it has, and
//! its signatures, each held to its bytes, permitting nothing it can't prove;
//! every answer the same with faults kept
//! as with none looked for, and under small bounds the same promises; its
//! file edited, a page added and a `/FreeText` whose font the form is to
//! hold, and saved whole, written or refused, the font in the form's fonts
//! under the name its `/DA` gives wherever it's added, every other font kept.
//! And where it isn't encrypted, its document written in the clear and under
//! a new encryption, its key drawn from the input and its IVs derived: read
//! with no password, each page's content refused as locked or read as in the
//! clear; unlocked by the password, read as in the clear. And a new document
//! of its first pages, their content written again operation by operation,
//! saved whole, with a table, linearized and under a new encryption, each
//! read back as written, the same in every kind; one of no page refused.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdfs::fuzz::read(data);
    pdfs::fuzz::write(data);
});
