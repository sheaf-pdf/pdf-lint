//! `JBIG2Decode` (ITU-T T.88 / ISO/IEC 14492) adapter over `hayro-jbig2`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};

use hayro_jbig2::{DecodeSettings, File, Globals, Page};
use pdf_objects::fault::{Place, Sink};
use pdf_objects::limits::Budget;
use pdf_objects::{Data, Dict, Resolve, Rules, Streams, Why};

use crate::error::Error;
use crate::fault::Fault;
use crate::header::{ImageCodec, Reading, check_dimensions};
use crate::limits::{charge, fits, past_stream};
use crate::samples::SampleData;

const JBIG2_FILE_HEADER: [u8; 8] = [0x97, 0x4A, 0x42, 0x32, 0x0D, 0x0A, 0x1A, 0x0A];

pub(crate) struct Jbig2Decoded {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) samples: SampleData,
}

/// Decodes a `JBIG2Decode` stream (and optional `/JBIG2Globals` stream) into 1-bit packed
/// [`SampleData`].
///
/// Per ISO 32000-2 §7.4.7, foreground (black) pixels are stored as bit `0` and background (white)
/// pixels are stored as bit `1`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn decode_jbig2<'o, O, S>(
    objects: O,
    data: &[u8],
    parms: Option<&Dict>,
    dict_width: u32,
    dict_height: u32,
    rules: Rules,
    budget: &mut Budget,
    place: Place,
    sink: &mut S,
) -> Result<Jbig2Decoded, Error>
where
    O: Resolve<'o> + Streams + Copy,
    S: Sink<Fault> + ?Sized,
{
    let globals_bytes: Option<Cow<'_, [u8]>> = match parms.and_then(|d| d.get(b"JBIG2Globals")) {
        None => None,
        Some(raw) => {
            // The globals' stream reached as the rules reach a value: by PDFium's as
            // `GetStreamFor` reaches it, through one reference; by ISO 32000-2's through its
            // chain. None where it reaches no stream.
            let reading = Reading {
                objects,
                rules,
                place,
            };
            let stream_id = match raw.as_reference() {
                Some(id) => reading
                    .object(id, sink)?
                    .filter(|(_, object)| object.as_stream().is_some())
                    .map(|(id, _)| id),
                None => None,
            };
            if raw.as_reference().is_some() && stream_id.is_none() {
                None
            } else if let Some(id) = stream_id {
                // Within what's left of the budget's memory and its `stream_bytes`, past the one
                // the budget runs out, and past the other the stream doesn't read, as a stream
                // past a cap.
                let limit = budget.stream_limit();
                let globals = match objects.decoded(id, limit) {
                    Ok(bytes) if bytes.len() > limit => return Err(past_stream(budget)),
                    Ok(bytes) => bytes,
                    Err(u)
                        if u.why == Why::Limit
                            && budget.memory_remaining() <= budget.stream_bytes() =>
                    {
                        return Err(past_stream(budget));
                    }
                    Err(u) => return Err(Error::Unreadable(u)),
                };
                charge(globals.len() as u64, budget)?;
                Some(globals)
            } else if let Some(stream) = raw.as_stream() {
                match &stream.data {
                    Data::Bytes(bytes) => {
                        let _ = fits(bytes.len() as u64, budget)?;
                        Some(Cow::Borrowed(bytes.as_slice()))
                    }
                    _ => None,
                }
            } else {
                None
            }
        }
    };

    let mut precheck = Jbig2PrecheckState::default();
    if let Some(bytes) = globals_bytes.as_deref()
        && !bytes.is_empty()
    {
        validate_jbig2_segments(bytes, false, budget, &mut precheck)?;
    }
    validate_jbig2_segments(
        data,
        data.starts_with(&JBIG2_FILE_HEADER),
        budget,
        &mut precheck,
    )?;

    let settings = DecodeSettings { strict: false };

    let run = catch_unwind(AssertUnwindSafe(|| -> Result<Jbig2Decoded, Error> {
        let parsed_globals = match &globals_bytes {
            Some(bytes) if !bytes.is_empty() => {
                Some(Globals::new(bytes, &settings).map_err(|e| Error::Codec {
                    codec: ImageCodec::Jbig2,
                    detail: format!("JBIG2Globals decode failed: {}", super::words(&e)),
                })?)
            }
            _ => None,
        };

        if data.starts_with(&JBIG2_FILE_HEADER) {
            let file = File::new(data, &settings).map_err(|e| Error::Codec {
                codec: ImageCodec::Jbig2,
                detail: super::words(&e),
            })?;
            let page = file.page(0).ok_or_else(|| Error::Codec {
                codec: ImageCodec::Jbig2,
                detail: "JBIG2 file contains no pages".to_string(),
            })?;
            decode_page(&page, budget)
        } else {
            let page =
                Page::new_embedded(data, parsed_globals.as_ref(), &settings).map_err(|e| {
                    Error::Codec {
                        codec: ImageCodec::Jbig2,
                        detail: super::words(&e),
                    }
                })?;
            decode_page(&page, budget)
        }
    }));

    let decoded = match run {
        Ok(res) => res?,
        Err(_) => {
            return Err(Error::Codec {
                codec: ImageCodec::Jbig2,
                detail: "internal JBIG2 decoder panic caught".to_string(),
            });
        }
    };

    if decoded.width != dict_width || decoded.height != dict_height {
        sink.fault(place, Fault::DimensionMismatch);
    }

    Ok(decoded)
}

