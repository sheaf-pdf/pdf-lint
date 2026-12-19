//! What the machine tells of a glyph's drawing as it runs: each operator
//! that clears the stack, with its arguments, and each mask, with its
//! bytes. The analysis hears none of it ([`NoOutline`]); an outline drawn
//! from a glyph's program is a listener of its own on the same machine, so
//! there is one interpreter of a charstring, whatever is asked of it. A
//! listener that draws ([`Outline::GEOMETRY`]) hears every run of every
//! subroutine, so the machine summarises none of them for it.

#[cfg(any(test, cff_font_fuzzing))]
use alloc::vec::Vec;

use super::{Fixed, Operator};

/// A listener to a glyph's run: each hook is called as the machine runs
/// the operator it names, in the program's order, through every call.
/// Each does nothing unless its implementor says otherwise.
pub(crate) trait Outline {
    /// Whether it draws: hears each operator's arguments, every run of
    /// every subroutine, as an outline needs them. The machine summarises a
    /// pure subroutine's run (`summary`) only for a listener that doesn't,
    /// as a summary keeps what a run leaves on the stack and not what it
    /// drew, so a listener that draws has every call run, a unit of work a
    /// byte. Each implementor says which it is.
    const GEOMETRY: bool;

    /// A stack-clearing operator (§4: `|-`) run: a hint operator, a mask
    /// (before [`Outline::mask`]), a path operator or `endchar` (an
    /// `endchar` a glyph's program ends without, too: §3.1), with its
    /// arguments in order, the width taken off where it's the operator that
    /// gives it (§4.1, Note 4). The arguments are as the stack held them,
    /// whether or not they are a count its pattern takes.
    fn operator(&mut self, operator: Operator, arguments: &[Fixed]) {
        let _ = (operator, arguments);
    }

    /// A mask operator, `hintmask` or `cntrmask`, run (§4.3), with its
    /// bytes: none where no stem is declared.
    fn mask(&mut self, operator: Operator, bytes: &[u8]) {
        let _ = (operator, bytes);
    }
}

/// Lends a listener to a run, which gives it back with all it heard.
impl<T: Outline + ?Sized> Outline for &mut T {
    const GEOMETRY: bool = T::GEOMETRY;

    fn operator(&mut self, operator: Operator, arguments: &[Fixed]) {
        (**self).operator(operator, arguments);
    }

    fn mask(&mut self, operator: Operator, bytes: &[u8]) {
        (**self).mask(operator, bytes);
    }
}

/// Hears nothing: the analysis's, whose pure subroutine runs are
/// summarised.
#[derive(Clone, Copy, Debug, Default)]
pub(crate) struct NoOutline;

impl Outline for NoOutline {
    const GEOMETRY: bool = false;
}

/// What a [`Recording`] heard, one hook's call.
#[cfg(any(test, cff_font_fuzzing))]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Heard {
    /// A stack-clearing operator, with its arguments.
    Operator(Operator, Vec<Fixed>),
    /// A mask operator, with its bytes.
    Mask(Operator, Vec<u8>),
}

/// Keeps every call of each hook, in order: the tests' listener, held to
/// what each operator is given and to another reader's masks; and, as it
/// draws, the run with no summary that the summaries are held to.
#[cfg(any(test, cff_font_fuzzing))]
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Recording {
    /// The calls, in the order the machine made them.
    pub(crate) heard: Vec<Heard>,
}

#[cfg(any(test, cff_font_fuzzing))]
impl Outline for Recording {
    const GEOMETRY: bool = true;

    fn operator(&mut self, operator: Operator, arguments: &[Fixed]) {
        self.heard
            .push(Heard::Operator(operator, arguments.to_vec()));
    }

    fn mask(&mut self, operator: Operator, bytes: &[u8]) {
        self.heard.push(Heard::Mask(operator, bytes.to_vec()));
    }
}
