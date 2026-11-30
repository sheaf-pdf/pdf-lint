//! pdf-ccitt's decoder's promises in Group 3's two codings, on any input:
//! on any bytes, code words or framed rows under any parameters and caps,
//! read again with damaged rows tolerated, and its rows beside
//! hayro-ccitt's, an outside decoder. A target of its own, beside `ccitt`,
//! as its bodies read each input several times over.

#![no_main]

#[path = "../hayro.rs"]
mod hayro;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdf_ccitt::fuzz::group3(data);
    pdf_ccitt::fuzz::group3_differential(data, hayro::decoded);
});
