# pdf-lint

Validate PDF files against the [Arlington PDF Model](https://github.com/pdf-association/arlington-pdf-model) (the PDF Association's machine-readable grammar of ISO 32000-2) and ISO 32000-2 rules for content streams, page trees, name/number trees, XMP metadata, color spaces, fonts, object streams, and linearization.

`pdf-lint` ships as both a standalone command-line tool and a Rust library. It parses, decompresses, and decrypts PDFs directly from raw bytes (requiring no external tools like `qpdf`), so every finding points to the exact file or decoded-stream byte range where the problem occurs:

```text
example.pdf: PDF 1.7, 6 objects checked, 2 findings
- type: PageObject/MediaBox at Root/Pages/Kids[0], in 3 0 R (merged): [0 0 612] [bytes 163..182]
    | /MediaBox [0 0 612]
- duplicate: PageObject/Rotate at Root/Pages/Kids[0], in 3 0 R (merged): 90 (its key written again later) [bytes 152..162]
    | /Rotate 90
```

## Checking Only What Your Tool Wrote

Most real-world PDFs already contain minor spec violations. If your software edits or updates existing PDFs, validating the entire output file produces noisy reports full of pre-existing issues. `pdf-lint` provides targeted diff and scoping modes:

- **`--last-update`** — Validates only objects written in the newest incremental update (without needing the original input file). Rewritten objects are checked as `merged`, newly added objects as `built`, and findings already present in the preceding revision are suppressed.
- **`--baseline in.pdf`** — Suppresses findings that already existed in `in.pdf`. Incremental updates are matched by object ID; full rewrites (which renumber objects) are matched by structural path (e.g. `Root/Pages/Kids[3]/Annots[0]`).
- **`--hold objects.txt`** — Validates only the object IDs listed in `objects.txt` (`12 0 built` for newly constructed objects, `3 0 merged` for modified objects).
- **`--exempt keys.txt`** — Allows custom private keys in `built` objects (one PDF name per line, e.g. `/MyKey` or `/My*` prefix wildcards).
- **`--unlisted <built|all|never>`** — Controls where keys absent from the Arlington grammar are reported (`built` by default, since `merged` objects often carry third-party keys from the input PDF; Annex E second/third-class names are always allowed).

## What It Checks

`pdf-lint` walks all objects reachable from the trailer—plus object streams, linearization dictionaries, and historical trailers from earlier incremental updates—and validates:

- **Arlington object grammar:** Key types, direct vs. indirect requirements, required keys (including inherited page attributes), allowed values, special-case predicates, PDF version introductions/deprecations (`--deprecations`), broken references, unlisted keys, and duplicate dictionary keys.
- **Merged form fields & widgets:** Dictionaries that combine a single form field and widget annotation (ISO 32000-2 §12.5.6.19) are validated against both Arlington tables simultaneously unless `--one-table` is passed.
- **Declared extensions:** Automatically enables extensions declared in `/Extensions` (`ADBE_Extn3`, `ETSI_PAdES`, `/ISO_` specs) or XMP metadata (`ISO_19005_3`, `PDF_VT2`), plus any passed via `--extensions` (such as `AAPL`, `OpenOffice`, `Malforms`).
- **Page trees & viewer divergences (`page-tree`, `viewer`):** Validates `/Kids`, `/Parent`, `/Count`, cycles, and empty trees via [pdf-semantics](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-semantics), and flags cases where a PDFium-based viewer sees a different page count, page object, or page box/rotation than strict ISO 32000-2 rules.
- **Name and number trees (`tree`):** Checks `/Limits`, key ordering, duplicate/looping nodes, and empty intermediate nodes.
- **XMP metadata (`xmp`):** Validates UTF-8 encoding and well-formed XML structure of the catalog's metadata stream, decompressed and decrypted as content streams are.
- **Color spaces & fonts (`color-space`, `font`):** Validates Indexed lookup table lengths, ICC `/Alternate` component counts, Separation/DeviceN colorants, simple font `/Widths`, CIDFont `/DescendantFonts` and `/W` arrays, `/ToUnicode` and `/UseCMap` streams, and `/CapHeight` requirements on Latin fonts via [pdf-color](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-color) and [pdf-fonts](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-fonts).
- **Object streams (`packed`):** Flags prohibited entries inside object streams (nested streams, `/Encrypt`, `/Length` targets, linearization dictionaries, and unencrypted strings in encrypted files).
- **Content streams (`balance`, `marked`, `operator`, `operands`, `resource`, `content`, `unused`):** Validates `q`/`Q` graphics-state balance, `BMC`/`BDC`/`EMC` nesting, allowed operator states (ISO 32000-2 Figure 9), Annex A operand counts/types, missing `/Resources` entries, lexical divergences between ISO 32000-2 and PDFium, and optionally `--unused` resources via [pdf-content-streams](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-content-streams).
- **Linearization (`linearization`, `updated`):** Validates Annex F layout, offsets, and hint tables via [pdf-linearize](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-linearize) (with `--departures` for minor real-world deviations), and flags linearized files whose linearization was voided by a later incremental update.
- **Low-level syntax & structure (`reader`):** Flags stream `/Length` mismatches, missing `endobj`, non-20-byte xref rows, trailing bytes past `%%EOF`, overlapping object-stream offsets, and filter/decryption faults via [pdf-structure](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-structure).

Checks that cannot be completed due to missing passwords, unsupported security handlers/filters, or resource caps are recorded in `not_checked` counts rather than guessed.

## The command line

```text
Checks each FILE against the Arlington PDF Model, and its content against
ISO 32000-2, reading it from its bytes, and prints each finding with the
bytes it's at. It decodes object streams, cross-reference streams and
content streams, and decrypts what's encrypted, itself.

Usage: pdf-lint [OPTIONS] <FILE>...

Arguments:
  <FILE>...  a file to check; - is standard input

Options:
      --hold <FILE>           hold only the objects FILE names, a line each:
                              `12 0 built` or `3 0 merged`
      --built                 hold every object as built, so that a key the
                              model doesn't list is a finding
                              (by default, as merged)
      --exempt <FILE>         keys a built object may have though the model
                              doesn't list them, a name a line: `/MyKey`, or
                              `/My*` for every key it begins
      --unlisted <W>          which held objects a key the model doesn't list is
                              a finding in: built (the default), all, or never;
                              it's counted in any
      --deprecations          find what the version checked at deprecates: a
                              key, a type or a value (by default, counted only)
      --unused                find each resource the content read never uses, as
                              a font or an image its resources name for nothing
                              (by default, counted only); not --unlisted's keys
      --departures            find a linearized file's departures from Annex F
                              that readers get past, as its errors are
                              (by default, counted only)
      --extensions <E>        check each FILE under these extensions too,
                              besides those it declares: the model's names for
                              them, a comma between (Malforms,AAPL)
      --last-update           hold only the objects the newest incremental
                              update wrote: those it rewrote as merged, new
                              ones as built; and leave out what a rewritten
                              object, or the trailer, already had in the
                              revision it updates
      --baseline <FILE>       leave out the findings FILE, the file each FILE
                              was written from, already had: an incremental
                              update of it object by object, a rewrite of it by
                              where each finding is, or, where FILE has nothing
                              there, anywhere in it
      --pdf-version <V>       check each FILE as PDF V, 1.0 to 1.7 or 2.0, not
                              as the version its header and catalog give, and
                              what it's set against, a baseline or the revision
                              before an update, as V too
      --model <DIR>           check against the tables in DIR, a checkout of the
                              Arlington model's tsv/latest, as they are, not the
                              embedded ones, whose cells that contradict
                              ISO 32000-2 are corrected
      --one-table             check each object as one table, as TestGrammar
                              does: a field and its widget merged in one
                              dictionary as one of the two (by default, as
                              both), and a key unlisted by the first table
                              that reaches an object though another that
                              does lists it
      --allow <TSV>           leave out the findings TSV allows: a # header,
                              then table, key, rule, file, version and reason,
                              tab apart; a version, as the file is checked as
      --full                  print the whole report: tables, checks not made,
                              keys the model doesn't list
      --password <PW>         the files' password, user or owner, when it isn't
                              empty: tried in its SASLprep form (RFC 4013) and
                              as UTF-8, then in PDFDocEncoding, WinAnsiEncoding
                              and MacRomanEncoding; it's in the process's
                              arguments, which others on the machine may read:
                              --password-file keeps it out
      --password-file <FILE>  the files' password, as --password takes it, but
                              read from FILE's first line, its line end off, and
                              no further; - is standard input
      --jobs <N>              check N files at once (by default, as many as
                              there are CPUs); the report is in the files' order
                              all the same
      --format <F>            text (the default), or json: a line of JSON for
                              each file, with its findings and the whole
                              report's counts
  -V, --version               print the version, and the model's commit,
                              corrections, additions and hash
  -h, --help                  print this

It exits 0 when every file is clean, 1 when there are findings, and 2
when a file can't be read or the command line is wrong.
```

## Text Output

Each file's report is a line naming the file and its counts, then a line for each finding (its rule, table and key, path, object, how it's held, value, and where its bytes are), with those bytes, escaped, on a line under it. A name, key, string or tree entry the file gives is shown by its first 80 bytes, cut at a whole character and marked `…`, and a key or value by its first 80 characters. Each control or format character, line or paragraph separator the file gives a line, or a file's name, is written `\u{..}`, so a file never writes to the terminal or starts a line of its own.

