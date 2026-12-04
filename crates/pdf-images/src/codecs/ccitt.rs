//! `CCITTFaxDecode` (ITU-T T.4 / T.6 Group 3 & Group 4) adapter over `pdf-ccitt`: its strict
//! reading under `Rules::Iso`, and under `Rules::Pdfium` PDFium's, the image made of its rows as
//! PDFium makes it.

use pdf_ccitt::Reading as FaxReading;
use pdf_ccitt::{Cap, Coding, DecodeParms, Decoded, Decoder, End, Options, Params};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::{Dict, Resolve, Rules, Value};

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
/// under `Rules::Pdfium` by its reading of PDFium's ([`decode_as_pdfium`]).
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

/// The image's `/DecodeParms` as PDFium reads them: every key an integer
/// ([`integer_for`]), a flag true where that isn't 0, in the order [`decode_parms`] reads them.
/// `/DamagedRowsBeforeError` isn't read, as PDFium's decoder takes none.
fn pdfium_parms<'o, R: Resolve<'o> + Copy>(
    objects: R,
    parms: Option<&Dict>,
) -> Result<DecodeParms, Error> {
    let mut read = DecodeParms::default();
    let Some(d) = parms else {
        return Ok(read);
    };
    let integer = |key: &[u8], absent: i64| -> Result<i64, Error> {
        let absent = i32::try_from(absent).unwrap_or(0);
        integer_for(objects, d, key, absent).map(i64::from)
    };
    let flag = |key: &[u8], absent: bool| -> Result<bool, Error> {
        Ok(integer_for(objects, d, key, i32::from(absent))? != 0)
    };
    read.k = integer(b"K", read.k)?;
    read.end_of_line = flag(b"EndOfLine", read.end_of_line)?;
    read.encoded_byte_align = flag(b"EncodedByteAlign", read.encoded_byte_align)?;
    read.columns = integer(b"Columns", read.columns)?;
    read.rows = integer(b"Rows", read.rows)?;
    read.end_of_block = flag(b"EndOfBlock", read.end_of_block)?;
    read.black_is_1 = flag(b"BlackIs1", read.black_is_1)?;
    Ok(read)
}

/// What PDFium's integer accessor reads of `dict`'s `key` (`GetIntegerFor`): `absent` where the
/// dictionary has no such key; else its value after one reference and no further, 0 for a
/// reference to nothing or to another reference; an integer as PDFium's parser holds it, in 32
/// bits ([`held`]); a real cut toward 0 from its 32-bit float, saturating; `true` 1; and anything
/// else 0. An object that can't be read is the error it is.
///
/// An [`Object`](pdf_objects::Object)'s integer is what its reader made of it, which keeps no
/// sign: `pdf-objects`' parser under `Rules::Pdfium` reads one written with a plus sign past
/// 2,147,483,647 as 0, as PDFium does, where under ISO 32000-2's rules it's the integer written.
fn integer_for<'o, R: Resolve<'o>>(
    objects: R,
    dict: &Dict,
    key: &[u8],
    absent: i32,
) -> Result<i32, Error> {
    let Some(value) = dict.get(key) else {
        return Ok(absent);
    };
    let value = match value.as_reference() {
        Some(id) => match objects.try_resolve(id)? {
            Some(target) if target.as_reference().is_none() => target,
            _ => return Ok(0),
        },
        None => value,
    };
    Ok(match value.value() {
        Value::Integer(n) => held(*n),
        Value::Real(real) => *real as f32 as i32,
        Value::Bool(true) => 1,
        _ => 0,
    })
}

/// An integer as PDFium's parser holds it: one 0 to 4,294,967,295 in 32 bits unsigned, read as
/// signed, so wrapping to below 0 past 2,147,483,647; one below 0 as it is to -2,147,483,648; and
/// past those 0. `pdf-ccitt`'s parameters hold an integer in 32 bits so too, so holding it twice
/// is holding it once.
fn held(n: i64) -> i32 {
    match u32::try_from(n) {
        Ok(unsigned) => unsigned as i32,
        Err(_) => i32::try_from(n).unwrap_or(0),
    }
}

/// A `CCITTFaxDecode` failure, in `detail`'s words.
fn codec_error(detail: String) -> Error {
    Error::Codec {
        codec: ImageCodec::CcittFax,
        detail,
    }
}

