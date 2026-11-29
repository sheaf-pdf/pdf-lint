//! Pages of 1-bit pixels made to look like scans: blank, text at 300 and
//! 600 dpi, a halftone, a change at every pixel each way, and noise. Packed
//! rows, the leftmost pixel in a byte's high bit, a 1 bit black. Each is
//! made from fixed seeds, the same on every run, so what it codes to is
//! known: the lengths below, for the pages made by exact arithmetic.
//!
//! The unit tests use all of it; the benchmarks and the libtiff tests read
//! this file by `#[path]` and use a part.

extern crate std;

use std::format;
use std::string::{String, ToString};
use std::vec;
use std::vec::Vec;

/// What [`blank`] at 2,550 by 3,300 codes to, in bytes, the
/// end-of-facsimile block among them. Each of these lengths is what
/// libtiff's encoder and another, written apart, gave alike.
pub const BLANK_CODED: usize = 416;
/// What [`text`] at 300 dpi, 2,550 by 3,300, seed 1, codes to.
pub const TEXT300_CODED: usize = 82_283;
/// What [`text`] at 600 dpi, 5,100 by 6,600, seed 2, codes to.
pub const TEXT600_CODED: usize = 153_209;
/// What [`alternating`] at 2,550 by 512 codes to.
pub const ALT_CODED: usize = 164_861;
/// What [`checker`] at 2,550 by 512 codes to.
pub const CHECKER_CODED: usize = 490_528;
/// What [`noise`] at 2,550 by 512, seed 3, codes to.
pub const NOISE_CODED: usize = 343_656;
/// What [`wide`] codes to: [`text`] at 300 dpi, 100,000 by 256.
pub const WIDE_CODED: usize = 186_440;

/// A page of packed rows, 1 black.
pub struct Page {
    /// What it is and its size, for messages.
    pub name: String,
    pub width: u32,
    pub height: u32,
    /// A row's bytes.
    pub stride: usize,
    pub data: Vec<u8>,
    /// What it codes to, in bytes, where that's known on every platform:
    /// not for the halftone, whose screen is drawn with `sin` and `cos`.
    pub coded: Option<usize>,
}

impl Page {
    /// A white page.
    pub fn new(name: &str, width: u32, height: u32) -> Self {
        let stride = (width as usize).div_ceil(8);
        Page {
            name: name.to_string(),
            width,
            height,
            stride,
            data: vec![0; stride * height as usize],
            coded: None,
        }
    }

    /// The pixel at `x` and `y` set black, where it's on the page.
    #[inline]
    pub fn set(&mut self, x: usize, y: usize) {
        if x < self.width as usize && y < self.height as usize {
            self.data[y * self.stride + (x >> 3)] |= 0x80 >> (x & 7);
        }
    }

    /// The pixel at `x` and `y` flipped, where it's on the page.
    #[inline]
    pub fn flip(&mut self, x: usize, y: usize) {
        if x < self.width as usize && y < self.height as usize {
            self.data[y * self.stride + (x >> 3)] ^= 0x80 >> (x & 7);
        }
    }

    /// Whether the pixel at `x` and `y` is black.
    #[inline]
    pub fn get(&self, x: usize, y: usize) -> bool {
        self.data[y * self.stride + (x >> 3)] & (0x80 >> (x & 7)) != 0
    }

    pub fn pixels(&self) -> u64 {
        self.width as u64 * self.height as u64
    }
}

/// A seeded generator (splitmix64).
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0xD1B5_4A32_D192_ED03)
    }

    pub fn draw(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// A draw below `n`, or 0 for an `n` of 0.
    pub fn below(&mut self, n: u64) -> u64 {
        self.draw() % n.max(1)
    }

    /// True with a chance of `p`.
    pub fn chance(&mut self, p: f64) -> bool {
        (self.draw() >> 11) as f64 / ((1u64 << 53) as f64) < p
    }
}

pub fn blank(width: u32, height: u32) -> Page {
    Page::new("blank", width, height)
}

/// Every other pixel black in every row: a change at every pixel, each row
/// the one above it.
pub fn alternating(width: u32, height: u32) -> Page {
    let mut p = Page::new("alt", width, height);
    for y in 0..height as usize {
        for x in (0..width as usize).step_by(2) {
            p.set(x, y);
        }
    }
    p
}

/// A checkerboard of single pixels: a change at every pixel, each row the
/// complement of the one above it.
pub fn checker(width: u32, height: u32) -> Page {
    let mut p = Page::new("checker", width, height);
    for y in 0..height as usize {
        for x in ((y & 1)..width as usize).step_by(2) {
            p.set(x, y);
        }
    }
    p
}

