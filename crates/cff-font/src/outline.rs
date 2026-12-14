//! A glyph's outline (Technical Note #5177, §4.1): the path its Type 2
//! charstring draws, told to a caller's [`Path`] as the program runs.
//!
//! [`Font::outline`](crate::Font::outline) runs a glyph's program on the
//! machine [`Font::glyph`](crate::Font::glyph) analyses it on, so one
//! reading of a charstring gives both, and tells a [`Path`] each subpath it
//! draws: where it moves to, its lines and its curves, each a [`Point`] in
//! the charstring's own coordinates, exact and untransformed, and where each
//! subpath closes. [`Font::matrix`](crate::Font::matrix) gives the matrix
//! that takes those coordinates to text space.
//!
//! [`Font::outlines`](crate::Font::outlines) keeps what a drawing reads of
//! a font apart from the font, an [`Outlines`], which borrows nothing: for
//! a caller that owns a font's bytes and can't keep a
//! [`Font`](crate::Font), which borrows them, beside them.
//! [`Outlines::draw`] is given the data again and draws a glyph as
//! [`Font::outline`](crate::Font::outline) does, by the same code.
//!
//! ```
//! use cff_font::charstring::Fixed;
//! use cff_font::outline::{Path, Point};
//!
//! /// Keeps the corners of the box a path's points lie in.
//! #[derive(Debug, Default)]
//! struct Corners(Option<[Fixed; 4]>);
//!
//! impl Corners {
//!     fn point(&mut self, Point { x, y }: Point) {
//!         let [x0, y0, x1, y1] = self.0.unwrap_or([x, y, x, y]);
//!         self.0 = Some([x0.min(x), y0.min(y), x1.max(x), y1.max(y)]);
//!     }
//! }
//!
//! impl Path for Corners {
//!     fn move_to(&mut self, to: Point) {
//!         self.point(to);
//!     }
//!     fn line_to(&mut self, to: Point) {
//!         self.point(to);
//!     }
//!     fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
//!         for point in [c1, c2, to] {
//!             self.point(point);
//!         }
//!     }
//!     fn close(&mut self) {}
//! }
//!
//! let at = |x, y| Point { x: Fixed::from_i16(x), y: Fixed::from_i16(y) };
//! let mut corners = Corners::default();
//! corners.move_to(at(10, 20));
//! corners.line_to(at(-5, 40));
//! corners.close();
//! let [x0, y0, x1, y1] = corners.0.unwrap().map(Fixed::to_f64);
//! assert_eq!([x0, y0, x1, y1], [-5.0, 20.0, 10.0, 40.0]);
//! ```

use crate::charstring::Fixed;

mod draw;
mod handle;

pub(crate) use handle::component;

#[cfg(test)]
mod tests;

pub use handle::Outlines;

/// A point of a glyph's outline, in its charstring's own coordinates
/// (Technical Note #5177, §4.1): each a 16.16 number, [`Fixed`], from the
/// glyph's origin, the exact sum of the numbers the charstring gives, with
/// no matrix, scale or rounding applied. A font's units are its
/// `FontMatrix`'s ([`Font::matrix`](crate::Font::matrix)), a thousand to the
/// em by default.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct Point {
    /// The horizontal coordinate.
    pub x: Fixed,
    /// The vertical coordinate.
    pub y: Fixed,
}