/// Under `Rules::Pdfium`, PDFium refuses the fax image's parameters or empty stream.
fn pdfium_refused(detail: impl Into<String>) -> Error {
    Error::Refused {
        codec: ImageCodec::CcittFax,
        detail: detail.into(),
    }
}

/// The decoder's options: an output cap fitted to `height` rows of `params`, a working cap of
/// `working`, `damaged_rows` tolerated, and the reading `rules` name: the strict reading under
/// `Rules::Iso`, PDFium's under any other.
fn fax_options(
    params: &Params,
    height: u32,
    working: usize,
    damaged_rows: u32,
    rules: Rules,
) -> Options {
    let reading = match rules {
        Rules::Iso => FaxReading::Iso,
        _ => FaxReading::Pdfium,
    };
    let caps = pdf_ccitt::Limits::DEFAULT
        .with_rows(params, height)
        .with_working(working);
    Options::new(caps)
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
/// `limits` bound what is made ([`decode_rows`]).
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
    let mut params = Params::from(parms);
    params.columns = columns;
    // A `/Rows` of 0 leaves the height to the data (Table 11), and is read as the image's own, as
    // is one below 0; any count above 0 is the rows the data is said to hold.
    params.rows = Some(params.rows.unwrap_or(height));

    let mut forward = Forward {
        sink,
        place,
        given: 0,
    };
    let rows = decode_rows(
        data,
        &params,
        parms.damaged_rows(),
        Rules::Iso,
        width,
        height,
        limits,
        &mut forward,
    )?;
    ended(&rows.decoded)?;
    if rows.decoded.rows < height {
        forward.sink.fault(place, Fault::TruncatedFax);
    }
    let Rows {
        mut samples,
        image_bytes,
        row_bytes,
        ..
    } = rows;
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

/// Whether the rows a strict decode gave are the image's: at the end-of-block pattern, the rows
/// stated, the data's end, or the image's height of rows (the output cap), they are, as they
/// are after a fault that came once rows had; a fault before any row is an error, and so is any
/// other end.
fn ended(decoded: &Decoded) -> Result<(), Error> {
    match decoded.end {
        End::EndOfBlock | End::Rows | End::Data | End::Cap(Cap::Output) => Ok(()),
        End::Fault(_) if decoded.rows > 0 => Ok(()),
        other => Err(codec_error(other.to_string())),
    }
}

/// `data` decoded as PDFium draws a fax image `width` by `height` (as of chromium/8152), by
/// `pdf-ccitt`'s reading of PDFium's fax decoder and the rules PDFium's image layer keeps around
/// it, under `Rules::Pdfium`:
///
/// - No data is no image ([`Error::Refused`]).
/// - The dictionary is read as PDFium reads it, every key an integer ([`pdfium_parms`]); then
///   [`Params::pdfium`] settles the decoder's parameters, refusing those PDFium makes no decoder
///   of: columns (`/Columns`, or the width where it's 0) or the rows its decoder is made with
///   (`/Rows`, or the height where it's 0 or past 65,535) below 1 or past 65,535. So the limit is
///   on those, not on the image's own size: an image past 65,535 a side is drawn where they're
///   within it. A refusal is no image ([`Error::Refused`]).
/// - A decoder's row of fewer bytes than the image's row is no image ([`Error::Refused`]).
/// - The decoder is asked for the image's height of rows, whatever `/Rows` counts, each cut to
///   the image's width, or white from where it ends, as under ISO 32000-2's rules.
/// - No fault ends the decode, so damaged rows are drawn as PDFium draws them; and rows that
///   never came, where the data ended first, are sample 0 under either `/BlackIs1`, and said
///   ([`Fault::TruncatedFax`]). Each fault the reading notes is given to `sink` as
///   [`Fault::Fax`], the first [`MOST_FAULTS`] of them.
///
/// `limits` bound what is made ([`decode_rows`]).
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
    if data.is_empty() {
        return Err(pdfium_refused("no data"));
    }
    let parms = pdfium_parms(objects, parms)?;
    let params = Params::pdfium(parms, width, height)
        .map_err(|_| pdfium_refused(pdfium_param_refusal(&parms, width, height)))?;
    let row_bytes = (width as usize).div_ceil(8);
    if params.stride() < row_bytes {
        return Err(pdfium_refused(format!(
            "/Columns ({}) codes rows of fewer bytes than the image's width ({width})",
            params.columns
        )));
    }

    let mut forward = Forward {
        sink,
        place,
        given: 0,
    };
    let rows = decode_rows(
        data,
        &params,
        0,
        Rules::Pdfium,
        width,
        height,
        limits,
        &mut forward,
    )?;
    match rows.decoded.end {
        End::Rows | End::Data | End::Cap(Cap::Output) => {}
        other => return Err(codec_error(other.to_string())),
    }
    if rows.decoded.rows < height {
        forward.sink.fault(place, Fault::TruncatedFax);
    }
    let Rows {
        mut samples,
        image_bytes,
        row_bytes,
        ..
    } = rows;
    samples.resize(image_bytes, 0);
    Ok(SampleData::Packed {
        bpc: 1,
        stride: row_bytes,
        data: samples,
    })
}