/// Every pixel drawn from `seed`: no likeness between rows or along them.
/// The bits past the width are 0.
pub fn noise(width: u32, height: u32, seed: u64) -> Page {
    let mut p = Page::new("noise", width, height);
    let mut r = Rng::new(seed);
    for b in p.data.iter_mut() {
        *b = r.draw() as u8;
    }
    let tail = width & 7;
    if tail != 0 {
        let mask = !(0xFFu8 >> tail);
        for y in 0..height as usize {
            p.data[(y + 1) * p.stride - 1] &= mask;
        }
    }
    p
}

/// A clustered-dot halftone, a 6 by 6 cell, of a field that darkens and
/// lightens smoothly across the page and down it.
pub fn halftone(width: u32, height: u32) -> Page {
    let mut p = Page::new("halftone", width, height);
    const C: usize = 6;
    // The cell's positions ranked by their distance from its centre.
    let mut order: Vec<(f64, usize)> = (0..C * C)
        .map(|i| {
            let (x, y) = ((i % C) as f64 - 2.5, (i / C) as f64 - 2.5);
            (x * x + y * y + (i as f64) * 1e-3, i)
        })
        .collect();
    order.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap());
    let mut thresh = [0u8; C * C];
    for (rank, &(_, i)) in order.iter().enumerate() {
        thresh[i] = rank as u8;
    }
    let (w, h) = (width as f64, height as f64);
    for y in 0..height as usize {
        let fy = (y as f64 / h * core::f64::consts::TAU * 2.0).cos();
        for x in 0..width as usize {
            let fx = (x as f64 / (w.min(5100.0)) * core::f64::consts::TAU * 1.5).sin();
            // Darkness, 0.08 to 0.92.
            let gray = 0.5 + 0.42 * fx * fy;
            if gray * 36.0 > thresh[(y % C) * C + (x % C)] as f64 + 0.5 {
                p.set(x, y);
            }
        }
    }
    p
}

/// A glyph of a text page: `w` by `h` pixels, black `true`.
struct Glyph {
    w: usize,
    h: usize,
    px: Vec<bool>,
}

/// A glyph of stems, bars, a ring and a diagonal, as `r` draws them, in a
/// cell `cell_w` wide and `h` high, its strokes `stroke` wide.
fn make_glyph(r: &mut Rng, cell_w: usize, h: usize, stroke: usize) -> Glyph {
    let w = (cell_w * 4 / 5).max(3);
    let mut px = vec![false; w * h];
    let mut put = |x: i64, y: i64| {
        if x >= 0 && y >= 0 && (x as usize) < w && (y as usize) < h {
            px[y as usize * w + x as usize] = true;
        }
    };
    // The top of the x-height.
    let xh = h * 2 / 5;
    let stems = [1, 2, 2, 3, 0][r.below(5) as usize];
    for s in 0..stems {
        let x0 = if stems == 1 {
            r.below((w - stroke.min(w - 1)) as u64) as usize
        } else {
            s * (w - stroke.min(w - 1)) / (stems - 1).max(1)
        };
        let top = if r.chance(0.35) { 0 } else { xh };
        for y in top..h {
            for dx in 0..stroke {
                put((x0 + dx) as i64, y as i64);
            }
        }
    }
    let bars = [0, 1, 1, 2][r.below(4) as usize];
    let bar_t = (stroke * 3 / 4).max(1);
    for _ in 0..bars {
        let y0 = [xh, (xh + h) / 2, h - bar_t][r.below(3) as usize];
        let x0 = r.below((w / 3) as u64 + 1) as usize;
        let x1 = w - r.below((w / 3) as u64 + 1) as usize;
        for y in y0..(y0 + bar_t).min(h) {
            for x in x0..x1 {
                put(x as i64, y as i64);
            }
        }
    }
    if r.chance(0.45) {
        // A ring in the x-height, between two ellipses. Each square is a
        // product, which rounds the same on every platform.
        let (cx, cy) = (w as f64 / 2.0, (xh + h) as f64 / 2.0);
        let (rx, ry) = (w as f64 / 2.0 - 0.5, (h - xh) as f64 / 2.0 - 0.5);
        let t = stroke as f64;
        for y in xh..h {
            for x in 0..w {
                let (dx, dy) = (x as f64 + 0.5 - cx, y as f64 + 0.5 - cy);
                let (ox, oy) = (dx / rx, dy / ry);
                let outer = ox * ox + oy * oy;
                let (ix, iy) = (dx / (rx - t).max(0.5), dy / (ry - t).max(0.5));
                let inner = ix * ix + iy * iy;
                if outer <= 1.0 && inner >= 1.0 {
                    put(x as i64, y as i64);
                }
            }
        }
    }
    if r.chance(0.25) {
        // A diagonal stroke.
        let dir = r.chance(0.5);
        for y in xh..h {
            let f = (y - xh) as f64 / (h - xh).max(1) as f64;
            let x = if dir { f } else { 1.0 - f } * (w - stroke.min(w - 1)) as f64;
            for dx in 0..stroke {
                put(x as i64 + dx as i64, y as i64);
            }
        }
    }
    Glyph { w, h, px }
}