fn decode_page(page: &Page<'_>, budget: &mut Budget) -> Result<Jbig2Decoded, Error> {
    let w = page.width();
    let h = page.height();
    check_dimensions(w, h)?;

    let stride = (w as usize).div_ceil(8);
    let total_bytes = charge((stride as u64) * u64::from(h), budget)?;
    let mut writer = PackedJbig2Sink {
        width: w,
        stride,
        row: 0,
        col: 0,
        data: vec![0_u8; total_bytes],
    };

    page.decode(&mut writer).map_err(|e| Error::Codec {
        codec: ImageCodec::Jbig2,
        detail: super::words(&e),
    })?;

    Ok(Jbig2Decoded {
        width: w,
        height: h,
        samples: SampleData::Packed {
            bpc: 1,
            stride,
            data: writer.data,
        },
    })
}

struct PackedJbig2Sink {
    width: u32,
    stride: usize,
    row: usize,
    col: u32,
    data: Vec<u8>,
}

impl hayro_jbig2::Decoder for PackedJbig2Sink {
    #[inline]
    fn push_pixel(&mut self, black: bool) {
        if self.col < self.width {
            let row_start = self.row * self.stride;
            if row_start < self.data.len() {
                // ISO 32000-2 §7.4.7: `0` = foreground (black), `1` = background (white).
                if !black {
                    let byte_idx = row_start + (self.col as usize >> 3);
                    let shift = 7 - (self.col & 7);
                    self.data[byte_idx] |= 1_u8 << shift;
                }
            }
            self.col += 1;
        }
    }

    #[inline]
    fn push_pixel_chunk(&mut self, black: bool, chunk_count: u32) {
        let pixels = chunk_count.saturating_mul(8);
        let avail = self.width.saturating_sub(self.col);
        let take_chunks = (pixels.min(avail) / 8) as usize;
        if take_chunks > 0 {
            let row_start = self.row * self.stride;
            let byte_offset = row_start + (self.col as usize >> 3);
            if byte_offset + take_chunks <= self.data.len() {
                let fill = if black { 0x00_u8 } else { 0xFF_u8 };
                self.data[byte_offset..byte_offset + take_chunks].fill(fill);
            }
            self.col += (take_chunks as u32) * 8;
        }
    }

    #[inline]
    fn next_line(&mut self) {
        self.row += 1;
        self.col = 0;
    }
}

/// Upper bound on segment count scanned in a single JBIG2 file or stream.
const MAX_JBIG2_SEGMENTS: usize = 16_384;

/// The most pixels a bitmap `hayro-jbig2` is given to make may have, a page's, a region's, a
/// halftone grid's or a pattern dictionary's, and the most instances a text region may place: a
/// number of ours (kind 4, as [`pdf_objects::limits`] has the kinds), checked before decoding
/// since the decoder allocates them itself. What each comes to in bytes fits the budget too.
const BITMAP_PIXELS: u64 = 128 << 20;

/// Upper bound on cumulative decoded region pixels as a multiple of [`BITMAP_PIXELS`].
const MAX_REGION_PIXEL_MULTIPLE: u64 = 16;

