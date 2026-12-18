//! cff-font's promises, on any input: a font set read from any bytes, and
//! fonts of it the input picks, from any of its fonts, under the default
//! caps or a cap the input chooses and by each reading, its faults no more
//! than its work, its memory given back, every lookup inside the data, and
//! its readings telling the same faults and parting only where PDFium's
//! reads an encoding otherwise, and where the input picks them, the same
//! whatever hears its faults and its budget met exactly; a font of the shape
//! the input chooses, built and read back as it was built, then read again
//! with bytes the input chooses changed; and the input as reals' exact
//! decimals, written and read back.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let _ = cff_font::fuzz::container(data);
    let _ = cff_font::fuzz::built(data);
    cff_font::fuzz::decimal(data);
});
