//! The CCITT fax codings, ITU-T T.4 (Group 3) and T.6 (Group 4): a standalone
//! `#![no_std]` codec between packed rows of 1-bit pixels and coded bytes, with
//! PDF `/CCITTFaxDecode` (ISO 32000-2, 7.4.6) and PDFium support in [`pdf`] and
//! TIFF 6.0 / Class F (RFC 2306) tag support in [`tiff`].
//!
//! **It encodes and decodes Group 4 and Group 3**: T.6's coding of each row
//! against the row above it, and T.4's two, each row coded alone or, in the
//! mixed coding, alone or against the row above as a tag bit says, in either
//! [`BitOrder::MsbFirst`] or [`BitOrder::LsbFirst`] byte bit order (TIFF
//! `FillOrder = 1` or `2`).
//! [`encode`] a page at once and [`Encoder`] rows as they come; [`decode`]
//! a block at once, [`decode_into`] into a buffer of the caller's, [`scan`]
//! its rows counted and none made, and [`Decoder`] a row at a time; each in
//! any of the three codings, and under any of three readings: strictly
//! ([`Reading::Strict`]), as TIFF 6.0 specifies ([`Reading::Tiff`]), or as
//! PDFium reads it ([`Reading::Pdfium`]). To read a PDF's fax images from
//! their dictionaries, see pdf-images or pdfs, which decode them with this
//! crate, by the strict reading under ISO 32000-2's rules and by PDFium's
//! under PDFium's; to find where an inline image's fax data ends as PDFium
//! ends it, pdf-content-streams' `image-ends` feature; and to put a Group 4
//! image in a PDF, pdf-images' `encode_ccitt_g4`, which writes the image's
//! dictionary around these bytes. The encoder gives back the [`Params`]
//! that read the block back, its rows counted, so nothing is typed twice:
//!
//! ```
//! use ccitt::{Options, Params, Polarity, decode, encode};
//!
//! // Three rows of 16 pixels, packed: one bit a pixel, the leftmost in a
//! // byte's high bit, two bytes a row. Here a 1 bit is black.
//! let pixels = [
//!     0b0000_0000, 0b0000_0000,
//!     0b0011_1100, 0b0000_1111,
//!     0b0011_1100, 0b0000_1111,
//! ];
//! let params = Params::group4(16, Polarity::BlackIs1);
//!
//! let mut coded = Vec::new();
//! let written = encode(&pixels, &params, &mut coded).unwrap();
//! // The first row V(0); the second H, white 2, black 4, then H, white 6,
//! // black 4; the third V(0) at each change; then the end-of-facsimile block.
//! assert_eq!(coded, [0x97, 0x67, 0x9f, 0x80, 0x08, 0x00, 0x80]);
//! assert_eq!(written.rows, Some(3));
//!
//! // And back: the block decoded under the parameters the encoder gave.
//! let decoded = decode(&coded, &written, &Options::DEFAULT).unwrap();
//! assert_eq!(decoded, pixels);
//! ```
//!
//! # Pixels
//!
//! Pixels are packed rows: one bit a pixel, the leftmost in the high bit of
//! a row's first byte, each row a whole number of bytes
//! ([`Params::stride`]), as a PDF image's samples are (ISO 32000-2, 7.4.6
//! and 8.9.3). Which bit value is black is a [`Polarity`], which has no
//! default. The bits past the width in a row's last byte aren't pixels:
//! the encoder never reads them, and the decoder writes them 0.
//!
//! # Encoding
//!
//! In Group 4 the bytes are those T.6's coding procedure fixes (2.2.4), as
//! it leaves an encoder no choice: the same on every target, and the same
//! as any encoder's that follows it. The block ends in the
//! end-of-facsimile block (T.6, 2.4.1.1) unless [`Params::end_of_block`] is
//! false, then zero bits to a whole byte (2.4.1.2).
//!
//! In Group 3 a row coded alone is its runs, white and black in turn from
//! a white run, of none where the row starts black (T.4, 4.1.1), which
//! leaves no choice either. In the mixed coding the block's first row is
//! coded alone, and so is every `k`th row after it
//! ([`Coding::Group3Mixed`]) and no other, the rest against the row above
//! by T.6's procedure (T.4, 4.2.1), so that one is coded alone at least
//! every `k` rows (4.2.1.1). Around the rows, the parameters say the
//! framing, twelve forms in all ([`Encoder::new`] lists them):
//!
//! - [`Params::end_of_line`]: an end-of-line code, eleven zeros and a one,
//!   before each row (4.1.2), in the mixed coding followed by the tag bit
//!   that says how the row is coded (4.2.2). Without it, no code between
//!   rows, in the one-dimensional coding alone.
//! - [`Align::RowStart`], with no end-of-line codes: each row padded to the
//!   byte, so that the next starts on one, as TIFF's compression 2 has it
//!   (TIFF 6.0, section 10). [`Align::EndOfLine`], with them: zeros before
//!   each code so that it ends on a byte, TIFF's fill (section 11,
//!   T4Options bit 2), which is the fill T.4 allows between a row and its
//!   code (4.1.3, 4.2.3).
//! - [`Params::end_of_block`]: the return to control after the last row,
//!   six end-of-line codes, the first the last row's own, in the mixed
//!   coding each tagged 1 (4.1.4, 4.2.4). Then zero bits to a whole byte
//!   (ISO 32000-2, 7.4.6).
//! - [`Params::bit_order`]: [`BitOrder::MsbFirst`] (high bit first, the
//!   default and TIFF `FillOrder = 1`) or [`BitOrder::LsbFirst`] (low bit
//!   first, TIFF `FillOrder = 2`).
//!
//! So every `/K 0` that Table 11's flags can say is written but
//! `/EncodedByteAlign` with `/EndOfLine`, and the mixed coding wherever its
//! codes are promised and its rows aren't put on a byte; the rest is
//! refused (below).
//!
//! ```
//! use ccitt::pdf::DecodeParms;
//! use ccitt::{Align, Coding, Options, Params, Polarity, decode, encode};
//!
//! // Two rows of 8 pixels: a white row, then black from the third pixel to
//! // the sixth. A 1 bit is black.
//! let pixels = [0b0000_0000, 0b0011_1100];
//!
//! // T.4's page: each row coded alone after an end-of-line code, and the
//! // return to control after the last. The block the decoder reads below.
//! let page = Params::new(Coding::Group3, 8, Polarity::BlackIs1).with_end_of_line(true);
//! let mut coded = Vec::new();
//! encode(&pixels, &page, &mut coded).unwrap();
//! assert_eq!(coded, [
//!     0x00, 0x19, 0x80, 0x0b, 0xb7,
//!     0x00, 0x10, 0x01, 0x00, 0x10, 0x01, 0x00, 0x10, 0x01,
//! ]);
//!
//! // The mixed coding, a row coded alone every second row, each code ended
//! // on a byte, its rows stated and no pattern: a TIFF strip's layout in
//! // compression 3 with T4Options bits 0 and 2.
//! let strip = Params::new(Coding::Group3Mixed { k: 2 }, 8, Polarity::BlackIs1)
//!     .with_end_of_line(true)
//!     .with_align(Align::EndOfLine)
//!     .with_end_of_block(false)
//!     .with_rows(2);
//! let mut coded = Vec::new();
//! let written = encode(&pixels, &strip, &mut coded).unwrap();
//! // Four zeros and a code, the tag 1, white 8; six zeros and a code, the
//! // tag 0, then H, white 2, black 4, and V(0).
//! assert_eq!(coded, [0x00, 0x01, 0xcc, 0x00, 0x01, 0x17, 0x70]);
//!
//! // Fill needs no flag: a PDF dictionary says `/EncodedByteAlign false`, and
//! // its parameters read the block back.
//! let parms = DecodeParms::from_params(&written);
//! assert_eq!((parms.k, parms.end_of_line, parms.encoded_byte_align), (2, true, false));
//! let decoded = decode(&coded, &Params::from(parms), &Options::DEFAULT).unwrap();
//! assert_eq!(decoded, pixels);
//! ```
//!
//! An [`Encoder`] takes rows in any number at a push, rows padded past
//! a row's bytes ([`Encoder::push_strided`]), and already-decoded [`Row`]s
//! straight from a [`Decoder`] ([`Encoder::push_row`], for lossless transcoding
//! without painting or change finding), and appends every whole byte
//! coded so far. Told its rows, it ends the block itself at the last of
//! them; not told, it's ended by [`Encoder::finish`], which gives the rows
//! it counted. Multi-strip or tiled callers can reuse one [`Scratch`] across
//! strips so subsequent strips allocate nothing:
//!
//! ```
//! use ccitt::{Encoder, Params, Polarity, encode};
//!
//! // Bands of 8 rows from a scanner, 1,728 pixels wide, each row padded to
//! // 224 bytes, the page's height not known until the end. A 0 bit is black.
//! let params = Params::group4(1728, Polarity::WhiteIs1);
//! let mut band = vec![0xff; 8 * 224];
//! band[224 * 3 + 100] = 0b1110_0111;
//! // The padding past each row's 216 bytes isn't read, whatever it holds.
//! band[224 * 5 + 220] = 0;
//!
//! let mut encoder = Encoder::new(&params).unwrap();
//! let mut coded = Vec::new();
//! for _ in 0..4 {
//!     encoder.push_strided(&band, 224, &mut coded).unwrap();
//! }
//! let written = encoder.finish(&mut coded).unwrap();
//! assert_eq!(written.rows, Some(32));
//!
//! // The same bytes as the page encoded at once, each row its 216 bytes.
//! let rows: Vec<u8> = band.chunks(224).flat_map(|row| &row[..216]).copied().collect();
//! let mut page = Vec::new();
//! encode(&rows.repeat(4), &params, &mut page).unwrap();
//! assert_eq!(page, coded);
//! ```
//!
//! What it refuses is an [`Unencodable`], each found before a bit is
//! written: no columns; parameters it doesn't write, each for a reason
//! ([`Unencodable::Format`]): in Group 4 end-of-line codes or rows padded
//! to a byte, and in Group 3 end-of-line codes with rows that start on a
//! byte, fill with no codes to fill before, the mixed coding with no
//! codes, and a `k` of 0; pixels that aren't whole rows, a stride short of
//! a row, a decoded [`Row`] of another width ([`Unencodable::Width`]), a row
//! count stated that isn't the rows given, and more rows than
//! a `u32` counts. Any `u32` width is taken, with no arithmetic that
//! overflows; but PDFium, and so Chrome, draws nothing of an image wider or
//! taller than [`pdf::PDFIUM_MAX_DIMENSION`], 65,535, whose `/Columns` and
//! `/Rows` are its size.
//!
//! The encoder holds two rows' changes, 4 bytes a change, each row's with
//! room for 4,092 at first. A row with more grows its room, by doubling
//! and to no more than a change for each of its pixels: on rows that
//! change at every pixel the encoder comes to hold 64 bytes for each of a
//! row's bytes (32 in Group 3's one-dimensional coding, which uses one of
//! the two), and half as much again for the moment a row's room grows.
//! Where that can't be had, the allocator ends the process (or, on a
//! 32-bit target, a `Vec` past `isize::MAX` bytes panics), as for any
//! `Vec` that grows. The coded bytes can be several times the pixels on
//! data Group 4 doesn't suit: three times on a checkerboard of single
//! pixels, four on rows of alternate pixels between white rows. A wide row
//! coded alone comes to 4.5 bits a pixel at the worst, on alternate
//! pixels, and in Group 3 each row's code, tag and fill or pad to as many
//! as 20 bits more.
//!
//! # Decoding
//!
//! The decoder reads the three codings [`Coding`] names: Group 4, T.6's
//! coding (2.2), each row's codes against the row above it, whichever of
//! the modes T.6 allows a writer took; Group 3 one-dimensional, each row
//! its runs, white and black in turn (T.4, 4.1.1); and Group 3 mixed,
//! each row coded alone or against the row above as the tag bit before it
//! says (4.2.2), whatever `k` the data was written with (Table 11). Its rows
//! are those the encoder takes, black the bit value [`Params::polarity`]
//! says and the bits past the width 0; `/BlackIs1` is the filter's key
//! alone ([`Polarity::BlackIs1`]). It reads them three ways, which read sound
//! data alike ([`Reading`], in [`Options`]): strictly by default
//! ([`Reading::Strict`]), as ISO 32000-2 has the filter correct nothing; as
//! TIFF 6.0 specifies ([`Reading::Tiff`]), which tightens Compression 2
//! strips (no EOL/RTC recognition and non-zero row-end pad bits ignored); and
//! as PDFium does ([`Reading::Pdfium`], below).
//! Three levels, over one loop, each under any reading:
//!
//! - [`decode`], a block at once: the rows, where every row came with no
//!   fault, or an [`Error`] that holds what decoded and why it's not clean.
//! - [`decode_into`], the rows appended to a buffer of the caller's, and
//!   [`scan`], the rows counted and none made: each gives a [`Decoded`],
//!   how many rows, how many bytes of the data it read, and why it ended
//!   ([`End`]), the same for the same arguments.
//! - [`Decoder`], a row at a time, each painted where the caller wants it
//!   ([`Row::paint`]) or fed straight into an [`Encoder`] via
//!   [`Encoder::push_row`], reading no further than the row it gave, or, as
//!   PDFium reads, than what that reading takes after a row.
//! - [`Scratch`], reusable internal row buffers for multi-strip or tiled
//!   encoding and decoding (`Scratch::encode`, `Scratch::encoder`,
//!   `Scratch::decode`, `Scratch::decode_into`, `Scratch::scan`,
//!   `Scratch::decoder`) with zero heap allocations after the first strip.
//!
//! ```
//! use ccitt::{Coding, End, Options, Params, Polarity, decode_into};
//!
//! // Two rows of 8 pixels in Group 3's one-dimensional coding, as T.4 frames
//! // them: an end-of-line code, eleven zeros and a one, before each row; the
//! // first row white 8 (10011), the second white 2 (0111), black 4 (011) and
//! // white 2 (0111); then the return to control, six end-of-line codes, the
//! // first of them the last row's own.
//! let coded = [
//!     0x00, 0x19, 0x80, 0x0b, 0xb7,
//!     0x00, 0x10, 0x01, 0x00, 0x10, 0x01, 0x00, 0x10, 0x01,
//! ];
//! let params = Params::new(Coding::Group3, 8, Polarity::BlackIs1).with_end_of_line(true);
//!
//! let mut pixels = Vec::new();
//! let decoded = decode_into(&coded, &params, &Options::DEFAULT, &mut pixels).unwrap();
//! assert_eq!(pixels, [0b0000_0000, 0b0011_1100]);
//! // The rows end at the return to control, which was read, every byte of it.
//! assert_eq!((decoded.rows, decoded.read, decoded.end), (2, 14, End::EndOfBlock));
//! ```
//!
//! What it refuses is a [`Refused`], about the parameters and never the
//! data, found before anything is read or allocated: no columns, and data
//! whose bits a `u64` can't count; and under PDFium's reading (below), no
//! row count or more than 65,535 columns ([`Refused::Pdfium`]).
//! [`Refused::Format`] is returned by [`tiff::TiffParams`] for unsupported
//! TIFF uncompressed mode (bit 1 of `T4Options` / `T6Options`) or
//! non-canonical TIFF strip layouts; the decoder itself reads every [`Coding`],
//! [`Align`], and [`BitOrder`].
//!
//! **Faults go to a sink.** Damage in the data is no error: each [`Fault`],
//! its kind ([`FaultKind`]), its row and the bit its code begins at, is
//! given as it's met to a [`Sink`] of the caller's ([`decode_into_with`],
//! [`scan_with`], [`Decoder::with_sink`]). `()`, which the calls without
//! `_with` are given, wants none, and the decoder then skips the work that
//! only finds a fault or works out its place: the rows and the [`Decoded`]
//! are the same whatever the sink. An `Option<Fault>` keeps the first and
//! wants none after it. A `Vec<Fault>` keeps every one, and no cap bounds
//! it: data can be made to hold a fault for each bit read, so it's for data
//! that's trusted, or short.
//!
//! Under the strict reading, the default ([`Reading::Strict`]), seven kinds
//! are damage a row can't be read past, and each ends a decode
//! ([`End::Fault`]): the rows end with the last whole row before the
//! fault, as ISO 32000-2 has the filter correct nothing and resynchronize
//! nowhere (7.4.6), and a row partly decoded is never given; but for the
//! one exception the standard makes, damaged rows tolerated in Group 3
//! (below). The rest leave the pixels, or where the block ends,
//! determined: a pass code with nothing to pass, a run of no pixels, fill
//! that isn't zeros, a missing end-of-line code or end-of-block pattern,
//! fewer rows than stated, data after them, and a pattern not promised;
//! and in Group 3, a first row tagged as coded against a row above, which
//! is read against a white row, end-of-line codes that repeat short of the
//! pattern, and a damaged row replaced.
//!
//! ```
//! use ccitt::{End, Fault, FaultKind, Options, Params, Polarity, decode_into_with};
//!
//! // The first example's block with one bit of its third row cleared: two
//! // V(0) codes, then a V(-1), then ten zeros and a one, which are no code.
//! let coded = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
//! let params = Params::group4(16, Polarity::BlackIs1).with_rows(3);
//!
//! let mut pixels = Vec::new();
//! let mut faults: Vec<Fault> = Vec::new();
//! let options = Options::DEFAULT;
//! let decoded = decode_into_with(&coded, &params, &options, &mut pixels, &mut faults).unwrap();
//!
//! // The two rows before the fault stand; the row it's in isn't given.
//! assert_eq!(decoded.rows, 2);
//! assert_eq!(pixels, [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0000_1111]);
//! let damage = Fault { kind: FaultKind::Code, row: 2, bit: 26 };
//! assert_eq!(decoded.end, End::Fault(damage));
//! assert_eq!(faults, [damage]);
//! assert!(!decoded.is_complete());
//! ```
//!
//! **What ends a decode, strictly.** At a row's start, end-of-line codes,
//! eleven zeros and a one (T.4, 4.1.2) with any fill zeros before them
//! (4.1.3), are taken while they're next, whatever [`Params::end_of_line`]
//! says, as Table 11 has a reader always take them. In Group 4 two of them
//! one after the other are the end-of-facsimile block (T.6, 2.4.1.1); in
//! Group 3 six are the return to control (T.4, 4.1.4), in the mixed coding
//! each with its tag bit (4.2.4). Either ends the data, promised or not.
//! Fewer than 8 bits left, all zeros, are the data's end, the pad to its
//! last byte (7.4.6). A row count stated ([`Params::rows`]) is never
//! passed, and after its last row nothing is read but the codes that are
//! the block's own, where they're next: the end-of-block pattern where it's
//! promised, and in Group 3 the last row's own end-of-line code where the
//! data has codes, each looked for in 32 bits and no further. So data may
//! run on into bytes that aren't its own, and what a call costs follows the
//! bits it reads, not the data's length, but where damaged rows are
//! tolerated (below).
//!
//! **Group 3's framing, strictly.** The data has end-of-line codes where
//! they're promised or it opens with one. In the mixed coding each code is
//! followed by its tag bit, 1 for a row coded alone, and a row with no code
//! before it has its tag bit alone. Two to five codes one after another
//! are no pattern: they're said
//! ([`FaultKind::RepeatedEndOfLine`]) and end nothing, the rows after
//! them decoding; of seven or more the first six are the pattern. Where
//! rows start on a byte ([`Align::RowStart`]), the bits to it are skipped,
//! whatever they are (Table 11), in Group 4 before each row's look for a
//! code. In Group 3, where the data has codes, the zeros before a code are
//! its fill, so the two layouts T.4's fill allows are read, the pad
//! before a code that begins on the byte and fill that ends the code on
//! it, and the pad is skipped only where no code is next; zeros between a
//! code and its row, which T.4 doesn't have, aren't read. That has a price:
//! where the data has codes and a row's own is missing, the row's pad and
//! the zeros its first code opens with are read as a code wherever they
//! come to eleven or more, and the row misread ([`Params::align`] says
//! which rows). A first row tagged as coded against a row above is read
//! against a white row ([`FaultKind::FirstRow`]).
//!
//! **Damaged rows, tolerated.** A damaged row ends a decode, as in Group
//! 4, unless the caller tolerates some ([`Options::damaged_rows`], a PDF's
//! `/DamagedRowsBeforeError` as [`pdf::DecodeParms::damaged_rows`] gives it),
//! which applies in Group 3 with end-of-line codes promised under both
//! [`Reading::Strict`] and [`Reading::Tiff`]. Then a damaged row's end is
//! found at the first end-of-line code from its first bit, on the bits, and
//! [`Options::damaged_row_policy`] ([`DamagedRowPolicy`]) chooses how the
//! row is replaced ([`Replacement`]) and how the budget is counted
//! ([`DamagedRowScope`]). By default ([`DamagedRowPolicy::DEFAULT`]), matching
//! ISO 32000-2 Table 11, a replaced row is the row before it where that was
//! decoded sound else white ([`Replacement::PreviousIfSoundElseWhite`]), and
//! the budget is total damaged rows ([`DamagedRowScope::Total`]); Class F
//! callers can also choose [`Replacement::RepeatPrevious`],
//! [`Replacement::White`], or [`Replacement::KeepPartial`], and
//! [`DamagedRowScope::Consecutive`] to cap consecutive bad lines. Each
//! replacement says its fault then [`FaultKind::Replaced`], marks the row
//! ([`Row::is_replacement`]), and updates both [`Decoded::replaced`] (TIFF
//! tag 326 `BadFaxLines`) and [`Decoded::max_consecutive_replaced`] (TIFF
//! tag 328 `ConsecutiveBadFaxLines`), and reading goes on at the code.
//! Past the count, or with no code after it, a damaged row ends the
//! decode. Under the rule a row is a line, what lies between two codes,
//! where the data has lines, a code between rows showing that it has:
//! there a row whole at the width with more before the next code is
//! damaged too, where with none tolerated it stands and what follows is
//! read as the next row, so a code missing between two sound rows makes
//! them one replacement. Data flagged as having codes that has none
//! between its rows has no lines, and its rows stand as with none
//! tolerated, whatever codes end it. The look for a row's
//! end reads on to the next code, or, where none comes, to the data's
//! end, once in a decode at the most; and where the block's own bytes
//! hold no code after a row whose end is looked for, one in the bytes
//! that follow is taken for it, so a caller that tolerates damaged rows
//! gives the decoder the block's own bytes.
//!
//! **Caps.** [`Limits`], in [`Options`], are the caller's, with defaults. A
//! decode that would pass one ends before the row that would, and says so
//! ([`End::Cap`]): a cap is never guessed past. Each bounds a hazard of
//! valid data:
//!
//! - [`Limits::output`], 256 MiB of rows by default. A Group 4 block codes
//!   a white row in one bit, so 4 KiB of one bits are 32,768 rows, and at
//!   65,535 columns that's 8 KiB of rows for each bit read. It bounds a block of
//!   no stated height too, and past 4,294,967,295 rows [`Cap::Rows`] does.
//!   [`decode_into`] gives the caller's buffer room no further than it
//!   leaves.
//! - [`Limits::working`], 16 MiB by default: the room of the decoder's
//!   own, the two rows' changes it holds at 4 bytes a change, so 8 bytes
//!   for each change a row may have (a third row's too, half as much
//!   again, where damaged rows are tolerated and rows are read ahead).
//!   Nothing is reserved from the width or
//!   the height: a block 4,294,967,295 columns wide over a few bytes holds
//!   32 KiB.
//! - Each bounds the room. For the moment a row's room or the caller's
//!   buffer grows, an allocator that can't grow a block where it is holds
//!   the old room beside the new: the decoder up to half as much again as
//!   the working cap, and the buffer its old room beside its new, each
//!   within the output cap.
//! - No cap is needed for the rest: a run's make-up codes are refused the
//!   moment their sum passes the row, before another is read, and zeros
//!   are counted inside the data alone, to its end at most.
//!
//! **Rows that never decoded aren't made up.** No byte is written for a
//! row that didn't decode. A caller who wants a whole image makes it of
//! zeros, and paints the rows that come: those that never did are sample 0,
//! whatever the polarity.
//!
//! ```
//! use ccitt::{Decoder, End, Options, Params, Polarity};
//!
//! // The first example's block cut after its third byte: the last code of
//! // its third row is gone, and the end-of-facsimile block.
//! let coded = [0x97, 0x67, 0x9f];
//! let params = Params::group4(16, Polarity::BlackIs1).with_rows(3);
//!
//! // The whole image, its three rows of zeros, each row that comes painted
//! // in its place.
//! let mut image = vec![0; 3 * params.stride()];
//! let mut decoder = Decoder::new(&coded, &params, &Options::DEFAULT).unwrap();
//! while let Some(row) = decoder.next_row() {
//!     let at = row.index() as usize * row.stride();
//!     row.paint(&mut image[at..at + row.stride()]).unwrap();
//! }
//! let decoded = decoder.finish();
//! assert_eq!(decoded.rows, 2);
//! assert!(matches!(decoded.end, End::Fault(_)));
//!
//! // The third row never came, and is the zeros it was made of.
//! assert_eq!(image, [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0000_1111, 0, 0]);
//! ```
//!
//! **PDFium's reading.** A caller that is to draw what a viewer built on
//! PDFium draws, or to find where PDFium ends an inline image, decodes
//! under [`Reading::Pdfium`] ([`Options::with_reading`]), with the
//! parameters PDFium makes of the image's `/DecodeParms`: to draw it,
//! [`pdf::DecodeParms::pdfium_params`], which states the image's own height of
//! rows, as PDFium asks its decoder for them whatever `/Rows` says; and to
//! find where an inline image's data ends,
//! [`pdf::DecodeParms::pdfium_inline_params`], which states the rows PDFium's
//! decoder is made with. It gives the rows PDFium's fax decoder gives of any
//! data, as of chromium/8152, and [`Decoded::read`] is where that decoder
//! stops, unless a cap ended the decode first: PDFium has none, so a caller
//! that looks for its stop fits the output cap to the rows stated
//! ([`Options::for_params`], [`scan`]). A row is read as far as its codes go
//! and given as painted; no fault ends a decode, though each is still said;
//! no end-of-block pattern is read; and before and after rows the reading
//! takes what PDFium takes. What's around the decoder in PDFium stays the
//! caller's: the dictionary's values read as PDFium reads them, each as an
//! integer, a real or a number where a flag is among them
//! ([`pdf::DecodeParms::pdfium_params`]); no image of no data, nor where the
//! decoder isn't made or its rows are fewer bytes than the image's; each
//! row cut, or made white, to the image's width; rows that never came,
//! sample 0; and where an inline image ends, from the decoder's stop.
//!
//! ```
//! use ccitt::pdf::DecodeParms;
//! use ccitt::{End, Options, Reading, decode_into};
//!
//! // The damaged block above: its third row's codes, two V(0) and a V(-1),
//! // are followed by ten zeros and a one.
//! let coded = [0x97, 0x67, 0x9e, 0x80, 0x08, 0x00, 0x80];
//! // An image 16 by 3, its /DecodeParms with no /Rows.
//! let parms = DecodeParms { k: -1, columns: 16, black_is_1: true, ..DecodeParms::default() };
//! let params = parms.pdfium_params(16, 3).unwrap();
//! assert_eq!(params.rows, Some(3));
//!
//! let options = Options::for_params(&params).with_reading(Reading::Pdfium);
//! let mut pixels = Vec::new();
//! let decoded = decode_into(&coded, &params, &options, &mut pixels).unwrap();
//! // The third row is given as painted: black from 2 to 6, and the black run
//! // the V(-1) opened at 11 never painted, as twelve bits that are no code
//! // end the row.
//! assert_eq!(pixels, [0b0000_0000, 0b0000_0000, 0b0011_1100, 0b0000_1111, 0b0011_1100, 0]);
//! assert_eq!((decoded.rows, decoded.read, decoded.end), (3, 5, End::Rows));
//! ```
//!
//! # Parameters
//!
//! Coded data doesn't say how it's to be read: not its width, its coding,
//! whether an end-of-block pattern ends it, its bit order, nor which bit
//! value is black. One plain value, [`Params`], holds what must travel with
//! it; [`pdf::DecodeParms`] is the same as a PDF's `/DecodeParms` spells it
//! (the eight keys of Table 11), and [`tiff::TiffParams`] is the same in
//! TIFF 6.0 / Class F tag terms (`Compression`, `FillOrder`, `T4Options`,
//! `T6Options`, `PhotometricInterpretation`):
//!
//! ```
//! use ccitt::pdf::{DecodeParms, coding_from_k};
//! use ccitt::{Align, Coding, Params, Polarity};
//!
//! // A Group 4 stream's `/DecodeParms`, read from its dictionary by the caller.
//! let parms = DecodeParms {
//!     k: -1,
//!     columns: 2550,
//!     rows: 3300,
//!     black_is_1: true,
//!     ..DecodeParms::default()
//! };
//!
//! // What must travel with the coded bytes, in this crate's terms.
//! let params = Params::from(parms);
//! assert_eq!(params.coding, Coding::Group4);
//! assert_eq!(params.polarity, Polarity::BlackIs1);
//! assert_eq!((params.columns, params.rows), (2550, Some(3300)));
//! assert!(params.end_of_block);
//!
//! // Each row of pixels is a whole number of bytes: 2,550 pixels in 319.
//! assert_eq!(params.stride(), 319);
//!
//! // And back, as a PDF writes them.
//! assert_eq!(DecodeParms::from_params(&params), parms);
//!
//! // As PDFium reads them for an image 2,550 by 3,300: here the same.
//! assert_eq!(parms.pdfium_params(2550, 3300), Ok(params));
//!
//! // Group 3, one-dimensional, no end-of-line codes, each row starting on a byte.
//! let fax = Params::new(coding_from_k(0), 1728, Polarity::WhiteIs1).with_align(Align::RowStart);
//! let written = DecodeParms::from_params(&fax);
//! assert_eq!((written.k, written.end_of_line, written.encoded_byte_align), (0, false, true));
//! ```
//!
//! # `no_std`
//!
//! The crate is `#![no_std]` and uses `alloc`, so a target without `std`
//! brings a global allocator.

