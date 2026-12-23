//! The drawing of a glyph (Technical Note #5177, §4.1): a listener to the
//! charstring machine's run that keeps the current point and tells a
//! [`Path`] what each path operator draws, by its pattern of arguments; and
//! the driver that runs a glyph so and then, where its `endchar` is a
//! `seac`'s (Appendix C), its two components, each a run of the same
//! machine within the same budget.

use super::{Path, Point};
use crate::charstring::{
    Components, Fixed, Glyph, Machine, Mode, NoMarker, Operator, Outline, Programs, Run, Summaries,
};
use crate::dict::{self, Dict, Number};
use crate::error::{Error, Refusal};
use crate::fault::{Fault, Place, Sink, Structure};
use crate::font::Font;
use crate::limits::Budget;
use crate::reading::Reading;

/// The six numbers of a curve, each pair relative to the point before it
/// (§4.1): `dxa dya dxb dyb dxc dyc`.
type Curve = [Fixed; 6];

/// 0, which an operator's pattern leaves out for a coordinate that doesn't
/// change.
const ZERO: Fixed = Fixed::ZERO;

/// What draws a run: the machine's listener, which hears each
/// stack-clearing operator with its arguments and each mask with its
/// bytes, and tells `path` the subpaths they draw.
struct Drawer<'p, P: Path + ?Sized> {
    /// What it draws to.
    path: &'p mut P,
    /// The run's origin in the glyph's coordinates: the glyph's own, or a
    /// `seac`'s accent's offset.
    origin: Point,
    /// The current point, from the run's origin: (0, 0) at first (§4.1).
    at: Point,
    /// Whether a subpath is open: a `move_to` told, its `close` not yet.
    open: bool,
    /// Whether a coordinate's sum wrapped.
    wrapped: bool,
    /// Whether it draws an operator given a count its pattern doesn't take
    /// as PDFium does: a drawing's of a font read as PDFium reads one.
    pdfium: bool,
}

