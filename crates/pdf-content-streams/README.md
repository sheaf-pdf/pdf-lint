# pdf-content-streams

PDF content stream lexer, operator parser, analyzer, writer, and byte-preserving splicer (ISO 32000-2, §7.8.2), matching PDFium's parsing rules as of chromium/8152.

`pdf-content-streams` operates on decoded stream bytes and resource dictionaries without performing file I/O directly. Built on [pdf-tokenizer](https://crates.io/crates/pdf-tokenizer), [pdf-objects](https://crates.io/crates/pdf-objects), [pdf-filters](https://crates.io/crates/pdf-filters), and [pdf-color](https://crates.io/crates/pdf-color), it re-exports `pdf-objects` and `pdf-color` for version-matched interop.

## Core Concepts

- **Token & operation lexing (`tokens`, `operations`, `Operand`):**
  - `tokens` yields byte ranges and raw token slices bounded exactly where PDFium's content parser ends them (including arrays, dictionaries, and inline images).
  - `operations` groups operands with their trailing operator (`Operator` typed per ISO 32000-2 Annex A, alongside `Category` and graphics-object `State` transitions).
  - `Operand` defers value parsing until requested (`name`, `Operand::number`, `object`), and optional `fault::Sink` hooks report where ISO 32000-2 differs from PDFium at zero cost when `()` is passed. A `fault::Fault` names its kind (`Fault::kind`, a `fault::FaultKind`, fieldless), as what stops a read does (`Error::kind`, an `ErrorKind`): each's `name` is the variant's name in kebab case (`ErrorKind::HexString` is `hex-string`), which stays as it is where the words change, and each's `ALL` lists every kind.
- **Inline-image boundary detection & dictionary expansion (`InlineImage`, `ResCx`):** Unfiltered inline images are sized from their image dictionary and resource color space component counts (`ResCx::read`); Flate and LZW inline images decode via `pdf-filters` to find where PDFium stops, optional `image-ends` support decodes DCT (JPEG) and CCITTFax streams, and `InlineImage::to_dict` (`expand_inline_key`, `expand_inline_value`) expands ISO 32000-2 §8.9.7 abbreviations into a standard `Dict`.
- **Multi-stream pages (`Join`, `Concat`, `contents`):** Concatenates a page's `/Contents` stream array with separating spaces (matching PDFium) while mapping byte spans back to individual streams (`Pos`, `SpanAcross`); `contents` lists the streams `/Contents` names, as the join takes them, without decoding any.
- **Page analysis (`balance`, `marked`, `names_used`, `kept`):** Inspect `q`/`Q` graphics-state balance, marked-content sequences (`BMC`/`BDC`/`EMC`) with resolved property lists, and referenced resource names—either as whole-page passes or single-operation steppers (`Balance::take`, `MarkedNest::step`, `NameSet::take`). `Balance::isolation` says how many `q`s and `Q`s around content keep what it leaves set from what's drawn after it.
- **Content writing & deduplicated resources (`ContentWriter`, `Res`, `Reserved`):** Emit canonical PDF content operators while deferring resource naming (`ContentWriter::named`) so generated names avoid collisions with existing `/Resources` bindings (`Reserved::read`). `Res` hashes resource object graphs via XXH3-128 (`ResId`) so identical resources deduplicate cleanly in maps. Each resource is written into any pdf-objects `ObjectStore` once a file (`Res::object_in`), through a `HashMap<Res, ObjectId>` the caller keeps, and what content draws with is bound into a `/Resources` of its own (`ResourceNeeds::bound`) or one there already (`ResourceNeeds::bind`, which copies a dictionary other pages share before binding into it, as pdf-objects' `store::copied` copies one out, by the read triage); a store that rolls back rolls that cache back with it.
- **Safe byte splicing (`splice`, `splice_each`, `without_keys`):** Remove byte ranges (such as marked-content blocks) from a page's streams while preserving surrounding bytes verbatim, rejecting removals that could alter downstream graphics state and re-verifying spliced output.
- **Resource bounds & log hygiene (`Budget`, `OPERANDS`, `DEPTH`, `VALUES`, `SPACE_VALUES`):** Every pass spends the call's `pdf_objects::limits::Budget` (inline images' ends found, inline color spaces looked up, splice checks as work; marked content kept as memory; an inline image's data and a page's joined streams at most `stream_bytes`), and stops at the crate's constants for operands, nesting and values, never panics on untrusted content, and bounds what it prints: `Debug` gives strings, operands and image data by their length, and a fault's words quote content escaped and cut at 40 bytes, one line whatever it holds. `Tokens` and `Operations` own the budget they're handed and give back what's left (`into_budget`).

## Quickstart

Join two page content streams from a stream provider, iterate operations, and inspect graphics balance and marked content:

```rust
use pdf_content_streams::pdf_objects::limits::{Bounds, Budget};
use pdf_content_streams::pdf_objects::{
    Object, ObjectId, Unreadable, Why, WithStreams, resolve_fn,
};
use pdf_content_streams::{
    CodedEnds, Join, Operator, Pos, Properties, ResCx, balance, marked,
};

// A reader that gives streams 4 and 5, decoded.
let nothing = resolve_fn(|_: ObjectId| None::<&Object>);
let streams = WithStreams::new(nothing, |id: ObjectId, _limit: usize| match id.number {
    4 => Ok(b"q /Span <</MCID 0>> BDC BT (Hel".to_vec()),
    5 => Ok(b"lo) Tj ET EMC Q".to_vec()),
    _ => Err(Unreadable::new(id, Why::Damaged, "no such stream")),
});
// The call's budget, which a stream that fails to decode spends.
let (mut join, mut budget) = (Join::new(&Bounds::DEFAULT), Budget::default());
join.push_from(&streams, ObjectId::new(4, 0), &mut budget).unwrap();
join.push_from(&streams, ObjectId::new(5, 0), &mut budget).unwrap();
let page = join.finish();

// Each operation, with the operands before it, spending the budget.
let res = ResCx::none();
let mut read = page.operations(&res, budget.take());
let ops: Vec<_> = read.by_ref().collect::<Result<_, _>>().unwrap();
budget = read.into_budget();
let names: Vec<_> = ops.iter().map(|op| op.name()).collect();
assert_eq!(names, [&b"q"[..], b"BDC", b"BT", b"Tj", b"ET", b"EMC", b"Q"]);
assert_eq!(ops[3].operator(), Operator::Show);

// Operands are read when asked. Operand 0 is the last, as PDFium takes them.
assert_eq!(ops[1].arg(1).unwrap().name().as_deref(), Some(&b"Span"[..]));
let props = ops[1].arg(0).unwrap().object().unwrap();
let mcid = props.as_dict().and_then(|d| d.get(b"MCID"));
assert_eq!(mcid.and_then(Object::as_integer), Some(0));

// The string runs from the first stream into the second, as in PDFium.
let shown = page.span(ops[3].range());
assert_eq!(shown.start, Pos { stream: 0, at: 27 });
assert_eq!(shown.end, Pos { stream: 1, at: 6 });

// The page's `q`/`Q` balance, and its marked content.
let ends = CodedEnds::StandIn;
assert_eq!(balance(&page, &res, ends, &mut budget).unwrap().net, 0);
let lists = Properties::default();
let found = marked(&page, &lists, &res, ends, &mut budget).unwrap();
assert_eq!(found[0].tag, b"Span");
assert_eq!(found[0].span.to_string(), "stream 0 byte 2 to stream 1 byte 13");
```

Write content and assign collision-free resource names at finalization:

```rust
use pdf_content_streams::pdf_objects::{Object, ObjectId, dict, resolve_fn};
use pdf_content_streams::{ContentWriter, Res, Reserved};

let font = Res::dict(dict! {
    "Type" => Object::name("Font"),
    "Subtype" => Object::name("Type1"),
    "BaseFont" => Object::name("Helvetica"),
})
.unwrap();
let mut w = ContentWriter::new();
w.begin_text();
w.font(font.clone(), 12.0);
w.text_move(72.0, 700.0);
w.show(b"Hello, (world)");
w.end_text();
let (content, needs) = w.named(&Reserved::default());
let name = String::from_utf8_lossy(&needs.0[0].name).into_owned();
let want = format!("BT\n/{name} 12 Tf\n72 700 Td\n(Hello, \\(world\\)) Tj\nET\n");
assert_eq!(content, want.as_bytes());

// Avoid colliding with an existing `/Resources` binding for a different font:
let objects = [Object::from(dict! {
    "Type" => Object::name("Font"),
    "BaseFont" => Object::name("Courier"),
})];
let resolve = resolve_fn(|id: ObjectId| objects.get((id.number as usize).checked_sub(1)?));
let resources = Object::from(dict! { "Font" => dict! { name.as_str() => Object::reference(1) } });
let (_, renamed) = w.named(&Reserved::read(resolve, Some(&resources)));
assert_ne!(renamed.0[0].name, needs.0[0].name);
assert_eq!(renamed.0[0].res, font);
```

## Cargo Features

- **`image-ends`** *(optional)*: Enables exact DCT ([zune-jpeg](https://crates.io/crates/zune-jpeg)) and CCITTFax ([ccitt](https://crates.io/crates/ccitt)) inline-image end detection when a reading's `CodedEnds` is `CodedEnds::Decoded` (`Tokens::coded_ends`, `Operations::coded_ends`, or the `ends` the page passes take).
- **`simd`** *(optional)*: Enables runtime CPU SIMD dispatch in `memchr`, `twox-hash`, and (when enabled) `zune-jpeg`.
- **`tracing`** *(optional)*: Emits `tracing` spans (byte lengths and counts only, never content) around page passes, splices, resource reads, and `ContentWriter::named`.

## License

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
