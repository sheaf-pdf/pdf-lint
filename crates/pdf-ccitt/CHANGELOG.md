# Changelog

## 0.1.0-alpha.1 (unreleased)

The first release, and an alpha: until a release says it's stable, any alpha may change the API, each saying here what changed and how code follows. A crate that depends on an alpha names it exactly, `=0.1.0-alpha.1`: cargo's default, `0.1.0-alpha.1`, takes any later alpha of 0.1.0 too.

- **The parameters.** `Params` holds what must travel with CCITT-coded data for it to be read as the same pixels: the `Coding` (Group 4, Group 3 one-dimensional, or Group 3 two-dimensional with an encoder's `k`), the columns, the rows where they're known, the `Polarity` of the packed rows, end-of-line codes, `Align` (zero bits before each coded row, or none), and the end-of-block pattern. It's made by `Params::new`, `Params::group4` or from a `DecodeParms`, and changed by its `with_` methods or its public fields; `Params::stride` is a row's bytes.
- **A PDF's `/DecodeParms`.** `DecodeParms` is ISO 32000-2 Table 11's eight keys by their names, and `Default` the table's defaults. `Params::from` takes the seven that describe the data (`/K` by its sign alone, `/Rows 0` as not known), and `Params::decode_parms` gives them back, but for rows stated as `Some(0)` and a two-dimensional `k` of 0, which come back as not known and as 1.
- **`Polarity`'s two values are named for the pixel a 1 bit is**, `WhiteIs1` and `BlackIs1`, as `/BlackIs1` is, and it has no default.
- **The code words and the bit I/O, inside.** The run codes, mode codes and end-of-line code are typed once, as T.4's Tables 2, 3a, 3b and 4 print them, and every table the coders will use is built from them by `const fn`, with no build script: a word that breaks its set's prefix-freeness or Kraft sum, a run length out of its table's order, or a table slot filled twice or not at all stops the build. A bit writer and a bit reader hold their bits in a `u64`; the reader reads zeros past the end of the data and says that it has. None of it is public: the coders that use it are to follow.
- **`#![no_std]`**, with `unsafe` forbidden; its one dependency is thiserror, without std.
