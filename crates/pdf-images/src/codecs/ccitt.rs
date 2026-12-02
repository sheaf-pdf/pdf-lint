//! `CCITTFaxDecode` (ITU-T T.4 / T.6 Group 3 & Group 4) adapter: under `Rules::Iso` over
//! `pdf-ccitt`'s strict reading, and under `Rules::Pdfium` over `hayro-ccitt`, holding an image
//! to PDFium's fax limit.

use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro_ccitt::{DecodeSettings, DecoderContext, EncodingMode};
use pdf_ccitt::Reading as FaxReading;
use pdf_ccitt::{Cap, DecodeParms, Decoded, Decoder, End, Options, PDFIUM_MAX_DIMENSION, Params};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::{Dict, Resolve, Rules};

use crate::error::Error;
use crate::fault::Fault;
use crate::header::{ImageCodec, check_dimensions, check_sample_budget, read_bool, read_int};
use crate::limits::{LimitKind, Limits};
use crate::samples::SampleData;

/// The most of the decoder's faults an image gives the caller's sink. A stream can be made to
/// hold one for each row, and a sink that keeps them would grow with it; past this the decode
/// goes on unreported, and [`Fault::TruncatedFax`] still says where rows are missing.
const MOST_FAULTS: u32 = 64;

/// Decodes a `CCITTFaxDecode` stream into 1-bit packed [`SampleData`].
///
/// Follows ISO 32000-2 §7.4.6 Table 11:
/// - When `/BlackIs1` is `false` (default), black pixels produce sample `0` and white pixels
///   produce sample `1`.
/// - When `/BlackIs1` is `true`, black pixels produce sample `1` and white pixels produce sample
///   `0`.
///
/// Under `Rules::Iso` the data is read by `pdf-ccitt`'s strict reading ([`decode_strictly`]);
/// under `Rules::Pdfium` by `hayro-ccitt`, read leniently ([`decode_as_pdfium`]).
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
    match rules {
        Rules::Iso => {
            let parms = decode_parms(objects, parms)?;
            decode_strictly(data, parms, width, height, limits, place, sink)
        }
        _ => decode_as_pdfium(objects, data, parms, width, height, limits, place, sink),
    }
}

/// The image's `/DecodeParms` as their types say, each entry absent, or of another type, at its
/// default (ISO 32000-2, 7.4.6, Table 11), and a reference followed.
fn decode_parms<'o, R: Resolve<'o> + Copy>(
    objects: R,
    parms: Option<&Dict>,
) -> Result<DecodeParms, Error> {
    let mut read = DecodeParms::default();
    let Some(d) = parms else {
        return Ok(read);
    };
    if let Some(k) = read_int(objects, d, b"K")? {
        read.k = k;
    }
    if let Some(end_of_line) = read_bool(objects, d, b"EndOfLine")? {
        read.end_of_line = end_of_line;
    }
    if let Some(align) = read_bool(objects, d, b"EncodedByteAlign")? {
        read.encoded_byte_align = align;
    }
    if let Some(columns) = read_int(objects, d, b"Columns")? {
        read.columns = columns;
    }
    if let Some(rows) = read_int(objects, d, b"Rows")? {
        read.rows = rows;
    }
    if let Some(end_of_block) = read_bool(objects, d, b"EndOfBlock")? {
        read.end_of_block = end_of_block;
    }
    if let Some(black_is_1) = read_bool(objects, d, b"BlackIs1")? {
        read.black_is_1 = black_is_1;
    }
    if let Some(damaged) = read_int(objects, d, b"DamagedRowsBeforeError")? {
        read.damaged_rows_before_error = damaged;
    }
    Ok(read)
}

/// A `CCITTFaxDecode` failure, in `detail`'s words.
fn codec_error(detail: String) -> Error {
    Error::Codec {
        codec: ImageCodec::CcittFax,
        detail,
    }
}

