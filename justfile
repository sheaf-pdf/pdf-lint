# Development tasks. CI runs these same recipes, so a local `just ci` checks
# what CI checks, but pdf-structure's tests on Windows (CI's
# `structure-windows` job), which no recipe runs.

# Every recipe's cargo builds without incremental state, as CI's does: a
# recipe builds each crate under many feature sets, and the incremental
# state each of those builds would keep (tens of gigabytes after a `just
# ci`) is written by every one and read only where that same build runs
# again after an edit. CARGO_INCREMENTAL set by the caller wins
# (`CARGO_INCREMENTAL=1 just test-unit -p pdf-objects` keeps it). The dev
# profile's debug info is line tables alone (Cargo.toml's `[profile.dev]`,
# and fuzz/Cargo.toml's); `_package-run`'s verification builds of packaged
# crates (which take no workspace profile) set `CARGO_PROFILE_DEV_DEBUG=0`
# unless set by the caller.
export CARGO_INCREMENTAL := env("CARGO_INCREMENTAL", "0")

# The oldest Rust pdf-tokenizer, pdf-filters, pdf-crypt, cff-font,
# pdf-objects, pdf-structure, pdf-content-streams, pdf-semantics, pdf-color,
# pdf-images, pdf-fonts, pdf-gfx, pdf-annots, pdf-forms, pdf-raster,
# pdf-linearize, pdfs, pdf-arlington and pdf-lint support, from their
# Cargo.toml. pdf-lint's is its library's, and the binary's as `cargo
# install` builds it; its release archives are built with stable Rust.
tokenizer_msrv := `grep -m1 '^rust-version' crates/pdf-tokenizer/Cargo.toml | cut -d'"' -f2`
filters_msrv := `grep -m1 '^rust-version' crates/pdf-filters/Cargo.toml | cut -d'"' -f2`
crypt_msrv := `grep -m1 '^rust-version' crates/pdf-crypt/Cargo.toml | cut -d'"' -f2`
cff_font_msrv := `grep -m1 '^rust-version' crates/cff-font/Cargo.toml | cut -d'"' -f2`
objects_msrv := `grep -m1 '^rust-version' crates/pdf-objects/Cargo.toml | cut -d'"' -f2`
structure_msrv := `grep -m1 '^rust-version' crates/pdf-structure/Cargo.toml | cut -d'"' -f2`
content_msrv := `grep -m1 '^rust-version' crates/pdf-content-streams/Cargo.toml | cut -d'"' -f2`
semantics_msrv := `grep -m1 '^rust-version' crates/pdf-semantics/Cargo.toml | cut -d'"' -f2`
color_msrv := `grep -m1 '^rust-version' crates/pdf-color/Cargo.toml | cut -d'"' -f2`
images_msrv := `grep -m1 '^rust-version' crates/pdf-images/Cargo.toml | cut -d'"' -f2`
fonts_msrv := `grep -m1 '^rust-version' crates/pdf-fonts/Cargo.toml | cut -d'"' -f2`
gfx_msrv := `grep -m1 '^rust-version' crates/pdf-gfx/Cargo.toml | cut -d'"' -f2`
annots_msrv := `grep -m1 '^rust-version' crates/pdf-annots/Cargo.toml | cut -d'"' -f2`
forms_msrv := `grep -m1 '^rust-version' crates/pdf-forms/Cargo.toml | cut -d'"' -f2`
raster_msrv := `grep -m1 '^rust-version' crates/pdf-raster/Cargo.toml | cut -d'"' -f2`
linearize_msrv := `grep -m1 '^rust-version' crates/pdf-linearize/Cargo.toml | cut -d'"' -f2`
pdfs_msrv := `grep -m1 '^rust-version' crates/pdfs/Cargo.toml | cut -d'"' -f2`
arlington_msrv := `grep -m1 '^rust-version' crates/pdf-arlington/Cargo.toml | cut -d'"' -f2`
lint_msrv := `grep -m1 '^rust-version' crates/pdf-lint/Cargo.toml | cut -d'"' -f2`

# The nightly the fuzz targets build on: `nightly`, or the toolchain
# FUZZ_TOOLCHAIN names, as CI's fuzzing pins one.
fuzz_toolchain := env("FUZZ_TOOLCHAIN", "nightly")

# The nightly `api` lists pdf-lint's public API on: the toolchain
# API_TOOLCHAIN names, or the one CI's fuzzing pins, whose rustdoc JSON
# cargo-public-api 0.52.0 reads. A pinned one, where `fuzz_toolchain` is
# whichever nightly is installed: on another, the list may print otherwise.
# When CI's fuzzing pin moves, this moves with it, and the list is taken
# again.
api_toolchain := env("API_TOOLCHAIN", "nightly-2026-10-16")

# The pdfium-oracle the PDFium recipes run (`_pdfium`, `test-pdfium`,
# `pdfium-answers`): the one PDFIUM_ORACLE names, or the one on PATH, which
# `_pdfium` holds to the version pdfium-oracle.lock's `tool` names (read as
# the tool's action reads it, which CI installs it through). The build it
# asks is the lock's.
pdfium_oracle := env("PDFIUM_ORACLE", "pdfium-oracle")
pdfium_oracle_version := `sed -n 's/^tool[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' pdfium-oracle.lock | head -n 1`

# The crates that read no file (AGENTS.md's zero-io class, which the
# layering test, crates/pdf-fixtures/tests/layers.rs, holds this list to),
# whose libraries `zero-io` lints.
zero_io := "pdf-tokenizer pdf-filters pdf-crypt cff-font pdf-objects pdf-semantics pdf-content-streams pdf-color pdf-images pdf-fonts pdf-gfx pdf-annots pdf-forms pdf-raster pdf-linearize pdf-arlington"

# The published crates `just package` verifies, split into two sets:
# `package_alone`, crates whose published version on crates.io satisfies
# their dependents' requirement (`pdf-tokenizer` 0.2), verified by
# themselves so dependents still resolve against crates.io; and
# `package_together`, the remaining published crates, verified in one
# shared fresh target directory and local overlay so each crate and
# dependency builds once rather than up to nineteen times. Held to every
# published crate in the workspace by crates/pdf-fixtures/tests/layers.rs.
package_alone := "pdf-tokenizer"
package_together := "pdf-objects pdf-filters pdf-crypt cff-font pdf-color pdf-images pdf-structure pdf-content-streams pdf-semantics pdf-fonts pdf-gfx pdf-annots pdf-forms pdf-raster pdf-linearize pdfs pdf-arlington pdf-lint"

# List the recipes.
default:
    @just --list --unsorted

# Everything CI runs, but `semver` and `api`, which need cargo-semver-checks
# and cargo-public-api installed, and pdf-structure's tests on Windows, which
# CI's `structure-windows` job runs.
ci: fmt clippy zero-io test test-qpdf test-pdfium doc fuzzing targets package msrv

# Check formatting; `cargo fmt --all` fixes it.
fmt:
    cargo fmt --all -- --check

# Lint every crate, with its tests and binaries; then the libraries and the
# binary as they're built for use, without the features only their tests
# turn on; then the filters with their default alone, miniz_oxide, the
# build a dependent that names no feature gets, which the workspace's
# unified features hide (its other members turn zlib-rs on), and with
# zlib-rs their only Flate backend; then the content streams without
# `image-ends`, which pdf-lint turns on in every workspace build, and with
# it, `simd` and its spans (`tracing`), which nothing else turns on; then
# pdf-semantics without its clock, as pdf-lint takes it, and with its spans
# (`tracing`), which nothing else turns on; then pdf-linearize's engine,
# without its adapter, and with its spans (`tracing`) and its test writer,
# which nothing else turns on, and the lopdf adapter's library alone, where
# pdf-linearize is that engine without `family`, which pdf-lint turns on in
# every workspace build; then pdf-fonts with Adobe's predefined CMaps and its
# spans (`tracing`), which nothing else turns on, and what embeds a font
# (`embed`), which pdfs turns on, with no feature at all, and with `embed`
# alone, without the reading's programs; then pdf-gfx with what lays text out
# in a font embedded (`embed`), alone and with `text-layout`, without the
# reading's programs, and pdf-forms with what draws a value in a fallback
# font (`embed`), alone and with `text-layout`, without them; then pdf-color,
# pdf-images and pdf-raster across their default, stripped and optional
# features (`icc`, `simd`, `zlib-rs`, `tracing`); then
# pdf-structure with its spans (`tracing`), which nothing else
# turns on; then pdfs as a user gets it, with no feature at all, with
# `images`, `raster`, `embed` or `pdfium` alone, and with every feature it has,
# which nothing else turns on all at once; then pdf-lint's library alone,
# without the command line's dependencies.
clippy:
    cargo clippy --locked --workspace --all-targets -- -D warnings
    cargo clippy --locked --workspace --lib --bins -- -D warnings
    cargo clippy --locked -p pdf-filters --all-targets -- -D warnings
    cargo clippy --locked -p pdf-filters --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-filters --no-default-features --features zlib-rs --all-targets -- -D warnings
    cargo clippy --locked -p pdf-objects --features filters --all-targets -- -D warnings
    cargo clippy --locked -p pdf-color --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-color --features icc --all-targets -- -D warnings
    cargo clippy --locked -p pdf-images --all-targets -- -D warnings
    cargo clippy --locked -p pdf-images --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-images --features icc,simd,zlib-rs,tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-content-streams --all-targets -- -D warnings
    cargo clippy --locked -p pdf-content-streams --features simd,image-ends,tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-semantics --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-semantics --features tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-linearize --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-linearize --features tracing,insecure-test-writer --all-targets -- -D warnings
    cargo clippy --locked -p pdf-linearize-lopdf --lib -- -D warnings
    cargo clippy --locked -p pdf-fonts --features predefined-cmaps,tracing,embed --all-targets -- -D warnings
    cargo clippy --locked -p pdf-fonts --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-fonts --no-default-features --features embed --all-targets -- -D warnings
    cargo clippy --locked -p pdf-gfx --features predefined-cmaps,tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-gfx --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-gfx --no-default-features --features programs --all-targets -- -D warnings
    cargo clippy --locked -p pdf-gfx --no-default-features --features text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdf-gfx --no-default-features --features embed --all-targets -- -D warnings
    cargo clippy --locked -p pdf-gfx --no-default-features --features embed,text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdf-annots --features predefined-cmaps,tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-annots --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-annots --no-default-features --features programs --all-targets -- -D warnings
    cargo clippy --locked -p pdf-annots --no-default-features --features text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdf-forms --features predefined-cmaps,tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-forms --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-forms --no-default-features --features programs --all-targets -- -D warnings
    cargo clippy --locked -p pdf-forms --no-default-features --features text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdf-forms --no-default-features --features embed --all-targets -- -D warnings
    cargo clippy --locked -p pdf-forms --no-default-features --features embed,text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdf-raster --all-targets -- -D warnings
    cargo clippy --locked -p pdf-raster --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdf-raster --no-default-features --features programs --all-targets -- -D warnings
    cargo clippy --locked -p pdf-raster --no-default-features --features text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdf-raster --features predefined-cmaps,simd,zlib-rs,tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdf-structure --features tracing --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --no-default-features --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --no-default-features --features images --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --no-default-features --features raster --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --no-default-features --features embed --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --no-default-features --features text-layout --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --no-default-features --features pdfium --all-targets -- -D warnings
    cargo clippy --locked -p pdfs --features pdfium,image-ends,predefined-cmaps,simd,tracing,insecure-test-writer --all-targets -- -D warnings
    cargo clippy --locked -p pdf-lint --no-default-features --all-targets -- -D warnings

