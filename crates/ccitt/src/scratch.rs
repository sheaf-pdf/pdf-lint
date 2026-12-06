//! Reusable scratch buffers ([`Scratch`]) for zero-allocation multi-strip and
//! tiled encoding and decoding.

use alloc::vec::Vec;
use core::fmt;

use crate::decoder::{Decoded, Decoder, Error, Options, Refused, Sink};
use crate::encoder::{Encoder, Unencodable};
use crate::line::Line;
use crate::params::Params;

/// Reusable internal row buffers for encoding and decoding multiple strips or
/// tiles without reallocating between them.
///
/// Each standalone [`Encoder::new`] or [`Decoder::new`] allocates two row
/// buffers (up to 16 KiB each at first) to hold the reference and coding rows'
/// changing elements, plus an optional third buffer for Group 3 damaged-row
/// lookahead. For multi-strip or tiled TIFFs with dozens or hundreds of strips
/// per page, holding one `Scratch` across strips keeps those allocations and
/// reuses them: once warmed to the widest and densest row, subsequent strips of
/// the same or narrower width allocate nothing.
///
/// `Scratch` carries no configuration or strip state between calls — only raw
/// buffer capacity. [`Scratch::new`] allocates nothing until its first encode
/// or decode, and one `Scratch` can be reused across any mix of codings,
/// widths, polarities, bit orders, encodings, and decodings. If a `Scratch`
/// that grew under an encoder or a larger
/// [`Limits::working`](crate::Limits::working) cap is later passed to a
/// decoder with a smaller working cap, its buffers are resized down so
/// [`Limits::working`](crate::Limits::working) is always strictly enforced.
///
/// ```
/// use ccitt::{Options, Params, Polarity, Scratch};
///
/// // Encode and decode two 8-pixel strips reusing one Scratch.
/// let params = Params::group4(8, Polarity::BlackIs1).with_rows(2);
/// let strip_a = [0b0011_1100, 0b0011_1100];
/// let strip_b = [0b1100_0011, 0b0000_0000];
///
/// let mut scratch = Scratch::new();
/// let mut coded_a = Vec::new();
/// let mut coded_b = Vec::new();
/// scratch.encode(&strip_a, &params, &mut coded_a).unwrap();
/// scratch.encode(&strip_b, &params, &mut coded_b).unwrap();
///
/// let mut out = Vec::new();
/// scratch.decode_into(&coded_a, &params, &Options::DEFAULT, &mut out).unwrap();
/// scratch.decode_into(&coded_b, &params, &Options::DEFAULT, &mut out).unwrap();
/// assert_eq!(out, [0b0011_1100, 0b0011_1100, 0b1100_0011, 0b0000_0000]);
/// ```
///
/// `Debug` prints buffer capacities, never pixels or change positions.
pub struct Scratch {
    pub(crate) reference: Line,
    pub(crate) coding: Line,
    pub(crate) spare: Option<Line>,
}

impl Scratch {
    /// Empty scratch buffers with no heap allocations until first used.
    #[must_use]
    pub const fn new() -> Scratch {
        Scratch {
            reference: Line::empty(),
            coding: Line::empty(),
            spare: None,
        }
    }

    /// Scratch buffers freshly sized for an owned [`Encoder`].
    pub(crate) fn for_encoder(columns: u32) -> Scratch {
        Scratch {
            reference: Line::white(columns),
            coding: Line::white(columns),
            spare: None,
        }
    }

    /// Scratch buffers freshly sized for an owned [`Decoder`].
    pub(crate) fn for_decoder(columns: u32, most: usize) -> Scratch {
        Scratch {
            reference: Line::white_within(columns, most),
            coding: Line::white_within(columns, most),
            spare: None,
        }
    }

    /// Resets the scratch buffers for an encoder of `columns` pixels.
    pub(crate) fn prepare_encoder(&mut self, columns: u32) {
        self.reference.reset_for_encoder(columns);
        self.coding.reset_for_encoder(columns);
    }

    /// Resets the scratch buffers for a decoder of `columns` pixels under a
    /// working cap of `cap` changes per line (`most = min(columns, cap)`).
    pub(crate) fn prepare_decoder(&mut self, columns: u32, most: usize, cap: usize) {
        self.reference.reset_within(columns, most, cap);
        self.coding.reset_within(columns, most, cap);
        if let Some(spare) = &mut self.spare {
            if !spare.fits_cap(cap) {
                self.spare = None;
            } else {
                spare.clear();
            }
        }
    }

