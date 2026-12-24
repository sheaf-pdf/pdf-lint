//! A file's signatures found, read, placed and held to the bytes they sign, on
//! arbitrary bytes (`pdf_signatures::fuzz::check`), the same whatever the sink
//! and within small bounds or refused for them; and of the same bytes as a PDF file
//! (`pdf_signatures::fuzz::over`).

#![no_main]

use pdf_signatures::fuzz::{check, over};
use pdf_signatures::{Layout, RevisionEnd};
use pdf_structure::fuzz::options;
use pdf_structure::read::Reading;

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    check(data);
    if let Ok(reading) = Reading::open(data, &options()) {
        let ends = reading.revisions().iter().map(|revision| {
            revision.end.map(|end| RevisionEnd {
                eof: end.eof() as u64,
                line: end.line() as u64,
            })
        });
        let revisions: Vec<_> = ends.collect();
        let layout = Layout {
            header: reading.facts().header_offset.unwrap_or(0) as u64,
            revisions: &revisions,
        };
        over(&reading, reading.trailer().dict(), data, &layout);
    }
});