# Lint the libraries of the crates that read no file (`zero_io`) against
# what such a crate must not call: a file, the environment, a process, the
# network or the standard streams (ci/zero-io/clippy.toml, which this alone
# reads, as clippy can't scope a configuration to some crates). With their
# default features, with every feature, and as the fuzz targets build them
# (--cfg fuzzing, in their target directory). Their tests may read files,
# and pdf-structure, pdfs and pdf-lint do.
zero-io:
    #!/usr/bin/env bash
    set -euo pipefail
    crates=()
    for crate in {{ zero_io }}; do crates+=(-p "$crate"); done
    deny=(-D clippy::disallowed_methods -D clippy::disallowed_types)
    export CLIPPY_CONF_DIR=ci/zero-io
    cargo clippy --locked --no-deps --lib "${crates[@]}" -- "${deny[@]}"
    cargo clippy --locked --no-deps --lib --all-features "${crates[@]}" -- "${deny[@]}"
    RUSTFLAGS="--cfg fuzzing" cargo clippy --locked --no-deps --lib "${crates[@]}" --target-dir target/fuzzing -- "${deny[@]}"

# Workspace unit and integration tests through cargo-nextest (no doctests;
# pass extra nextest arguments, e.g. `just test-unit -p pdf-structure`).
test-unit *args="--workspace":
    cargo nextest run --locked {{ args }}

# Unit tests (through cargo-nextest) and doctests: the workspace's, where the
# filters have both Flate backends, as pdf-structure's tests turn zlib-rs on,
# and the content streams `image-ends`, as pdf-lint turns it on; then the
# filters' with their default alone, miniz_oxide, the build a dependent that
# names no feature gets, which the workspace's unified features hide, and with
# zlib-rs alone; then the content streams' without `image-ends`, and with
# it, `simd`, the dependencies' SIMD, and its spans, which nothing else
# turns on and only its tests read; then pdf-semantics' without its clock,
# and with its spans, which only its tests read; then pdf-linearize's
# engine, without its adapter, and with its spans, which only its tests
# read; then pdf-fonts' with Adobe's predefined CMaps and its spans, which
# only its tests read, and what embeds a font, with no feature at all, and
# with `embed` alone, without the reading's programs; then pdf-gfx's with what
# lays text out in a font embedded, alone and with `text-layout`, without the
# reading's programs, and pdf-forms' with what draws a value in a fallback
# font, alone and with `text-layout`, without them; then pdf-color's,
# pdf-images' and pdf-raster's across their default, stripped and optional
# features; then pdf-structure's
# with its spans, which only those tests read; then pdfs' as a user gets
# it, without `image-ends`, which pdf-lint turns on, with no feature at all,
# with `images`, `raster` or `embed` alone, and with every feature it forwards
# but its test writer.
test:
    cargo nextest run --locked --workspace
    cargo test --locked --workspace --doc
    cargo nextest run --locked -p pdf-filters
    cargo test --locked -p pdf-filters --doc
    cargo nextest run --locked -p pdf-filters --no-default-features
    cargo test --locked -p pdf-filters --no-default-features --doc
    cargo nextest run --locked -p pdf-filters --no-default-features --features zlib-rs
    cargo test --locked -p pdf-filters --no-default-features --features zlib-rs --doc
    cargo nextest run --locked -p pdf-objects --features filters
    cargo test --locked -p pdf-objects --features filters --doc
    cargo nextest run --locked -p pdf-color --no-default-features
    cargo test --locked -p pdf-color --no-default-features --doc
    cargo nextest run --locked -p pdf-color --features icc
    cargo test --locked -p pdf-color --features icc --doc
    cargo nextest run --locked -p pdf-images
    cargo test --locked -p pdf-images --doc
    cargo nextest run --locked -p pdf-images --no-default-features
    cargo test --locked -p pdf-images --no-default-features --doc
    cargo nextest run --locked -p pdf-images --features icc,simd,zlib-rs,tracing
    cargo test --locked -p pdf-images --features icc,simd,zlib-rs,tracing --doc
    cargo nextest run --locked -p pdf-content-streams
    cargo test --locked -p pdf-content-streams --doc
    cargo nextest run --locked -p pdf-content-streams --features simd,image-ends,tracing
    cargo test --locked -p pdf-content-streams --features simd,image-ends,tracing --doc
    cargo nextest run --locked -p pdf-semantics --no-default-features
    cargo test --locked -p pdf-semantics --no-default-features --doc
    cargo nextest run --locked -p pdf-semantics --features tracing
    cargo test --locked -p pdf-semantics --features tracing --doc
    cargo nextest run --locked -p pdf-linearize --no-default-features
    cargo test --locked -p pdf-linearize --no-default-features --doc
    cargo nextest run --locked -p pdf-linearize --features tracing
    cargo test --locked -p pdf-linearize --features tracing --doc
    cargo nextest run --locked -p pdf-fonts --features predefined-cmaps,tracing,embed
    cargo test --locked -p pdf-fonts --features predefined-cmaps,tracing,embed --doc
    cargo nextest run --locked -p pdf-fonts --no-default-features
    cargo test --locked -p pdf-fonts --no-default-features --doc
    cargo nextest run --locked -p pdf-fonts --no-default-features --features embed
    cargo nextest run --locked -p pdf-gfx --features predefined-cmaps,tracing
    cargo test --locked -p pdf-gfx --features predefined-cmaps,tracing --doc
    cargo nextest run --locked -p pdf-gfx --no-default-features
    cargo test --locked -p pdf-gfx --no-default-features --doc
    cargo nextest run --locked -p pdf-gfx --no-default-features --features programs
    cargo nextest run --locked -p pdf-gfx --no-default-features --features text-layout
    cargo nextest run --locked -p pdf-gfx --no-default-features --features embed
    cargo nextest run --locked -p pdf-gfx --no-default-features --features embed,text-layout
    cargo test --locked -p pdf-gfx --no-default-features --features embed,text-layout --doc
    cargo nextest run --locked -p pdf-annots --features predefined-cmaps,tracing
    cargo test --locked -p pdf-annots --features predefined-cmaps,tracing --doc
    cargo nextest run --locked -p pdf-annots --no-default-features
    cargo test --locked -p pdf-annots --no-default-features --doc
    cargo nextest run --locked -p pdf-annots --no-default-features --features programs
    cargo nextest run --locked -p pdf-annots --no-default-features --features text-layout
    cargo nextest run --locked -p pdf-forms --features predefined-cmaps,tracing
    cargo test --locked -p pdf-forms --features predefined-cmaps,tracing --doc
    cargo nextest run --locked -p pdf-forms --no-default-features
    cargo test --locked -p pdf-forms --no-default-features --doc
    cargo nextest run --locked -p pdf-forms --no-default-features --features programs
    cargo nextest run --locked -p pdf-forms --no-default-features --features text-layout
    cargo nextest run --locked -p pdf-forms --no-default-features --features embed
    cargo nextest run --locked -p pdf-forms --no-default-features --features embed,text-layout
    cargo test --locked -p pdf-forms --no-default-features --features embed,text-layout --doc
    cargo nextest run --locked -p pdf-raster
    cargo test --locked -p pdf-raster --doc
    cargo nextest run --locked -p pdf-raster --no-default-features
    cargo test --locked -p pdf-raster --no-default-features --doc
    cargo nextest run --locked -p pdf-raster --no-default-features --features programs
    cargo nextest run --locked -p pdf-raster --no-default-features --features text-layout
    cargo nextest run --locked -p pdf-raster --features predefined-cmaps,simd,zlib-rs,tracing
    cargo test --locked -p pdf-raster --features predefined-cmaps,simd,zlib-rs,tracing --doc
    cargo nextest run --locked -p pdf-structure --features tracing
    cargo test --locked -p pdf-structure --features tracing --doc
    cargo nextest run --locked -p pdfs
    cargo test --locked -p pdfs --doc
    cargo nextest run --locked -p pdfs --no-default-features
    cargo test --locked -p pdfs --no-default-features --doc
    cargo nextest run --locked -p pdfs --no-default-features --features images
    cargo test --locked -p pdfs --no-default-features --features images --doc
    cargo nextest run --locked -p pdfs --no-default-features --features raster
    cargo test --locked -p pdfs --no-default-features --features raster --doc
    cargo nextest run --locked -p pdfs --no-default-features --features embed
    cargo nextest run --locked -p pdfs --no-default-features --features pdfium
    cargo nextest run --locked -p pdfs --features pdfium,image-ends,predefined-cmaps,simd,tracing
    cargo test --locked -p pdfs --features pdfium,image-ends,predefined-cmaps,simd,tracing --doc