/// The decoder's options: an output cap of `output` bytes, `damaged_rows` tolerated, and
/// whose reading.
fn fax_options(output: usize, damaged_rows: u32, reading: FaxReading) -> Options {
    Options::new(pdf_ccitt::Limits::DEFAULT.with_output(output))
        .with_damaged_rows(damaged_rows)
        .with_reading(reading)
}

/// Gives each of the decoder's faults to the caller's sink at the image's place, as
/// [`Fault::Fax`], until [`MOST_FAULTS`] have been given; it wants none after them, nor where
/// the caller's sink wants none, so the decoder then skips the work that finds them.
struct Forward<'s, S: ?Sized> {
    sink: &'s mut S,
    place: Place,
    given: u32,
}

impl<S: Sink<Fault> + ?Sized> pdf_ccitt::Sink for Forward<'_, S> {
    fn fault(&mut self, fault: pdf_ccitt::Fault) {
        if self.given < MOST_FAULTS {
            self.given += 1;
            self.sink.fault(self.place, Fault::Fax(fault));
        }
    }

    fn wants(&self) -> bool {
        self.given < MOST_FAULTS && self.sink.wants()
    }
}

/// `data` decoded by `pdf-ccitt`'s strict reading, as ISO 32000-2 has the filter read it
/// (7.4.6): no damage is corrected, and the first row that can't be read ends the image, the
/// rows before it standing; but in Group 3 with end-of-line codes, where
/// `/DamagedRowsBeforeError` lets the decoder replace that many damaged rows.
///
/// `/Columns` 0 is the image's width, and one no `u32` holds is refused. The rows the decoder is
/// told the data holds are `/Rows` where it's above 0, else the image's height; the image takes
/// no more than its height of them. Where `/Columns` isn't the width, each row is decoded into a
/// row of its own, then cut to the image's width, or made white from where it ends. Rows that
/// never came are white, and said ([`Fault::TruncatedFax`]); a fault before any row came is
/// [`Error::Codec`]. Each fault the decoder meets is given to `sink` as [`Fault::Fax`], the
/// first [`MOST_FAULTS`] of them, so where the data says less than its dictionary promises (no
/// end-of-block pattern, data after the rows, fewer rows than `/Rows`), that is said too.
///
/// `limits` bound what is made: the columns are held to [`Limits::max_width`], and the image's
/// bytes, with the decoder's own row where `/Columns` isn't the width, to
/// [`Limits::max_sample_bytes`], each before anything is allocated. What the decoder holds
/// while it works is its own, not counted here: two rows' changes, 4 bytes a change and no more
/// changes than columns, so 8 bytes a column (about 256 KiB at the default 32,768 columns; a
/// third row's more where damaged rows are tolerated), and never past `pdf-ccitt`'s working
/// cap, 16 MiB, at which the decode ends in an error.
fn decode_strictly<S>(
    data: &[u8],
    parms: DecodeParms,
    width: u32,
    height: u32,
    limits: &Limits,
    place: Place,
    sink: &mut S,
) -> Result<SampleData, Error>
where
    S: Sink<Fault> + ?Sized,
{
    // A `/Columns` of 0 is read as the image's width; one no `u32` holds is refused here, as the
    // conversion to the decoder's parameters would hold it to one.
    let columns = match parms.columns {
        0 => width,
        columns => u32::try_from(columns)
            .map_err(|_| codec_error(format!("invalid /Columns ({columns})")))?,
    };
    if columns > limits.max_width {
        return Err(Error::Limit {
            kind: LimitKind::Width,
            value: u64::from(columns),
            max: u64::from(limits.max_width),
        });
    }
    let mut params = Params::from(parms);
    params.columns = columns;
    // A `/Rows` of 0 leaves the height to the data (Table 11), and is read as the image's own, as
    // is one below 0; any count above 0 is the rows the data is said to hold.
    params.rows = Some(params.rows.unwrap_or(height));

    // The image's rows, and where the decoder's rows aren't the image's, a row of the decoder's
    // to paint each into.
    let row_bytes = (width as usize).div_ceil(8);
    let scratch = if columns == width { 0 } else { params.stride() };
    let bytes = check_sample_budget(
        row_bytes as u64 * u64::from(height) + scratch as u64,
        limits,
    )?;
    let image_bytes = bytes - scratch;

    // The image's height of the decoder's rows at the most, so that a `/Rows` past the height
    // stops at it.
    let output = params.stride().saturating_mul(height as usize);
    let options = fax_options(output, parms.damaged_rows(), FaxReading::Iso);
    let mut forward = Forward {
        sink,
        place,
        given: 0,
    };
    let mut samples = Vec::with_capacity(image_bytes);
    let decoded = if scratch == 0 {
        pdf_ccitt::decode_into_with(data, &params, &options, &mut samples, &mut forward)
            .map_err(|refused| codec_error(refused.to_string()))?
    } else {
        let mut row = vec![0_u8; scratch];
        let mut decoder = Decoder::with_sink(data, &params, &options, &mut forward)
            .map_err(|refused| codec_error(refused.to_string()))?;
        while let Some(given) = decoder.next_row() {
            given
                .paint(&mut row)
                .map_err(|wrong| codec_error(wrong.to_string()))?;
            let at = samples.len();
            samples.resize(at + row_bytes, 0);
            fit(&row, columns, &mut samples[at..], width, parms.black_is_1);
        }
        decoder.finish()
    };
    ended(&decoded)?;

    if decoded.rows < height {
        forward.sink.fault(place, Fault::TruncatedFax);
    }
    fill_white(
        &mut samples,
        image_bytes,
        row_bytes,
        width,
        parms.black_is_1,
    );
    Ok(SampleData::Packed {
        bpc: 1,
        stride: row_bytes,
        data: samples,
    })
}