    /// Encodes `pixels` as `params` say into `out`, reusing these scratch
    /// buffers. Behaves identically to [`encode`](crate::encode).
    ///
    /// # Errors
    ///
    /// [`Unencodable`], as [`encode`](crate::encode), before a bit is written.
    pub fn encode(
        &mut self,
        pixels: &[u8],
        params: &Params,
        out: &mut Vec<u8>,
    ) -> Result<Params, Unencodable> {
        crate::encoder::encode_in_scratch(pixels, params, out, self)
    }

    /// A streaming [`Encoder`] that borrows these scratch buffers for the
    /// duration of one block. Behaves identically to [`Encoder::new`].
    ///
    /// When the returned encoder finishes (via [`Encoder::finish`]) or is
    /// dropped early, `self` retains its allocations for the next strip or
    /// tile.
    ///
    /// # Errors
    ///
    /// [`Unencodable::Columns`] or [`Unencodable::Format`], as
    /// [`Encoder::new`], leaving `self` unchanged.
    pub fn encoder(&mut self, params: &Params) -> Result<Encoder<&mut Scratch>, Unencodable> {
        Encoder::with_scratch(params, self)
    }

    /// Decodes `data` as `params` and `options` say into a new `Vec<u8>`,
    /// reusing these scratch buffers. Behaves identically to
    /// [`decode`](crate::decode).
    ///
    /// # Errors
    ///
    /// [`Error`], as [`decode`](crate::decode).
    pub fn decode(
        &mut self,
        data: &[u8],
        params: &Params,
        options: &Options,
    ) -> Result<Vec<u8>, Error> {
        crate::decoder::decode_in_scratch(data, params, options, self)
    }

    /// Decodes `data` into `out`, reusing these scratch buffers. Behaves
    /// identically to [`decode_into`](crate::decode_into).
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`decode_into`](crate::decode_into), leaving `self`
    /// unchanged.
    pub fn decode_into(
        &mut self,
        data: &[u8],
        params: &Params,
        options: &Options,
        out: &mut Vec<u8>,
    ) -> Result<Decoded, Refused> {
        self.decode_into_with(data, params, options, out, &mut ())
    }

    /// Decodes `data` into `out`, reporting faults to `sink` and reusing these
    /// scratch buffers. Behaves identically to
    /// [`decode_into_with`](crate::decode_into_with).
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`decode_into_with`](crate::decode_into_with), leaving
    /// `self` unchanged.
    pub fn decode_into_with<S: Sink + ?Sized>(
        &mut self,
        data: &[u8],
        params: &Params,
        options: &Options,
        out: &mut Vec<u8>,
        sink: &mut S,
    ) -> Result<Decoded, Refused> {
        crate::decoder::decode_into_in_scratch(data, params, options, out, sink, self)
    }

    /// Scans `data` without painting pixels, reusing these scratch buffers.
    /// Behaves identically to [`scan`](crate::scan).
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`scan`](crate::scan), leaving `self` unchanged.
    pub fn scan(
        &mut self,
        data: &[u8],
        params: &Params,
        options: &Options,
    ) -> Result<Decoded, Refused> {
        self.scan_with(data, params, options, &mut ())
    }

    /// Scans `data` without painting pixels, reporting faults to `sink` and
    /// reusing these scratch buffers. Behaves identically to
    /// [`scan_with`](crate::scan_with).
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`scan_with`](crate::scan_with), leaving `self`
    /// unchanged.
    pub fn scan_with<S: Sink + ?Sized>(
        &mut self,
        data: &[u8],
        params: &Params,
        options: &Options,
        sink: &mut S,
    ) -> Result<Decoded, Refused> {
        crate::decoder::scan_in_scratch(data, params, options, sink, self)
    }

    /// A streaming [`Decoder`] that borrows these scratch buffers for the
    /// duration of one strip or block. Behaves identically to
    /// [`Decoder::new`].
    ///
    /// When the returned decoder finishes (via [`Decoder::finish`]) or is
    /// dropped early, `self` retains its allocations for the next strip or
    /// tile.
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`Decoder::new`], leaving `self` unchanged.
    pub fn decoder<'d>(
        &'d mut self,
        data: &'d [u8],
        params: &Params,
        options: &Options,
    ) -> Result<Decoder<'d>, Refused> {
        Decoder::with_scratch(data, params, options, self)
    }

    /// A streaming [`Decoder`] with fault `sink` that borrows these scratch
    /// buffers for the duration of one strip or block. Behaves identically to
    /// [`Decoder::with_sink`].
    ///
    /// # Errors
    ///
    /// [`Refused`], as [`Decoder::with_sink`], leaving `self` unchanged.
    pub fn decoder_with_sink<'d, S: Sink>(
        &'d mut self,
        data: &'d [u8],
        params: &Params,
        options: &Options,
        sink: S,
    ) -> Result<Decoder<'d, S>, Refused> {
        Decoder::with_sink_and_scratch(data, params, options, sink, self)
    }
}