impl<'p, P: Path + ?Sized> Drawer<'p, P> {
    /// A drawer to `path` of a run whose origin is at `origin`, which
    /// draws a miscounted operator as PDFium does where `pdfium`.
    fn new(path: &'p mut P, origin: Point, pdfium: bool) -> Drawer<'p, P> {
        Drawer {
            path,
            origin,
            at: Point::default(),
            open: false,
            wrapped: false,
            pdfium,
        }
    }

    /// The arguments PDFium draws `operator` by, of those it's given, a
    /// count the machine found PDFium to draw at: a moveto's last two, or
    /// its last; `hhcurveto`'s and `vvcurveto`'s but their first two where
    /// the count is two or three more than a multiple of four; and
    /// `hvcurveto`'s and `vhcurveto`'s but their first two where it's two
    /// more, and but those and the last where it's three more. Every other
    /// operator's are the note's whole groups from its first.
    fn chosen(operator: Operator, arguments: &[Fixed]) -> &[Fixed] {
        use Operator::*;
        let count = arguments.len();
        let range = match operator {
            Rmoveto => count.saturating_sub(2)..count,
            Hmoveto | Vmoveto => count.saturating_sub(1)..count,
            Hhcurveto | Vvcurveto if count % 4 >= 2 => 2..count,
            Hvcurveto | Vhcurveto if count % 4 == 2 => 2..count,
            Hvcurveto | Vhcurveto if count % 4 == 3 => 2..count - 1,
            _ => 0..count,
        };
        arguments.get(range).unwrap_or(arguments)
    }

    /// `a + b`, wrapping as a [`Fixed`]'s sums do, which it notes.
    fn sum(&mut self, a: Fixed, b: Fixed) -> Fixed {
        let (bits, wrapped) = a.to_bits().overflowing_add(b.to_bits());
        self.wrapped |= wrapped;
        Fixed::from_bits(bits)
    }

    /// The point (`dx`, `dy`) from `from`.
    fn step(&mut self, from: Point, dx: Fixed, dy: Fixed) -> Point {
        Point {
            x: self.sum(from.x, dx),
            y: self.sum(from.y, dy),
        }
    }

    /// `point`, of the run's coordinates, in the glyph's: from the run's
    /// origin.
    fn placed(&mut self, point: Point) -> Point {
        self.step(self.origin, point.x, point.y)
    }

    /// Opens a subpath at the current point where none is open: a line's
    /// or a curve's before any moveto.
    fn open(&mut self) {
        if !self.open {
            let at = self.placed(self.at);
            self.path.move_to(at);
            self.open = true;
        }
    }

    /// Closes the open subpath, where one is.
    fn close(&mut self) {
        if self.open {
            self.path.close();
            self.open = false;
        }
    }

    /// A moveto by (`dx`, `dy`): the open subpath closed, and one begun
    /// there.
    fn move_by(&mut self, dx: Fixed, dy: Fixed) {
        self.close();
        self.at = self.step(self.at, dx, dy);
        let at = self.placed(self.at);
        self.path.move_to(at);
        self.open = true;
    }

    /// A line by (`dx`, `dy`).
    fn line_by(&mut self, dx: Fixed, dy: Fixed) {
        self.open();
        self.at = self.step(self.at, dx, dy);
        let at = self.placed(self.at);
        self.path.line_to(at);
    }

    /// A curve by the control points `c1` and `c2` to `to`, each of the
    /// run's coordinates.
    fn curve(&mut self, c1: Point, c2: Point, to: Point) {
        self.open();
        let (c1, c2, end) = (self.placed(c1), self.placed(c2), self.placed(to));
        self.path.curve_to(c1, c2, end);
        self.at = to;
    }

    /// A curve by `curve`'s six numbers, each pair from the point before
    /// it.
    fn curve_by(&mut self, [dxa, dya, dxb, dyb, dxc, dyc]: Curve) {
        let c1 = self.step(self.at, dxa, dya);
        let c2 = self.step(c1, dxb, dyb);
        let to = self.step(c2, dxc, dyc);
        self.curve(c1, c2, to);
    }

    /// `rlineto`'s lines, one each pair of `arguments`.
    fn lines(&mut self, arguments: &[Fixed]) {
        for &[dx, dy] in arguments.as_chunks::<2>().0 {
            self.line_by(dx, dy);
        }
    }

    /// `hlineto`'s and `vlineto`'s lines: one an argument, across and up in
    /// turn, the first across where `horizontal`.
    fn turning_lines(&mut self, mut horizontal: bool, arguments: &[Fixed]) {
        for &d in arguments {
            match horizontal {
                true => self.line_by(d, ZERO),
                false => self.line_by(ZERO, d),
            }
            horizontal = !horizontal;
        }
    }

    /// `rrcurveto`'s curves, one each six of `arguments`; gives what's left
    /// of them, fewer than six.
    fn curves<'a>(&mut self, arguments: &'a [Fixed]) -> &'a [Fixed] {
        let (sixes, rest) = arguments.as_chunks::<6>();
        for &curve in sixes {
            self.curve_by(curve);
        }
        rest
    }

    /// `hhcurveto`'s and `vvcurveto`'s curves: one each four arguments,
    /// each beginning and ending across where `horizontal`, or up; the
    /// first argument, where the count is one more than a multiple of four,
    /// is apart: the first curve's other coordinate at its start.
    fn aligned_curves(&mut self, horizontal: bool, arguments: &[Fixed]) {
        let (mut other, curves) = match arguments {
            [first, rest @ ..] if arguments.len() % 4 == 1 => (*first, rest),
            _ => (ZERO, arguments),
        };
        for &[da, dxb, dyb, dc] in curves.as_chunks::<4>().0 {
            self.curve_by(match horizontal {
                true => [da, other, dxb, dyb, dc, ZERO],
                false => [other, da, dxb, dyb, ZERO, dc],
            });
            other = ZERO;
        }
    }

    /// `hvcurveto`'s and `vhcurveto`'s curves: one each four arguments,
    /// beginning across and ending up, then beginning up and ending across,
    /// in turn, the first beginning across where `horizontal`; a fifth
    /// argument that is the last of all is the last curve's other
    /// coordinate at its end.
    fn turning_curves(&mut self, mut horizontal: bool, mut arguments: &[Fixed]) {
        while let &[d1, d2, d3, d4, ref rest @ ..] = arguments {
            let (last, rest) = match rest {
                &[last] => (last, &[][..]),
                _ => (ZERO, rest),
            };
            self.curve_by(match horizontal {
                true => [d1, ZERO, d2, d3, last, d4],
                false => [ZERO, d1, d2, d3, d4, last],
            });
            horizontal = !horizontal;
            arguments = rest;
        }
    }

    /// `hflex`'s two curves: the start, the end and their control points
    /// at one height, the joining point and its control points at another,
    /// `dy2` from it.
    fn hflex(&mut self, [dx1, dx2, dy2, dx3, dx4, dx5, dx6]: [Fixed; 7]) {
        self.curve_by([dx1, ZERO, dx2, dy2, dx3, ZERO]);
        // Back down by what the first curve went up.
        let back = Fixed::from_bits(dy2.to_bits().wrapping_neg());
        self.curve_by([dx4, ZERO, dx5, back, dx6, ZERO]);
    }

    /// `hflex1`'s two curves: the start and the end at one height, the
    /// joining point and its control points at another.
    fn hflex1(&mut self, [dx1, dy1, dx2, dy2, dx3, dx4, dx5, dy5, dx6]: [Fixed; 9]) {
        let y = self.at.y;
        self.curve_by([dx1, dy1, dx2, dy2, dx3, ZERO]);
        let c1 = self.step(self.at, dx4, ZERO);
        let c2 = self.step(c1, dx5, dy5);
        let end = Point::new(self.sum(c2.x, dx6), y);
        self.curve(c1, c2, end);
    }

    /// `flex1`'s two curves: five pairs, then one number, which is the
    /// last point's x where the five pairs' sum is wider than it's high,
    /// the last point then at the start's y; and else its y, at the
    /// start's x (§4.1).
    fn flex1(&mut self, pairs: [[Fixed; 2]; 5], d6: Fixed) {
        let start = self.at;
        let mut points = [start; 5];
        let mut from = start;
        // Five 16.16 numbers' sum is within an `i64`.
        let (mut dx, mut dy) = (0_i64, 0_i64);
        for (point, [x, y]) in points.iter_mut().zip(pairs) {
            from = self.step(from, x, y);
            *point = from;
            dx += i64::from(x.to_bits());
            dy += i64::from(y.to_bits());
        }
        let [p1, p2, p3, p4, p5] = points;
        let end = match dx.abs() > dy.abs() {
            true => Point::new(self.sum(p5.x, d6), start.y),
            false => Point::new(start.x, self.sum(p5.y, d6)),
        };
        self.curve(p1, p2, p3);
        self.curve(p4, p5, end);
    }
}