/// Upper bound on total symbols matching `hayro-jbig2`'s `MAX_SYMBOLS`.
const MAX_JBIG2_SYMBOLS: u64 = 1 << 20;

#[derive(Default)]
struct Jbig2PrecheckState {
    exported_symbols: HashMap<u32, u64>,
    total_new_symbols: u64,
    total_region_pixels: u64,
}

struct ParsedSegmentHeader {
    number: u32,
    seg_type: u8,
    referred: Vec<u32>,
    data_length: Option<usize>,
}

/// Validates JBIG2 segment headers against [`BITMAP_PIXELS`], `budget` and ITU-T T.88 invariants
/// before handing untrusted bytes to `hayro-jbig2`.
///
/// `hayro-jbig2 0.4` allocates region, pattern, halftone, and symbol bitmaps up to `u16::MAX` per
/// side and up to `1 << 20` symbols inside `Globals::new` / `Page::decode` without consulting
/// `pdf-images`'s budget. Checking segment headers up front catches oversized pages/regions,
/// impossible symbol export counts, and MQ arithmetic symbol-count amplification before decoding.
fn validate_jbig2_segments(
    data: &[u8],
    standalone: bool,
    budget: &Budget,
    state: &mut Jbig2PrecheckState,
) -> Result<(), Error> {
    let mut pos = 0_usize;
    let mut sequential = true;

    if standalone {
        if data.len() < JBIG2_FILE_HEADER.len() + 1 {
            return Ok(());
        }
        let flags = data[JBIG2_FILE_HEADER.len()];
        if flags & 0xF0 != 0 {
            return Ok(());
        }
        sequential = flags & 0x01 != 0;
        let unknown_pages = flags & 0x02 != 0;
        pos = JBIG2_FILE_HEADER.len() + 1;
        if !unknown_pages {
            if pos + 4 > data.len() {
                return Ok(());
            }
            pos += 4;
        }
    }

    let mut segments: Vec<(ParsedSegmentHeader, &[u8])> = Vec::new();
    if sequential {
        while pos < data.len() {
            if segments.len() >= MAX_JBIG2_SEGMENTS {
                return Err(Error::Codec {
                    codec: ImageCodec::Jbig2,
                    detail: "JBIG2 stream exceeds segment count limit".to_string(),
                });
            }
            let Some(header) = parse_segment_header(data, &mut pos) else {
                break;
            };
            let is_eof = header.seg_type == 51;
            let seg_data = match header.data_length {
                Some(len) => {
                    let Some(end) = pos.checked_add(len) else {
                        break;
                    };
                    if end > data.len() {
                        break;
                    }
                    let slice = &data[pos..end];
                    pos = end;
                    slice
                }
                None => {
                    if header.seg_type != 38 && header.seg_type != 39 {
                        break;
                    }
                    let Some((slice, row_count)) = scan_unknown_length_generic(&data[pos..]) else {
                        break;
                    };
                    if u64::from(row_count) > BITMAP_PIXELS {
                        return Err(past_pixels("region rows", u64::from(row_count)));
                    }
                    pos += slice.len();
                    slice
                }
            };
            segments.push((header, seg_data));
            if is_eof {
                break;
            }
        }
    } else {
        let mut headers = Vec::new();
        while pos < data.len() {
            if headers.len() >= MAX_JBIG2_SEGMENTS {
                return Err(Error::Codec {
                    codec: ImageCodec::Jbig2,
                    detail: "JBIG2 file exceeds segment count limit".to_string(),
                });
            }
            let Some(header) = parse_segment_header(data, &mut pos) else {
                return Ok(());
            };
            let is_eof = header.seg_type == 51;
            headers.push(header);
            if is_eof {
                break;
            }
        }
        for header in headers {
            let Some(len) = header.data_length else {
                return Ok(());
            };
            let Some(end) = pos.checked_add(len) else {
                return Ok(());
            };
            if end > data.len() {
                return Ok(());
            }
            let slice = &data[pos..end];
            pos = end;
            segments.push((header, slice));
        }
    }

    if standalone {
        segments.sort_by_key(|(h, _)| h.number);
    }

    for (header, seg_data) in &segments {
        check_segment_limits(header, seg_data, budget, state)?;
    }
    Ok(())
}

