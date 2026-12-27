//! What a submission's gates say about the change.

use super::*;

/// Decide a submission from its gate outcomes. Graph integrity is advice and
/// never part of this verdict (#280).
///
/// A genuine failure always wins: deferral requires that *every* gate that
/// did not pass be a host fault, so it can never hide a real one.
pub(super) fn gate_verdict(outcomes: &[crate::gates::GateRunOutcome]) -> GateVerdict {
    let mut not_passed = outcomes
        .iter()
        .filter(|o| o.status != crate::types::GateStatus::Pass)
        .peekable();
    if not_passed.peek().is_none() {
        GateVerdict::Passed
    } else if not_passed.all(crate::gates::GateRunOutcome::is_host_fault) {
        GateVerdict::Deferred
    } else {
        GateVerdict::Failed
    }
}

impl SubmissionGateVerification {
    pub(super) fn not_run() -> Self {
        Self {
            status: SubmissionGateVerificationStatus::NotRun,
            configured_gates: 0,
            selected_gates: 0,
            executed_gates: 0,
            cached_gates: 0,
        }
    }
}