/// A page of text, its glyphs drawn from `seed`: 12 to the inch, 6 lines to
/// the inch, ragged lines, gaps between paragraphs, margins of a tenth of
/// the width, then edges moved by a pixel and lone pixels flipped, as a
/// scan thresholded to 1 bit has them.
pub fn text(width: u32, height: u32, dpi: u32, seed: u64) -> Page {
    let mut p = Page::new(&format!("text{dpi}"), width, height);
    let mut r = Rng::new(seed);
    let s = dpi as f64 / 300.0;
    let cell_w = ((25.0 * s) as usize).max(6);
    let pitch = ((50.0 * s) as usize).max(8);
    let gh = ((32.0 * s) as usize).max(6);
    let stroke = ((4.0 * s) as usize).max(1);
    let glyphs: Vec<Glyph> = (0..64)
        .map(|_| make_glyph(&mut r, cell_w, gh, stroke))
        .collect();
    let left = (width as usize) / 10;
    let right = width as usize - left;
    let cols = (right - left) / cell_w;
    let top = pitch;
    let mut y0 = top;
    let mut para_left = 0usize;
    while y0 + gh + pitch / 4 < height as usize {
        if para_left == 0 {
            para_left = 2 + r.below(7) as usize;
            // A gap before the paragraph.
            y0 += pitch / 2;
            continue;
        }
        para_left -= 1;
        let n = if para_left == 0 {
            cols * (20 + r.below(70) as usize) / 100
        } else {
            cols
        };
        let mut word = 1 + r.below(9) as usize;
        for c in 0..n {
            if word == 0 {
                word = 1 + r.below(9) as usize;
                continue;
            }
            word -= 1;
            let g = &glyphs[r.below(glyphs.len() as u64) as usize];
            let x0 = left + c * cell_w + r.below(2) as usize;
            for gy in 0..g.h {
                for gx in 0..g.w {
                    if g.px[gy * g.w + gx] {
                        p.set(x0 + gx, y0 + gy);
                    }
                }
            }
        }
        y0 += pitch;
    }
    // One edge in ten along a row moved a pixel to the right.
    for y in 0..height as usize {
        let mut prev = false;
        let mut x = 0usize;
        while x < width as usize {
            // A white byte passed at once.
            if x & 7 == 0 && !prev && p.data[y * p.stride + (x >> 3)] == 0 {
                x += 8;
                continue;
            }
            let b = p.get(x, y);
            if b != prev && r.chance(0.10) {
                p.flip(x, y);
                x += 1;
                prev = b;
                continue;
            }
            prev = b;
            x += 1;
        }
    }
    // One pixel in 100,000 flipped.
    let n = p.pixels() / 100_000;
    for _ in 0..n {
        let (x, y) = (
            r.below(width as u64) as usize,
            r.below(height as u64) as usize,
        );
        p.flip(x, y);
    }
    p
}

/// The pages the benchmarks time, each with its size in its name and,
/// where it's known on every platform, what it codes to.
pub fn standard() -> Vec<Page> {
    let named = |mut p: Page, name: &str, coded: Option<usize>| {
        p.name = name.to_string();
        p.coded = coded;
        p
    };
    vec![
        named(blank(2550, 3300), "blank-2550x3300", Some(BLANK_CODED)),
        named(
            text(2550, 3300, 300, 1),
            "text300-2550x3300",
            Some(TEXT300_CODED),
        ),
        named(
            text(5100, 6600, 600, 2),
            "text600-5100x6600",
            Some(TEXT600_CODED),
        ),
        named(halftone(2550, 1024), "halftone-2550x1024", None),
        named(alternating(2550, 512), "alt-2550x512", Some(ALT_CODED)),
        named(checker(2550, 512), "checker-2550x512", Some(CHECKER_CODED)),
        named(noise(2550, 512, 3), "noise-2550x512", Some(NOISE_CODED)),
    ]
}

/// Text at 300 dpi 100,000 pixels wide and 256 rows high, seed 100,010.
pub fn wide() -> Page {
    let mut p = text(100_000, 256, 300, 100_010);
    p.name = "text300-100000x256".to_string();
    p.coded = Some(WIDE_CODED);
    p
}