# qpdf, the tests' oracle: its official Linux x86_64 zip at 12.4.2, kept in
# target/ beside what it unpacks to (nothing is done where that's there),
# and held to its pinned SHA-256 (from the release's qpdf-12.4.2.sha256)
# each time it's unpacked, so a zip kept from an earlier run or restored
# from a cache is checked before it's used: one that isn't it fails, never
# unpacked or fetched over (delete it to fetch it again). A download is
# written beside the zip and renamed to it once its SHA-256 holds. CI's
# cache of the zip (ci.yml's `check` job) names this version and SHA-256 in
# its path and key: a bump changes them there too.
_qpdf:
    #!/usr/bin/env bash
    set -euo pipefail
    version=12.4.2
    sha256=db367d897829f22c4198ce1094143c9d467bd6ee7dfabc44ba6f02056b24f8b1
    if [ "$(rustc -vV | sed -n 's/^host: //p')" != x86_64-unknown-linux-gnu ]; then
        echo "qpdf $version is fetched for Linux x86_64 only: name another in PDF_LINT_QPDF" >&2
        exit 2
    fi
    dir=$PWD/target/qpdf-$version
    zip=$PWD/target/qpdf-$version-bin-linux-x86_64.zip
    if [ -x "$dir/bin/qpdf" ]; then exit 0; fi
    if [ ! -f "$zip" ]; then
        mkdir -p "${zip%/*}"
        part=$(mktemp "$zip.XXXXXX")
        trap 'rm -f "$part"' EXIT
        curl -fsSL --retry 3 -o "$part" \
            "https://github.com/qpdf/qpdf/releases/download/v$version/${zip##*/}"
        echo "$sha256  $part" | sha256sum --check --quiet
        mv "$part" "$zip"
    fi
    if ! echo "$sha256  $zip" | sha256sum --check --quiet --status; then
        echo "$zip isn't qpdf $version's release zip (its SHA-256 isn't $sha256):" \
            "delete it to fetch it again" >&2
        exit 1
    fi
    rm -rf "$dir"
    mkdir -p "$dir"
    unzip -q "$zip" -d "$dir"

# The tests of qpdf as the tests run it, pdf-fixtures'; then the tests that
# set the reader, and what the writer writes, beside qpdf, pdf-structure's,
# then the page trees pdf-semantics writes, then the fonts pdf-fonts embeds
# (with `embed`, which a `-p` build has only where it's named, and what qpdf
# says of each printed), then the annotations pdf-annots writes and the
# appearances pdf-forms makes (with `embed`, so those in a fallback font
# too), then the forms pdfs makes or extends with an annotation's font, and
# the Group 4 images it puts on a page, then the checker's in pdf-lint, then
# what pdf-linearize lays out, and its lopdf adapter, which `just test`
# leaves out as ignored, against the pinned qpdf (the corpus tests aside).
test-qpdf: _qpdf
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-fixtures -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-structure --lib qpdf::tests -- --ignored --skip a_corpus_ --skip the_fixtures_are_written
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-semantics --test qpdf -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-fonts --features embed --lib tests::written::qpdf_checks_the_written_cases_clean -- --ignored --exact --nocapture
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-annots --test qpdf -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-forms --features embed --test qpdf -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdfs --test annots -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdfs --test images -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-lint --lib qpdf:: -- --ignored --skip a_corpus_
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-lint --test qpdf -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-linearize --test qpdf -- --ignored
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-linearize-lopdf --test qpdf -- --ignored

# PDFium, the oracle of the readers that follow PDFium's rules: the build
# pdfium-oracle.lock pins (pdfium-binaries' Linux x86_64 build of
# chromium/N), fetched by pdfium-oracle into target/pdfium-N/, held to the
# lock's SHA-256s and, where gh can, its build provenance attested; its
# library's path printed. The tool must be the version the lock's `tool`
# names. PDFIUM_ORACLE_LIB names a library in the build's place, which the
# tool's `check` and `cmyk-lut` bind too, and refuse unless it's a build the
# tool fetched and verified: so after `pdfium-oracle fetch --build N`,
# `PDFIUM_ORACLE_LIB=target/pdfium-N/lib/libpdfium.so just test-pdfium` asks
# build N every case, the CMYK grid and the live suites, each answer held to
# the record. To bump it: `pdfium-oracle check --build N` lists each answer
# that moves at build N; read each against PDFium's changes, then lock the
# build (`pdfium-oracle fetch --build N` gives its SHA-256s), name it
# wherever a crate says which build it reads as (`pdfium-oracle pins` names
# each that says another), and run `just pdfium-answers`.
_pdfium:
    #!/usr/bin/env bash
    set -euo pipefail
    version="{{ pdfium_oracle_version }}"
    if [ -z "$version" ]; then
        echo "pdfium-oracle.lock names no pdfium-oracle version (tool = \"X.Y.Z\")" >&2
        exit 2
    fi
    install="cargo install --locked --git https://github.com/sheaf-pdf/pdfium-oracle --tag v$version"
    if ! command -v "{{ pdfium_oracle }}" >/dev/null; then
        echo "no pdfium-oracle: install it with \`$install\`, or name one in PDFIUM_ORACLE" >&2
        exit 2
    fi
    have=$("{{ pdfium_oracle }}" --version)
    echo "pdfium-oracle: $(command -v "{{ pdfium_oracle }}"), $have" >&2
    if [ "$have" != "pdfium-oracle $version" ]; then
        echo "pdfium-oracle.lock names pdfium-oracle $version: install it with \`$install\`, or name one in PDFIUM_ORACLE" >&2
        exit 2
    fi
    if [ -n "${PDF_LINT_PDFIUM:-}" ]; then
        echo "PDF_LINT_PDFIUM is no longer read: name a build's library in PDFIUM_ORACLE_LIB (\`pdfium-oracle fetch --build N\` fetches one)" >&2
        exit 2
    fi
    if [ -n "${PDFIUM_ORACLE_LIB:-}" ]; then
        realpath -e -- "$PDFIUM_ORACLE_LIB"
    else
        "{{ pdfium_oracle }}" fetch
    fi

# The crates' PDFium cases, each set pdfium-oracle.toml names: each
# generator writing the cases committed beside it and every pin naming the
# locked build, then every case asked of PDFium and its answer held to the
# one recorded, pdf-color's CMYK grid held to PDFium's, and
# pdf-raster-oracle's live suites. A token for gh, which the fetch alone
# uses, reaches no process that loads the library.
test-pdfium:
    #!/usr/bin/env bash
    set -euo pipefail
    lib=$("{{ just_executable() }}" _pdfium)
    "{{ pdfium_oracle }}" cases
    "{{ pdfium_oracle }}" check
    "{{ pdfium_oracle }}" cmyk-lut
    env -u GH_TOKEN -u GITHUB_TOKEN PDF_RASTER_PDFIUM="$lib" cargo nextest run --locked \
        --run-ignored only -E 'test(pdfium)' -p pdf-raster-oracle

# Write the crates' PDFium cases anew from their generators, and their
# answers at the locked build (chromium-N.txt), for `git diff` to show what
# moved: when cases are added, and at a bump, once each answer that moved
# has been read.
pdfium-answers: _pdfium
    "{{ pdfium_oracle }}" cases --write
    "{{ pdfium_oracle }}" record

# Write the files qpdf makes from the tests' clean file anew, into
# crates/pdf-structure/tests/files, which the tests read: only when the
# clean file or the kinds change.
fixtures: _qpdf
    PDF_LINT_QPDF="$PWD/target/qpdf-12.4.2/bin/qpdf" cargo test --locked -p pdf-structure --lib qpdf::tests::the_fixtures_are_written -- --ignored --exact

# Build the fuzz targets as cargo-fuzz does (`--cfg fuzzing`), on stable,
# so that what only they compile, the fuzz modules, can't break unseen; and
# lint the libraries so with no feature, as a crate that depends on one and
# fuzzes itself builds them, pdf-lint's among them: the seeds that use the
# tests' file writer are compiled for the tests alone. Then pdf-crypt,
# pdf-structure and pdf-linearize alone, without the test writer, which
# pdf-fixtures turns on in every workspace build, and pdf-linearize's own
# feature for it, which fuzz/ turns on: what of their fuzz bodies needs it
# is compiled with it alone, and what they do without it is linted too.
fuzzing:
    RUSTFLAGS="--cfg fuzzing" cargo check --locked --manifest-path fuzz/Cargo.toml --target-dir target/fuzzing
    RUSTFLAGS="--cfg fuzzing" cargo clippy --locked --workspace --lib --target-dir target/fuzzing -- -D warnings
    RUSTFLAGS="--cfg fuzzing" cargo clippy --locked -p pdf-crypt -p pdf-structure -p pdf-linearize --lib --target-dir target/fuzzing -- -D warnings

# Build the API docs, failing on warnings: with every feature on, then
# as they're published, then pdf-content-streams without `image-ends`,
# which pdf-lint turns on, and pdf-semantics without its clock, as pdf-lint
# takes it, which the workspace's unified features would hide, then
# pdf-linearize's engine, without its adapter, then pdf-fonts with no feature,
# and with what embeds a font alone, then pdf-gfx with no feature, and with
# what lays text out in a font embedded, alone and with `text-layout`, then
# pdf-forms with no feature, and with what draws a value in a fallback font,
# alone and with `text-layout`, then pdf-images and pdf-raster with and
# without their defaults, then pdfs as it's published, with no feature, with
# `images`, `raster`, `embed` or `pdfium` alone, which a link to what only a
# feature has would fail, then pdf-lint's library alone, without the command
# line's dependencies.
doc:
    RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps --all-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked --workspace --no-deps
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-filters --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-objects --no-deps --features filters
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-color --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-content-streams --no-deps
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-images --no-deps
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-images --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-semantics --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-linearize --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-fonts --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-fonts --no-deps --no-default-features --features embed
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-gfx --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-gfx --no-deps --no-default-features --features embed
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-gfx --no-deps --no-default-features --features embed,text-layout
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-annots --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-forms --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-forms --no-deps --no-default-features --features embed
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-forms --no-deps --no-default-features --features embed,text-layout
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-raster --no-deps
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-raster --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdfs --no-deps
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdfs --no-deps --no-default-features
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdfs --no-deps --no-default-features --features images
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdfs --no-deps --no-default-features --features raster
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdfs --no-deps --no-default-features --features embed
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdfs --no-deps --no-default-features --features pdfium
    RUSTDOCFLAGS="-D warnings" cargo doc --locked -p pdf-lint --no-deps --no-default-features

