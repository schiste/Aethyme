//! Text for report steps and unverified submissions.

use super::QuickTestStep;
use crate::gates::GateRunOutcome;
use crate::types::GateStatus;

pub(super) fn step(
    name: &'static str,
    status: &'static str,
    detail: impl Into<String>,
) -> QuickTestStep {
    QuickTestStep {
        name,
        status,
        detail: detail.into(),
    }
}

/// Why a submission did not verify, in the terms a caller needs.
///
/// A gate that refuses *before spawning* -- disk headroom under
/// `DEFAULT_GATE_HEADROOM_BYTES`, a resource lease it could not take -- records
/// `error` with a failure class and never runs the command. Reported as a bare
/// "did not verify", that is indistinguishable from a gate that ran and failed
/// the change, so a full disk reads as a broken diff (#270). The evidence is
/// already on the outcome; this states it.
pub(super) fn describe_unverified(conflicts: &[String], gates: &[GateRunOutcome]) -> String {
    let mut parts = Vec::new();
    if !conflicts.is_empty() {
        parts.push(format!("conflicts: {}", conflicts.join(", ")));
    }
    for gate in gates {
        if gate.status != GateStatus::Pass {
            let class = gate
                .failure_class
                .map(|class| format!(" [{}]", class.as_str()))
                .unwrap_or_default();
            let log = gate
                .log_path
                .as_deref()
                .map(|path| format!(" log={path}"))
                .unwrap_or_default();
            parts.push(format!(
                "gate {} {}{}{}",
                gate.gate,
                gate.status.as_str(),
                class,
                log
            ));
        }
    }
    if parts.is_empty() {
        "no conflict or gate evidence was recorded".to_string()
    } else {
        parts.join("; ")
    }
}

pub(super) fn short_commit(commit: &str) -> &str {
    &commit[..12.min(commit.len())]
}