impl Default for Scratch {
    fn default() -> Scratch {
        Scratch::new()
    }
}

impl fmt::Debug for Scratch {
    /// Prints buffer capacities, never pixels or change positions.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Scratch")
            .field("reference_capacity", &self.reference.capacity())
            .field("coding_capacity", &self.coding.capacity())
            .field("spare_capacity", &self.spare.as_ref().map(Line::capacity))
            .finish()
    }
}

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::vec;
    use std::vec::Vec;

    use super::Scratch;
    use crate::params::{Align, BitOrder, Coding, Params, Polarity};
    use crate::{
        Cap, Decoder, Encoder, End, Error, Fault, Limits, Options, Reading, Refused, Unencodable,
        encode,
    };

    #[test]
    fn scratch_is_send_sync_and_debug_hides_pixels() {
        fn holds<T: Send + Sync>() {}
        holds::<Scratch>();

        let scratch = Scratch::default();
        assert_eq!(scratch.reference.capacity(), 0);
        assert_eq!(scratch.coding.capacity(), 0);
        assert!(scratch.spare.is_none());
        let text = format!("{scratch:?}");
        assert!(text.contains("Scratch"), "{text}");
        assert!(text.contains("reference_capacity: 0"), "{text}");
    }

    #[test]
    fn refusals_leave_scratch_untouched() {
        let mut scratch = Scratch::new();
        // Unused scratch stays 0-capacity after every refusal kind.
        let bad_cols = Params::group4(0, Polarity::BlackIs1);
        assert_eq!(scratch.encoder(&bad_cols).err(), Some(Unencodable::Columns));
        assert_eq!(
            scratch.encode(&[], &bad_cols, &mut Vec::new()),
            Err(Unencodable::Columns)
        );
        assert_eq!(
            scratch.decoder(&[], &bad_cols, &Options::DEFAULT).err(),
            Some(Refused::Columns)
        );
        assert_eq!(
            scratch.decode(&[], &bad_cols, &Options::DEFAULT),
            Err(Error::Refused(Refused::Columns))
        );
        assert_eq!(
            scratch.decode_into(&[], &bad_cols, &Options::DEFAULT, &mut Vec::new()),
            Err(Refused::Columns)
        );
        assert_eq!(
            scratch.scan(&[], &bad_cols, &Options::DEFAULT),
            Err(Refused::Columns)
        );
        let bad_fmt = Params::group4(8, Polarity::BlackIs1).with_end_of_line(true);
        assert_eq!(scratch.encoder(&bad_fmt).err(), Some(Unencodable::Format));
        let stated = Params::group4(16, Polarity::BlackIs1).with_rows(2);
        assert_eq!(
            scratch.encode(&[0; 2], &stated, &mut Vec::new()),
            Err(Unencodable::Rows {
                stated: 2,
                given: 1,
            })
        );
        assert_eq!(
            scratch.encode(&[0; 1], &stated, &mut Vec::new()),
            Err(Unencodable::PartialRow { missing: 1 })
        );
        let pdfium_opts = Options::DEFAULT.with_reading(Reading::Pdfium);
        assert_eq!(
            scratch
                .decoder(&[], &Params::group4(8, Polarity::BlackIs1), &pdfium_opts)
                .err(),
            Some(Refused::Pdfium)
        );
        assert_eq!(scratch.reference.capacity(), 0);
        assert_eq!(scratch.coding.capacity(), 0);
        assert!(scratch.spare.is_none());

        // Refusals on an already-warm `Scratch` also leave its capacities untouched.
        let p = Params::group4(32, Polarity::BlackIs1).with_rows(1);
        let mut coded = Vec::new();
        scratch.encode(&[0u8; 4], &p, &mut coded).unwrap();
        let warm_caps = (scratch.reference.capacity(), scratch.coding.capacity());
        assert!(warm_caps.0 > 0 && warm_caps.1 > 0);
        assert_eq!(
            Encoder::with_scratch(&bad_cols, &mut scratch).err(),
            Some(Unencodable::Columns)
        );
        assert_eq!(
            Decoder::with_scratch(&coded, &bad_cols, &Options::DEFAULT, &mut scratch).err(),
            Some(Refused::Columns)
        );
        assert_eq!(
            scratch.encode(&[0u8; 8], &p, &mut Vec::new()),
            Err(Unencodable::Rows {
                stated: 1,
                given: 2,
            })
        );
        assert_eq!(
            (scratch.reference.capacity(), scratch.coding.capacity()),
            warm_caps
        );
    }

    #[test]
    fn scratch_reuses_across_codings_widths_readings_and_early_drop() {
        let mut scratch = Scratch::new();

        // Strip 0: 32-px Group 4 MSB.
        let p0 = Params::group4(32, Polarity::BlackIs1).with_rows(3);
        let px0 = [
            0b1010_0101,
            0x00,
            0xff,
            0b0011_1100, // row 0
            0b1010_0101,
            0x0f,
            0xf0,
            0b0011_1100, // row 1
            0x00,
            0x00,
            0x00,
            0x00, // row 2
        ];
        let mut c0 = Vec::new();
        let w0 = scratch.encode(&px0, &p0, &mut c0).unwrap();
        assert_eq!(w0, p0);
        assert_eq!(scratch.decode(&c0, &w0, &Options::DEFAULT).unwrap(), px0);
        assert_eq!(scratch.scan(&c0, &w0, &Options::DEFAULT).unwrap().rows, 3);

        // Early drop of streaming decoder still releases `&mut scratch` cleanly.
        {
            let mut dec = scratch.decoder(&c0, &w0, &Options::DEFAULT).unwrap();
            let first = dec.next_row().unwrap();
            assert_eq!(first.index(), 0);
            assert_eq!(first.columns(), 32);
            // Dropped without calling `finish()`.
        }

        // Strip 1: narrower edge tile (13 px), Compression 2 LSB-first under Reading::Tiff,
        // exercised via `Encoder::with_scratch` and `Decoder::with_scratch` directly.
        let p1 = Params::new(Coding::Group3, 13, Polarity::BlackIs1)
            .with_align(Align::RowStart)
            .with_end_of_block(false)
            .with_bit_order(BitOrder::LsbFirst)
            .with_rows(2);
        let px1 = [0b1101_0010, 0b1011_0000, 0b0000_1111, 0b0101_0000];
        let mut c1 = Vec::new();
        {
            let mut enc = Encoder::with_scratch(&p1, &mut scratch).unwrap();
            enc.push(&px1[..2], &mut c1).unwrap();
            enc.push(&px1[2..], &mut c1).unwrap();
            assert_eq!(enc.finish(&mut c1).unwrap(), p1);
        }
        let mut direct_out = Vec::new();
        {
            let mut dec = Decoder::with_scratch(
                &c1,
                &p1,
                &Options::DEFAULT.with_reading(Reading::Tiff),
                &mut scratch,
            )
            .unwrap();
            while let Some(row) = dec.next_row() {
                row.append_to(&mut direct_out);
            }
            assert!(dec.finish().is_complete());
        }
        assert_eq!(direct_out, px1);
        let mut out1 = Vec::new();
        let mut faults1: Vec<Fault> = Vec::new();
        let dec1 = scratch
            .decode_into_with(
                &c1,
                &p1,
                &Options::DEFAULT.with_reading(Reading::Tiff),
                &mut out1,
                &mut faults1,
            )
            .unwrap();
        assert!(dec1.is_complete() && faults1.is_empty());
        assert_eq!(out1, px1);

        // Strip 2: Reading::Pdfium via `decoder_with_sink` & `scan_with`.
        let mut faults2 = Vec::new();
        let pdfium_opts = Options::for_params(&w0).with_reading(Reading::Pdfium);
        let scan2 = scratch
            .scan_with(&c0, &w0, &pdfium_opts, &mut faults2)
            .unwrap();
        assert_eq!((scan2.rows, scan2.end), (3, End::Rows));
        assert!(faults2.is_empty());
        let mut dec2 = scratch
            .decoder_with_sink(&c0, &w0, &pdfium_opts, Vec::new())
            .unwrap();
        let mut out2 = Vec::new();
        while let Some(row) = dec2.next_row() {
            row.append_to(&mut out2);
        }
        let (done2, sink2) = dec2.finish_with_sink();
        assert_eq!((done2.rows, done2.end), (3, End::Rows));
        assert!(sink2.is_empty());
        assert_eq!(out2, px0);
    }

    #[test]
    fn scratch_strictly_enforces_smaller_working_cap_on_reuse() {
        // Grow `scratch` via `Encoder` on a dense alternating-pixel row of 1,000 pixels (1,000 changes).
        let mut scratch = Scratch::new();
        let wide = Params::group4(1000, Polarity::BlackIs1).with_rows(2);
        let dense = vec![0b1010_1010u8; 2 * wide.stride()];
        let mut coded = Vec::new();
        scratch.encode(&dense, &wide, &mut coded).unwrap();
        assert!(scratch.reference.capacity() >= 1004);

        // Now reuse the same `scratch` in `Decoder` with a tight working cap of 80 bytes (10 changes/line).
        let tight = Options::new(Limits::DEFAULT.with_working(80));
        let mut out = Vec::new();
        let decoded = scratch
            .decode_into(&coded, &wide, &tight, &mut out)
            .unwrap();
        assert_eq!(decoded.end, End::Cap(Cap::Working));
        assert_eq!(decoded.rows, 0);
        assert!(out.is_empty());
        // Working cap 0 also stops cleanly on a single-change row.
        let zero_cap = Options::new(Limits::DEFAULT.with_working(0));
        let decoded0 = scratch.scan(&coded, &wide, &zero_cap).unwrap();
        assert_eq!(decoded0.end, End::Cap(Cap::Working));
        assert_eq!(decoded0.rows, 0);

        // `Scratch::decode` returns `Err(Error::Unclean { fault: None, .. })`
        // when a cap stops decoding with zero faults (incomplete decode).
        let out_cap = Options::new(Limits::DEFAULT.with_output(wide.stride() as u64));
        match scratch.decode(&coded, &wide, &out_cap) {
            Err(Error::Unclean {
                pixels,
                decoded,
                fault,
            }) => {
                assert_eq!(pixels.len(), wide.stride());
                assert_eq!(decoded.rows, 1);
                assert_eq!(decoded.end, End::Cap(Cap::Output));
                assert_eq!(fault, None);
            }
            other => panic!("expected Unclean(Cap::Output, fault: None), got {other:?}"),
        }

        // Reusing a warm `Scratch` under a cap divisible by 8 (e.g., `working = 160`
        // -> `cap = 20`, where `160 % 8 == 0`) keeps the warm buffer on an
        // all-white row (0 changes, so nothing regrows it) instead of shrinking
        // it to `0 + 4` elements.
        let mut keep_ws = Scratch::new();
        let p20 = Params::group4(20, Polarity::BlackIs1).with_rows(1);
        let mut c20 = Vec::new();
        keep_ws.encode(&[0x00, 0x00, 0x00], &p20, &mut c20).unwrap();
        assert_eq!(keep_ws.reference.capacity(), 24);
        let cap20 = Options::new(Limits::DEFAULT.with_working(160));
        let d20 = keep_ws.scan(&c20, &p20, &cap20).unwrap();
        assert!(d20.is_complete());
        assert_eq!(keep_ws.reference.capacity(), 24);

        // Also test `spare` shrink/drop after a lookahead decode with a large cap.
        let mut look_scratch = Scratch::new();
        let g3 = Params::new(Coding::Group3, 64, Polarity::BlackIs1)
            .with_end_of_line(true)
            .with_end_of_block(false);
        // Two 1D rows with NO EOL between them, followed by RTC, triggering `rows_ahead` -> allocates `spare`.
        let mut bare_coded = Vec::new();
        encode(
            &vec![0b1010_1010; 2 * g3.stride()],
            &Params::new(Coding::Group3, 64, Polarity::BlackIs1).with_end_of_block(true),
            &mut bare_coded,
        )
        .unwrap();
        let tol = Options::DEFAULT.with_damaged_rows(u32::MAX);
        let got = look_scratch.scan(&bare_coded, &g3, &tol).unwrap();
        assert_eq!(got.rows, 2);
        assert!(look_scratch.spare.is_some());
        // Reuse `look_scratch` under a smaller cap (working = 80 -> 10 changes) -> drops oversized `spare`.
        let got_tight = look_scratch
            .scan(&bare_coded, &g3, &tight.with_damaged_rows(u32::MAX))
            .unwrap();
        assert_eq!(got_tight.end, End::Cap(Cap::Working));
        assert!(look_scratch.spare.is_none());
    }
}
