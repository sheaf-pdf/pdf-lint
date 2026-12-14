//! cff-font's limits and budget in this crate's terms, for each call made of it: a CFF
//! program's keys read as it's opened and a glyph of it drawn (`programs`), and one
//! checked and cut for embedding (`embed`).
//!
//! cff-font is given what's left of the call's [`Budget`] as its own limits: the work
//! left as its work, and the memory left as its working memory, each apart. The work it
//! does is charged back on every path, a refusal's too; its working memory is given back
//! by the time it returns. Its running out is said as the budget's ([`exhausted`]), so
//! that none of its types is this crate's API. A glyph's drawing is given its fuel
//! as cff-font's work, and what it cost is the work cff-font did (`draw_limits`,
//! `draw_cost`), which the glyph's callers charge.

use cff_font::{Exhausted, Limits};
use pdf_objects::limits::{Budget, BudgetExhausted};

/// cff-font's limits for a call within what's left of `budget`: its work, and its
/// memory as cff-font's working memory; its output's cap its own, which a caller that
/// writes sets ([`Limits::with_output`]).
pub(crate) fn limits(budget: &Budget) -> Limits {
    Limits::DEFAULT
        .with_work(budget.work_remaining())
        .with_working(budget.memory_remaining())
}

/// Charges `budget` the work cff-font did within `cff`, which was given what was left
/// of it ([`limits`]), so all of it is charged.
pub(crate) fn charge_back(budget: &mut Budget, cff: &cff_font::Budget) {
    debug_assert_eq!(cff.working_used(), 0, "cff-font holds nothing after a call");
    let used = cff.work_used().min(budget.work_remaining());
    let _ = budget.charge_work(used);
}

/// cff-font's budget's running out within what was left of `outer` ([`limits`]), as
/// `outer`'s: its work's as the work's, what it used beside what `outer` had used, and
/// its working memory's as the memory's. None for its output's cap, which a call that
/// writes says in its own terms, and for a kind of running out cff-font may come to
/// have.
pub(crate) fn exhausted(exhausted: Exhausted, outer: &Budget) -> Option<BudgetExhausted> {
    match exhausted {
        Exhausted::Work {
            used, requested, ..
        } => Some(BudgetExhausted::Work {
            used: outer.work_used().saturating_add(used),
            requested,
            limit: outer.work_limit(),
        }),
        Exhausted::Working {
            used, requested, ..
        } => Some(BudgetExhausted::Memory {
            used: outer.memory_used().saturating_add(used),
            requested,
            limit: outer.memory_limit(),
        }),
        _ => None,
    }
}

/// `outer`'s memory run out by `requested` bytes more.
pub(crate) fn memory(outer: &Budget, requested: usize) -> BudgetExhausted {
    BudgetExhausted::Memory {
        used: outer.memory_used(),
        requested,
        limit: outer.memory_limit(),
    }
}

/// cff-font's limits for one glyph's drawing within `fuel`: its work the fuel, a unit
/// a byte of charstring run, a call, the glyph and a fault, and no working memory, as a
/// drawing holds none.
#[cfg(feature = "programs")]
pub(crate) fn draw_limits(fuel: usize) -> Limits {
    let work = u64::try_from(fuel).unwrap_or(u64::MAX);
    Limits::DEFAULT.with_work(work).with_working(0)
}

/// What a glyph's drawing within `cff` cost, of the fuel it was given
/// ([`draw_limits`]): the work cff-font did.
#[cfg(feature = "programs")]
pub(crate) fn draw_cost(cff: &cff_font::Budget) -> usize {
    usize::try_from(cff.work_used()).unwrap_or(usize::MAX)
}
