# Changelog

## 0.1.0-alpha.1 (unreleased)

First release. It's an alpha: any alpha may change the API, and each entry here says what changed and how to update. Depend on the exact version, `=0.1.0-alpha.1`; a plain `0.1.0-alpha.1` lets cargo take later alphas too. Its integration tests don't build from the package: they take their test files from `pdf-fixtures`, which is never published.

### Added

- `Renderer`, `render_page`, `render_page_with`, `render_content`, and `render_content_with`: zero-I/O pure-Rust 2D PDF page, Form XObject, annotation, and AcroForm widget rasterizer over any `Resolve + Streams` provider, supporting both strict ISO 32000-2 (`Rules::Iso`) and viewer (`Rules::Pdfium`, as of chromium/8152) policies.
- `Viewport` (`Page`, `Tile`, `Dpi`, `Custom`), `ResolvedViewport`, `RenderOpts` (`dpi`, `page_width`, `with_viewport`, `with_stop`), `Draw`, `Appearances`, `RenderMedium`, `AntiAlias`, and `RenderSummary`: closed-form viewport resolution, overlay selection, cooperative cancellation (`Error::Cancelled`), and honest approximation reporting (`RenderSummary::approximated`).
- `RenderOpts::default()` (and `dpi`, `page_width`, `with_viewport`) renders by ISO 32000-2's rules (`Rules::Iso`), as every library crate of the family reads by default; a viewer sets `rules` to `Rules::Pdfium`. An appearance's `/BBox` and `/Matrix` are read by `RenderOpts::rules` too.
- `Pixmap` and `PixelFormat` (`Rgba8`, `Bgra8`, `Rgba8Premul`): upfront-budgeted pixel buffers with redacted `Debug` formatting, straight-alpha pixel access (`pixel_rgba8`, `to_rgba8_vec`, `to_rgba_image`, `into_rgba_image`), and zero-dependency PNG encoding (`to_png`).
- `FontFallback`, `FontQuery` (`std14`, `style`, `base_font`, `family_name`, `cid_ordering`, `sample_char`), and `RenderCache`: thread-safe cross-page font and fallback-program cache with buffer-pointer deduplication, plus built-in Latin/ZapfDingbats legibility contours.
- `Limits`, `LimitKind`, `Error`, and `Fault`: upfront resource caps (`max_width`, `max_height`, `max_pixels`, `max_pixmap_bytes`, `max_layer_depth`, `max_tile_side`, `max_tile_pixels`, `max_shading_samples`, `max_scene_bytes`, `max_annots`), with `bounds`, the `pdf-objects` `Bounds` each image, fallback font program, color space, function and optional-content read, each read of a page's annotations and of its form, and each widget's appearance made is given a fresh budget of, and whose work and memory bound the render's own counts of operators, glyphs, content bytes and bytes decompressed across its content streams (each run out an `Error::Gfx` of `pdf_gfx::Error::Budget`), each content stream's interpretation given a budget of them no larger than what's left of those counts and 2,000,000 path segments, and typed non-fatal `Sink<Fault>` diagnostics.
- Optional `programs` (default), `text-layout` (default), `icc` (default), `predefined-cmaps`, `simd`, `zlib-rs`, and `tracing` features.
