# cff-font

Adobe's Compact Font Format (CFF, Technical Note #5176) and its Type 2 charstrings (Technical Note #5177), for untrusted input, in safe `no_std` Rust: every call bounded by limits its caller sets, no input able to make it panic, and each departure from the format said at its place in the data.

**This version reads no font yet.** It holds what a call is bounded by, `Limits` spent through a `Budget`; the types a reader's faults are given in, a `Place` in the data's `Structure` and a `Sink`; and the strings a font names things by, a `Sid`, with the format's 391 standard strings (Technical Note #5176, Appendix A).

## Quickstart

```rust
use cff_font::{Budget, Error, Exhausted, Limits, Place, Sid, Sink, Structure};

// A call's budget, here of 100 units of work, spent through its parts.
let mut budget = Budget::new(Limits::DEFAULT.with_work(100));
budget.charge_work(60).unwrap();
budget.charge_work(40).unwrap();
assert_eq!(budget.work_remaining(), 0);

// A charge past the limit is refused, and what's spent stays as it was.
let refused = budget.charge_work(1).unwrap_err();
assert_eq!(refused, Exhausted::Work { used: 100, requested: 1, limit: 100 });
assert_eq!(budget.work_used(), 100);
let error = Error::from(refused);
assert_eq!(error.to_string(), "work budget exceeded (100 + 1 > 100 units)");

// A reader's faults go to a sink of the caller's choosing, each at its place.
#[derive(Debug, PartialEq)]
enum Odd {
    Unsorted,
}
let mut faults: Vec<(Place, Odd)> = Vec::new();
faults.fault(Place::new(Structure::Charset, 120), Odd::Unsorted);
assert_eq!(faults, [(Place::new(Structure::Charset, 120), Odd::Unsorted)]);

// The standard strings, which every font shares, by SID: 34 is `A`. A SID
// past the 391 of them names a string of the font's own, in its String INDEX.
assert_eq!(Sid::new(34).standard(), Some(b"A".as_slice()));
assert_eq!(Sid::new(400).string_index(), Some(9));
```

## Bounds

Every limit is one of four kinds, and only the first is the caller's to set:

1. **What hostile input may cost (`Limits`):** `output`, the bytes one output may come to (64 MiB by default); `working`, the working memory a call may hold at once (128 MiB); and `work`, the units of work a call may do (2^26). A call spends them through one `Budget`, handed down as `&mut Budget` through its parts, which a caller may share between calls too. A charge past a limit is refused (`Exhausted`, `Error::Exhausted`) and leaves what's spent as it was.
2. **A rule of the API**, a constant: how many glyphs an output may name, say.
3. **Where the Technical Notes stop**, a constant: a DICT operator takes 48 operands at most (#5176, §4), and a Type 2 charstring's interpreter has an argument stack of 48, 96 stem hints, subroutines nested 10 deep, a charstring of 65,535 bytes and a transient array of 32 elements (#5177, Appendix B).
4. **What the code can't do**, a constant: how many digits of a real number it reads, say.

A constant comes with the reader that stops at it, so this version, which has no reader, has none in its API yet; nothing in it charges the budget but its caller.

## Faults and errors

A departure from the format that a reader can read past is a fault, given to the call's `Sink` with its `Place`, the `Structure` it's in and its offset from the data's first byte:

- `()` wants no fault, and a reader skips the work done only for one.
- `Option<(Place, F)>` keeps the first fault and wants none after it.
- `Vec<(Place, F)>` keeps every one, in order: one entry a fault, each after work charged to the budget, so `Limits::work` bounds how many.
- `&mut S` lends a sink of the caller's own, `dyn` or not.

What stops a call is an `Error`; in this version, a budget run out.

## Requirements & License

- **MSRV:** Rust 1.92 (`edition = "2024"`).
- **`no_std`:** `#![no_std]` with `alloc` (a target without `std` must provide a global allocator); `unsafe` code forbidden; one dependency, `thiserror`, without its `std`.

Licensed under either of Apache License, Version 2.0 ([LICENSE-APACHE](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-APACHE)) or MIT license ([LICENSE-MIT](https://github.com/sheaf-pdf/pdf-lint/blob/main/LICENSE-MIT)) at your option.
