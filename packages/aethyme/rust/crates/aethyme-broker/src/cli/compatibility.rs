//! What a read-only snapshot may do.

use super::*;

/// How the router permits this broker invocation to observe broker state.
/// Degraded repository compatibility uses `ReadOnlySnapshot`; ordinary
/// current-repository operation retains reconciliation behavior.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompatibilityMode {
    Normal,
    /// Carries the router's explanation so a refusal can say why the command
    /// is read-only and what to run next, not merely that it is.
    ReadOnlySnapshot(ReadOnlyCompatibility),
}

/// Why the router chose a read-only snapshot for this repository, and the
/// action that restores normal (writing) broker commands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ReadOnlyCompatibility {
    /// The repository's compatibility state relative to this binary, e.g.
    /// "repository deployment schema 0 requires an embedded upgrade to schema 1".
    pub cause: String,
    /// The command that returns the repository to normal operation.
    pub remediation: Option<String>,
}

/// The one wording for a flag or command refused because it would write
/// broker state while the router only allows a read-only snapshot. It names
/// the cause, the action that lifts the restriction, and the read-only
/// alternative that works now.
pub(super) fn read_only_refusal(
    parsed: &Parsed,
    refused: &str,
    snapshot_alternative: &str,
) -> UsageError {
    let mut message = format!(
        "{refused} writes broker state, so it is unavailable while this repository runs broker \
         diagnostics as a read-only compatibility snapshot"
    );
    if let Some(compatibility) = &parsed.read_only_compatibility {
        message.push_str(&format!(": {}", compatibility.cause));
        if let Some(remediation) = &compatibility.remediation {
            message.push_str(&format!(".\nTo restore it: {remediation}"));
        }
    }
    message.push_str(&format!(
        ".\nFor the recorded snapshot now: {snapshot_alternative}"
    ));
    UsageError::Message(message)
}

/// Set the read-only snapshot flags in their one order: the router's
/// compatibility read-only open first, then routine status. A routine status
/// is an observation, including advisory delivery: it does not migrate or
/// create storage or mark notes delivered merely by polling. It remembers that
/// it is merely routine only when no compatibility open already set the flag,
/// which is what [`gc_service_may_repair`] reads.
pub(super) fn mark_read_only_snapshot(
    args: &[String],
    mode: &CompatibilityMode,
    parsed: &mut Parsed,
) {
    if let CompatibilityMode::ReadOnlySnapshot(compatibility) = mode {
        parsed.read_only_snapshot = true;
        parsed.read_only_compatibility = Some(compatibility.clone());
    }
    if routine_status(args) {
        parsed.routine_status_snapshot = !parsed.read_only_snapshot;
        parsed.read_only_snapshot = true;
    }
}

/// Whether this status may start the scheduled GC service's one background
/// rebind (`gc service status` in a detached child). Every status that may
/// write may, and so does a routine status, whose snapshot is read-only by
/// design rather than by necessity; a compatibility read-only open (the broker
/// database is newer than this binary) may not.
pub(super) fn gc_service_may_repair(parsed: &Parsed) -> bool {
    !parsed.read_only_snapshot || parsed.routine_status_snapshot
}
