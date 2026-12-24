//! A file's signatures found and read on arbitrary bytes
//! (`pdf_signatures::fuzz::check`), the same whatever the sink and within
//! small bounds or refused for them; and of the same bytes as a PDF file
//! (`pdf_signatures::fuzz::over`).

#![no_main]

use pdf_signatures::fuzz::{check, over};
use pdf_structure::fuzz::options;
use pdf_structure::read::Reading;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    check(data);
    if let Ok(reading) = Reading::open(data, &options()) {
        over(&reading, reading.trailer().dict());
    }
});