# Build this platform's release archive in dist/, and check it runs as
# it's unpacked, as the release workflow does each
# platform's. On Linux the binary is static, for musl, whose target must be
# installed (`rustup target add x86_64-unknown-linux-musl`).
dist:
    #!/usr/bin/env bash
    set -euo pipefail
    case "$(rustc -vV | sed -n 's/^host: //p')" in
    x86_64-unknown-linux-gnu) platform=linux-x86_64 target=x86_64-unknown-linux-musl ;;
    aarch64-unknown-linux-gnu) platform=linux-aarch64 target=aarch64-unknown-linux-musl ;;
    aarch64-apple-darwin) platform=macos-arm64 target=aarch64-apple-darwin ;;
    x86_64-apple-darwin) platform=macos-x86_64 target=x86_64-apple-darwin ;;
    x86_64-pc-windows-msvc) platform=windows-x86_64 target=x86_64-pc-windows-msvc ;;
    *) echo "no release archive for this platform" >&2; exit 2 ;;
    esac
    exe=
    if [ "$platform" = windows-x86_64 ]; then
        exe=.exe
        export RUSTFLAGS="-C target-feature=+crt-static"
    fi
    cargo build --release --locked -p pdf-lint --target "$target"
    release/dist.sh "$platform" "$target" "target/$target/release/pdf-lint$exe" dist

# Lint pdf-structure, its tests too, for Windows, whose reads of a file by
# position are code of its own, and whose file identity is same-file's,
# through winapi-util: the only build of that code; and its library for a
# target whose `usize` is 32 bits and which has no files
# (wasm32-unknown-unknown), where getrandom has no generator unless a build
# picks one: its `unsupported` backend, which refuses every draw at run
# time. Both targets must be installed (`rustup target add
# x86_64-pc-windows-gnu wasm32-unknown-unknown`); every other recipe builds
# for this platform alone.
structure-cross:
    cargo clippy --locked -p pdf-structure --all-targets --target x86_64-pc-windows-gnu -- -D warnings
    RUSTFLAGS='--cfg getrandom_backend="unsupported"' cargo clippy --locked -p pdf-structure --lib --target wasm32-unknown-unknown -- -D warnings

# Build pdf-lint's library and binary for Windows and for a target with
# files that's neither Unix nor Windows (wasm32-wasip1), each of which reads
# standard input for `--password-file -` by code of its own: the only
# builds of that code, as `just dist` builds for Linux alone. Both targets
# must be installed (`rustup target add x86_64-pc-windows-gnu
# wasm32-wasip1`).
lint-cross:
    cargo check --locked -p pdf-lint --bins --target x86_64-pc-windows-gnu
    cargo check --locked -p pdf-lint --bins --target wasm32-wasip1

# Build the tokenizer for a target without std, which must be installed
# (`rustup target add thumbv6m-none-eabi`).
tokenizer-no-std:
    cargo build --locked -p pdf-tokenizer --target thumbv6m-none-eabi

# Build the tokenizer against core alone, built from source on nightly,
# whose rust-src must be installed (`rustup component add rust-src
# --toolchain nightly`): the target ships alloc beside core, so only this
# build shows the tokenizer needs neither std nor alloc.
tokenizer-core-only:
    cargo +nightly build --locked -p pdf-tokenizer --target thumbv6m-none-eabi -Z build-std=core

# Build cff-font for a target without std, which must be installed
# (`rustup target add thumbv6m-none-eabi`): the crate alone, as the
# workspace's other members turn on thiserror's std, which would hide a use
# of std from it.
cff-font-no-std:
    cargo build --locked -p cff-font --target thumbv6m-none-eabi

# Cross-platform, no_std, core-only and release-archive builds.
targets: dist structure-cross lint-cross tokenizer-no-std tokenizer-core-only cff-font-no-std

# Package and verify `verify_crates` in a fresh target directory `dir`
# (under the workspace root) and isolated `CARGO_HOME`, then check each
# crate in `check_crates` for allowed files and no `[[bench]]` target in
# its packaged manifest. Removes `dir` on success; leaves it for inspection
# on failure. Verification builds compile with `CARGO_PROFILE_DEV_DEBUG=0`
# unless set by the caller (no verify binary runs, and no compiled artifact
# enters a `.crate` archive). The dry run asks the registry, so it needs
# the network.
_package-run dir verify_crates check_crates:
    #!/usr/bin/env bash
    set -euo pipefail
    shopt -s nullglob
    read -ra verify <<< "{{ verify_crates }}"
    read -ra check <<< "{{ check_crates }}"
    if [ "${#verify[@]}" -eq 0 ]; then exit 0; fi
    dir=$PWD/{{ dir }}
    rm -rf "$dir"
    # A crate of the family the package depends on at a version not yet on
    # crates.io (an alpha, named exactly) is packaged beside it, as a publish
    # in order would: cargo verifies each package against the earlier ones
    # through a registry of its own, instead of asking crates.io for them.
    # Cargo unpacks that local registry into `$CARGO_HOME/registry/src/-*`
    # keyed by `$dir` and reuses an earlier unpack at the same version
    # without checking the `.crate` bytes, so give the run a fresh
    # `CARGO_HOME` under `$dir` that shares only crates.io's index, cache,
    # and unpacked sources.
    cargo_home=${CARGO_HOME:-$HOME/.cargo}
    mkdir -p "$dir/cargo-home/registry/src"
    for f in config.toml config; do
        if [ -e "$cargo_home/$f" ]; then ln -s "$cargo_home/$f" "$dir/cargo-home/$f"; fi
    done
    for d in index cache; do
        if [ -d "$cargo_home/registry/$d" ]; then ln -s "$cargo_home/registry/$d" "$dir/cargo-home/registry/$d"; fi
    done
    for s in "$cargo_home"/registry/src/index.*; do
        if [ -e "$s" ]; then ln -s "$s" "$dir/cargo-home/registry/src/"; fi
    done
    packages=()
    for crate in "${verify[@]}"; do packages+=(-p "$crate"); done
    debug=${CARGO_PROFILE_DEV_DEBUG:-0}
    CARGO_HOME="$dir/cargo-home" CARGO_TARGET_DIR="$dir" CARGO_PROFILE_DEV_DEBUG="$debug" \
        cargo publish --dry-run --locked "${packages[@]}"
    for crate in "${check[@]}"; do
        files="$dir/files-$crate.txt"
        extra_file="$dir/extra-$crate.txt"
        CARGO_HOME="$dir/cargo-home" CARGO_TARGET_DIR="$dir" \
            cargo package --list --locked -p "$crate" > "$files"
        # What a crate's package holds beside its sources, README,
        # CHANGELOG, manifest and lock, file by file, so that a file added
        # beside them still fails: pdf-fonts' data, each file with its
        # terms (Adobe's metrics and their notice, the two glyph lists),
        # and the FreeType Project License; pdf-arlington's build script,
        # which embeds the model, the model's licence and notice, where
        # it's from, and the corrections and additions the build makes to
        # the copy it embeds. A crate's files of one kind may be held
        # instead by where they are and how many, `tables` and `count`, so
        # that one added, dropped or put elsewhere fails without a line for
        # each: the model's tables, upstream's files in `model/tsv/latest`,
        # 613 at the commit `model/SOURCE.md` names (the count moves with
        # them).
        extra=()
        tables=
        count=0
        case "$crate" in
        pdf-fonts)
            extra=(
                assets/afm/Courier.afm assets/afm/Courier-Bold.afm
                assets/afm/Courier-BoldOblique.afm assets/afm/Courier-Oblique.afm
                assets/afm/Helvetica.afm assets/afm/Helvetica-Bold.afm
                assets/afm/Helvetica-BoldOblique.afm assets/afm/Helvetica-Oblique.afm
                assets/afm/Symbol.afm assets/afm/Times-Bold.afm
                assets/afm/Times-BoldItalic.afm assets/afm/Times-Italic.afm
                assets/afm/Times-Roman.afm assets/afm/ZapfDingbats.afm
                assets/afm/MustRead.html assets/glyphlist.txt assets/zapfdingbats.txt
                FTL.TXT
            ) ;;
        pdf-arlington)
            extra=(
                build.rs model/LICENSE model/NOTICE.txt model/SOURCE.md
                model/corrections.tsv model/additions/EncodingMap.tsv
                model/additions/FieldChoice.tsv model/additions/FieldTx.tsv
            )
            tables='model/tsv/latest/[^/]+\.tsv'
            count=613 ;;
        esac
        : > "$extra_file"
        if [ "${#extra[@]}" -gt 0 ]; then printf '%s\n' "${extra[@]}" > "$extra_file"; fi
        kinds='src/.*\.rs|README\.md|CHANGELOG\.md|Cargo\.toml|Cargo\.toml\.orig|Cargo\.lock|\.cargo_vcs_info\.json'
        if [ -n "$tables" ]; then kinds="$kinds|$tables"; fi
        if grep -v -E "^($kinds)\$" "$files" | grep -v -x -F -f "$extra_file"; then
            echo "$crate: the package holds more than its sources, README, CHANGELOG, manifest and lock, and the files its list names (above)" >&2
            exit 1
        fi
        if grep -v -x -F -f "$files" "$extra_file" | grep .; then
            echo "$crate: the package lacks files its list names (above)" >&2
            exit 1
        fi
        if [ -n "$tables" ]; then
            held=$(grep -c -x -E "$tables" "$files" || true)
            if [ "$held" -ne "$count" ]; then
                echo "$crate: the package holds $held files under $tables, where its list says $count" >&2
                exit 1
            fi
        fi
        manifest=("$dir"/package/"$crate"-[0-9]*/Cargo.toml)
        if [ "${#manifest[@]}" -ne 1 ] || [ ! -f "${manifest[0]}" ]; then
            echo "$crate: no packaged manifest under $dir/package to read" >&2
            exit 1
        fi
        if grep -q '^\[\[bench\]\]' "${manifest[0]}"; then
            echo "$crate: the packaged manifest declares a benchmark the package doesn't hold" >&2
            exit 1
        fi
    done
    rm -rf "$dir"

