//! `CCITTFaxDecode` (ITU-T T.4 / T.6 Group 3 & Group 4) adapter over `hayro-ccitt`, holding an
//! image to PDFium's fax limit under `Rules::Pdfium` alone.

use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro_ccitt::{DecodeSettings, DecoderContext, EncodingMode};
use pdf_ccitt::PDFIUM_MAX_DIMENSION;
use pdf_objects::fault::{Place, Sink};
use pdf_objects::{Dict, Resolve, Rules};

use crate::error::Error;
use crate::fault::Fault;
use crate::header::{ImageCodec, check_dimensions, check_sample_budget, read_bool, read_int};
use crate::limits::Limits;
use crate::samples::SampleData;

/// The most columns `hayro-ccitt` is given: it adds 1 to the position at a row's end, which
/// overflows a `u32` at `u32::MAX` columns.
const MAX_COLUMNS: u32 = u32::MAX - 1;

/// Decodes a `CCITTFaxDecode` stream into 1-bit packed [`SampleData`].
///
/// Follows ISO 32000-2 §7.4.6 Table 11:
/// - When `/BlackIs1` is `false` (default), black pixels produce sample `0` and white pixels
///   produce sample `1`.
/// - When `/BlackIs1` is `true`, black pixels produce sample `1` and white pixels produce sample
///   `0`.
///
/// Under `Rules::Pdfium` an image wider or taller than [`PDFIUM_MAX_DIMENSION`], or a `/Columns`
/// outside 1 to it, is refused, and a `/Rows` past it is read as the image's height. PDFium
/// holds to that limit the columns and rows its fax decoder is given (as of chromium/8152):
/// `/Columns`, or the width where it's 0, and `/Rows`, or the height where it's 0 or past the
/// limit. So it draws nothing of an image whose parameters state its own size past the limit,
/// and can draw one past it whose parameters state a size within it, which this refuses all
/// the same. Under `Rules::Iso`, as Table 11 sets no such bound, `limits` alone bound the image
/// and its `/Columns`, and a `/Rows` above 0 is the rows the data is said to hold. Under either,
/// the columns given to `hayro-ccitt` stop at [`MAX_COLUMNS`]. Each refusal comes before
/// anything is allocated or decoded.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_ccitt<'o, R, S>(
    objects: R,
    data: &[u8],
    parms: Option<&Dict>,
    width: u32,
    height: u32,
    rules: Rules,
    limits: &Limits,
    place: Place,
    sink: &mut S,
) -> Result<SampleData, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    check_dimensions(width, height, limits)?;
    let pdfium_cap = match rules {
        Rules::Iso => None,
        _ => Some(PDFIUM_MAX_DIMENSION),
    };
    if let Some(cap) = pdfium_cap
        && (width > cap || height > cap)
    {
        return Err(Error::Codec {
            codec: ImageCodec::CcittFax,
            detail: format!("dimensions ({width}x{height}) exceed PDFium's fax limit ({cap})"),
        });
    }

    let k = match parms {
        Some(d) => read_int(objects, d, b"K")?.unwrap_or(0),
        None => 0,
    };
    let end_of_line = match parms {
        Some(d) => read_bool(objects, d, b"EndOfLine")?.unwrap_or(false),
        None => false,
    };
    let byte_align = match parms {
        Some(d) => read_bool(objects, d, b"EncodedByteAlign")?.unwrap_or(false),
        None => false,
    };
    let columns_raw = match parms {
        Some(d) => read_int(objects, d, b"Columns")?.unwrap_or(1728),
        None => 1728,
    };
    let rows_raw = match parms {
        Some(d) => read_int(objects, d, b"Rows")?.unwrap_or(0),
        None => 0,
    };
    let end_of_block = match parms {
        Some(d) => read_bool(objects, d, b"EndOfBlock")?.unwrap_or(true),
        None => true,
    };
    let black_is_1 = match parms {
        Some(d) => read_bool(objects, d, b"BlackIs1")?.unwrap_or(false),
        None => false,
    };
    let damaged_allowed = match parms {
        Some(d) => read_int(objects, d, b"DamagedRowsBeforeError")?.unwrap_or(0),
        None => 0,
    };

    // A `/Columns` of 0 is read as the image's width.
    let columns = if columns_raw == 0 {
        width
    } else if let Some(cap) = pdfium_cap {
        if !(1..=i64::from(cap)).contains(&columns_raw) {
            return Err(Error::Codec {
                codec: ImageCodec::CcittFax,
                detail: format!("/Columns ({columns_raw}) outside PDFium's fax limit (1 to {cap})"),
            });
        }
        columns_raw as u32
    } else {
        u32::try_from(columns_raw).map_err(|_| Error::Codec {
            codec: ImageCodec::CcittFax,
            detail: format!("invalid /Columns ({columns_raw})"),
        })?
    };
    if columns > MAX_COLUMNS {
        return Err(Error::Codec {
            codec: ImageCodec::CcittFax,
            detail: format!("{columns} columns exceed the fax decoder's maximum ({MAX_COLUMNS})"),
        });
    }
    if columns > limits.max_width {
        return Err(Error::Limit {
            kind: crate::limits::LimitKind::Width,
            value: u64::from(columns),
            max: u64::from(limits.max_width),
        });
    }

    // A `/Rows` of 0 leaves the height to the data (Table 11), and is read as the image's own, as
    // is one below 0. Under PDFium's rules one past 65,535 is read the same, as PDFium takes a
    // `/Rows` past its fax limit as not given; under ISO 32000-2's, any count above 0 is the rows
    // the data is said to hold.
    let rows = match pdfium_cap {
        _ if rows_raw <= 0 => height,
        Some(cap) if rows_raw > i64::from(cap) => height,
        _ => u32::try_from(rows_raw).unwrap_or(u32::MAX),
    };

    let stride = (width as usize).div_ceil(8);
    let total_bytes = check_sample_budget((stride as u64) * u64::from(height), limits)?;

    let settings = DecodeSettings {
        columns,
        rows,
        end_of_block,
        end_of_line,
        rows_are_byte_aligned: byte_align,
        encoding: if k < 0 {
            EncodingMode::Group4
        } else if k == 0 {
            EncodingMode::Group3_1D
        } else {
            EncodingMode::Group3_2D
        },
        strict: false,
    };

    let default_byte = if black_is_1 { 0x00_u8 } else { 0xFF_u8 };
    let tail_bits = (width & 7) as u8;
    let last_byte_mask = if tail_bits == 0 {
        0xFF_u8
    } else {
        !((1_u8 << (8 - tail_bits)) - 1)
    };

    let mut row_sink = PackedRowSink {
        width,
        height,
        stride,
        black_is_1,
        last_byte_mask,
        rows_pushed: 0,
        data: vec![default_byte; total_bytes],
    };
    if tail_bits != 0 {
        for r in 0..(height as usize) {
            row_sink.data[(r + 1) * stride - 1] &= last_byte_mask;
        }
    }

    let outcome = catch_unwind(AssertUnwindSafe(|| {
        let mut ctx = DecoderContext::new(settings);
        hayro_ccitt::decode(data, &mut row_sink, &mut ctx)
    }));

    match outcome {
        Ok(Ok(_)) => {
            if row_sink.rows_pushed < height {
                sink.fault(place, Fault::TruncatedFax);
            }
            Ok(SampleData::Packed {
                bpc: 1,
                stride,
                data: row_sink.data,
            })
        }
        Ok(Err(err)) => {
            if row_sink.rows_pushed > 0 || damaged_allowed > 0 {
                sink.fault(place, Fault::TruncatedFax);
                Ok(SampleData::Packed {
                    bpc: 1,
                    stride,
                    data: row_sink.data,
                })
            } else {
                Err(Error::Codec {
                    codec: ImageCodec::CcittFax,
                    detail: format!("{err:?}"),
                })
            }
        }
        Err(_) => Err(Error::Codec {
            codec: ImageCodec::CcittFax,
            detail: "internal CCITT decoder panic caught".to_string(),
        }),
    }
}

