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

/// How content's `q`s and `Q`s balance: the net count, and the lowest the
/// running count goes from 0 (never above 0). `q … cm` is `{ net: 1,
/// min_prefix: 0 }`, `Q q` is `{ net: 0, min_prefix: -1 }`. ISO 32000-2
/// asks that they balance, a page's streams read as one (8.4.2): `{ net:
/// 0, min_prefix: 0 }`.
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
/// assert_eq!((counted.net, counted.min_prefix), (0, -1));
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
}

impl Balance {
    /// The count after `op`, content's next operation.
    pub fn take(&mut self, op: &Operation) {
        match op.name() {
            b"q" => self.net = self.net.saturating_add(1),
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
    /// each of those and for each state it leaves saved. `(1, 1)` for
    /// content that balances.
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
    /// let (open, close) = counted.isolation();
    /// assert_eq!((open, close), (2, 2));
    /// ```
    #[must_use]
    pub fn isolation(&self) -> (u64, u64) {
        // `net` is never below `min_prefix` in a count, but both are public.
        let lowest = i64::from(self.min_prefix.min(self.net).min(0));
        let open = 1 - lowest;
        let close = open + i64::from(self.net);
        (open.unsigned_abs(), close.unsigned_abs())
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
