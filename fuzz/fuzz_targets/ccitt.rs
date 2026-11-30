//! pdf-ccitt's promises, on any input: the Group 4 encoder's on any rows,
//! read back by hayro-ccitt, an outside decoder, and by the crate's own;
//! the decoder's on any bytes under any parameters and caps, in Group 4,
//! and its rows beside hayro-ccitt's; and those the bit writer and the bit
//! reader make with the code tables. Group 3's are the `group3` target's.

#![no_main]

#[path = "../hayro.rs"]
mod hayro;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdf_ccitt::fuzz::encoder(data, hayro::decoded);
    pdf_ccitt::fuzz::decoder(data);
    pdf_ccitt::fuzz::differential(data, hayro::decoded);
    pdf_ccitt::fuzz::code_words(data);
    pdf_ccitt::fuzz::reader(data);
});