#![no_std]

extern crate alloc;

pub(crate) mod bits;
pub(crate) mod codes;
mod decoder;
mod encoder;
#[cfg(any(test, fuzzing))]
#[doc(hidden)]
pub mod fuzz;
mod line;
#[cfg(test)]
mod pages;
mod params;
pub mod pdf;
#[cfg(any(test, fuzzing))]
mod reference;
mod scratch;
#[cfg(any(test, fuzzing))]
mod slow;
pub(crate) mod tables;
pub mod tiff;
#[cfg(test)]
mod witnesses;

pub use decoder::{
    Cap, DamagedRowPolicy, DamagedRowScope, Decoded, Decoder, End, Error, Fault, FaultKind, Limits,
    Options, Reading, Refused, Replacement, Row, Sink, WrongLength, decode, decode_into,
    decode_into_with, scan, scan_with,
};
pub use encoder::{Encoder, Unencodable, encode};
pub use params::{Align, BitOrder, Coding, Params, Polarity};
pub use scratch::Scratch;

// A row's columns are a `u32` and its bytes a `usize` (`Params::stride`):
// a target whose `usize` is narrower doesn't build, rather than cut them.
const _: () = assert!(usize::BITS >= 32);

/// The README's example, run as a doctest.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
pub struct ReadmeDoctests;