# Package one crate as a publish would, in a target directory of its own
# (target/<the crate's name without `pdf-`>-package), made fresh each time,
# with any unpublished family dependencies in `beside`; `_package-run` says
# what's checked. Kept for single-crate publish jobs (publish.yml) and
# local checks.
_package crate *beside: (_package-run ("target/" + trim_start_match(crate, "pdf-") + "-package") (if beside == "" { crate } else { crate + " " + beside }) crate)

# Package each crate in `package_alone` by itself.
_package-alone:
    #!/usr/bin/env bash
    set -euo pipefail
    read -ra crates <<< "{{ package_alone }}"
    if [ "${#crates[@]}" -eq 0 ]; then exit 0; fi
    for crate in "${crates[@]}"; do
        "{{ just_executable() }}" _package-run "target/${crate#pdf-}-package" "$crate" "$crate"
    done

# Package the tokenizer as a publish would; `_package` says what's checked.
tokenizer-package: (_package "pdf-tokenizer")

# Package pdf-objects as a publish would, pdf-filters beside it while the
# version its optional `filters` feature names isn't published; `_package` says
# what's checked.
objects-package: (_package "pdf-objects" "pdf-filters")

# Package the filters as a publish would; `_package` says what's checked.
filters-package: (_package "pdf-filters")

# Package pdf-crypt as a publish would; `_package` says what's checked.
crypt-package: (_package "pdf-crypt")

# Package cff-font as a publish would; `_package` says what's checked.
cff-font-package: (_package "cff-font")

# Package pdf-color as a publish would, pdf-objects and pdf-filters beside it
# while the versions they name aren't published; `_package` says what's checked.
color-package: (_package "pdf-color" "pdf-objects" "pdf-filters")

# Package pdf-images as a publish would, pdf-objects, pdf-color,
# pdf-content-streams and pdf-filters beside it while the versions it
# and they name aren't published; `_package` says what's checked.
images-package: (_package "pdf-images" "pdf-objects" "pdf-color" "pdf-content-streams" "pdf-filters")

# Package pdf-structure as a publish would, pdf-objects, pdf-crypt and
# pdf-filters beside it while the versions it names aren't published;
# `_package` says what's checked.
structure-package: (_package "pdf-structure" "pdf-objects" "pdf-crypt" "pdf-filters")

# Package the content streams as a publish would, pdf-objects, pdf-color
# and pdf-filters beside them while the versions they name aren't
# published; `_package` says what's checked.
content-streams-package: (_package "pdf-content-streams" "pdf-objects" "pdf-color" "pdf-filters")

# Package pdf-semantics as a publish would, pdf-objects and pdf-filters beside
# it while the versions they name aren't published; `_package` says what's
# checked.
semantics-package: (_package "pdf-semantics" "pdf-objects" "pdf-filters")

# Package pdf-fonts as a publish would, pdf-objects, pdf-color,
# pdf-content-streams, pdf-filters and cff-font beside it while the versions
# it and they name aren't published (cff-font for its `programs` and
# `embed`); `_package` says what's checked, and lists the data the package
# holds with its terms.
fonts-package: (_package "pdf-fonts" "pdf-objects" "pdf-color" "pdf-content-streams" "pdf-filters" "cff-font")

# Package pdf-gfx as a publish would, pdf-objects, pdf-color,
# pdf-content-streams, pdf-semantics, pdf-fonts, pdf-filters and cff-font
# beside it while the versions it and they name aren't published (cff-font
# for pdf-fonts' `programs` and `embed`); `_package` says what's checked.
gfx-package: (_package "pdf-gfx" "pdf-objects" "pdf-color" "pdf-content-streams" "pdf-semantics" "pdf-fonts" "pdf-filters" "cff-font")

# Package pdf-annots as a publish would, pdf-objects, pdf-color,
# pdf-content-streams, pdf-semantics, pdf-fonts, pdf-gfx, pdf-filters and
# cff-font beside it while the versions it and they name aren't published
# (cff-font for pdf-fonts' `programs` and `embed`); `_package` says what's
# checked.
annots-package: (_package "pdf-annots" "pdf-objects" "pdf-color" "pdf-content-streams" "pdf-semantics" "pdf-fonts" "pdf-gfx" "pdf-filters" "cff-font")

# Package pdf-forms as a publish would, pdf-objects, pdf-color,
# pdf-content-streams, pdf-semantics, pdf-fonts, pdf-gfx, pdf-annots,
# pdf-filters and cff-font beside it while the versions it and they name
# aren't published (cff-font for pdf-fonts' `programs` and `embed`);
# `_package` says what's checked.
forms-package: (_package "pdf-forms" "pdf-objects" "pdf-color" "pdf-content-streams" "pdf-semantics" "pdf-fonts" "pdf-gfx" "pdf-annots" "pdf-filters" "cff-font")

# Package pdf-raster as a publish would, pdf-objects, pdf-color, pdf-images,
# pdf-content-streams, pdf-semantics, pdf-fonts, pdf-gfx, pdf-annots,
# pdf-forms, pdf-filters and cff-font beside it while the versions it and
# they name aren't published (cff-font for pdf-fonts' `programs` and
# `embed`); `_package` says what's checked.
raster-package: (_package "pdf-raster" "pdf-objects" "pdf-color" "pdf-images" "pdf-content-streams" "pdf-semantics" "pdf-fonts" "pdf-gfx" "pdf-annots" "pdf-forms" "pdf-filters" "cff-font")

# Package pdf-linearize as a publish would, pdf-objects, pdf-crypt,
# pdf-structure, pdf-semantics, pdf-color, pdf-content-streams and pdf-filters
# beside it while the versions it and they name aren't published; `_package`
# says what's checked.
linearize-package: (_package "pdf-linearize" "pdf-objects" "pdf-crypt" "pdf-structure" "pdf-semantics" "pdf-color" "pdf-content-streams" "pdf-filters")

# Package pdfs as a publish would, pdf-objects, pdf-crypt, pdf-color,
# pdf-images, pdf-filters, pdf-structure, pdf-content-streams,
# pdf-semantics, pdf-fonts, pdf-gfx, pdf-annots, pdf-forms, pdf-raster,
# pdf-linearize and cff-font beside it while the versions it and they name
# aren't published (cff-font for pdf-fonts' `programs` and `embed`, which
# pdfs turns on); `_package` says what's checked.
pdfs-package: (_package "pdfs" "pdf-objects" "pdf-crypt" "pdf-color" "pdf-images" "pdf-filters" "pdf-structure" "pdf-content-streams" "pdf-semantics" "pdf-fonts" "pdf-gfx" "pdf-annots" "pdf-forms" "pdf-raster" "pdf-linearize" "cff-font")

# Package pdf-arlington as a publish would, the model it embeds with its
# licence and notice beside its sources, and pdf-objects, pdf-color and
# pdf-filters beside it while the versions they name aren't published;
# `_package` says what's checked, and lists the files the package holds beside
# its sources.
arlington-package: (_package "pdf-arlington" "pdf-objects" "pdf-color" "pdf-filters")

# Package pdf-lint as a publish would, pdf-objects, pdf-filters, pdf-crypt,
# pdf-color, pdf-structure, pdf-content-streams, pdf-semantics, pdf-fonts,
# pdf-linearize, pdf-arlington and cff-font beside it while the versions it
# and they name aren't published (cff-font for pdf-fonts' `programs` and
# `embed`, neither of which pdf-lint turns on); pdf-tokenizer and ccitt are
# verified against crates.io's, as the versions they name are published.
# `_package` says what's checked. The package's own tests don't build from
# it, as its manifest says: their file writer, pdf-fixtures, is never
# published.
lint-package: (_package "pdf-lint" "pdf-objects" "pdf-filters" "pdf-crypt" "pdf-color" "pdf-structure" "pdf-content-streams" "pdf-semantics" "pdf-fonts" "pdf-linearize" "pdf-arlington" "cff-font")

# Package every published crate as a publish would: each crate in
# `package_alone` by itself (so dependents resolve its published version
# from crates.io), then all crates in `package_together` in one shared
# fresh target directory and local overlay; `_package-run` says what's
# checked.
package: _package-alone (_package-run "target/package" package_together package_together)

# Check the tokenizer's public API against the version published on
# crates.io, with cargo-semver-checks, which must be installed (CI installs
# a pinned build): a break the version doesn't allow fails.
tokenizer-semver:
    cargo semver-checks check-release -p pdf-tokenizer

# Check pdf-lint's public API against the version published on crates.io,
# as `tokenizer-semver` holds the tokenizer's: pdf-lint is on a release line
# of its own, not an alpha's, so the tool holds each version to what its
# number allows. Its API is its own items alone, as `api` holds it: it
# re-exports no crate and names no other crate's type, so a new alpha of a
# crate it's built on, a change of an exact (`=`) requirement in its
# manifest, moves nothing here.
lint-semver:
    cargo semver-checks check-release -p pdf-lint

