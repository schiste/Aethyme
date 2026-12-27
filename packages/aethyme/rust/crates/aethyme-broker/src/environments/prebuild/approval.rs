//! A prebuild whose commands are not approved.

use super::{PrebuildReport, PrebuildState};
use crate::broker::gate_trust::environment::ApprovalRefusal;

/// Report the refusal. The detail is left out when the last look already said
/// it, so the supervisor prints it once; `env prebuild --run` always gets it.
pub(super) fn unapproved(
    mut report: PrebuildReport,
    state: &mut PrebuildState,
    refusal: &ApprovalRefusal,
    force: bool,
) -> PrebuildReport {
    let reason = format!("{}: {}", refusal.code, refusal.message);
    let new = state.reason.as_deref() != Some(reason.as_str());
    report.result = "not_approved";
    report.detail = (force || new).then(|| reason.clone());
    state.reason = Some(reason);
    report
}
