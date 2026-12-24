//! Reservation states and nonce lookup outcomes.

use super::*;

impl State {
    pub(super) fn held(self) -> bool {
        !matches!(self, Self::Consumed | Self::ReleasedUnused)
    }

    pub(super) fn code(self) -> &'static str {
        match self {
            Self::Reserved => "reserved",
            Self::PartlyConsumed => "partly_consumed",
            Self::CompletionPending => "completion_pending",
            Self::Consumed => "consumed",
            Self::ReleasedUnused => "released_unused",
            Self::ConsumptionUnknown => "consumption_unknown",
        }
    }
}

pub(super) fn nonce_lookup_outcome(matches: usize) -> NonceLookupOutcome {
    match matches {
        0 => NonceLookupOutcome::NotFound,
        1 => NonceLookupOutcome::Found,
        _ => NonceLookupOutcome::Ambiguous,
    }
}
