//! Why a call fails.

use crate::limits::Exhausted;

/// Why a call failed: what stopped it before it could give what it was asked
/// for. Damage a reader reads past isn't an error but a fault, given to the
/// call's [`Sink`](crate::Sink).
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The call's budget ran out: never the data's fault as such, so that with
    /// more ([`Limits`](crate::Limits)) the same call may go through.
    #[error(transparent)]
    Exhausted(#[from] Exhausted),
}

#[cfg(test)]
mod tests {
    use core::error::Error as _;
    use std::string::ToString;

    use super::*;

    #[test]
    fn a_refused_charge_is_an_error_that_says_it() {
        let refused = Exhausted::Work {
            used: 2,
            requested: 3,
            limit: 4,
        };
        let error = Error::from(refused);
        assert_eq!(error, Error::Exhausted(refused));
        assert_eq!(error.to_string(), refused.to_string());
        assert!(error.source().is_none(), "the refusal is the error itself");

        let working = Exhausted::Working {
            used: 5,
            requested: 6,
            limit: 7,
        };
        let from: Error = working.into();
        assert_eq!(from, Error::Exhausted(working));
    }

    #[test]
    fn a_charge_refused_inside_a_call_comes_out_by_the_question_mark() {
        fn spend(budget: &mut crate::Budget, units: u64) -> Result<(), Error> {
            budget.charge_work(units)?;
            Ok(())
        }
        let mut budget = crate::Budget::new(crate::Limits::DEFAULT.with_work(1));
        assert_eq!(spend(&mut budget, 1), Ok(()));
        assert_eq!(
            spend(&mut budget, 1),
            Err(Error::Exhausted(Exhausted::Work {
                used: 1,
                requested: 1,
                limit: 1
            }))
        );
    }
}