fn parse_segment_header(data: &[u8], pos: &mut usize) -> Option<ParsedSegmentHeader> {
    let number = read_u32_be(data, pos)?;
    let flags = read_u8(data, pos)?;
    let seg_type = flags & 0x3F;
    let page_assoc_long = flags & 0x40 != 0;

    let count_and_retention = read_u8(data, pos)?;
    let short_count = (count_and_retention >> 5) & 0x07;
    if short_count == 5 || short_count == 6 {
        return None;
    }
    let referred_count = if short_count < 7 {
        usize::from(short_count)
    } else {
        let rest = read_slice(data, pos, 3)?;
        let count =
            u32::from_be_bytes([count_and_retention & 0x1F, rest[0], rest[1], rest[2]]) as usize;
        let retention_bytes = count.checked_add(1)?.div_ceil(8);
        skip_bytes(data, pos, retention_bytes)?;
        count
    };

    let number_size = if number <= 256 {
        1_usize
    } else if number <= 65_536 {
        2
    } else {
        4
    };
    let numbers_bytes = read_slice(data, pos, referred_count.checked_mul(number_size)?)?;
    let mut referred = Vec::with_capacity(referred_count);
    match number_size {
        1 => referred.extend(numbers_bytes.iter().copied().map(u32::from)),
        2 => {
            for &chunk in numbers_bytes.as_chunks::<2>().0 {
                referred.push(u32::from(u16::from_be_bytes(chunk)));
            }
        }
        _ => {
            for &chunk in numbers_bytes.as_chunks::<4>().0 {
                referred.push(u32::from_be_bytes(chunk));
            }
        }
    }

    skip_bytes(data, pos, if page_assoc_long { 4 } else { 1 })?;
    let raw_len = read_u32_be(data, pos)?;
    let data_length = (raw_len != 0xFFFF_FFFF).then_some(raw_len as usize);

    Some(ParsedSegmentHeader {
        number,
        seg_type,
        referred,
        data_length,
    })
}

fn scan_unknown_length_generic(rest: &[u8]) -> Option<(&[u8], u32)> {
    let flags = *rest.get(17)?;
    let uses_mmr = (flags & 1) != 0;
    let at_bytes = match (uses_mmr, (flags >> 1) & 0x03, (flags & 0x10) != 0) {
        (true, _, _) => 0,
        (false, 0, false) => 8,
        (false, 0, true) => 24,
        (false, _, _) => 2,
    };
    let start = 18_usize.checked_add(at_bytes)?;
    if start + 6 > rest.len() {
        return None;
    }
    let marker: [u8; 2] = if uses_mmr { [0x00, 0x00] } else { [0xFF, 0xAC] };
    for offset in start..=rest.len() - 6 {
        if rest[offset..offset + 2] == marker {
            let row_count = u32::from_be_bytes([
                rest[offset + 2],
                rest[offset + 3],
                rest[offset + 4],
                rest[offset + 5],
            ]);
            return Some((&rest[..offset + 6], row_count));
        }
    }
    None
}

