//! pdf-ccitt's promises under PDFium's reading, on any input: the decoder
//! in each coding on any bytes, code words or framed rows under any
//! parameters the reading takes and any caps, every call held to one answer
//! and to what the reading promises, and its rows and how far it read held
//! to a slow reader of the reading, written apart; the parameters it
//! refuses refused; and the encoder's blocks read back as their pixels. A
//! target of its own, beside `ccitt` and `group3`, as its body reads each
//! input several times over.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdf_ccitt::fuzz::pdfium(data);
});
