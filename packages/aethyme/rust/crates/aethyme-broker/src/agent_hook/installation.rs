//! Notices about the local installation.

use super::*;

/// Append anything wrong with the local installation to a `SessionStart`
/// outcome.
///
/// This is the one event where they belong: session start is rare, it is already
/// producing a paragraph, and the process/installation diagnostics concern the
/// build the agent is about to use. On every other event it would be noise
/// repeated per turn.
///
/// Reporting only, and no network: see [`crate::install_health`]. A `Deny`
/// outcome is returned untouched, because a refusal must not be diluted by
/// housekeeping the agent cannot act on right now.
pub(super) fn with_installation_notice(outcome: HookOutcome, warnings: &[String]) -> HookOutcome {
    if warnings.is_empty() {
        return outcome;
    }
    match outcome {
        HookOutcome::Deny(reason) => HookOutcome::Deny(reason),
        HookOutcome::Silent => HookOutcome::Context(warnings.join("\n\n")),
        HookOutcome::Context(text) => {
            HookOutcome::Context(format!("{text}\n\n{}", warnings.join("\n\n")))
        }
    }
}

/// The notice on its own, for the path where there is no broker outcome to
/// append it to. Empty stays `None` so an unreachable broker remains
/// indistinguishable from silence, as before.
pub(super) fn installation_context(warnings: &[String]) -> Option<HookOutcome> {
    (!warnings.is_empty()).then(|| HookOutcome::Context(warnings.join("\n\n")))
}