fn check_segment_limits(
    header: &ParsedSegmentHeader,
    seg_data: &[u8],
    budget: &Budget,
    state: &mut Jbig2PrecheckState,
) -> Result<(), Error> {
    match header.seg_type {
        // Page Information (T.88 §7.4.8)
        48 => {
            if seg_data.len() >= 8 {
                let w = u32::from_be_bytes([seg_data[0], seg_data[1], seg_data[2], seg_data[3]]);
                let h = u32::from_be_bytes([seg_data[4], seg_data[5], seg_data[6], seg_data[7]]);
                if h != 0xFFFF_FFFF {
                    let pixels = u64::from(w) * u64::from(h);
                    if pixels > BITMAP_PIXELS {
                        return Err(past_pixels("page", pixels));
                    }
                    let stride = u64::from(w).div_ceil(8);
                    let _ = fits(stride.saturating_mul(u64::from(h)), budget)?;
                }
            }
        }
        // Region segments: Text (4, 6, 7), Halftone (20, 22, 23), Generic (36, 38, 39),
        // Generic Refinement (40, 42, 43).
        4 | 6 | 7 | 20 | 22 | 23 | 36 | 38 | 39 | 40 | 42 | 43 => {
            if seg_data.len() >= 17 {
                let w = u32::from_be_bytes([seg_data[0], seg_data[1], seg_data[2], seg_data[3]]);
                let h = u32::from_be_bytes([seg_data[4], seg_data[5], seg_data[6], seg_data[7]]);
                let pixels = u64::from(w) * u64::from(h);
                if pixels > BITMAP_PIXELS {
                    return Err(past_pixels("region", pixels));
                }
                state.total_region_pixels = state.total_region_pixels.saturating_add(pixels);
                let max_total_pixels = BITMAP_PIXELS.saturating_mul(MAX_REGION_PIXEL_MULTIPLE);
                if state.total_region_pixels > max_total_pixels {
                    return Err(past_pixels("regions", state.total_region_pixels));
                }
                let stride = u64::from(w).div_ceil(8);
                let _ = fits(stride.saturating_mul(u64::from(h)), budget)?;

                // Halftone grid dimensions (T.88 §7.4.5.1.2)
                if matches!(header.seg_type, 20 | 22 | 23) && seg_data.len() >= 26 {
                    let gw = u32::from_be_bytes([
                        seg_data[18],
                        seg_data[19],
                        seg_data[20],
                        seg_data[21],
                    ]);
                    let gh = u32::from_be_bytes([
                        seg_data[22],
                        seg_data[23],
                        seg_data[24],
                        seg_data[25],
                    ]);
                    let grid_pixels = u64::from(gw) * u64::from(gh);
                    if grid_pixels > BITMAP_PIXELS {
                        return Err(past_pixels("halftone grid", grid_pixels));
                    }
                }

                // Text region instance count (T.88 §7.4.3.1.4)
                if matches!(header.seg_type, 4 | 6 | 7) && seg_data.len() >= 19 {
                    let tflags = u16::from_be_bytes([seg_data[17], seg_data[18]]);
                    let use_huffman = (tflags & 0x0001) != 0;
                    let use_refinement = (tflags & 0x0002) != 0;
                    let ref_template = (tflags >> 15) & 1;
                    let mut p = 19_usize;
                    if use_huffman {
                        p += 2;
                    }
                    if use_refinement && ref_template == 0 {
                        p += 4;
                    }
                    if p + 4 <= seg_data.len() {
                        let num_instances = u64::from(u32::from_be_bytes([
                            seg_data[p],
                            seg_data[p + 1],
                            seg_data[p + 2],
                            seg_data[p + 3],
                        ]));
                        if num_instances > BITMAP_PIXELS {
                            return Err(past_pixels("text region instances", num_instances));
                        }
                        let max_for_len = (seg_data.len() as u64).saturating_mul(32);
                        if num_instances > max_for_len {
                            return Err(Error::Codec {
                                codec: ImageCodec::Jbig2,
                                detail: format!(
                                    "JBIG2 text region declares {num_instances} instances in {} bytes",
                                    seg_data.len()
                                ),
                            });
                        }
                    }
                }
            }
        }
        // Pattern Dictionary (T.88 §7.4.4)
        16 => {
            if seg_data.len() >= 7 {
                let pw = u64::from(seg_data[1]);
                let ph = u64::from(seg_data[2]);
                let gray_max = u64::from(u32::from_be_bytes([
                    seg_data[3],
                    seg_data[4],
                    seg_data[5],
                    seg_data[6],
                ]));
                let num_patterns = gray_max.saturating_add(1);
                let collective_w = num_patterns.saturating_mul(pw);
                let collective_pixels = collective_w.saturating_mul(ph);
                if collective_pixels > BITMAP_PIXELS {
                    return Err(past_pixels("pattern dictionary", collective_pixels));
                }
                if collective_w > u64::from(u16::MAX) {
                    return Err(Error::Codec {
                        codec: ImageCodec::Jbig2,
                        detail: format!(
                            "JBIG2 pattern dictionary width {collective_w} exceeds 65535"
                        ),
                    });
                }
                let _ = fits(collective_w.div_ceil(8).saturating_mul(ph), budget)?;
            }
        }
        // Symbol Dictionary (T.88 §7.4.2)
        0 if seg_data.len() >= 2 => {
            let sflags = u16::from_be_bytes([seg_data[0], seg_data[1]]);
            let use_huffman = (sflags & 0x0001) != 0;
            let use_refagg = (sflags & 0x0002) != 0;
            let template = (sflags >> 10) & 0x03;
            let ref_template = (sflags >> 12) & 0x01;
            let mut p = 2_usize;
            if !use_huffman {
                p += if template == 0 { 8 } else { 2 };
            }
            if use_refagg && ref_template == 0 {
                p += 4;
            }
            if p + 8 <= seg_data.len() {
                let num_exported = u64::from(u32::from_be_bytes([
                    seg_data[p],
                    seg_data[p + 1],
                    seg_data[p + 2],
                    seg_data[p + 3],
                ]));
                let num_new = u64::from(u32::from_be_bytes([
                    seg_data[p + 4],
                    seg_data[p + 5],
                    seg_data[p + 6],
                    seg_data[p + 7],
                ]));
                let coded = &seg_data[p + 8..];

                // Cap declared new symbols against the effective coded payload length so
                // MQ arithmetic coding cannot spin past EOF / markers decoding thousands of
                // synthetic symbols from a few bytes.
                let max_new_for_coded = if use_huffman {
                    (coded.len() as u64).saturating_mul(4)
                } else {
                    mq_effective_len(coded) as u64
                };
                if num_new > max_new_for_coded {
                    return Err(Error::Codec {
                        codec: ImageCodec::Jbig2,
                        detail: format!(
                            "JBIG2 symbol dictionary declares {num_new} new symbols in {} coded bytes",
                            coded.len()
                        ),
                    });
                }

                // T.88 §6.5.10 / §7.4.2.1.5: exported symbols must come from SDINSYMS U SDNEWSYMS.
                let input_symbols = header
                    .referred
                    .iter()
                    .filter_map(|num| state.exported_symbols.get(num))
                    .copied()
                    .fold(0_u64, u64::saturating_add);
                if num_exported > input_symbols.saturating_add(num_new) {
                    return Err(Error::Codec {
                        codec: ImageCodec::Jbig2,
                        detail: format!(
                            "JBIG2 symbol dictionary exports {num_exported} symbols with only {} available",
                            input_symbols.saturating_add(num_new)
                        ),
                    });
                }

                let max_symbols = BITMAP_PIXELS.min(MAX_JBIG2_SYMBOLS);
                state.total_new_symbols = state.total_new_symbols.saturating_add(num_new);
                if state.total_new_symbols > max_symbols || num_exported > max_symbols {
                    return Err(past_pixels(
                        "symbols",
                        state.total_new_symbols.max(num_exported),
                    ));
                }
                state.exported_symbols.insert(header.number, num_exported);
            }
        }
        _ => {}
    }
    Ok(())
}

