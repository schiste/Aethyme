//! Step errors and timings.

use super::*;

/// The outcome of a step whose execution returned a broker error instead of
/// a command result.
pub(super) fn preparation_step_error_outcome(error: &BrokerOpError) -> &'static str {
    if matches!(
        error,
        BrokerOpError::Preparation(
            PreparationError::CommandOutcomeUnknown { .. }
                | PreparationError::CleanupUnknown { .. }
        )
    ) {
        "unknown"
    } else {
        "error"
    }
}

/// Every configured step: those in `ran` (a prefix, in order), then the rest
/// as `skipped`.
pub(super) fn preparation_step_timings(
    steps: &[PreparationStep],
    ran: &[PreparationStepTiming],
) -> Vec<PreparationStepTiming> {
    ran.iter()
        .cloned()
        .chain(
            steps
                .iter()
                .enumerate()
                .skip(ran.len())
                .map(|(index, step)| PreparationStepTiming::skipped(index, step)),
        )
        .collect()
}

/// Attach `timings` to the command metric as `preparation_steps`, replacing
/// any earlier list, so whichever path the preparation leaves by reports
/// every step.
pub(super) fn attach_preparation_steps(timings: &[PreparationStepTiming]) {
    crate::phase_telemetry::attach("preparation_steps", serde_json::json!(timings));
}