impl<P: Path + ?Sized> Outline for Drawer<'_, P> {
    const GEOMETRY: bool = true;

    /// Draws what a path operator's arguments give by its pattern (§4.1),
    /// and closes the open subpath at `endchar`. An operator given a count
    /// its pattern doesn't take draws the whole groups it has, from the
    /// first, and nothing for the rest ([`Path`]'s fourth rule). A hint
    /// operator draws nothing.
    fn operator(&mut self, operator: Operator, arguments: &[Fixed]) {
        use Operator::*;
        let arguments = match self.pdfium {
            true => Self::chosen(operator, arguments),
            false => arguments,
        };
        match (operator, arguments) {
            (Rmoveto, &[dx, dy, ..]) => self.move_by(dx, dy),
            (Hmoveto, &[dx, ..]) => self.move_by(dx, ZERO),
            (Vmoveto, &[dy, ..]) => self.move_by(ZERO, dy),
            (Rlineto, _) => self.lines(arguments),
            (Hlineto, _) => self.turning_lines(true, arguments),
            (Vlineto, _) => self.turning_lines(false, arguments),
            (Rrcurveto, _) => {
                self.curves(arguments);
            }
            (Hhcurveto, _) => self.aligned_curves(true, arguments),
            (Vvcurveto, _) => self.aligned_curves(false, arguments),
            (Hvcurveto, _) => self.turning_curves(true, arguments),
            (Vhcurveto, _) => self.turning_curves(false, arguments),
            // A curve each six, then a line where two more are left.
            (Rcurveline, _) => {
                if let &[dx, dy, ..] = self.curves(arguments) {
                    self.line_by(dx, dy);
                }
            }
            // A line each pair before the curve's six.
            (Rlinecurve, &[.., _, _, _, _, _, _]) => {
                let before = arguments.len() - 6;
                let (lines, curve) = arguments.split_at(before - before % 2);
                self.lines(lines);
                self.curves(curve);
            }
            // Its thirteenth argument is the flex depth, which nothing
            // here is flattened by; PDFium draws one without it.
            (Flex, &[a, b, c, d, e, f, g, h, i, j, k, l, ref depth @ ..])
                if self.pdfium || !depth.is_empty() =>
            {
                self.curve_by([a, b, c, d, e, f]);
                self.curve_by([g, h, i, j, k, l]);
            }
            (Hflex, &[a, b, c, d, e, f, g, ..]) => self.hflex([a, b, c, d, e, f, g]),
            (Hflex1, &[a, b, c, d, e, f, g, h, i, ..]) => self.hflex1([a, b, c, d, e, f, g, h, i]),
            (Flex1, &[x1, y1, x2, y2, x3, y3, x4, y4, x5, y5, d6, ..]) => {
                self.flex1([[x1, y1], [x2, y2], [x3, y3], [x4, y4], [x5, y5]], d6);
            }
            (Endchar, _) => self.close(),
            _ => {}
        }
    }

    fn mask(&mut self, operator: Operator, bytes: &[u8]) {
        match operator {
            Operator::Cntrmask => self.path.counter_mask(bytes),
            _ => self.path.hint_mask(bytes),
        }
    }
}