# Hold pdf-lint's public API to crates/pdf-lint/api.txt, the list
# cargo-public-api makes of it (0.52.0, which must be installed, on
# `api_toolchain`; CI installs both pinned), without the blanket and
# auto-trait impls, and with the derived ones, a type's `Clone`, `PartialEq`
# or `Ord` and an error's `Display` among them, which a caller relies on as
# on any item: an item or a derive added, changed or gone fails until the
# list is taken again (`just api-list > crates/pdf-lint/api.txt`), so that a
# change to the API is one its commit shows. And it names no other crate's
# items: a path in the list that doesn't begin with `pdf_lint`, `core`,
# `alloc` or `std` fails, as a public `From` of another crate's type, a
# derive of another crate's trait, or one in a signature, a field or a bound
# would put there; and so does a `pub use` line, which the list has for a
# re-export of another crate's item alone, under pdf-lint's own path (its own
# items, re-exported, are listed where they're given).
api:
    #!/usr/bin/env bash
    set -euo pipefail
    listed=$(just api-list)
    heads=$(grep -oE '(^|[^:A-Za-z0-9_])[A-Za-z_][A-Za-z0-9_]*::' <<<"$listed" | sed -E 's/^[^A-Za-z_]//; s/::$//' | sort -u)
    foreign=$(grep -vxE 'pdf_lint|core|alloc|std' <<<"$heads" || true)
    if [ -n "$foreign" ]; then
        echo "pdf-lint's public API names another crate's items:" >&2
        for crate in $foreign; do
            grep -nE "(^|[^:A-Za-z0-9_])$crate::" <<<"$listed" >&2
        done
        exit 1
    fi
    reexported=$(grep -nE '^pub (use|extern crate) ' <<<"$listed" || true)
    if [ -n "$reexported" ]; then
        echo "pdf-lint's public API re-exports another crate's items:" >&2
        echo "$reexported" >&2
        exit 1
    fi
    if ! diff -u crates/pdf-lint/api.txt - <<<"$listed"; then
        echo "pdf-lint's public API isn't crates/pdf-lint/api.txt's: where the change is meant, take the list again (just api-list > crates/pdf-lint/api.txt)" >&2
        exit 1
    fi

# pdf-lint's public API as `api` holds it, on standard output: `-ss` leaves
# out the blanket and auto-trait impls and keeps the derived ones.
api-list:
    @cargo +{{ api_toolchain }} public-api -p pdf-lint -ss --target-dir target/api

# An alpha's public API against the version crates.io has, with
# cargo-semver-checks (installed as `tokenizer-semver` needs it). While the
# manifest's version is a published one, nothing of its API may move: a
# change that would need a new version fails, as `--release-type patch` holds
# it (by itself the tool takes a pre-release to allow anything, and checks
# nothing of one). A version not on crates.io yet is the next alpha, which
# may change anything, its CHANGELOG saying what: nothing holds it here.
_semver crate:
    #!/usr/bin/env bash
    set -euo pipefail
    crate='{{ crate }}'
    version=$(sed -n 's/^version = "\(.*\)"$/\1/p' "crates/$crate/Cargo.toml" | head -n 1)
    tmp=$(mktemp)
    trap 'rm -f "$tmp"' EXIT
    status=$(curl -sS --connect-timeout 15 --max-time 60 -o "$tmp" -w '%{http_code}' "https://index.crates.io/${crate:0:2}/${crate:2:2}/$crate")
    if [ "$status" = "404" ]; then
        echo "$crate $version isn't on crates.io yet: unpublished"
    elif [ "$status" != "200" ]; then
        echo "index.crates.io returned HTTP $status for $crate" >&2
        exit 1
    elif grep -qF "\"vers\":\"$version\"" "$tmp"; then
        cargo semver-checks check-release -p "$crate" --baseline-version "$version" --release-type patch
    else
        echo "$crate $version isn't on crates.io yet: the next alpha, whose CHANGELOG says what changed"
    fi

# Check pdf-objects' public API against its version on crates.io; `_semver`
# says how an alpha is held.
objects-semver: (_semver "pdf-objects")

# Check the filters' public API against their version on crates.io; `_semver`
# says how an alpha is held.
filters-semver: (_semver "pdf-filters")

# Check pdf-crypt's public API against its version on crates.io; `_semver`
# says how an alpha is held.
crypt-semver: (_semver "pdf-crypt")

# Check pdf-color's public API against its version on crates.io; `_semver`
# says how an alpha is held.
color-semver: (_semver "pdf-color")

# Check every published crate's public API against crates.io.
semver: tokenizer-semver objects-semver filters-semver crypt-semver color-semver lint-semver

# Test the tokenizer on its oldest supported Rust, which must be installed.
tokenizer-msrv:
    cargo +{{ tokenizer_msrv }} nextest run --locked -p pdf-tokenizer
    cargo +{{ tokenizer_msrv }} test --locked -p pdf-tokenizer --doc

# Test the filters on their oldest supported Rust, which must be installed,
# without a Flate backend and with both Flate backends.
filters-msrv:
    cargo +{{ filters_msrv }} nextest run --locked -p pdf-filters --no-default-features
    cargo +{{ filters_msrv }} test --locked -p pdf-filters --no-default-features --doc
    cargo +{{ filters_msrv }} nextest run --locked -p pdf-filters --all-features
    cargo +{{ filters_msrv }} test --locked -p pdf-filters --all-features --doc

# Test pdf-crypt on its oldest supported Rust, which must be installed.
crypt-msrv:
    cargo +{{ crypt_msrv }} nextest run --locked -p pdf-crypt
    cargo +{{ crypt_msrv }} test --locked -p pdf-crypt --doc

# Test cff-font on its oldest supported Rust, which must be installed.
cff-font-msrv:
    cargo +{{ cff_font_msrv }} nextest run --locked -p cff-font
    cargo +{{ cff_font_msrv }} test --locked -p cff-font --doc

# Test pdf-objects on its oldest supported Rust, which must be installed,
# with default features and with `filters`.
objects-msrv:
    cargo +{{ objects_msrv }} nextest run --locked -p pdf-objects
    cargo +{{ objects_msrv }} test --locked -p pdf-objects --doc
    cargo +{{ objects_msrv }} nextest run --locked -p pdf-objects --features filters
    cargo +{{ objects_msrv }} test --locked -p pdf-objects --features filters --doc

# Test pdf-structure on its oldest supported Rust, which must be installed,
# without its spans and with them.
structure-msrv:
    cargo +{{ structure_msrv }} nextest run --locked -p pdf-structure
    cargo +{{ structure_msrv }} test --locked -p pdf-structure --doc
    cargo +{{ structure_msrv }} nextest run --locked -p pdf-structure --features tracing
    cargo +{{ structure_msrv }} test --locked -p pdf-structure --features tracing --doc

# Test pdf-content-streams on its oldest Rust, then with `image-ends` on
# that feature's, and with it, `simd` and `tracing`, each of which must be
# installed.
content-msrv:
    cargo +{{ content_msrv }} nextest run --locked -p pdf-content-streams
    cargo +{{ content_msrv }} test --locked -p pdf-content-streams --doc
    cargo +{{ content_msrv }} nextest run --locked -p pdf-content-streams --features image-ends
    cargo +{{ content_msrv }} test --locked -p pdf-content-streams --features image-ends --doc
    cargo +{{ content_msrv }} nextest run --locked -p pdf-content-streams --features image-ends,simd,tracing
    cargo +{{ content_msrv }} test --locked -p pdf-content-streams --features image-ends,simd,tracing --doc

# Test pdf-semantics on its oldest supported Rust, which must be installed,
# as it's published, without its clock and with its spans.
semantics-msrv:
    cargo +{{ semantics_msrv }} nextest run --locked -p pdf-semantics
    cargo +{{ semantics_msrv }} test --locked -p pdf-semantics --doc
    cargo +{{ semantics_msrv }} nextest run --locked -p pdf-semantics --no-default-features
    cargo +{{ semantics_msrv }} test --locked -p pdf-semantics --no-default-features --doc
    cargo +{{ semantics_msrv }} nextest run --locked -p pdf-semantics --features tracing
    cargo +{{ semantics_msrv }} test --locked -p pdf-semantics --features tracing --doc

# Test pdf-color on its oldest supported Rust, which must be installed, without
# `icc` and with it.
color-msrv:
    cargo +{{ color_msrv }} nextest run --locked -p pdf-color
    cargo +{{ color_msrv }} test --locked -p pdf-color --doc
    cargo +{{ color_msrv }} nextest run --locked -p pdf-color --features icc
    cargo +{{ color_msrv }} test --locked -p pdf-color --features icc --doc

# Test pdf-images on its oldest supported Rust, which must be installed, with
# no feature and with every optional feature.
images-msrv:
    cargo +{{ images_msrv }} nextest run --locked -p pdf-images
    cargo +{{ images_msrv }} test --locked -p pdf-images --doc
    cargo +{{ images_msrv }} nextest run --locked -p pdf-images --features icc,simd,zlib-rs,tracing
    cargo +{{ images_msrv }} test --locked -p pdf-images --features icc,simd,zlib-rs,tracing --doc

# Test pdf-fonts on its oldest supported Rust, as it's published, skrifa and
# cff-font among it, with no feature, with its spans, and with what embeds a
# font, subsetter among it, which must be installed.
fonts-msrv:
    cargo +{{ fonts_msrv }} nextest run --locked -p pdf-fonts
    cargo +{{ fonts_msrv }} test --locked -p pdf-fonts --doc
    cargo +{{ fonts_msrv }} nextest run --locked -p pdf-fonts --no-default-features
    cargo +{{ fonts_msrv }} test --locked -p pdf-fonts --no-default-features --doc
    cargo +{{ fonts_msrv }} nextest run --locked -p pdf-fonts --features tracing
    cargo +{{ fonts_msrv }} test --locked -p pdf-fonts --features tracing --doc
    cargo +{{ fonts_msrv }} nextest run --locked -p pdf-fonts --features embed
    cargo +{{ fonts_msrv }} test --locked -p pdf-fonts --features embed --doc

