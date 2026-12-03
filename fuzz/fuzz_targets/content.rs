//! A page's content, on any bytes: read whole and as two streams, joined
//! alike, its tokens tiling it, each operand read as an object and its
//! number as PDFium reads it, its operations its tokens grouped, and read
//! again under small caps, what finding inline images' ends may cost among
//! them, the same up to the cap's error; each read through a sink that
//! keeps its faults the same, the faults inside it in the order of their
//! ends, where an object ends an inline image's dictionary and each lone
//! `BI` told, and each 0x80 and 0xFF read as white-space between tokens
//! told, a space in its place reading the same; each operation typed and
//! stepped through the graphics objects' states; its `q`/`Q` balance,
//! marked content and resource names what their steppers give, an operation
//! at a time, and what it keeps with its ranges taken out, those at the top
//! and every one, in no order and overlapping; and its searches for an
//! inline image's end and its walks past one to `EI`, remembered or not,
//! and its skims of arrays and dictionaries, what plain ones find; its
//! operations written again reading as they did, and the writer's calls its
//! bytes choose read back as written, and resources they choose the same
//! exactly where their digests' bytes are; and its marked ranges at the top
//! taken out, alone and together, and their lists written again without a
//! tool's keys, alone and with what's taken out, what's kept reading as it
//! did; and an image's color space counted alike in its dictionary and in
//! the resources, under any caps on either. Marked content's cap and an
//! inline color space's are held at their edges, and `splice_each`'s reads
//! at its cap and a byte under; content that holds an image a cap sized is
//! refused by every edit; and `Res::of` refuses of the objects it's given
//! exactly what holds data not in memory. And its bytes as a page's
//! `/Contents` and the objects it names, joined under the default cap and a
//! small one, as a plain reading of PDFium's joins them: the same streams, an
//! element that's no stream an empty one, and so a stream whose data doesn't
//! decode, said, or refused by the same object for the same reason, or past
//! the cap. With the `image-ends` feature, which the fuzz crate turns on,
//! it's read with an inline image's DCT and CCITTFax data decoded to find
//! where it ends, and its tokens tile it read by the stand-in too; and its
//! bytes as an inline image's fax parameters and data, where PDFium's
//! decoder and ISO 32000-2 end that within it, and what finding the end
//! costs no more than the bytes after `ID`.

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| pdf_content_streams::fuzz::content(data));