/// What one run of a drawing draws: a glyph, or a `seac`'s component.
#[derive(Clone, Copy)]
struct Part {
    /// The glyph.
    gid: u16,
    /// Where its origin is.
    origin: Point,
    /// A `seac`'s component's `seac` glyph's Font DICT; `None` for a glyph
    /// drawn for itself.
    subrs: Option<u8>,
}

/// One run of a drawing: `part`'s glyph of `programs`' font, which the
/// caller has found analysable, drawn to `path` from its origin, charging
/// and telling what [`Font::glyph`]'s analysis of it does; `wrapped` set
/// where a coordinate's sum wrapped. A font read as PDFium reads one is
/// run as PDFium runs a charstring, and a `seac`'s component then with the
/// Local Subrs of its `seac` glyph's Font DICT, as PDFium runs it.
fn run<P: Path + ?Sized, S: Sink<Fault>>(
    programs: Programs<'_>,
    part: Part,
    path: &mut P,
    wrapped: &mut bool,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Run, Error> {
    // The run's own unit, as an analysis's.
    budget.charge_work(1)?;
    let mode = match programs.reading() {
        Reading::Pdfium => Mode::Pdfium,
        _ => Mode::Drawing,
    };
    let Part { gid, origin, subrs } = part;
    let mut drawer = Drawer::new(path, origin, mode == Mode::Pdfium);
    // A listener that draws has every call run, so no summary is kept or
    // taken, and nothing is held.
    let mut summaries = Summaries::new();
    // The machine is run where it's made, never moved.
    let run = match Machine::new(programs, gid, &mut drawer, NoMarker, &mut summaries) {
        Ok(ref mut machine) => {
            machine.set_mode(mode);
            if let Some(fd) = subrs.filter(|_| mode == Mode::Pdfium) {
                machine.set_subrs_of(fd);
            }
            machine.run(budget, faults)
        }
        Err(error) => Err(error),
    };
    summaries.release(budget);
    *wrapped |= drawer.wrapped;
    run
}

/// A drawing's error as its caller is given it: what a drawing of a font
/// read as PDFium reads one refuses is a glyph PDFium draws nothing of
/// ([`Error::Undrawn`]). A token its program's end cuts short isn't among
/// them, as such a drawing reads it; were one refused, it would stay the
/// note's error, as PDFium fails no glyph at it.
fn undrawn(error: Error, reading: Reading) -> Error {
    match (error, reading) {
        (
            Error::Charstring {
                glyph,
                subr,
                place,
                why,
            },
            Reading::Pdfium,
        ) if why != Refusal::Truncated => Error::Undrawn {
            glyph,
            subr,
            place,
            why,
        },
        (error, _) => error,
    }
}

/// A drawing of glyph `gid` of `programs`' font to `path`, as
/// [`Font::outline`] says it: [`Font::outline`]'s of the font's own
/// programs, and [`Outlines::draw`](super::Outlines::draw)'s of those a
/// handle kept the places of, the one driver of both. The glyph's own run,
/// then, where its `endchar` is a `seac`'s, its base's from the origin and
/// its accent's from the `seac`'s offset, each in the same budget; then the
/// one fault of a coordinate that wrapped in any of them.
pub(super) fn outline<P: Path + ?Sized, S: Sink<Fault>>(
    programs: Programs<'_>,
    gid: u16,
    path: &mut P,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Glyph, Error> {
    let reading = programs.reading();
    let drawn = whole(programs, gid, path, budget, faults);
    drawn.map_err(|error| undrawn(error, reading))
}

/// [`outline`]'s drawing, its errors as the runs give them.
fn whole<P: Path + ?Sized, S: Sink<Fault>>(
    programs: Programs<'_>,
    gid: u16,
    path: &mut P,
    budget: &mut Budget,
    faults: &mut S,
) -> Result<Glyph, Error> {
    programs.analysable(gid)?;
    let mut wrapped = false;
    let origin = Point::default();
    let own = Part {
        gid,
        origin,
        subrs: None,
    };
    let drawn = run(programs, own, path, &mut wrapped, budget, faults)?;
    if let Some(seac) = drawn.seac {
        let Components {
            base,
            accent,
            adx,
            ady,
        } = seac.components;
        // PDFium runs each component with the `seac` glyph's Local Subrs.
        let subrs = Some(programs.fd(gid));
        for (component, origin) in [(base, origin), (accent, Point::new(adx, ady))] {
            let part = Part {
                gid: component,
                origin,
                subrs,
            };
            let part = run(programs, part, path, &mut wrapped, budget, faults)?;
            if part.seac.is_some() {
                return Err(seac.refuse(Refusal::SeacNested { component }));
            }
        }
    }
    if wrapped {
        budget.charge_work(1)?;
        let place = Place::new(Structure::CharStringsIndex, programs.start(gid));
        faults.fault(place.with_glyph(gid), Fault::Coordinate);
    }
    Ok(drawn.glyph)
}

impl Font<'_> {
    /// Draws glyph `gid`'s outline to `path` (Technical Note #5177, §4.1),
    /// and gives what [`Font::glyph`] gives of it, a [`Glyph`]: its width,
    /// its stem hints and, where it's a `seac`, its components.
    ///
    /// Its charstring is run as [`Font::glyph`] runs it, on the same
    /// machine, and `path` is told each subpath as the program draws it, by
    /// the rules [`Path`] gives: each point a [`Point`] in the charstring's
    /// own coordinates, an exact 16.16 sum with no matrix applied
    /// ([`Font::matrix`] gives the font's), every moveto, line and curve,
    /// a flex as its two curves, each subpath closed, and each mask where
    /// it stands. The stem hints are read, for the masks' length and
    /// [`Glyph::stems`], and not told: the path is unhinted.
    ///
    /// Where the glyph's `endchar` is a `seac`'s (Appendix C), what its own
    /// program drew stays told, and its two components are drawn after it,
    /// each as a glyph of its own from its first byte, with its own stem
    /// hints and its own width, read and left: the base first, from the
    /// glyph's origin whatever the glyph's own program moved, then the
    /// accent, each of its points moved by the `seac`'s (`adx`, `ady`). The
    /// glyph given is the `seac`'s own. A component that is itself a `seac`
    /// is refused, as Appendix C says they "may not be nested".
    ///
    /// A drawing runs the program and rewrites none of it, so, unlike
    /// [`Font::glyph`], it doesn't refuse a call whose subroutine number
    /// isn't written just before it: it calls the subroutine the stack's
    /// top names, by its integer part. Everything else is read, told and
    /// refused as [`Font::glyph`] does it.
    ///
    /// That is the drawing of a font read by the note
    /// ([`Reading::Strict`]). A font read as PDFium reads one
    /// ([`Reading::Pdfium`], [`Font::reading`]) is drawn as PDFium, as of
    /// chromium/8152, draws a charstring, by the rules that reading gives:
    /// what the note's drawing refuses and PDFium draws past is read past
    /// as PDFium reads it, told once as a fault ([`Fault::ReadPast`]), and
    /// what PDFium fails a glyph at is an error of its own
    /// ([`Error::Undrawn`]), a glyph PDFium draws nothing of.
    ///
    /// It charges what [`Font::glyph`] charges, a unit of work for the
    /// glyph, one for each byte its programs read, one for each call and
    /// one for each fault, but that it runs every call of a subroutine and
    /// summarises none, a unit a byte each time, so its work is that of the
    /// path it tells: a font built to draw subroutines that each call the
    /// next eight times, ten deep, 8^10 calls, spends the work limit and is
    /// refused there, with the path told what was drawn before; a `seac`'s
    /// components each charge the same, a glyph each. It allocates nothing
    /// and holds no working memory. Faults are
    /// given to `faults` as [`Font::glyph`] gives them, a component's
    /// placed with the component; and one more, once a glyph, after its
    /// run and its components': a coordinate's sum that wrapped
    /// ([`Fault::Coordinate`]), for a unit of work.
    ///
    /// # Errors
    ///
    /// What [`Font::glyph`] gives, but [`Refusal::ComputedSubr`] and
    /// [`Refusal::FractionalSubr`]; a component's refusal, which names the
    /// component as its glyph; and [`Refusal::SeacNested`], at the glyph's
    /// `endchar`. A font read as PDFium reads one gives
    /// [`Error::Undrawn`] in place of [`Error::Charstring`], with the same
    /// fields, for what PDFium fails the glyph at, and no error for what
    /// that reading reads past. On an error `path` has been told what was
    /// drawn before it, a subpath perhaps left without its close.
    pub fn outline<P: Path + ?Sized>(
        &self,
        gid: u16,
        path: &mut P,
        budget: &mut Budget,
        mut faults: impl Sink<Fault>,
    ) -> Result<Glyph, Error> {
        outline(self.programs(), gid, path, budget, &mut faults)
    }

    /// The matrix that takes glyph `gid`'s coordinates, as
    /// [`Font::outline`] tells them, to text space, six numbers `a b c d
    /// tx ty` as `f64`s, by which a point (x, y) goes to
    /// (a·x + c·y + tx, b·x + d·y + ty). `None` for a GID past the last.
    ///
    /// A name-keyed font's is its Top DICT's `FontMatrix`
    /// ([`Font::font_matrix`]). A CIDFont's glyph takes its Font DICT's
    /// `FontMatrix` first and then the Top DICT's, so the matrix is their
    /// product, one that isn't written counting as the identity; and where
    /// neither is written, Table 9's default, `0.001 0 0 0.001 0 0`.
    /// Technical Note #5176 gives no rule for the two together: this is the
    /// CIDFont format's own, where a Font DICT's matrix maps its glyphs to
    /// the font's space. [`Font::font_matrix`] and a Font DICT's
    /// `FontMatrix` ([`Font::font_dict`]) give the two apart, each number
    /// exactly as it's written.
    ///
    /// A `FontMatrix` is the one its DICT's reading keeps: the last of two,
    /// and none where it isn't written with six numbers
    /// ([`Fault::Operands`]).
    ///
    /// The matrix is the note's whichever reading the font was read by
    /// ([`Font::reading`]), and a renderer may place a glyph otherwise.
    /// PDFium, as of chromium/8152, applies a name-keyed font's
    /// `FontMatrix` whole, as this matrix does, its scale, its shear and
    /// its offset, and the last of two (the probes
    /// `program-cff-draw-matrix-real`, `-sheared`, `-moved` and `-twice`,
    /// whose recorded boxes the crate's PDFium test holds this matrix to); but
    /// one that maps every point onto a line it draws by the identity
    /// (`-flat`), and one written with seven numbers by its first six
    /// (`-seven`). A CIDFont's glyphs it draws by this product where one of
    /// the two matrices alone is written (`program-cid-keyed-matrix-top`,
    /// `-font`), and where the Top DICT's is `0.001 0 0 0.001 0 0` and the
    /// Font DICT's the identity (`-both-one`); where the Top DICT's is the
    /// identity and the Font DICT's `0.001 0 0 0.001 0 0`, it draws them
    /// larger than the product does (`-one-both`).
    #[must_use]
    pub fn matrix(&self, gid: u16) -> Option<[f64; 6]> {
        let fd = self.fd_index(gid)?;
        let top = written(self.top_dict());
        let own = (self.font_dict(usize::from(fd))).and_then(written);
        Some(match (own, top) {
            (Some(own), Some(top)) => product(own, top),
            (Some(one), None) | (None, Some(one)) => one,
            (None, None) => self.font_matrix().map(Number::to_f64),
        })
    }
}

/// The `FontMatrix` `dict` writes, where it writes one, of six numbers.
fn written(dict: &Dict<'_>) -> Option<[f64; 6]> {
    let matrix = <[Number; 6]>::try_from(dict.get(dict::Operator::FontMatrix)?).ok()?;
    Some(matrix.map(Number::to_f64))
}

/// The matrix that applies `first` and then `second`: their product, as
/// PostScript concatenates two.
fn product(first: [f64; 6], second: [f64; 6]) -> [f64; 6] {
    let [a, b, c, d, tx, ty] = first;
    let [a2, b2, c2, d2, tx2, ty2] = second;
    [
        a * a2 + b * c2,
        a * b2 + b * d2,
        c * a2 + d * c2,
        c * b2 + d * d2,
        tx * a2 + ty * c2 + tx2,
        tx * b2 + ty * d2 + ty2,
    ]
}