/// Whether the rows a decode gave are the image's: at the end-of-block pattern, the rows
/// stated, the data's end, or the image's height of rows (the output cap), they are, as they
/// are after a fault that came once rows had; a fault before any row, a row past the decoder's
/// working cap, and any other end, are an error.
fn ended(decoded: &Decoded) -> Result<(), Error> {
    match decoded.end {
        End::EndOfBlock | End::Rows | End::Data | End::Cap(Cap::Output) => Ok(()),
        End::Fault(_) if decoded.rows > 0 => Ok(()),
        End::Fault(fault) => Err(codec_error(fault.to_string())),
        End::Cap(Cap::Working) => Err(codec_error(
            "a row has more changes than the decoder's working cap allows".to_string(),
        )),
        other => Err(codec_error(format!("the decoder ended at {other:?}"))),
    }
}

/// The decoder's `row` of `columns` pixels as the image's `out` of `width`: cut where it's
/// wider, white from its end where it's narrower, and the bits past `width` in the last byte 0.
fn fit(row: &[u8], columns: u32, out: &mut [u8], width: u32, black_is_1: bool) {
    let white = if black_is_1 { 0x00 } else { 0xFF };
    let pixels = columns.min(width);
    let whole = (pixels / 8) as usize;
    out[..whole].copy_from_slice(&row[..whole]);
    out[whole..].fill(white);
    let part = pixels % 8;
    if part != 0 {
        let kept = !(0xFF_u8 >> part);
        out[whole] = (row[whole] & kept) | (white & !kept);
    }
    let tail = width % 8;
    if tail != 0
        && let Some(last) = out.last_mut()
    {
        *last &= !(0xFF_u8 >> tail);
    }
}

/// `samples`, whole rows of `row_bytes`, made `bytes` long with white rows, the bits past `width`
/// in each one's last byte 0.
fn fill_white(samples: &mut Vec<u8>, bytes: usize, row_bytes: usize, width: u32, black_is_1: bool) {
    let start = samples.len();
    samples.resize(bytes, if black_is_1 { 0x00 } else { 0xFF });
    let tail = width % 8;
    if !black_is_1 && tail != 0 {
        for row in samples[start..].chunks_exact_mut(row_bytes) {
            if let Some(last) = row.last_mut() {
                *last &= !(0xFF_u8 >> tail);
            }
        }
    }
}