/// What a bitmap or a count past [`BITMAP_PIXELS`] is told as: the decoder refusing it.
fn past_pixels(what: &str, count: u64) -> Error {
    Error::Codec {
        codec: ImageCodec::Jbig2,
        detail: format!("JBIG2 {what} of {count} past the {BITMAP_PIXELS} decoded"),
    }
}

/// Returns the byte length of an MQ arithmetic-coded payload up to the first marker code
/// (`0xFF` followed by `0x90..=0xFF`, ITU-T T.88 Annex E.1.1 / G.2), past which the MQ decoder
/// never advances its input pointer.
fn mq_effective_len(coded: &[u8]) -> usize {
    for i in 0..coded.len().saturating_sub(1) {
        if coded[i] == 0xFF && coded[i + 1] > 0x8F {
            return i;
        }
    }
    coded.len()
}

fn read_u8(data: &[u8], pos: &mut usize) -> Option<u8> {
    let b = *data.get(*pos)?;
    *pos += 1;
    Some(b)
}

fn read_u32_be(data: &[u8], pos: &mut usize) -> Option<u32> {
    let s = read_slice(data, pos, 4)?;
    Some(u32::from_be_bytes([s[0], s[1], s[2], s[3]]))
}

fn read_slice<'a>(data: &'a [u8], pos: &mut usize, len: usize) -> Option<&'a [u8]> {
    let end = pos.checked_add(len)?;
    if end > data.len() {
        return None;
    }
    let slice = &data[*pos..end];
    *pos = end;
    Some(slice)
}