## JSON Output (`--format json`)

With `--format json`, `pdf-lint` emits one JSON object per line (JSON Lines):

- **Metadata & configuration:** `pdf_lint` (tool version), `file`, `version`, `checked_as`, `model` (64-hex-digit SHA-256 hash of the active Arlington tables), `extensions`, `one_table`, `unlisted_in`, `deprecations`, `unused_findings`, `departure_findings`.
- **Findings (`findings`):** Array of objects with `rule`, `code`, `table`, `key`, `path`, `object` (`[num, gen]` or `null`), `made`, `value`, and `at` (`{ "stream": [num, gen] | null, "start": usize, "end": usize }` or `null`).
- **Finding codes (`code`):** A name for the kind of thing a finding says, which stays as it is where the words of its `value` may change: group findings, or act on one kind of them, by it. It is the rule's name (`missing`, `operands`), or, for a finding in the words of the reader that told it, the rule's name, `/`, and the kind's name (`font/widths-length`, `color-space/lookup-length`, `reader/xref-length`, `linearization/page-count`, `packed/stream`); what stops content being read is `content/stop/` and its kind (`content/stop/string`). The library lists every code of its version (`Code::all()`); the development branch's are in [`codes.txt`](https://github.com/sheaf-pdf/pdf-lint/blob/main/crates/pdf-lint/codes.txt).
- **Summary counts:** `objects`, `keys`, `carried`, `allowed`, `tables`, `not_checked`, `unlisted`, `deprecated`, `content_read`, `linearized` (`"holds"`, `"fails"`, `"updated"`, `"not-taken"`, or `null`), `unused`, `departures`, `ignored`, `no_table`, `ties`, `truncated`, `two_contexts`, and `two_tables`.
- **Unreadable files:** Emit `{ "pdf_lint", "model", "file", "error" }`.

## Installation & Library Usage

### Prebuilt Binaries

Each [GitHub release](https://github.com/sheaf-pdf/pdf-lint/releases) provides self-contained archives for Linux (`x86_64`, `aarch64`, static musl), macOS (`arm64`, `x86_64`), and Windows (`x86_64`, static CRT), bundled with required third-party notices. *(On macOS, if downloaded via a browser, clear Gatekeeper quarantine with `xattr -dr com.apple.quarantine <folder>`.)*

### Building from Source

```sh
cargo install --locked pdf-lint
# or from a local checkout:
cargo install --locked --path crates/pdf-lint
```

### Using `pdf-lint` as a Rust Library

Depend on `pdf-lint` with `default-features = false` to omit CLI-only dependencies (`clap`, `serde`, `serde_json`, `anyhow`):

- **`pdf_lint::check(&data, &hold, &options)`** validates a file from its bytes: it reads them by ISO 32000-2's rules, opens an encrypted file with `Options::passwords`, and checks the objects `hold` names with their content, font, and metadata streams, historical revision prefixes, and Annex F linearization. A file that isn't checked is an `OpenError` (`Locked`, or `NoUpdate`). `Options::stream_bytes` and `Options::memory` bound what the reader decodes of a hostile file, and `Options::content_budget` and `Options::font_budget` what the checks do.
- **`Options::last_update`** holds what the newest incremental update wrote and gives the revision before it as `Report::before`; **`Report::since`**, **`Report::by_path`**, and **`Report::beyond`** provide programmatic baseline and incremental filtering.
- **`Model::load(dir)?`** reads the model in a `tsv/latest` folder (a `grammar::LoadError` where it doesn't load, whose cause under `Model` is an error to print, of no type the API names) for **`Options::model`**, in place of the embedded one, `Model::embedded()`; any number of models may be used in one process, each check against the one its options name.
- **`Snippets::new(&data, &options)`** gives the bytes each finding is at, as the text report shows them; **`Snippets::before`** those of `Report::before`'s findings.
- **`Finding::code`** is the finding's `Code`, JSON's `code`: `code.as_str()` is `font/widths-length`. **`Code::all()`** lists every code; one renamed or dropped is a breaking release.
- The API is `pdf-lint`'s own alone: it re-exports no crate and names no other crate's type (an object is an `ObjectRef`, a version a `Version`, a place a `Span`), so a new version of a crate it's built on changes nothing a dependent names. To read a file's objects or the model's rows directly, depend on [pdf-structure](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-structure), [pdf-objects](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-objects), or [pdf-arlington](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-arlington) by name.

## Embedded Arlington Model & Corrections

[pdf-arlington](https://github.com/sheaf-pdf/pdf-lint/tree/main/crates/pdf-arlington) embeds upstream's `tsv/latest` tables at a pinned commit (`pdf_arlington::COMMIT`) and applies a small set of spec-backed corrections (`pdf_arlington::grammar::corrections()`) and additions (`pdf_arlington::grammar::additions()`) where upstream contradicts ISO 32000-2 (for example: `/DA` on non-variable-text button fields, `fn:IsFullyQualifiedFieldName` on hide actions, optional `/DecodeParms` length checks, `SMaskInData` defaults, legacy PDF 1.4 `/DR` on fields, and PDF 1.0 `EncodingMap` dictionaries). Pass `--model <DIR>` to check against an unmodified upstream `tsv/latest` directory instead.

## License

Licensed under the Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)).

The embedded Arlington PDF Model and logic adapted from upstream `TestGrammar` (Copyright 2020–2022 PDF Association, Inc.) are also licensed under Apache-2.0; release archives bundle `ARLINGTON-NOTICE.txt`, `THIRD-PARTY-NOTICES.txt`, and font metric notices.
