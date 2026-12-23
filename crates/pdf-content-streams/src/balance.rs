//! A page's `q`/`Q` balance (ISO 32000-2, 8.4.2): how many graphics states
//! its content leaves saved, and how far it restores states it didn't
//! save, counted from its operations; content that can't be read gives
//! the operations' error, never a count.

use pdf_objects::limits::Budget;

use crate::error::Error;
use crate::inline::ResCx;
use crate::limits::{CodedEnds, ReadAs};
use crate::operations::Operation;
use crate::page::Concat;
use crate::phases::phase;

/// How content's `q`s and `Q`s balance: the net count, and the lowest and
/// the highest the running count goes from 0. `q … cm` is `{ net: 1,
/// min_prefix: 0, max_prefix: 1 }`, `Q q` is `{ net: 0, min_prefix: -1,
/// max_prefix: 0 }`. ISO 32000-2 asks that they balance, a page's streams
/// read as one (8.4.2): a `net` and a `min_prefix` of 0.
///
/// It's counted an operation at a time ([`take`](Balance::take)), so a
/// caller stepping through content for more than its balance counts it in
/// the same pass; [`balance`] counts a page's.
///
/// ```
/// use pdf_content_streams::pdf_objects::limits::Budget;
/// use pdf_content_streams::{Balance, CodedEnds, Concat, ResCx, balance};
///
/// let page = Concat::new(&[b"Q q q 1 0 0 1 9 9 cm", b"Q"]);
/// let res = ResCx::none();
/// let mut budget = Budget::default();
/// let counted = balance(&page, &res, CodedEnds::StandIn, &mut budget).unwrap();
/// assert_eq!((counted.net, counted.min_prefix, counted.max_prefix), (0, -1, 1));
///
/// let mut stepped = Balance::default();
/// for op in page.operations(&res, budget) {
///     stepped.take(&op.unwrap());
/// }
/// assert_eq!(stepped, counted);
/// ```
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Balance {
    /// The `q`s less the `Q`s.
    pub net: i32,
    /// The lowest the running count goes, from 0: below it where a `Q`
    /// restores a state the content didn't save.
    pub min_prefix: i32,
    /// The highest the running count goes, from 0.
    pub max_prefix: i32,
}

/// How many `q`s before content, and how many `Q`s after it, leave nothing
/// of its graphics state to what's drawn next ([`Balance::isolation`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub struct Isolation {
    /// The `q`s to write before the content.
    pub saves: usize,
    /// The `Q`s to write after it.
    pub restores: usize,
}

impl Balance {
    /// The count after `op`, content's next operation.
    pub fn take(&mut self, op: &Operation) {
        match op.name() {
            b"q" => {
                self.net = self.net.saturating_add(1);
                self.max_prefix = self.max_prefix.max(self.net);
            }
            b"Q" => {
                self.net = self.net.saturating_sub(1);
                self.min_prefix = self.min_prefix.min(self.net);
            }
            _ => {}
        }
    }

    /// How many `q`s before the content counted, and how many `Q`s after
    /// it, leave nothing of its graphics state to what's drawn next (ISO
    /// 32000-2, 8.4.2): one `q` and as many more as its `Q`s restore states
    /// it didn't save, so none of them reaches past the first; and a `Q` for
    /// each of those and for each state it leaves saved. One of each for
    /// content that balances.
    ///
    /// `states` is the most states what reads the result keeps saved at
    /// once, past which it refuses it (pdf-gfx's `STATES`). At most half of
    /// what the content's own `q`s leave of them are written, though one
    /// always is: so content that was read is read still, and what's
    /// written can be isolated again in turn. Where that's fewer than are
    /// needed, what the content sets after the `Q`s they don't hold isn't
    /// kept from what's drawn next. Every `Q` is given all the same: counted
    /// from fewer `q`s they'd leave states saved where the content saves
    /// some after those `Q`s, and one too many restores nothing.
    ///
    /// ```
    /// use pdf_content_streams::pdf_objects::limits::Budget;
    /// use pdf_content_streams::{Balance, ResCx, operations};
    ///
    /// // A `Q` with nothing saved, a matrix, and a `q` left open.
    /// let content = b"Q 2 0 0 2 0 0 cm q";
    /// let mut counted = Balance::default();
    /// for op in operations(content, &ResCx::none(), Budget::default()) {
    ///     counted.take(&op.unwrap());
    /// }
    /// let isolation = counted.isolation(256);
    /// assert_eq!((isolation.saves, isolation.restores), (2, 2));
    /// ```
    #[must_use]
    pub fn isolation(&self, states: usize) -> Isolation {
        // `net` is never outside the other two in a count, but all are
        // public.
        let lowest = i64::from(self.min_prefix.min(self.net).min(0));
        let highest = self.max_prefix.max(self.net).max(0);
        let saves = 1 - lowest;
        let restores = saves + i64::from(self.net);
        let count = |count: i64| usize::try_from(count).unwrap_or(usize::MAX);
        let room = states.saturating_sub(count(highest.into())) / 2;
        Isolation {
            saves: count(saves).min(room.max(1)),
            restores: count(restores),
        }
    }
}

/// How `content`'s `q`s and `Q`s balance, its operations read with `res`,
/// inline images' coded data's ends found as `ends` says, spending
/// `budget`; the error that stops them, if one does.
///
/// # Errors
///
/// The [`Error`] that stops its operations
/// ([`operations`](fn@crate::operations)).
pub fn balance(
    content: &Concat,
    res: &ResCx,
    ends: CodedEnds,
    budget: &mut Budget,
) -> Result<Balance, Error> {
    balance_as(content, res, ReadAs::new(ends), budget)
}

/// [`balance`], its operations read as `how` says.
pub(crate) fn balance_as(
    content: &Concat,
    res: &ResCx,
    how: ReadAs,
    budget: &mut Budget,
) -> Result<Balance, Error> {
    phase!(
        DEBUG,
        "balance",
        len = content.bytes().len(),
        streams = content.stream_count(),
    );
    content.lend(res, how, budget, |operations| {
        let mut balance = Balance::default();
        for op in operations {
            balance.take(&op?);
        }
        Ok(balance)
    })
}