fn skip_bytes(data: &[u8], pos: &mut usize, len: usize) -> Option<()> {
    let end = pos.checked_add(len)?;
    if end > data.len() {
        return None;
    }
    *pos = end;
    Some(())
}

#[cfg(test)]
mod tests {
    use pdf_objects::limits::{Bounds, BudgetExhausted};

    use super::*;

    fn symbol_dict_segment(
        seg_num: u32,
        flags: u16,
        num_exported: u32,
        num_new: u32,
        coded: &[u8],
    ) -> Vec<u8> {
        let mut out = Vec::new();
        let use_huffman = (flags & 1) != 0;
        let template = (flags >> 10) & 3;
        let at_len = if use_huffman {
            0
        } else if template == 0 {
            8
        } else {
            2
        };
        let data_len = (2 + at_len + 8 + coded.len()) as u32;
        out.extend_from_slice(&seg_num.to_be_bytes());
        out.push(0x00); // SymbolDictionary, short page assoc
        out.push(0x00); // 0 referred segments
        out.push(0x00); // global
        out.extend_from_slice(&data_len.to_be_bytes());
        out.extend_from_slice(&flags.to_be_bytes());
        out.extend(std::iter::repeat_n(0xFF_u8, at_len));
        out.extend_from_slice(&num_exported.to_be_bytes());
        out.extend_from_slice(&num_new.to_be_bytes());
        out.extend_from_slice(coded);
        out
    }

