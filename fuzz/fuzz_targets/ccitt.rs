//! pdf-ccitt's promises, on any input: the Group 4 encoder's on any rows,
//! read back by hayro-ccitt, an outside decoder; and those the bit writer
//! and the bit reader make with the code tables.

#![no_main]

use pdf_ccitt::Params;
use pdf_ccitt::fuzz::Decoded;

/// The rows an outside decoder gives, each as its changes.
struct Rows(Vec<Vec<u32>>);

impl hayro_ccitt::Decoder for Rows {
    fn push_row(&mut self, changes: &[u32]) {
        self.0.push(changes.to_vec());
    }
}

/// `data` read by hayro-ccitt, strict, as Group 4 under `params`, as the
/// crate's unit tests read it: the columns, the rows where stated (else to
/// the end-of-block pattern or the end), and whether the pattern may end
/// the data. Its rows as their changes, and the bytes read.
fn decoded(data: &[u8], params: &Params) -> Decoded {
    let settings = hayro_ccitt::DecodeSettings {
        columns: params.columns,
        rows: params.rows.unwrap_or(0),
        end_of_block: params.end_of_block,
        end_of_line: false,
        rows_are_byte_aligned: false,
        encoding: hayro_ccitt::EncodingMode::Group4,
        strict: true,
    };
    let mut read = Rows(Vec::new());
    let mut context = hayro_ccitt::DecoderContext::new(settings);
    let used = hayro_ccitt::decode(data, &mut read, &mut context).map_err(|e| e.to_string())?;
    Ok((read.0, used))
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    pdf_ccitt::fuzz::encoder(data, decoded);
    pdf_ccitt::fuzz::code_words(data);
    pdf_ccitt::fuzz::reader(data);
});