#[cfg(test)]
mod tests {
    extern crate std;

    use std::format;
    use std::vec::Vec;

    /// The README is shown on crates.io and docs.rs, where a path beside
    /// the crate reaches nothing: its licence links are the repository's
    /// URLs, the manifest's `repository` and the file, and no link of it
    /// climbs out of the crate.
    #[test]
    fn the_readmes_licence_links_reach_the_files() {
        let readme = include_str!("../README.md");
        let repository = env!("CARGO_PKG_REPOSITORY");
        for file in ["LICENSE-APACHE", "LICENSE-MIT"] {
            let link = format!("[{file}]({repository}/blob/main/{file})");
            assert!(
                readme.contains(&link),
                "{file}'s link isn't the repository's URL"
            );
        }
        assert!(!readme.contains("](../"), "a link climbs out of the crate");
    }

    /// The crate doc's example is the README's first, line for line, so that
    /// what docs.rs shows and what crates.io shows are one example, and each
    /// runs as a doctest, on Rust 1.92 too.
    #[test]
    fn the_crate_docs_example_is_the_readmes_first() {
        let readme: Vec<&str> = (include_str!("../README.md").lines())
            .skip_while(|line| *line != "```rust")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect();
        let doc: Vec<&str> = (include_str!("lib.rs").lines())
            .map_while(|line| line.strip_prefix("//!"))
            .map(|line| line.strip_prefix(' ').unwrap_or(line))
            .skip_while(|line| *line != "```")
            .skip(1)
            .take_while(|line| *line != "```")
            .collect();
        assert!(readme.len() > 10, "the README's first example: {readme:?}");
        assert_eq!(doc, readme);
    }
}
