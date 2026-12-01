//! pdf-ccitt's Group 3 promises, on any input: the decoder's in Group 3's
//! two codings, on any bytes, code words or framed rows under any
//! parameters and caps, read again with damaged rows tolerated, and its
//! rows beside hayro-ccitt's, an outside decoder; and the encoder's on any
//! rows in each framing it writes, its bytes held to a reference writer
//! written apart and to the fuzz bodies' writer, which frames the
//! encoder's row codes by its own rules, and read back by hayro-ccitt and
//! by the crate's own decoder, and the parameters it refuses refused. A
//! target of its own, beside `ccitt`, as its bodies read each input several
//! times over.

#![no_main]

#[path = "../hayro.rs"]
mod hayro;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdf_ccitt::fuzz::group3(data);
    pdf_ccitt::fuzz::group3_differential(data, hayro::decoded);
    pdf_ccitt::fuzz::encoder_group3(data, hayro::decoded);
});