# Test pdf-fonts with `predefined-cmaps` on that feature's oldest Rust, which must
# be installed.
fonts-cmaps-msrv:
    cargo +{{ fonts_msrv }} nextest run --locked -p pdf-fonts --features predefined-cmaps
    cargo +{{ fonts_msrv }} test --locked -p pdf-fonts --features predefined-cmaps --doc

# Test pdf-gfx on its oldest supported Rust, as it's published, with no
# feature, with its spans (`tracing`), and with what lays text out in a font
# embedded (`embed`), subsetter and cff-font among it, with `text-layout` and
# alone, which must be installed.
gfx-msrv:
    cargo +{{ gfx_msrv }} nextest run --locked -p pdf-gfx
    cargo +{{ gfx_msrv }} test --locked -p pdf-gfx --doc
    cargo +{{ gfx_msrv }} nextest run --locked -p pdf-gfx --no-default-features
    cargo +{{ gfx_msrv }} test --locked -p pdf-gfx --no-default-features --doc
    cargo +{{ gfx_msrv }} nextest run --locked -p pdf-gfx --features tracing
    cargo +{{ gfx_msrv }} test --locked -p pdf-gfx --features tracing --doc
    cargo +{{ gfx_msrv }} nextest run --locked -p pdf-gfx --features embed
    cargo +{{ gfx_msrv }} test --locked -p pdf-gfx --features embed --doc
    cargo +{{ gfx_msrv }} nextest run --locked -p pdf-gfx --no-default-features --features embed

# Test pdf-gfx with `predefined-cmaps` on that feature's oldest Rust, which
# must be installed.
gfx-cmaps-msrv:
    cargo +{{ gfx_msrv }} nextest run --locked -p pdf-gfx --features predefined-cmaps
    cargo +{{ gfx_msrv }} test --locked -p pdf-gfx --features predefined-cmaps --doc

# Test pdf-annots on its oldest supported Rust, as it's published, with no
# feature, and with its spans (`tracing`), which must be installed.
annots-msrv:
    cargo +{{ annots_msrv }} nextest run --locked -p pdf-annots
    cargo +{{ annots_msrv }} test --locked -p pdf-annots --doc
    cargo +{{ annots_msrv }} nextest run --locked -p pdf-annots --no-default-features
    cargo +{{ annots_msrv }} test --locked -p pdf-annots --no-default-features --doc
    cargo +{{ annots_msrv }} nextest run --locked -p pdf-annots --features tracing
    cargo +{{ annots_msrv }} test --locked -p pdf-annots --features tracing --doc

# Test pdf-annots with `predefined-cmaps` on that feature's oldest Rust, which
# must be installed.
annots-cmaps-msrv:
    cargo +{{ annots_msrv }} nextest run --locked -p pdf-annots --features predefined-cmaps
    cargo +{{ annots_msrv }} test --locked -p pdf-annots --features predefined-cmaps --doc

# Test pdf-forms on its oldest supported Rust, as it's published, with no
# feature, with its spans (`tracing`), and with what draws a value in a
# fallback font (`embed`), subsetter and cff-font among it, with `text-layout`
# and alone, which must be installed.
forms-msrv:
    cargo +{{ forms_msrv }} nextest run --locked -p pdf-forms
    cargo +{{ forms_msrv }} test --locked -p pdf-forms --doc
    cargo +{{ forms_msrv }} nextest run --locked -p pdf-forms --no-default-features
    cargo +{{ forms_msrv }} test --locked -p pdf-forms --no-default-features --doc
    cargo +{{ forms_msrv }} nextest run --locked -p pdf-forms --features tracing
    cargo +{{ forms_msrv }} test --locked -p pdf-forms --features tracing --doc
    cargo +{{ forms_msrv }} nextest run --locked -p pdf-forms --features embed
    cargo +{{ forms_msrv }} test --locked -p pdf-forms --features embed --doc
    cargo +{{ forms_msrv }} nextest run --locked -p pdf-forms --no-default-features --features embed

# Test pdf-forms with `predefined-cmaps` on that feature's oldest Rust, which
# must be installed.
forms-cmaps-msrv:
    cargo +{{ forms_msrv }} nextest run --locked -p pdf-forms --features predefined-cmaps
    cargo +{{ forms_msrv }} test --locked -p pdf-forms --features predefined-cmaps --doc

# Test pdf-raster on its oldest supported Rust, as it's published, with no
# feature, and with SIMD, zlib-rs, and numeric spans (`tracing`), which must
# be installed.
raster-msrv:
    cargo +{{ raster_msrv }} nextest run --locked -p pdf-raster
    cargo +{{ raster_msrv }} test --locked -p pdf-raster --doc
    cargo +{{ raster_msrv }} nextest run --locked -p pdf-raster --no-default-features
    cargo +{{ raster_msrv }} test --locked -p pdf-raster --no-default-features --doc
    cargo +{{ raster_msrv }} nextest run --locked -p pdf-raster --features simd,zlib-rs,tracing
    cargo +{{ raster_msrv }} test --locked -p pdf-raster --features simd,zlib-rs,tracing --doc

# Test pdf-raster with `predefined-cmaps` on that feature's oldest Rust, which
# must be installed.
raster-cmaps-msrv:
    cargo +{{ raster_msrv }} nextest run --locked -p pdf-raster --features predefined-cmaps
    cargo +{{ raster_msrv }} test --locked -p pdf-raster --features predefined-cmaps --doc

# Test pdf-linearize on its oldest supported Rust, which must be installed,
# with its adapter and without, and with its spans (`tracing`); and the lopdf
# adapter's crate, never published, on the same Rust, which its manifest names.
linearize-msrv:
    cargo +{{ linearize_msrv }} nextest run --locked -p pdf-linearize
    cargo +{{ linearize_msrv }} test --locked -p pdf-linearize --doc
    cargo +{{ linearize_msrv }} nextest run --locked -p pdf-linearize --no-default-features
    cargo +{{ linearize_msrv }} test --locked -p pdf-linearize --no-default-features --doc
    cargo +{{ linearize_msrv }} nextest run --locked -p pdf-linearize --features tracing
    cargo +{{ linearize_msrv }} test --locked -p pdf-linearize --features tracing --doc
    cargo +{{ linearize_msrv }} nextest run --locked -p pdf-linearize-lopdf
    cargo +{{ linearize_msrv }} test --locked -p pdf-linearize-lopdf --doc

# Test pdfs on its oldest supported Rust, which must be installed, as it's
# published, with no feature, with `images` or `raster` alone, and with every
# feature it forwards but its test writer.
pdfs-msrv:
    cargo +{{ pdfs_msrv }} nextest run --locked -p pdfs
    cargo +{{ pdfs_msrv }} test --locked -p pdfs --doc
    cargo +{{ pdfs_msrv }} nextest run --locked -p pdfs --no-default-features
    cargo +{{ pdfs_msrv }} test --locked -p pdfs --no-default-features --doc
    cargo +{{ pdfs_msrv }} nextest run --locked -p pdfs --no-default-features --features images
    cargo +{{ pdfs_msrv }} nextest run --locked -p pdfs --no-default-features --features raster
    cargo +{{ pdfs_msrv }} nextest run --locked -p pdfs --features pdfium,image-ends,predefined-cmaps,simd,tracing
    cargo +{{ pdfs_msrv }} test --locked -p pdfs --features pdfium,image-ends,predefined-cmaps,simd,tracing --doc

# Test pdf-arlington on its oldest supported Rust, which must be installed.
arlington-msrv:
    cargo +{{ arlington_msrv }} nextest run --locked -p pdf-arlington
    cargo +{{ arlington_msrv }} test --locked -p pdf-arlington --doc

# Test pdf-lint on its oldest supported Rust, which must be installed, as
# it's published, the command line among it, and its library alone, without
# the command line's dependencies.
lint-msrv:
    cargo +{{ lint_msrv }} nextest run --locked -p pdf-lint
    cargo +{{ lint_msrv }} test --locked -p pdf-lint --doc
    cargo +{{ lint_msrv }} nextest run --locked -p pdf-lint --no-default-features
    cargo +{{ lint_msrv }} test --locked -p pdf-lint --no-default-features --doc

# Test every crate on its oldest supported Rust.
msrv: tokenizer-msrv filters-msrv crypt-msrv cff-font-msrv objects-msrv structure-msrv content-msrv semantics-msrv color-msrv images-msrv fonts-msrv fonts-cmaps-msrv gfx-msrv gfx-cmaps-msrv annots-msrv annots-cmaps-msrv forms-msrv forms-cmaps-msrv raster-msrv raster-cmaps-msrv linearize-msrv pdfs-msrv arlington-msrv lint-msrv