/// What a glyph's outline is drawn to: [`Font::outline`](crate::Font::outline)
/// tells it the glyph's path as its charstring runs, in the program's order.
///
/// Whatever the charstring's bytes, a path is told by these rules, which an
/// implementor may rest on:
///
/// 1. **Every line and curve lies in a subpath:** each [`Path::line_to`] and
///    [`Path::curve_to`] comes after a [`Path::move_to`] and before its
///    [`Path::close`]. A line or a curve drawn where no subpath is open
///    (by an operator run before a glyph's first moveto, where the note
///    has none: §3.1, [`Fault::NoMoveto`](crate::Fault::NoMoveto)) opens
///    one at the current point, told as a `move_to` of it, the origin
///    where nothing has moved it.
/// 2. **Each `move_to` has exactly one `close`,** told before the next
///    `move_to` or at the glyph's end, as a moveto and `endchar` close an
///    open path (§4.1). Every moveto is told, a moveto that draws nothing
///    as a `move_to` and its `close`; a glyph that moves nowhere and draws
///    nothing tells neither.
/// 3. **A mask is told where it stands** among them, in a subpath or
///    between two ([`Path::hint_mask`], [`Path::counter_mask`]).
/// 4. **An operator given a count of arguments its pattern doesn't take**
///    ([`Fault::Arguments`](crate::Fault::Arguments), which the reading
///    reads past) draws the whole groups its pattern takes, from its first
///    argument, and nothing for the rest: `rrcurveto` of seven draws one
///    curve and of five none; a moveto moves by its first two arguments,
///    or its first; `hhcurveto` and `vvcurveto` take their first argument
///    apart only where the count is one more than a multiple of four, as
///    their pattern has it, and `hvcurveto` and `vhcurveto` a fifth for a
///    curve only where it's the last argument; `rcurveline` draws a curve
///    for each six and then a line by the two after them; a flex operator
///    given more than its count draws by its first, and `flex` given
///    twelve, one fewer than its count, draws nothing. (A count at which
///    readers part or a renderer draws nothing is refused instead:
///    [`Refusal::Arguments`](crate::Refusal::Arguments).) A drawing of a
///    font read as PDFium reads one draws such an operator as PDFium does,
///    by other arguments for some
///    ([`Reading::Pdfium`](crate::Reading::Pdfium)); every other rule here
///    holds of it.
/// 5. **On an error the path has been told what was drawn before it,** as
///    it's told while the charstring runs: then a subpath may be left
///    without its `close`, and a caller that wants a whole glyph or none
///    drops what it kept.
/// 6. **The calls are no more than the work the drawing charged,** as each
///    follows bytes the charstring was read by.
///
/// The stem hints aren't told: the path is the charstring's, unhinted.
pub trait Path {
    /// A subpath begins at `to`: a moveto operator's (`rmoveto`, `hmoveto`,
    /// `vmoveto`), or a line's or a curve's where none is open.
    fn move_to(&mut self, to: Point);

    /// A line from the current point to `to`.
    fn line_to(&mut self, to: Point);

    /// A Bézier curve from the current point to `to`, by the control points
    /// `c1` and `c2`. A flex (`flex`, `hflex`, `hflex1`, `flex1`) is told as
    /// its two curves, as it's drawn where it isn't flattened: the path
    /// has no device resolution to compare a flex's depth with.
    fn curve_to(&mut self, c1: Point, c2: Point, to: Point);

    /// The subpath the last [`Path::move_to`] began ends, closed.
    fn close(&mut self);

    /// A `hintmask`'s bytes, where it stands in the path (§4.3): a bit a
    /// stem hint the glyph declared, from each byte's high bit, and no byte
    /// where it declared none. Does nothing unless a path wants it: an
    /// unhinted path may want to know a mask came.
    fn hint_mask(&mut self, mask: &[u8]) {
        let _ = mask;
    }

    /// A `cntrmask`'s bytes, as [`Path::hint_mask`] gives a `hintmask`'s.
    /// Does nothing unless a path wants it.
    fn counter_mask(&mut self, mask: &[u8]) {
        let _ = mask;
    }
}

/// Lends a path to a drawing, which gives it back with all it was told.
impl<P: Path + ?Sized> Path for &mut P {
    fn move_to(&mut self, to: Point) {
        (**self).move_to(to);
    }

    fn line_to(&mut self, to: Point) {
        (**self).line_to(to);
    }

    fn curve_to(&mut self, c1: Point, c2: Point, to: Point) {
        (**self).curve_to(c1, c2, to);
    }

    fn close(&mut self) {
        (**self).close();
    }

    fn hint_mask(&mut self, mask: &[u8]) {
        (**self).hint_mask(mask);
    }

    fn counter_mask(&mut self, mask: &[u8]) {
        (**self).counter_mask(mask);
    }
}

impl Point {
    /// The point (`x`, `y`).
    #[must_use]
    pub const fn new(x: Fixed, y: Fixed) -> Point {
        Point { x, y }
    }
}