    #[test]
    fn symbol_dictionary_amplification_is_rejected_before_decoding() {
        let budget = Bounds::DEFAULT.with_memory(512 * 1024).budget();
        let mut coded = vec![0x25_u8; 41];
        coded.extend_from_slice(&[0xFF, 0xB2]);
        let seg = symbol_dict_segment(0x3200_0000, 0x0000, 1536, 25_964, &coded);
        let mut state = Jbig2PrecheckState::default();
        let err = validate_jbig2_segments(&seg, false, &budget, &mut state).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Codec {
                    codec: ImageCodec::Jbig2,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn symbol_dictionary_exporting_more_than_available_is_rejected() {
        let coded = vec![0x25_u8; 16];
        let seg = symbol_dict_segment(0, 0x0000, 10, 4, &coded);
        let mut state = Jbig2PrecheckState::default();
        let err = validate_jbig2_segments(&seg, false, &Budget::default(), &mut state).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Codec {
                    codec: ImageCodec::Jbig2,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn symbol_dictionary_trailing_bytes_after_mq_marker_do_not_inflate_budget() {
        let mut coded = vec![0xFF, 0xAC];
        coded.extend(std::iter::repeat_n(0x00_u8, 256));
        let seg = symbol_dict_segment(0, 0x0000, 1, 1, &coded);
        let mut state = Jbig2PrecheckState::default();
        let err = validate_jbig2_segments(&seg, false, &Budget::default(), &mut state).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Codec {
                    codec: ImageCodec::Jbig2,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    /// An immediate lossless generic region segment `width` by `height`.
    fn region(width: u32, height: u32) -> Vec<u8> {
        let mut seg = Vec::new();
        seg.extend_from_slice(&0_u32.to_be_bytes());
        seg.push(39); // ImmediateLosslessGenericRegion
        seg.push(0);
        seg.push(1);
        seg.extend_from_slice(&18_u32.to_be_bytes());
        seg.extend_from_slice(&width.to_be_bytes());
        seg.extend_from_slice(&height.to_be_bytes());
        seg.extend_from_slice(&0_u32.to_be_bytes());
        seg.extend_from_slice(&0_u32.to_be_bytes());
        seg.push(0x04);
        seg.push(0x01);
        seg
    }

    #[test]
    fn a_region_past_the_budget_or_the_decoders_bitmap_is_rejected_before_decoding() {
        // 1,024 by 16 is 2,048 bytes: within a budget of that much memory, and nothing charged
        // for it until it's decoded.
        let seg = region(1024, 16);
        let fitting = Bounds::DEFAULT.with_memory(2048).budget();
        let mut state = Jbig2PrecheckState::default();
        assert_eq!(
            validate_jbig2_segments(&seg, false, &fitting, &mut state),
            Ok(())
        );
        assert_eq!(fitting.memory_used(), 0);

        // A byte less and the budget runs out.
        let short = Bounds::DEFAULT.with_memory(2047).budget();
        let mut state = Jbig2PrecheckState::default();
        assert_eq!(
            validate_jbig2_segments(&seg, false, &short, &mut state),
            Err(Error::Budget(BudgetExhausted::Memory {
                used: 0,
                requested: 2048,
                limit: 2047,
            }))
        );

        // Past the budget's `stream_bytes`, the region is refused as one buffer too large.
        let narrow = Bounds::DEFAULT.with_stream_bytes(2047).budget();
        let mut state = Jbig2PrecheckState::default();
        assert_eq!(
            validate_jbig2_segments(&seg, false, &narrow, &mut state),
            Err(Error::TooLarge {
                bytes: 2048,
                max: 2047,
            })
        );

        // A side past 65,535 is no longer refused for its own sake: 70,000 by 3 fits.
        let mut state = Jbig2PrecheckState::default();
        assert_eq!(
            validate_jbig2_segments(&region(70_000, 3), false, &Budget::default(), &mut state),
            Ok(())
        );

        // Past the decoder's most pixels, whatever the budget, before it allocates them.
        let mut state = Jbig2PrecheckState::default();
        let err = validate_jbig2_segments(
            &region(1 << 16, (BITMAP_PIXELS >> 16) as u32 + 1),
            false,
            &Bounds::DEFAULT
                .with_memory(usize::MAX)
                .with_stream_bytes(usize::MAX)
                .budget(),
            &mut state,
        )
        .unwrap_err();
        assert!(
            matches!(
                err,
                Error::Codec {
                    codec: ImageCodec::Jbig2,
                    ..
                }
            ),
            "{err:?}"
        );
    }

    #[test]
    fn oversized_halftone_grid_and_pattern_dictionary_are_rejected() {
        // PatternDictionary: 32 patterns of 16 by 16, a collective bitmap 512 by 16, 1,024
        // bytes: past a budget of 1,000.
        let mut pat = Vec::new();
        pat.extend_from_slice(&0_u32.to_be_bytes());
        pat.push(16);
        pat.push(0);
        pat.push(0);
        pat.extend_from_slice(&7_u32.to_be_bytes());
        pat.push(0x01);
        pat.push(16); // pw
        pat.push(16); // ph
        pat.extend_from_slice(&31_u32.to_be_bytes()); // 32 patterns -> 512x16 = 8192 pixels
        let mut state = Jbig2PrecheckState::default();
        let budget = Bounds::DEFAULT.with_memory(1000).budget();
        assert_eq!(
            validate_jbig2_segments(&pat, false, &budget, &mut state),
            Err(Error::Budget(BudgetExhausted::Memory {
                used: 0,
                requested: 1024,
                limit: 1000,
            }))
        );
        let mut state = Jbig2PrecheckState::default();
        assert_eq!(
            validate_jbig2_segments(&pat, false, &Budget::default(), &mut state),
            Ok(())
        );

        // HalftoneRegion: 8x8 region, a grid of 16,384 by 16,384, past the decoder's most
        // pixels.
        let mut ht = Vec::new();
        ht.extend_from_slice(&1_u32.to_be_bytes());
        ht.push(23);
        ht.push(0);
        ht.push(1);
        ht.extend_from_slice(&26_u32.to_be_bytes());
        ht.extend_from_slice(&8_u32.to_be_bytes());
        ht.extend_from_slice(&8_u32.to_be_bytes());
        ht.extend_from_slice(&0_u32.to_be_bytes());
        ht.extend_from_slice(&0_u32.to_be_bytes());
        ht.push(0x04);
        ht.push(0x01);
        ht.extend_from_slice(&16_384_u32.to_be_bytes()); // grid_width
        ht.extend_from_slice(&16_384_u32.to_be_bytes()); // grid_height
        let mut state = Jbig2PrecheckState::default();
        let err = validate_jbig2_segments(&ht, false, &Budget::default(), &mut state).unwrap_err();
        assert!(
            matches!(
                err,
                Error::Codec {
                    codec: ImageCodec::Jbig2,
                    ref detail,
                } if detail.contains("halftone grid")
            ),
            "{err:?}"
        );
    }
}
