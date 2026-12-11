# Changelog

## 0.1.0-alpha.3 (unreleased)

### Added

- `SmallBytes` and `Name` inline small-buffer byte types (`<= 15` bytes inline), shrinking `Object` to 64 bytes and `Entry` to 112 bytes on 64-bit targets.
- `ResolveFn` / `resolve_fn` closure adapter and `Resolve` implementations for `&BTreeMap<ObjectId, Object>`, `&HashMap<ObjectId, Object, S>`, `Box<R>`, `Arc<R>`, `&WithStreams<R, F>`, and `&(dyn Resolve + Send + Sync)`.
- `Streams::decoded_standard`, `DecodedStream`, `FilterTail`, `FilterStep`, and shared `/Filter` + `/DecodeParms` pipeline parsing (`streams::parse_filter_chain`, `parse_filter_chain_with`, `ParsedFilterChain`, `StandardFilter`, `FilterPredictor`, `PredictorLayout`, `Unfiltered`, `expand_filter_name`, `FILTERS`): decode indirect streams through leading standard filters while stopping at trailing non-standard or image codecs (`DCTDecode`, `CCITTFaxDecode`, `JBIG2Decode`, `JPXDecode`), defaulting to `Streams::decoded` for existing implementations.
- `text::pdfium` submodule (`decode`, `Text`, `Encoding`, `Quirk`) for PDFium text-string decoding (as of chromium/8152), `text::decode_str(bytes, rules)`, `Str` decode helpers (`decode`, `decode_pdfium`, `decode_str`, `is_encrypted`), `Text::languages` for ISO 32000-2 §7.9.2.2.2 `0x1B` language tags, and `const fn pdf_doc_byte(char) -> Option<u8>`.
- `OwnedFault` (`Fault::into_owned`), `FaultSink` adapter from `fault::Sink<OwnedFault>` to `parse::Sink`, and `parse::Sink` implementations for `Vec<(Span, Fault<'a>)>` and `Vec<(Span, OwnedFault)>`.
- Parser faults `Fault::ZeroObjectNumber`, `Fault::SignedObjectId`, `Fault::StreamSpace`, `Fault::BeforeEndstream`, and `Fault::NoEndobj`; serializer errors `serialize::Error::RealOutOfRange`, `InlineStream`, `NulName`, and `ZeroObjectId`.
- `parse::Limits::new`, `Limits::with_nesting`, and `Limits::with_values`; `Object::eq_value`, `Object::name`, `Object::with_span`, and `Object::clear_span`; `Span::try_new`, `Span::slice_in`, and `Span::stream_slice_in`; `ExactSizeIterator` on `Dict` iterators (`Iter`, `IterMut`, `LastEntries`, `Duplicates`).
- Optional `filters` Cargo feature (`pdf-filters` without Flate backends, re-exported as `pdf_objects::pdf_filters`): canonical bidirectional `From` conversions between `StandardFilter`/`FilterPredictor`/`PredictorLayout` and `pdf-filters`'s `Filter`/`Predictor`/`Layout`, `streams::filter_reading(Rules) -> pdf_filters::Reading`, and `ParsedFilterChain::to_filters`.
- `StreamStatus` (`Intact`, `Partial`) on `DecodedStream` (`DecodedStream::partial`, `with_status`, `is_intact`, `is_partial`) so `Streams` implementations can report partial/damaged recovery honestly.
- `Triage` (`Damaged`, `Limit`, `Propagate`) and `Unreadable::triage(self)` for canonical `Why` classification, with `Why::Filter` now documented as valid from `Resolve::resolve` for compressed object-stream containers.
- `Why::Bounds`: a read past the reading's own `Bounds` (a stream whose data decodes past its `stream_bytes` where that's less than the caller's limit, or an object in an object stream those bounds, `stream_bytes` or `memory`, cut off before it), which a reading opened again with larger bounds reads. `triage` propagates it, as it does `Why::Capped`.
- `Unreadable::goes_without(&self)`, the use rule for stream data: true for `Why::Damaged` and `Why::Filter`, where the file broke the data and a reader goes without it, telling a fault, as PDFium does; every other reason is the reader's or the caller's and is never read as no data.
- `chain` (`Chain`): writes an error and each of its sources, joined by `": "`, so that text made of an error whose cause is its `source()` keeps the cause's words.
- `FilterChainError` is a `std::error::Error` where the resolver's error is one, each arm the error it holds, its words and its `source()`; `serialize::Refused::Write` is too. `Refused::Encrypt` keeps the encryptor's error in its words, as `Encrypt::Error` need only print.
- `access` module: dual-mode ISO 32000-2 and PDFium (`as of chromium/8152`) object accessors (`follow`, `follow_non_null`, `follow_id`, `direct`, `integer_for`, `i64_for`, `number_for`, `f32_for`, `bool_for`, `dict_of`, `dict_for`, `array_of`, `array_for`, `name_for`, `byte_string_for`, `stream_of`, `own_dict`, `pdfium_i32`, `pdfium_f32`, `pdfium_integer_of`, `pdfium_float_of`, `pdfium_real_text`, `Access`, `Reached`, and `access::Fault`).
- `limits` module: resource limits by what each is for. `Bounds` (`stream_bytes`, 256 MiB; `memory`, 2 GiB; `work`, 2^30 units; `DEFAULT`, the `const` setters `with_stream_bytes`, `with_memory` and `with_work`, and `budget`) are the only limits a caller sets, bounding what a hostile file may cost; each call spends one live `Budget` made from them (`from_bounds`, `unlimited`, `stream_bytes`, `stream_limit` as the lesser of `stream_bytes` and the bytes left, `charge_memory`, `release_memory` and `charge_work`, a refused charge leaving what's used as it was and only a release saturating, and `take`, which moves it out for an iterator to own and give back, leaving one that refuses every charge), refusing with `BudgetExhausted`. `HOPS` (32) is how many references a chain followed reference by reference passes through across the family (`Access::with_default_hops`), and `WORK_BYTES` (64) how many bytes scanned count as one unit of work.
- `fault::DecodedSpan`, `Place::decoded()` (`Place::in_decoded`, `with_at`, `with_decoded`, `From<DecodedSpan>`), `fault::map_sink` (`MapSink`), whose map takes each fault with its `Place` and gives the fault and place the inner sink is told, so a reader handing its reads to another tells its own faults at its own places, and bounded control-escaped `Display` quoting (`fault::quote`, `quote_max`, `Quoted`, `QUOTE_MAX_BYTES`).
- `Object::decrypt` (`Decrypt`) and `Object::mark_strings_plain` for narrow, span-preserving in-place decryption of `Str::Encrypted` leaves without permitting structural edits.
- `Structure` (`Object::structure`, `Dict::structure`, `Value::structure`, etc.): zero-allocation structure-only `Debug` adapter printing kinds, lengths, numbers, object IDs, and spans without text bytes.
- `store` module: `ObjectStore`, where a writer puts the objects it makes and changes, value by value (`lookup`, which reads as `Resolve::resolve` does; `reserve`; `put`; and a provided `add`), with no reading rules, budget or sink and puts that can't fail, so that copy-on-write, transactional, and undo-history object stores implement it alike; object-safe. `Stored`, a store read as a `Resolve` (a `Copy` view; its `Debug` prints nothing of its store). `Overlay`, a store over any resolver whose puts are held beside it and never written into it (`new`, `searching`, `base`, `puts`, `into_puts`), new numbers after the one its caller gives (the largest the resolver holds), or found by search where that isn't known; its `Debug` gives how many objects are put and the next number. A `reserve` gives a number the store holds no object at and no call gave, and a `put` takes any number, so an overlay's puts commit into its store through `put`, its next `reserve` past them.

### Changed

- **Breaking:** `Why::Capped` is now a constant cap alone (the parser's nesting and values, a filter chain past `FILTERS`, a chain through `HOPS`, the cap on a stream's data of a reader with no bounds to be opened again with); a reading's own `Bounds` are `Why::Bounds`. `Why` is not exhaustive, so this compiles as it did, but a match that names `Capped` meets the bounds as `Bounds`, and should name both where it treats them alike.
- **Breaking:** `Resolve` has one method, `resolve`, which gives `Result<Option<&'o Object>, Unreadable>`: the object, none where there's none, or why it doesn't read. It was `fn resolve(&self, id) -> Option<&'o Object>`, which read an object that doesn't read as one that isn't there, beside a provided `try_resolve`, which said why where an implementation wrote it; `try_resolve` is now `resolve`, and the lossy reading is gone. An implementation writes `resolve` alone, saying why, so none can claim never to fail by leaving it out; one that wraps another (`Box`, `Arc`, `&dyn Resolve`, `WithStreams`) forwards it. A closure's (`ResolveFn`) and a map's never fail. A caller that read lossily, `if let Some(o) = r.resolve(id)`, reads `r.resolve(id)` with `Unreadable::triage` (absent only where the file damaged the object), or, where taking an object that doesn't read for none is meant, spells it out, `r.resolve(id).ok().flatten()`, saying why, or reads through `access`' accessors, which read as PDFium's do.
- **Breaking:** `Limits`, the parser's own caps, is reached as `parse::Limits` alone, no longer re-exported at the crate's root beside `Bounds`, the only limits the family's readers take from a caller.
- **Breaking:** `StandardFilter` is `#[non_exhaustive]`, as a later edition or an extension may add a filter the generic pipeline decodes. `Value`, `Str`, `Form`, `parse::Body`, `FilterPredictor` and `FilterChainError` are documented as exhaustive on purpose.
- **Breaking:** Removed `Object::as_written_mut` in favor of `Object::decrypt` (`Decrypt`) and `Object::mark_strings_plain`, ensuring every structural mutation unconditionally clears spans.
- **Breaking:** Encapsulated `Place::at` behind `Place::at()` / `Place::decoded()` (mutually exclusive compact storage keeping `Place <= 48` bytes on 64-bit targets).
- `FilterStep` now derives `Debug` (matching the bounded `Debug` policy); callers needing zero-text logging use `Structure`.
- **Breaking:** Removed blanket `impl<F: Fn(ObjectId) -> Option<&Object>> Resolve for F` in favor of `ResolveFn` / `resolve_fn` to avoid trait coherence conflicts on smart pointers and wrapper types.
- **Breaking:** Encapsulated `Span` fields (`start()`, `end()`, `stream()`, `len()`, `is_empty()`, `range()`), `Object::at` (`at()`, `with_span()`, `clear_span()`), and `Entry` fields (`key()`, `key_at()`, `value()`, `value_mut()`, `set_key()`).
- **Breaking:** Replaced `Value::Name(Vec<u8>)` with `Value::Name(Name)` and `Str::Bytes` / `Str::Encrypted` payloads with `SmallBytes`; removed `Str::Text(String)` and `From<&str>` / `From<String>` -> `Value::Name` conversions on `Object` (use `Object::name` or `Object::text`).
- **Breaking:** Separated ISO 32000-2 `text` (`Encoding::{Utf16Be, Utf8, PdfDoc}`) from `text::pdfium`; `serialize::name` now returns `Result<(), serialize::Error>` to reject NUL bytes; replaced `Encrypt::clear_key` with `Encrypt::is_clear_key(&self, id, dict, key) -> bool`.
- **Breaking:** `Parser::header(&mut self, sink)` now accepts a fault sink, `Parser::body` / `Parser::stream` consume trailing `endobj` (or emit `Fault::NoEndobj`), and `parse::Error` is boxed (`8` bytes, dereferencing to `parse::ErrorKind`).
- Converted `Object` (`Drop`, `Clone`, `PartialEq`, `eq_value`), `Parser`, and `serialize` container walks to iterative heap-stack state machines for constant call-stack usage on deeply nested inputs.
- `Dict` lookup and duplicate detection use an inline 64-entry `u64` bitset and deterministic index sorting above 64 entries; `Dict::set` updates the last matching entry in place and removes shadowed duplicates.
- `WithStreams::decoded` now enforces the caller's byte `limit` (`Why::Limit`), and `Debug` redacts `Str::Encrypted` and `Data::Bytes` payloads alongside capped `Fault` byte previews.
- Raised MSRV from Rust 1.89 to 1.92 to match the workspace.
- What a parser fault, a parse error and `Unfiltered` quote of a file (a name, a number, a string, a keyword, a filter's name, a key) goes through `fault::quote`: escaped as `{:?}` escapes a string (a control character, `"`, `\` and a character that turns the text's direction among them), read as UTF-8 with U+FFFD for what isn't, and cut at 40 bytes before a character, marked `…` where it's cut. They were written as read, or cut at 40 bytes unmarked. A word of ASCII letters, digits and punctuation under 40 bytes is said as it was; a fault that quotes a string with a CR in it says `\r`. The fields keep the bytes as read. A delimiter where a value should be (`ErrorKind::Token`) is quoted with its quotes, as it was.
- `text::Text`'s and `text::pdfium::Text`'s `Debug` give the text, and each language tag, as a string's bytes print, escaped, their first 64 bytes, then their length; `Unfiltered`'s gives a filter's name and a key as a `Name` prints. They printed them whole.

### Fixed

- `StreamHead::scanned()` skips false `endstream` matches followed by regular characters, records window-boundary touches when `endstream` lands at a non-final window cut, and strips at most one preceding EOL (`\r\n`, `\n`, or `\r`).
- `text::decode` maps all 24 undefined bytes in ISO 32000-2 Table D.2 to `U+FFFD` with `Quirk::Undefined(u8)`, restricts `Object::text` verbatim `PDFDocEncoding` selection to defined identity code points, and strips `0x1B` language escapes before UTF-8/UTF-16 decoding.
- `serialize::real` round-trips finite `f64` values whose fixed-point token fits within 255 bytes instead of clamping at `3.4e38` or flushing subnormals to `0.0`.

## 0.1.0-alpha.2 (2026-11-07)

### Changed

- Raised MSRV from Rust 1.85 to 1.89 to match the workspace.

## 0.1.0-alpha.1 (2026-11-06)

First release. Pre-1.0 alpha releases may include breaking API changes documented here; depend on the exact version (`=0.1.0-alpha.1`).

### Added

- `Object`, `Value`, `ObjectId`, `Version`, and `Span`: owned PDF object representation (null, bool, integer, real, name, string with `Form`, array, `Dict`, boxed `Stream`, and `Ref`) paired with optional byte/object-stream spans that clear along mutated paths (`value_mut`, `as_*_mut`) while preserving spans on non-structural edits (`as_written_mut`).
- `Dict`, `Entry`, and `dict!`: entry-order-preserving dictionary retaining key spans and duplicate keys (`get`, `set`, `push`, `remove`, `remove_duplicates`) with named, fused iterators (`Iter`, `IterMut`, `LastEntries`, `Duplicates`).
- `Stream` and `Data`: stream dictionary + payload representation (`Data::At`, `Data::Bytes`, `Data::Unplaced`) with `/Length` synchronization (`Stream::new`, `set_bytes`).
- `Resolve` and `Streams` (`WithStreams`, `Unreadable`, `Why`): traits decoupling domain crates from file I/O for indirect object resolution and bounded stream decoding.
- `Object::references`, `Object::renumber`, and `Object::unplace`: source-order reference iteration, reference renumbering, and span stripping.
- `fault::Sink` and `fault::Place`: zero-cost-when-disabled (`()`) or collected (`Vec<(Place, F)>`) non-fatal diagnostic sink shared across domain crates.
- `parse::Parser`, `Limits`, and `Fault`: direct and indirect object parser over `pdf-tokenizer` supporting strict ISO 32000-2 (`Rules::Iso`) and PDFium (`Rules::Pdfium`) lexical rules, windowed file reads (`Error::Short`), object streams (`in_stream`), and nesting/value caps.
- `serialize` and `serialize::Encrypt`: canonical PDF object and stream serialization (`write`, `indirect`, `indirect_stream`, `indirect_with`, `indirect_stream_with`) with on-the-fly reference renumbering (`Renumber`) and streaming string/stream encryption hooks.
- `text` codec: UTF-16BE, UTF-8, and `PDFDocEncoding` text string decoding (`decode`, `decode_with`, `Quirk`) and lossless encoding (`encode`, `encode_as`, `Object::text`, `Unencodable`).

### Notes

- Re-exports `pdf-tokenizer` at `pdf_tokenizer`. Extracted and expanded from `pdf-lint 0.1.0`'s internal object, parser, text, and version modules.