/// Which key and value made [`Params::pdfium`] refuse `parms` for an image `width` by `height`
/// (`parms` having already been held in signed 32 bits by [`pdfium_parms`]).
fn pdfium_param_refusal(parms: &DecodeParms, width: u32, height: u32) -> String {
    if parms.columns == 0 && !(1..=65_535).contains(&width) {
        format!("/Width ({width}) outside PDFium's fax limit (1..=65535)")
    } else if parms.columns != 0 && !(1..=65_535).contains(&parms.columns) {
        format!(
            "/Columns ({}) outside PDFium's fax limit (1..=65535)",
            parms.columns
        )
    } else if parms.rows < 0 {
        format!(
            "/Rows ({}) outside PDFium's fax limit (1..=65535)",
            parms.rows
        )
    } else if parms.rows > 65_535 {
        debug_assert!(!(1..=65_535).contains(&height));
        format!(
            "/Rows ({}) and /Height ({height}) outside PDFium's fax limit (1..=65535)",
            parms.rows
        )
    } else {
        debug_assert_eq!(parms.rows, 0);
        debug_assert!(!(1..=65_535).contains(&height));
        format!("/Height ({height}) outside PDFium's fax limit (1..=65535)")
    }
}

/// The rows a decode gave, as the image's.
struct Rows {
    /// Each row that came, the image's width of it, the bits past the width 0.
    samples: Vec<u8>,
    /// What the decode came to.
    decoded: Decoded,
    /// The bytes all of the image's rows take.
    image_bytes: usize,
    /// The bytes an image's row takes.
    row_bytes: usize,
}

/// `data` decoded under `params` by the reading `rules` name, `damaged_rows` tolerated, into an
/// image `width` by `height`: where the decoder's columns are the width, its rows are the
/// image's, given straight into its samples; else each is decoded into a row of the decoder's,
/// then cut to the width, or made white from where it ends ([`fit`]). No more than the image's
/// height of rows is decoded: the output cap is that many of the decoder's rows. The decoder's
/// faults go to `forward`.
///
/// `limits` bound what is made: the columns are held to [`Limits::max_width`], and to
/// [`Limits::max_sample_bytes`] the image's bytes with what the decode holds beside them, each
/// before anything is allocated: the decoder's own row where `/Columns` isn't the width, and the
/// most the decoder's working rows can come to under the working cap it's given, which holds a
/// row's every change ([`working_rows`]). So no row has more changes than its cap allows, and
/// the decoder's own default, 16 MiB, bounds nothing here: a row of more than 2,097,152 changes
/// is read where `limits` let the image through.
#[allow(clippy::too_many_arguments)]
fn decode_rows<S>(
    data: &[u8],
    params: &Params,
    damaged_rows: u32,
    rules: Rules,
    width: u32,
    height: u32,
    limits: &Limits,
    forward: &mut Forward<'_, S>,
) -> Result<Rows, Error>
where
    S: Sink<Fault> + ?Sized,
{
    let columns = params.columns;
    if columns > limits.max_width {
        return Err(Error::Limit {
            kind: LimitKind::Width,
            value: u64::from(columns),
            max: u64::from(limits.max_width),
        });
    }

    // The image's rows; where the decoder's rows aren't the image's, a row of the decoder's to
    // paint each into; and the decoder's working rows. The sum is within a `usize`, so each of
    // its parts is.
    let row_bytes = (width as usize).div_ceil(8);
    let scratch = if columns == width { 0 } else { params.stride() };
    let (working, held) = working_rows(params, damaged_rows, rules);
    let beside = (scratch as u64).saturating_add(held);
    let bytes = check_sample_budget(
        (row_bytes as u64 * u64::from(height)).saturating_add(beside),
        limits,
    )?;
    let image_bytes = bytes - beside as usize;

    // The image's height of the decoder's rows at the most, so that a `/Rows` past the height
    // stops at it, without overflowing `usize` on 32-bit targets.
    let options = fax_options(params, height, working as usize, damaged_rows, rules);
    let mut samples = Vec::with_capacity(image_bytes);
    let decoded = if scratch == 0 {
        pdf_ccitt::decode_into_with(data, params, &options, &mut samples, forward)
            .map_err(|refused| codec_error(refused.to_string()))?
    } else {
        let black_is_1 = params.polarity.black_is_1();
        let mut row = vec![0_u8; scratch];
        let mut decoder = Decoder::with_sink(data, params, &options, forward)
            .map_err(|refused| codec_error(refused.to_string()))?;
        while let Some(given) = decoder.next_row() {
            given
                .paint(&mut row)
                .map_err(|wrong| codec_error(wrong.to_string()))?;
            let at = samples.len();
            samples.resize(at + row_bytes, 0);
            fit(&row, columns, &mut samples[at..], width, black_is_1);
        }
        decoder.finish()
    };
    Ok(Rows {
        samples,
        decoded,
        image_bytes,
        row_bytes,
    })
}