struct PackedRowSink {
    width: u32,
    height: u32,
    stride: usize,
    black_is_1: bool,
    last_byte_mask: u8,
    rows_pushed: u32,
    data: Vec<u8>,
}

impl hayro_ccitt::Decoder for PackedRowSink {
    fn push_row(&mut self, changes: &[u32]) {
        if self.rows_pushed >= self.height {
            return;
        }
        let y = self.rows_pushed as usize;
        self.rows_pushed += 1;
        let row = &mut self.data[y * self.stride..(y + 1) * self.stride];

        // `changes` alternates white -> black at even indices and black -> white at odd indices.
        let mut idx = 0;
        while idx < changes.len() {
            let start = changes[idx].min(self.width);
            let end = changes
                .get(idx + 1)
                .copied()
                .unwrap_or(self.width)
                .min(self.width);
            if start < end {
                set_bit_run(row, start as usize, end as usize, self.black_is_1);
            }
            idx += 2;
        }
        if let Some(last) = row.last_mut() {
            *last &= self.last_byte_mask;
        }
    }
}

fn set_bit_run(row: &mut [u8], start: usize, end: usize, bit_one: bool) {
    let first_byte = start >> 3;
    let last_byte = (end - 1) >> 3;
    let start_mask = 0xFF_u8 >> (start & 7);
    let end_shift = 8 - ((end - 1) & 7) - 1;
    let end_mask = !((1_u8 << end_shift) - 1);

    if first_byte == last_byte {
        let mask = start_mask & end_mask;
        if bit_one {
            row[first_byte] |= mask;
        } else {
            row[first_byte] &= !mask;
        }
        return;
    }

    if bit_one {
        row[first_byte] |= start_mask;
        row[first_byte + 1..last_byte].fill(0xFF);
        row[last_byte] |= end_mask;
    } else {
        row[first_byte] &= !start_mask;
        row[first_byte + 1..last_byte].fill(0x00);
        row[last_byte] &= !end_mask;
    }
}