# Fuzz a target for a while, on nightly with cargo-fuzz: `tokenize`, the
# tokenizer, by ISO 32000-2's rules and PDFium's; `filters`, the filters,
# decoding and encoding; `crypt`, pdf-crypt's security handler, new files'
# dictionaries and a password's forms; `cff`, cff-font's reading of a font
# set and its fonts from any bytes, under any caps and whatever hears its
# faults, a font of any shape built and read back as it was built, then
# damaged, and a real's exact decimal; `charstrings`, cff-font's analysis of
# a glyph's Type 2 charstring and of a set of glyphs' closure, of a font set
# read from any bytes and of programs cut from any bytes and built as a
# font, under any caps and whatever hears its faults, with its subroutines'
# summaries and without them, and a glyph's outline drawn of both, its path
# held to `Path`'s rules; `subset`, cff-font's subset of a font read
# from any bytes, as a font set, a font's shape built or programs cut and
# built, to any glyphs, keyed by its source's keys, its GIDs or CIDs drawn,
# under any caps and limits, read back and held to its source, and its own
# subset itself; `objects`, pdf-objects' parser, by
# ISO 32000-2's rules and PDFium's, its writer on what it read, and text
# strings; `structure`, pdf-structure's reader; `write`, pdf-structure's writer, on
# what its reader read; `content`, pdf-content-streams' tokens, operations,
# faults, operator table, the balance, marked content and names over them,
# its writer, content written again and the calls, its splices and lists
# written again, and an image's color space counted alike in its dictionary
# and in the resources; `semantics`, pdf-semantics' name and number trees,
# page tree, dates and XMP claims, each read and written, and a file's packet
# read through its streams; `color`, pdf-color's count of a space's
# components, its typed spaces, functions and color evaluation; `images`,
# pdf-images' codecs, masks, inline images, scrubbing, Flate/JPEG
# re-encoding and Group 4 encoding, read back; `fonts`,
# pdf-fonts' scan of a Type 1 program, under any caps, its reading of names, and its
# reading of a font, its program among them, on any parts and in a file;
# `embed`, pdf-fonts' embedding of a TrueType or CFF-outline OpenType program,
# whole, one table of a fixture program or a `CFF ` table, within bounds the
# input picks, the font it writes read back;
# `gfx`, pdf-gfx's geometry, interpreter, text layout and content re-encoder on
# any parts and in a file; `annots`, pdf-annots' reading of a page's
# annotations, destinations and reply threads from any objects, an
# annotation's border read alone and what its appearance setters write read
# back, a redaction
# mark made from what was read, flattening, and text drawn in a font given; `forms`, pdf-forms' field tree read from any objects and in a
# file, its fields' options and selections read and its button groups
# pressed, from plain data too, and its text fields', buttons' and choice
# fields' appearances made, from plain data (a text field's in a font and a
# TrueType or CFF-outline OpenType program the input carries as a fallback)
# and for each widget read; `raster`, pdf-raster's page and content rasterizer across viewports,
# clips, text, images, transparency, patterns, shadings and annotations;
# `linearize`, pdf-linearize's plan of any graph, what's assembled from it, hint tables from any bytes, any facts of a file,
# and any bytes as a file, laid out, read back and checked; `pdfs`, a file read
# through the facade, and written in the clear and encrypted, read locked and
# unlocked; `arlington`, pdf-arlington's loader on any tables and its
# evaluator on any predicate over any objects; or `check`, the reader and the
# checker.
# `structure`, `write` and `check` begin from the seeds pdf-lint's fuzz module
# makes, `write`'s with the third byte its input has; `cff`, `charstrings`,
# `subset`, `content`, `semantics`, `color`, `images`, `fonts`, `embed`, `gfx`, `annots`, `forms`, `raster`, `linearize`, `pdfs` and `arlington` from those their own crates' fuzz modules make,
# `embed`'s by pdf-fonts with its `embed` feature, without which it has none,
# and `forms`'s by pdf-forms with its `embed` feature, without which none
# carries a fallback's program. The nightly is `fuzz_toolchain`. A third
# argument names features of fuzz/'s to build the targets with: `simd`, the
# content streams' dependencies' SIMD, which `content` reaches (`just fuzz
# content 300 simd`); and
# `predefined-cmaps`, Adobe's predefined CMaps from pdf-fonts' bundle,
# which `fonts` and `gfx` reach (`just fuzz gfx 300 predefined-cmaps`), and which
# pdf-lint's binary, as `check` builds it, is without.
# cargo-fuzz otherwise builds for the target it was itself built for,
# which may be musl, where the sanitizer can't run.
fuzz target="tokenize" seconds="60" features="":
    #!/usr/bin/env bash
    set -euo pipefail
    host=$(rustc -vV | sed -n 's/^host: //p')
    built=()
    if [ -n "{{ features }}" ]; then built=(--features "{{ features }}"); fi
    case "{{ target }}" in
    tokenize)
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" tokenize -- -dict=fuzz/pdf.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    filters)
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" filters -- -max_total_time={{ seconds }} -timeout=10
        ;;
    crypt)
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" crypt -- -max_total_time={{ seconds }} -timeout=10 -len_control=0
        ;;
    cff)
        CFF_FONT_FUZZ_SEEDS="$PWD/fuzz/seeds/cff" cargo test --locked -q -p cff-font --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/cff
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" cff fuzz/corpus/cff fuzz/seeds/cff -- -dict=fuzz/cff.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    charstrings)
        CFF_FONT_FUZZ_SEEDS="$PWD/fuzz/seeds/charstrings" cargo test --locked -q -p cff-font --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/charstrings
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" charstrings fuzz/corpus/charstrings fuzz/seeds/charstrings -- -dict=fuzz/charstrings.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    subset)
        CFF_FONT_FUZZ_SEEDS="$PWD/fuzz/seeds/subset" cargo test --locked -q -p cff-font --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/subset
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" subset fuzz/corpus/subset fuzz/seeds/subset -- -dict=fuzz/charstrings.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    objects)
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" objects -- -dict=fuzz/pdf.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    structure)
        PDF_LINT_FUZZ_SEEDS="$PWD/fuzz/seeds/check" cargo test --locked -q -p pdf-lint --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/structure
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" structure fuzz/corpus/structure fuzz/seeds/check -- -dict=fuzz/check.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    write)
        PDF_LINT_FUZZ_SEEDS="$PWD/fuzz/seeds/write" cargo test --locked -q -p pdf-lint --lib fuzz::tests::the_write_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/write
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" write fuzz/corpus/write fuzz/seeds/write -- -dict=fuzz/check.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    content)
        PDF_CONTENT_STREAMS_FUZZ_SEEDS="$PWD/fuzz/seeds/content" cargo test --locked -q -p pdf-content-streams --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/content
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" content fuzz/corpus/content fuzz/seeds/content -- -dict=fuzz/content.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    semantics)
        PDF_SEMANTICS_FUZZ_SEEDS="$PWD/fuzz/seeds/semantics" cargo test --locked -q -p pdf-semantics --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/semantics
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" semantics fuzz/corpus/semantics fuzz/seeds/semantics -- -dict=fuzz/semantics.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    color)
        PDF_COLOR_FUZZ_SEEDS="$PWD/fuzz/seeds/color" cargo test --locked -q -p pdf-color --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/color
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" color fuzz/corpus/color fuzz/seeds/color -- -dict=fuzz/color.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    images)
        PDF_IMAGES_FUZZ_SEEDS="$PWD/fuzz/seeds/images" cargo test --locked -q -p pdf-images --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/images
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" images fuzz/corpus/images fuzz/seeds/images -- -dict=fuzz/images.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    fonts)
        PDF_FONTS_FUZZ_SEEDS="$PWD/fuzz/seeds/fonts" cargo test --locked -q -p pdf-fonts --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/fonts
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" fonts fuzz/corpus/fonts fuzz/seeds/fonts -- -dict=fuzz/fonts.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    embed)
        PDF_FONTS_FUZZ_SEEDS="$PWD/fuzz/seeds/embed" cargo test --locked -q -p pdf-fonts --features embed --lib fuzz::tests::the_embed_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/embed
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" embed fuzz/corpus/embed fuzz/seeds/embed -- -dict=fuzz/embed.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    gfx)
        PDF_GFX_FUZZ_SEEDS="$PWD/fuzz/seeds/gfx" cargo test --locked -q -p pdf-gfx --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/gfx
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" gfx fuzz/corpus/gfx fuzz/seeds/gfx -- -dict=fuzz/gfx.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    annots)
        PDF_ANNOTS_FUZZ_SEEDS="$PWD/fuzz/seeds/annots" cargo test --locked -q -p pdf-annots --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/annots
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" annots fuzz/corpus/annots fuzz/seeds/annots -- -dict=fuzz/annots.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    forms)
        PDF_FORMS_FUZZ_SEEDS="$PWD/fuzz/seeds/forms" cargo test --locked -q -p pdf-forms --features embed --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/forms
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" forms fuzz/corpus/forms fuzz/seeds/forms -- -dict=fuzz/forms.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    raster)
        PDF_RASTER_FUZZ_SEEDS="$PWD/fuzz/seeds/raster" cargo test --locked -q -p pdf-raster --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/raster
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" raster fuzz/corpus/raster fuzz/seeds/raster -- -dict=fuzz/raster.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    linearize)
        PDF_LINEARIZE_FUZZ_SEEDS="$PWD/fuzz/seeds/linearize" cargo test --locked -q -p pdf-linearize --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/linearize
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" linearize fuzz/corpus/linearize fuzz/seeds/linearize -- -dict=fuzz/linearize.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    pdfs)
        PDFS_FUZZ_SEEDS="$PWD/fuzz/seeds/pdfs" cargo test --locked -q -p pdfs --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/pdfs
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" pdfs fuzz/corpus/pdfs fuzz/seeds/pdfs -- -dict=fuzz/check.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    arlington)
        PDF_ARLINGTON_FUZZ_SEEDS="$PWD/fuzz/seeds/arlington" cargo test --locked -q -p pdf-arlington --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/arlington
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" arlington fuzz/corpus/arlington fuzz/seeds/arlington -- -dict=fuzz/arlington.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    check)
        PDF_LINT_FUZZ_SEEDS="$PWD/fuzz/seeds/check" cargo test --locked -q -p pdf-lint --lib fuzz::tests::the_seeds_are_written -- --ignored --exact
        mkdir -p fuzz/corpus/check
        cargo +{{ fuzz_toolchain }} fuzz run --target "$host" "${built[@]}" check fuzz/corpus/check fuzz/seeds/check -- -dict=fuzz/check.dict -max_total_time={{ seconds }} -timeout=10
        ;;
    *)
        echo "just fuzz: tokenize, filters, crypt, cff, charstrings, subset, objects, structure, write, content, semantics, color, images, fonts, embed, gfx, annots, forms, raster, linearize, pdfs, arlington or check" >&2
        exit 2
        ;;
    esac

# Cut a fuzz target's corpus in fuzz/corpus down to the inputs that keep
# what it covers, as CI's scheduled fuzzing does before keeping it.
fuzz-cmin target="tokenize":
    cargo +{{ fuzz_toolchain }} fuzz cmin --target "$(rustc -vV | sed -n 's/^host: //p')" {{ target }}
