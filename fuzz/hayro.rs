//! hayro-ccitt, an outside decoder of Group 4 and Group 3, as pdf-ccitt's
//! fuzz bodies are given it: the `ccitt` and `group3` targets each take
//! this file as a module.

use pdf_ccitt::fuzz::Outside;
use pdf_ccitt::{Align, Coding, Params};

/// The rows an outside decoder gives, each as its changes.
struct Rows(Vec<Vec<u32>>);

impl hayro_ccitt::Decoder for Rows {
    fn push_row(&mut self, changes: &[u32]) {
        self.0.push(changes.to_vec());
    }
}

/// `data` read by hayro-ccitt, strict, under `params`, as the crate's unit
/// tests read it: the coding (Group 4, or Group 3 one-dimensional or
/// mixed), the columns, the rows where stated (else to the end-of-block
/// pattern or the end), whether the pattern may end the data, whether
/// end-of-line codes are promised, and whether rows start on a byte. Its
/// rows as their changes, and the bytes read.
pub fn decoded(data: &[u8], params: &Params) -> Outside {
    let encoding = match params.coding {
        Coding::Group4 => hayro_ccitt::EncodingMode::Group4,
        Coding::Group3 => hayro_ccitt::EncodingMode::Group3_1D,
        Coding::Group3Mixed { .. } => hayro_ccitt::EncodingMode::Group3_2D,
    };
    let settings = hayro_ccitt::DecodeSettings {
        columns: params.columns,
        rows: params.rows.unwrap_or(0),
        end_of_block: params.end_of_block,
        end_of_line: params.end_of_line,
        rows_are_byte_aligned: params.align == Align::RowStart,
        encoding,
        strict: true,
    };
    let mut read = Rows(Vec::new());
    let mut context = hayro_ccitt::DecoderContext::new(settings);
    let used = hayro_ccitt::decode(data, &mut read, &mut context).map_err(|e| e.to_string())?;
    Ok((read.0, used))
}
