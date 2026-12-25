//! How one retirement attempt ends, and the hard stop.

use super::*;

/// A hard stop of the retirement decision: counted, never overridden.
pub(in super::super) fn retire_hard_stop(
    code: &'static str,
) -> Result<RetireOutcome, BrokerOpError> {
    crate::phase_telemetry::add(
        super::super::retire_deadline::hard_stop_counter(code),
        std::time::Duration::ZERO,
    );
    Ok(RetireOutcome::Kept(code))
}

/// How one retirement attempt ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RetireOutcome {
    /// Its content is in Git: moved into the trash without an archive.
    RetiredClean,
    /// Removed past its deadline, with the transient keeps it overrode
    /// recorded (`checkout_retirement.forced`).
    RetiredForced,
    /// Kept for now; the code names the precondition (counter
    /// `checkout_retirement_kept_<code>`).
    Kept(&'static str),
}

impl RetireOutcome {
    pub(super) fn counter(self) -> &'static str {
        match self {
            Self::RetiredClean => "checkout_retirement_retired_clean",
            Self::RetiredForced => "checkout_retirement_retired_forced",
            Self::Kept(code) => kept_counter(code),
        }
    }

    pub(super) fn retired(self) -> bool {
        !matches!(self, Self::Kept(_))
    }
}