/// `data` decoded by `hayro-ccitt`, read leniently, under `Rules::Pdfium`, holding the image to
/// PDFium's fax limit.
///
/// An image wider or taller than [`PDFIUM_MAX_DIMENSION`], or a `/Columns` outside 1 to it, is
/// refused, and a `/Rows` past it is read as the image's height. PDFium holds to that limit the
/// columns and rows its fax decoder is given (as of chromium/8152): `/Columns`, or the width
/// where it's 0, and `/Rows`, or the height where it's 0 or past the limit. So it draws nothing
/// of an image whose parameters state its own size past the limit, and can draw one past it
/// whose parameters state a size within it, which this refuses all the same. Each refusal comes
/// before anything is allocated or decoded.
#[allow(clippy::too_many_arguments)]
fn decode_as_pdfium<'o, R, S>(
    objects: R,
    data: &[u8],
    parms: Option<&Dict>,
    width: u32,
    height: u32,
    limits: &Limits,
    place: Place,
    sink: &mut S,
) -> Result<SampleData, Error>
where
    R: Resolve<'o> + Copy,
    S: Sink<Fault> + ?Sized,
{
    let cap = PDFIUM_MAX_DIMENSION;
    if width > cap || height > cap {
        return Err(Error::Codec {
            codec: ImageCodec::CcittFax,
            detail: format!("dimensions ({width}x{height}) exceed PDFium's fax limit ({cap})"),
        });
    }

    let DecodeParms {
        k,
        end_of_line,
        encoded_byte_align: byte_align,
        columns: columns_raw,
        rows: rows_raw,
        end_of_block,
        black_is_1,
        damaged_rows_before_error: damaged_allowed,
    } = decode_parms(objects, parms)?;

    // A `/Columns` of 0 is read as the image's width.
    let columns = if columns_raw == 0 {
        width
    } else {
        if !(1..=i64::from(cap)).contains(&columns_raw) {
            return Err(Error::Codec {
                codec: ImageCodec::CcittFax,
                detail: format!("/Columns ({columns_raw}) outside PDFium's fax limit (1 to {cap})"),
            });
        }
        columns_raw as u32
    };
    if columns > limits.max_width {
        return Err(Error::Limit {
            kind: LimitKind::Width,
            value: u64::from(columns),
            max: u64::from(limits.max_width),
        });
    }

    // A `/Rows` of 0 leaves the height to the data (Table 11), and is read as the image's own, as
    // is one below 0, and one past 65,535, as PDFium takes a `/Rows` past its fax limit as not
    // given.
    let rows = if rows_raw <= 0 || rows_raw > i64::from(cap) {
        height
    } else {
        u32::try_from(rows_raw).unwrap_or(u32::MAX)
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_ccitt::{Coding, FaultKind, Params, Polarity};
    use pdf_objects::fault::Place;
    use pdf_objects::{Dict, Object, ObjectId, Stream, Unreadable, Why, WithStreams, dict};

    use crate::{DecodeOptions, Error, Fault, ImageCodec, Limits, SampleData};

    /// A gray fax image `width` by `height` of `data`, its `/DecodeParms` `parms`.
    fn image(width: u32, height: u32, parms: Dict, data: Vec<u8>) -> Stream {
        Stream::new(
            dict! {
                "Subtype" => Object::name("Image"),
                "Width" => i64::from(width),
                "Height" => i64::from(height),
                "ColorSpace" => Object::name("DeviceGray"),
                "BitsPerComponent" => 1_i64,
                "Filter" => Object::name("CCITTFaxDecode"),
                "DecodeParms" => parms,
            },
            data,
        )
    }

    /// `image`'s samples under ISO 32000-2's rules and `limits`, with the faults a sink that
    /// keeps them was given; and `()`, a sink that wants none, given the same samples or error.
    fn read(image: &Stream, limits: &Limits) -> Result<(Vec<u8>, Vec<Fault>), Error> {
        let objects = BTreeMap::<ObjectId, Object>::new();
        let objects = WithStreams::new(&objects, |id, _| {
            Err(Unreadable::new(id, Why::Damaged, "no indirect streams"))
        });
        let samples = |read: Result<crate::RawImage, Error>| {
            read.map(|raw| match raw.samples() {
                SampleData::Packed { bpc: 1, data, .. } => data.clone(),
                _ => panic!("not 1-bit packed samples"),
            })
        };
        let options = DecodeOptions::ISO;
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let heard =
            crate::decode_stream_raw_with(objects, image, None, &options, limits, &mut faults);
        let quiet = crate::decode_stream_raw_with(objects, image, None, &options, limits, &mut ());
        let (heard, quiet) = (samples(heard), samples(quiet));
        assert_eq!(
            heard, quiet,
            "the samples a sink that wants no faults is given"
        );
        let faults = faults.into_iter().map(|(_, fault)| fault).collect();
        heard.map(|samples| (samples, faults))
    }

    /// What a fault says, the fax decoder's by its kind and its row, without the bit.
    #[derive(Debug, PartialEq)]
    enum Said {
        Fax(FaultKind, u32),
        Image(Fault),
    }

    /// What `faults` say, in order.
    fn said(faults: &[Fault]) -> Vec<Said> {
        faults
            .iter()
            .map(|fault| match fault {
                Fault::Fax(fax) => Said::Fax(fax.kind, fax.row),
                other => Said::Image(*other),
            })
            .collect()
    }

    /// `written`, a string of `0` and `1` with spaces between codes for the eye, as bytes, the
    /// last padded with zeros.
    fn bits(written: &str) -> Vec<u8> {
        let mut out = Vec::new();
        for (at, bit) in written.bytes().filter(|b| *b != b' ').enumerate() {
            if at % 8 == 0 {
                out.push(0);
            }
            if bit == b'1' {
                *out.last_mut().unwrap() |= 0x80 >> (at % 8);
            }
        }
        out
    }

    /// pdf-ccitt's own damaged block: three rows of 16 pixels, the third's codes followed by ten
    /// zeros and a one, which are no code word, at its bit 26.
    const DAMAGED: [u8; 7] = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];

    #[test]
    fn a_fault_is_given_with_its_row_and_bit_and_the_rows_before_it_stand() {
        for (black_is_1, white) in [(true, 0x00), (false, 0xff)] {
            let parms = dict! {
                "K" => -1_i64,
                "Columns" => 16_i64,
                "Rows" => 3_i64,
                "BlackIs1" => black_is_1,
            };
            let damaged = image(16, 3, parms, DAMAGED.to_vec());
            let (samples, faults) = read(&damaged, &Limits::DEFAULT).unwrap();
            // The two rows before the fault, then a white row where the third never came.
            let mut rows = [0x00, 0x00, 0x3c, 0x0f, 0x00, 0x00];
            if !black_is_1 {
                rows.iter_mut().for_each(|byte| *byte = !*byte);
            }
            rows[4..].fill(white);
            assert_eq!(samples, rows, "/BlackIs1 {black_is_1}");
            let code = pdf_ccitt::Fault {
                kind: FaultKind::Code,
                row: 2,
                bit: 26,
            };
            assert_eq!(faults, [Fault::Fax(code), Fault::TruncatedFax]);
            // The fault's own words, as a sink's caller shows them.
            assert_eq!(
                Fault::Fax(code).to_string(),
                "bits that are no code word, in row 2 at bit 26"
            );
        }

        // A fault before any row came is the image's error, in the fault's words: seven zeros
        // and a one where a mode code is to begin.
        let parms = dict! { "K" => -1_i64, "Columns" => 16_i64, "Rows" => 3_i64 };
        let none = image(16, 3, parms, bits("00000001 00000000 00000000"));
        assert_eq!(
            read(&none, &Limits::DEFAULT).err(),
            Some(Error::Codec {
                codec: ImageCodec::CcittFax,
                detail: "bits that are no code word, in row 0 at bit 0".to_string(),
            })
        );
    }

    #[test]
    fn data_that_ends_before_any_row_is_a_white_image_said_to_be_short() {
        // No data, and the end-of-facsimile block alone, ending on a byte and padded to one, each
        // with the rows stated and not, the end-of-block pattern promised and not.
        let data = [
            &[][..],
            &[0x00, 0x10, 0x01],
            &bits("000000000001 000000000001 000"),
        ];
        for (black_is_1, tail) in [(true, 0x00), (false, 0xf8)] {
            for data in data {
                for (rows, end_of_block) in [(None, true), (Some(2), true), (Some(2), false)] {
                    let mut parms = dict! {
                        "K" => -1_i64,
                        "Columns" => 13_i64,
                        "BlackIs1" => black_is_1,
                        "EndOfBlock" => end_of_block,
                    };
                    if let Some(rows) = rows {
                        parms.set("Rows", rows);
                    }
                    let empty = image(13, 2, parms, data.to_vec());
                    let (samples, faults) = read(&empty, &Limits::DEFAULT).unwrap();
                    // White, the three bits past the width in each row's last byte 0.
                    let white = [if black_is_1 { 0x00 } else { 0xff }, tail];
                    let at = format!("{data:?}, /Rows {rows:?}, /EndOfBlock {end_of_block}");
                    assert_eq!(samples, white.repeat(2), "{at}");
                    assert_eq!(
                        faults.last(),
                        Some(&Fault::TruncatedFax),
                        "{at}: {faults:?}"
                    );
                }
            }
        }
    }

    /// Rows of 16 pixels coded alone, with no end-of-line codes, a 1 bit black: each row a mark
    /// of its own.
    fn rows_coded_alone(rows: u32) -> (Vec<u8>, Vec<u8>) {
        let samples: Vec<u8> = (0..rows)
            .flat_map(|y| [0x0f_u8 << (y % 4), 0x81 >> (y % 3)])
            .collect();
        let params = Params::new(Coding::Group3, 16, Polarity::BlackIs1).with_rows(rows);
        let mut coded = Vec::new();
        pdf_ccitt::encode(&samples, &params, &mut coded).unwrap();
        (samples, coded)
    }

    #[test]
    fn the_decoders_faults_are_given_to_64_an_image_and_its_rows_read_on() {
        let (samples, coded) = rows_coded_alone(200);
        let parms = |end_of_line: bool| {
            dict! {
                "K" => 0_i64,
                "Columns" => 16_i64,
                "Rows" => 200_i64,
                "BlackIs1" => true,
                "EndOfLine" => end_of_line,
            }
        };
        // As written: no fault.
        let clean = image(16, 200, parms(false), coded.clone());
        assert_eq!(
            read(&clean, &Limits::DEFAULT),
            Ok((samples.clone(), vec![]))
        );

        // Said to have an end-of-line code before each row, it has none after the first: a
        // fault each row, which ends nothing. The first 64 are given, the rest aren't, and the
        // rows are the same.
        let promised = image(16, 200, parms(true), coded);
        let (back, faults) = read(&promised, &Limits::DEFAULT).unwrap();
        assert_eq!(back, samples);
        let first: Vec<Said> = (1..=64)
            .map(|row| Said::Fax(FaultKind::NoEndOfLine, row))
            .collect();
        assert_eq!(said(&faults), first);
    }

    #[test]
    fn damaged_rows_are_replaced_as_damaged_rows_before_error_allows() {
        // Three rows of 8 pixels coded alone, an end-of-line code before each: white 2, black 4,
        // white 2; then ten zeros and a one, which are no code; then white 8; then the last
        // row's own code. pdf-ccitt's own example.
        let coded = vec![0x00, 0x17, 0x6e, 0x00, 0x20, 0x04, 0x00, 0x66, 0x00, 0x20];
        let parms = |rows: i64, damaged: Option<i64>| {
            let mut parms = dict! {
                "K" => 0_i64,
                "Columns" => 8_i64,
                "Rows" => rows,
                "BlackIs1" => true,
                "EndOfLine" => true,
                "EndOfBlock" => false,
            };
            if let Some(damaged) = damaged {
                parms.set("DamagedRowsBeforeError", damaged);
            }
            parms
        };
        // None tolerated: the second row ends the image, the rest white.
        for damaged in [None, Some(0), Some(-1)] {
            let fax = image(8, 3, parms(3, damaged), coded.clone());
            let (samples, faults) = read(&fax, &Limits::DEFAULT).unwrap();
            assert_eq!(samples, [0x3c, 0x00, 0x00], "{damaged:?}");
            let reported = [
                Said::Fax(FaultKind::Code, 1),
                Said::Image(Fault::TruncatedFax),
            ];
            assert_eq!(said(&faults), reported, "{damaged:?}");
        }
        // One or more: the second row is the row before it, said, and the third row is read.
        for damaged in [1, 2, 1 << 40] {
            let fax = image(8, 3, parms(3, Some(damaged)), coded.clone());
            let (samples, faults) = read(&fax, &Limits::DEFAULT).unwrap();
            assert_eq!(samples, [0x3c, 0x3c, 0x00], "{damaged}");
            let reported = [
                Said::Fax(FaultKind::Code, 1),
                Said::Fax(FaultKind::Replaced, 1),
            ];
            assert_eq!(said(&faults), reported, "{damaged}");
        }

        // A damaged first row, then white 2, black 4, white 2: the image's error where none is
        // tolerated, and where one is, a white row in its place, there being none before it.
        let first = bits("000000000001 0000000001 000000000001 0111 011 0111 000000000001");
        let none_tolerated = image(8, 2, parms(2, None), first.clone());
        assert_eq!(
            read(&none_tolerated, &Limits::DEFAULT).err(),
            Some(Error::Codec {
                codec: ImageCodec::CcittFax,
                detail: "bits that are no code word, in row 0 at bit 12".to_string(),
            })
        );
        let one_tolerated = image(8, 2, parms(2, Some(1)), first);
        let (samples, faults) = read(&one_tolerated, &Limits::DEFAULT).unwrap();
        assert_eq!(samples, [0x00, 0x3c]);
        let reported = [
            Said::Fax(FaultKind::Code, 0),
            Said::Fax(FaultKind::Replaced, 0),
        ];
        assert_eq!(said(&faults), reported);
    }

    /// Rows of `columns` pixels, `width` taken of each as an image's rows: cut where they're
    /// wider, white past their end where they're narrower, the bits past `width` 0. A 1 bit is
    /// black where `black_is_1`.
    fn fitted(rows: &[u8], columns: u32, width: u32, black_is_1: bool) -> Vec<u8> {
        let (from, to) = ((columns as usize).div_ceil(8), (width as usize).div_ceil(8));
        let mut out = vec![0_u8; to * (rows.len() / from)];
        for (row, image) in rows.chunks(from).zip(out.chunks_mut(to)) {
            for x in 0..width as usize {
                let bit = if x < columns as usize {
                    row[x / 8] >> (7 - x % 8) & 1
                } else {
                    u8::from(!black_is_1)
                };
                image[x / 8] |= bit << (7 - x % 8);
            }
        }
        out
    }

    #[test]
    fn columns_other_than_the_width_are_cut_or_made_white_to_it() {
        // Two rows coded 8 wide in an image 16 wide, the first ending black: white past it.
        for black_is_1 in [false, true] {
            let polarity = Polarity::from_black_is_1(black_is_1);
            let mut rows = [0b0000_1111, 0b1100_0000];
            if !black_is_1 {
                rows.iter_mut().for_each(|byte| *byte = !*byte);
            }
            let mut coded = Vec::new();
            let params = Params::group4(8, polarity).with_rows(2);
            pdf_ccitt::encode(&rows, &params, &mut coded).unwrap();
            let parms = dict! { "K" => -1_i64, "Columns" => 8_i64, "BlackIs1" => black_is_1 };
            let (samples, faults) = read(&image(16, 2, parms, coded), &Limits::DEFAULT).unwrap();
            let white = if black_is_1 { 0x00 } else { 0xff };
            assert_eq!(samples, [rows[0], white, rows[1], white], "{polarity:?}");
            assert_eq!(faults, []);
        }

        // Narrower and wider by part of a byte and by whole bytes, in each polarity.
        for (columns, width) in [
            (10, 13),
            (13, 10),
            (5, 3),
            (3, 5),
            (9, 24),
            (24, 9),
            (31, 31),
        ] {
            for black_is_1 in [false, true] {
                let polarity = Polarity::from_black_is_1(black_is_1);
                let stride = (columns as usize).div_ceil(8);
                let mut rows: Vec<u8> = (0..4 * stride as u8)
                    .map(|i| i.wrapping_mul(0x5b) ^ 0xa6)
                    .collect();
                // The bits past the decoder's columns are 0, as it gives them.
                if columns % 8 != 0 {
                    for row in rows.chunks_mut(stride) {
                        row[stride - 1] &= !(0xff_u8 >> (columns % 8));
                    }
                }
                let mut coded = Vec::new();
                let params = Params::group4(columns, polarity).with_rows(4);
                pdf_ccitt::encode(&rows, &params, &mut coded).unwrap();
                let parms = dict! {
                    "K" => -1_i64,
                    "Columns" => i64::from(columns),
                    "BlackIs1" => black_is_1,
                };
                let fax = image(width, 4, parms, coded);
                let (samples, faults) = read(&fax, &Limits::DEFAULT).unwrap();
                let at = format!("/Columns {columns}, /Width {width}, {polarity:?}");
                assert_eq!(samples, fitted(&rows, columns, width, black_is_1), "{at}");
                assert_eq!(faults, [], "{at}");
            }
        }
    }

    #[test]
    fn rows_past_the_height_stop_at_it_and_rows_short_of_it_leave_the_rest_white() {
        // Six rows coded, each a mark of its own, in an image four tall.
        let (samples, coded) = {
            let samples: Vec<u8> = (0..6_u8).flat_map(|y| [0x80 >> y, 0x01 << y]).collect();
            let mut coded = Vec::new();
            let params = Params::group4(16, Polarity::BlackIs1).with_rows(6);
            pdf_ccitt::encode(&samples, &params, &mut coded).unwrap();
            (samples, coded)
        };
        // In an image as wide as the rows, and in one wider, each row then decoded into a row of
        // its own.
        for width in [16, 20] {
            let image_rows = |rows: usize| fitted(&samples[..2 * rows], 16, width, true);
            let read_with = |rows: Option<i64>| {
                let mut parms = dict! { "K" => -1_i64, "Columns" => 16_i64, "BlackIs1" => true };
                if let Some(rows) = rows {
                    parms.set("Rows", rows);
                }
                read(&image(width, 4, parms, coded.clone()), &Limits::DEFAULT).unwrap()
            };
            // A count past the height, past the data's rows or not: the image's four rows, and
            // nothing said, as nothing is read past them.
            for rows in [6, 8, i64::MAX] {
                let at = format!("/Width {width}, /Rows {rows}");
                assert_eq!(read_with(Some(rows)), (image_rows(4), vec![]), "{at}");
            }
            // No count is the height's: the rows after it aren't the end-of-block pattern
            // promised.
            let (back, faults) = read_with(None);
            assert_eq!(back, image_rows(4), "/Width {width}");
            let reported = [Said::Fax(FaultKind::DataAfterRows, 4)];
            assert_eq!(said(&faults), reported, "/Width {width}");
            // A count short of it: those rows, then white, and both said.
            let (back, faults) = read_with(Some(2));
            let mut rows = image_rows(2);
            rows.resize(back.len(), 0);
            assert_eq!(back, rows, "/Width {width}");
            let reported = [
                Said::Fax(FaultKind::DataAfterRows, 2),
                Said::Image(Fault::TruncatedFax),
            ];
            assert_eq!(said(&faults), reported, "/Width {width}");
        }
    }
}