/// What the decoder's working rows can come to for `params`, in bytes: the working cap to give it,
/// and the most it holds under that cap. The decoder keeps two rows as their changes, 4 bytes a
/// change and no more changes in a row than it has columns, so the cap is 8 bytes a column
/// (256 KiB at the default 32,768 columns), which no row can pass; and where `damaged_rows`
/// applies—under `Rules::Iso` in Group 3 with `/EndOfLine` (ISO 32000-2, Table 11)—it can keep a
/// third row, 4 bytes a column more. It allocates them as rows need them, so most images are
/// decoded in far less; for the moment a row's room grows it can hold as much again as it grows
/// from, as any buffer that grows.
fn working_rows(params: &Params, damaged_rows: u32, rules: Rules) -> (u64, u64) {
    let working = 8 * u64::from(params.columns);
    let tolerant = damaged_rows > 0
        && params.end_of_line
        && !matches!(params.coding, Coding::Group4)
        && matches!(rules, Rules::Iso);
    let third = if tolerant { working / 2 } else { 0 };
    (working, working + third)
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

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use pdf_ccitt::{Coding, FaultKind, Params, Polarity};
    use pdf_objects::fault::Place;
    use pdf_objects::{
        Dict, Object, ObjectId, Resolve, Stream, Unreadable, Why, WithStreams, dict,
    };

    use super::integer_for;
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
        read_under(&DecodeOptions::ISO, image, limits)
    }

    /// `image`'s samples under PDFium's rules and the default limits, as [`read`] has them.
    fn read_as_pdfium(image: &Stream) -> Result<(Vec<u8>, Vec<Fault>), Error> {
        read_under(&DecodeOptions::PDFIUM, image, &Limits::DEFAULT)
    }

    /// `image`'s samples under `options` and `limits`, as [`read`] has them.
    fn read_under(
        options: &DecodeOptions<'_>,
        image: &Stream,
        limits: &Limits,
    ) -> Result<(Vec<u8>, Vec<Fault>), Error> {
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
        let mut faults: Vec<(Place, Fault)> = Vec::new();
        let heard =
            crate::decode_stream_raw_with(objects, image, None, options, limits, &mut faults);
        let quiet = crate::decode_stream_raw_with(objects, image, None, options, limits, &mut ());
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
            // The decoder's words after the filter's name, as a sink's caller shows them: the
            // whole message, so the decoder's fault isn't its source too.
            assert_eq!(
                Fault::Fax(code).to_string(),
                "CCITTFaxDecode data: bits that are no code word, in row 2 at bit 26"
            );
            assert!(std::error::Error::source(&Fault::Fax(code)).is_none());
            assert_eq!(Fault::from(code), Fault::Fax(code));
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

    /// The objects `integer_for` follows a reference into: 1 0 R is 7, 2 0 R a reference to 1 0
    /// R, and 3 0 R can't be read; any other is nothing.
    struct Objects(BTreeMap<ObjectId, Object>);

    impl<'o> Resolve<'o> for &'o Objects {
        fn resolve(&self, id: ObjectId) -> Option<&'o Object> {
            self.0.get(&id)
        }

        fn try_resolve(&self, id: ObjectId) -> Result<Option<&'o Object>, Unreadable> {
            if id == ObjectId::new(3, 0) {
                return Err(Unreadable::new(id, Why::Damaged, "a damaged object"));
            }
            Ok(self.resolve(id))
        }
    }

    #[test]
    fn integer_for_reads_a_value_as_pdfiums_integer_accessor_does() {
        let objects = Objects(BTreeMap::from([
            (ObjectId::new(1, 0), Object::from(7_i64)),
            (ObjectId::new(2, 0), Object::reference(1)),
        ]));
        let objects = &objects;
        let cases: [(Object, i32); 23] = [
            // An integer, held in 32 bits.
            (Object::from(0_i64), 0),
            (Object::from(65_535_i64), 65_535),
            (Object::from(-1_i64), -1),
            (Object::from(i64::from(i32::MIN)), i32::MIN),
            (Object::from(i64::from(i32::MAX) + 1), i32::MIN),
            (Object::from(i64::from(u32::MAX)), -1),
            (Object::from(1_i64 << 32), 0),
            (Object::from(i64::from(i32::MIN) - 1), 0),
            (Object::from(i64::MAX), 0),
            (Object::from(i64::MIN), 0),
            // A real, cut toward 0, saturating.
            (Object::from(3.9_f64), 3),
            (Object::from(-3.9_f64), -3),
            (Object::from(-0.5_f64), 0),
            (Object::from(-1.0_f64), -1),
            (Object::from(1e20_f64), i32::MAX),
            (Object::from(-1e20_f64), i32::MIN),
            // `true` 1, and anything else 0.
            (Object::from(true), 1),
            (Object::from(false), 0),
            (Object::name("Columns"), 0),
            (Object::null(), 0),
            // A reference followed once: to an integer, to another reference, to nothing.
            (Object::reference(1), 7),
            (Object::reference(2), 0),
            (Object::reference(9), 0),
        ];
        for (value, integer) in cases {
            let at = format!("{value:?}");
            let parms = dict! { "Columns" => value };
            assert_eq!(
                integer_for(objects, &parms, b"Columns", 1728),
                Ok(integer),
                "{at}"
            );
        }
        // Absent, the default; and an object that can't be read, the error it is.
        assert_eq!(integer_for(objects, &dict! {}, b"Columns", 1728), Ok(1728));
        let locked = dict! { "Columns" => Object::reference(3) };
        assert!(matches!(
            integer_for(objects, &locked, b"Columns", 1728),
            Err(Error::Unreadable(_))
        ));
    }

    /// `rows`, `columns` wide, in `polarity`, coded in Group 4 with no end-of-block pattern.
    fn group4(rows: &[u8], columns: u32, polarity: Polarity) -> Vec<u8> {
        let stride = (columns as usize).div_ceil(8);
        let params = Params::group4(columns, polarity)
            .with_rows((rows.len() / stride) as u32)
            .with_end_of_block(false);
        let mut coded = Vec::new();
        pdf_ccitt::encode(rows, &params, &mut coded).unwrap();
        coded
    }

    #[test]
    fn under_pdfium_rules_the_dictionary_is_read_as_integers() {
        // Two rows 16 wide in Group 4, a 1 bit black.
        let rows = [0x0f, 0xf0, 0x81, 0x18];
        let coded = group4(&rows, 16, Polarity::BlackIs1);
        // `/K` a real cut to -1, `/BlackIs1` the integer 1, `/Columns` a real cut to 16:
        // Group 4, black 1, 16 columns, where read as absent each is Group 3, white 1, 1,728.
        let parms = dict! {
            "K" => -1.9_f64,
            "Columns" => 16.7_f64,
            "BlackIs1" => 1_i64,
        };
        let fax = image(16, 2, parms, coded.clone());
        assert_eq!(read_as_pdfium(&fax), Ok((rows.to_vec(), vec![])));
        // `/BlackIs1` a real cut to 0 and the integer 0: white 1.
        for black_is_1 in [Object::from(0.9_f64), Object::from(0_i64)] {
            let parms = dict! { "K" => -1_i64, "Columns" => 16_i64, "BlackIs1" => black_is_1 };
            let fax = image(16, 2, parms, group4(&rows, 16, Polarity::WhiteIs1));
            assert_eq!(read_as_pdfium(&fax), Ok((rows.to_vec(), vec![])));
        }
        // `/Columns` -1 as 32 bits hold it, 2^32 - 1: no decoder, so no image, naming the
        // offending key and signed 32-bit value.
        let parms = dict! { "K" => -1_i64, "Columns" => i64::from(u32::MAX), "BlackIs1" => true };
        assert_eq!(
            read_as_pdfium(&image(16, 2, parms, coded.clone())).err(),
            Some(Error::Refused {
                codec: ImageCodec::CcittFax,
                detail: "/Columns (-1) outside PDFium's fax limit (1..=65535)".to_string(),
            })
        );

        // Every `Params::pdfium` refusal names the exact key and value that put the decoder's
        // dimensions outside `1..=65535`, while `/Rows` past 65,535 with a valid `/Height` falls
        // back to `/Height` and decodes.
        let mut raised = Limits::DEFAULT;
        raised.max_width = 70_000;
        raised.max_height = 70_000;
        let read_raised = |fax: &Stream| {
            let objects = BTreeMap::new();
            let streams = WithStreams::new(&objects, |id, _| {
                Err(Unreadable::new(id, Why::Damaged, "no indirect streams"))
            });
            crate::decode_stream_raw(streams, fax, None, &DecodeOptions::PDFIUM, &raised)
        };
        let fallback =
            dict! { "K" => -1_i64, "Columns" => 16_i64, "Rows" => 70_000_i64, "BlackIs1" => true };
        assert!(read_raised(&image(16, 2, fallback, coded.clone())).is_ok());

        for (width, height, parms, expected) in [
            (
                65_536,
                2,
                dict! { "K" => -1_i64, "Columns" => 0_i64 },
                "/Width (65536) outside PDFium's fax limit (1..=65535)",
            ),
            (
                16,
                2,
                dict! { "K" => -1_i64, "Columns" => 70_000_i64 },
                "/Columns (70000) outside PDFium's fax limit (1..=65535)",
            ),
            (
                16,
                2,
                dict! { "K" => -1_i64, "Columns" => 16_i64, "Rows" => -1_i64 },
                "/Rows (-1) outside PDFium's fax limit (1..=65535)",
            ),
            (
                16,
                65_536,
                dict! { "K" => -1_i64, "Columns" => 16_i64, "Rows" => 70_000_i64 },
                "/Rows (70000) and /Height (65536) outside PDFium's fax limit (1..=65535)",
            ),
            (
                16,
                65_536,
                dict! { "K" => -1_i64, "Columns" => 16_i64, "Rows" => 0_i64 },
                "/Height (65536) outside PDFium's fax limit (1..=65535)",
            ),
        ] {
            assert_eq!(
                read_raised(&image(width, height, parms, coded.clone())).err(),
                Some(Error::Refused {
                    codec: ImageCodec::CcittFax,
                    detail: expected.to_string(),
                }),
                "{expected}"
            );
        }
    }

    #[test]
    fn under_pdfium_rules_no_data_or_a_row_short_of_the_width_is_no_image() {
        let no_image = |detail: &str| {
            Some(Error::Refused {
                codec: ImageCodec::CcittFax,
                detail: detail.to_string(),
            })
        };
        // No data at all.
        let parms = dict! { "K" => -1_i64, "Columns" => 16_i64 };
        assert_eq!(
            read_as_pdfium(&image(16, 2, parms, vec![])).err(),
            no_image("no data")
        );

        // The decoder's rows a byte short of the image's: 8 columns in an image 16 wide, and 16
        // in one 17 wide.
        for (columns, width) in [(8, 16), (16, 17), (1, 9)] {
            let parms = dict! { "K" => -1_i64, "Columns" => i64::from(columns) };
            let coded = group4(
                &vec![0xff; 2 * (columns as usize).div_ceil(8)],
                columns,
                Polarity::WhiteIs1,
            );
            let detail = format!(
                "/Columns ({columns}) codes rows of fewer bytes than the image's width ({width})"
            );
            assert_eq!(
                read_as_pdfium(&image(width, 2, parms, coded)).err(),
                no_image(&detail),
                "/Columns {columns}, /Width {width}"
            );
        }

        // Rows of as many bytes, narrower within the last: the columns past them white, as
        // under ISO 32000-2's rules, in each polarity.
        for black_is_1 in [false, true] {
            let polarity = Polarity::from_black_is_1(black_is_1);
            let mut rows = [0b1010_0000, 0b0100_0000];
            if !black_is_1 {
                rows.iter_mut().for_each(|byte| *byte = !*byte & 0xf8);
            }
            let parms = dict! { "K" => -1_i64, "Columns" => 5_i64, "BlackIs1" => black_is_1 };
            let fax = image(8, 2, parms, group4(&rows, 5, polarity));
            let (samples, faults) = read_as_pdfium(&fax).unwrap();
            assert_eq!(samples, fitted(&rows, 5, 8, black_is_1), "{polarity:?}");
            assert_eq!(faults, [], "{polarity:?}");
        }
    }

    #[test]
    fn under_pdfium_rules_rows_that_never_came_are_sample_0_in_either_polarity() {
        // Two rows coded in an image four tall, in each polarity, and with a `/Rows` of 2, which
        // doesn't end the image: the two rows, then two of sample 0, said.
        for black_is_1 in [false, true] {
            let polarity = Polarity::from_black_is_1(black_is_1);
            let rows = [0x3c, 0x0f, 0xc3, 0xf0];
            for stated in [None, Some(2_i64)] {
                let mut parms = dict! {
                    "K" => -1_i64,
                    "Columns" => 16_i64,
                    "BlackIs1" => black_is_1,
                    "EndOfBlock" => false,
                };
                if let Some(stated) = stated {
                    parms.set("Rows", stated);
                }
                let fax = image(16, 4, parms, group4(&rows, 16, polarity));
                let (samples, faults) = read_as_pdfium(&fax).unwrap();
                let at = format!("{polarity:?}, /Rows {stated:?}");
                assert_eq!(samples, [0x3c, 0x0f, 0xc3, 0xf0, 0, 0, 0, 0], "{at}");
                assert_eq!(
                    faults.last(),
                    Some(&Fault::TruncatedFax),
                    "{at}: {faults:?}"
                );
            }
        }

        // A row narrower than the image, black, in an image three tall: the row that came is
        // white past its end, those that never came are 0 throughout.
        let row = [0x00, 0x00];
        let parms = dict! { "K" => -1_i64, "Columns" => 13_i64, "EndOfBlock" => false };
        let fax = image(16, 3, parms, group4(&row, 13, Polarity::WhiteIs1));
        let (samples, _) = read_as_pdfium(&fax).unwrap();
        assert_eq!(samples, [0x00, 0x07, 0x00, 0x00, 0x00, 0x00]);
    }

    #[test]
    fn under_pdfium_rules_a_fault_ends_nothing_and_is_given() {
        // pdf-ccitt's damaged block: under ISO 32000-2's rules the third row's fault ends the
        // image; under PDFium's the decode reads on, the third row as far as its codes went.
        let parms = dict! { "K" => -1_i64, "Columns" => 16_i64, "Rows" => 3_i64 };
        let damaged = image(16, 3, parms, DAMAGED.to_vec());
        let (samples, faults) = read_as_pdfium(&damaged).unwrap();
        assert_eq!(samples.len(), 6);
        assert_eq!(&samples[..4], [0xff, 0xff, 0xc3, 0xf0]);
        assert!(
            faults
                .iter()
                .any(|fault| matches!(fault, Fault::Fax(fax) if fax.kind == FaultKind::Code)),
            "{faults:?}"
        );

        // Rows each coded a column short of `/Columns`: a fault each row, which ends nothing,
        // the faults given to 64 an image, as under ISO 32000-2's rules.
        let (_, coded) = rows_coded_alone(200);
        let parms = dict! { "K" => 0_i64, "Columns" => 17_i64, "Rows" => 200_i64 };
        let (back, faults) = read_as_pdfium(&image(17, 200, parms, coded)).unwrap();
        assert_eq!(back.len(), 3 * 200);
        assert_eq!(faults.len(), 64, "{:?}", said(&faults[..4]));
    }
}
