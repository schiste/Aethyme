//! Evidence of running gates.

use super::*;

/// Evidence that a gate of the repository rooted at `main_root` is running
/// right now, one human-readable line per witness. Empty means none was found.
///
/// Two independent witnesses, because neither covers every run: a pidfile is
/// written only for a gate run on behalf of a session, while owner locks are
/// held by every run for its whole duration. Whatever cannot be read counts as
/// evidence -- this answers "may I delete a cache a gate could be writing
/// into?", and on 2026-09-26 a blanket delete that guessed wrong broke a live
/// gate (#295).
pub(crate) fn running_gate_evidence(main_root: &Path) -> Vec<String> {
    running_gate_evidence_until(main_root, || false, None)
        .expect("unbounded gate evidence scan completes")
}

/// Read the gate witnesses without allowing a health inventory to spend its
/// whole deadline walking an unexpectedly large run directory. An incomplete
/// result is unknown: callers must not use it to authorize cache removal.
pub(crate) fn running_gate_evidence_until(
    main_root: &Path,
    expired: impl FnMut() -> bool,
    entry_budget: Option<usize>,
) -> Option<Vec<String>> {
    running_gate_witnesses_until(main_root, expired, entry_budget).map(|witnesses| {
        witnesses
            .into_iter()
            .map(|witness| witness.evidence)
            .collect()
    })
}

/// Where a running-gate witness says its gate runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum GateWitnessCheckout {
    /// The canonical checkout the gate command runs in, as a current record
    /// written by this or a later binary states it.
    Recorded(PathBuf),
    /// Nothing positively identifies where the gate runs: a record written
    /// by an older binary, an unreadable or malformed one, an owner lock
    /// whose holder line is incomplete or names a process that is no longer
    /// running, or a directory that could not be read at all.
    Unknown,
}

/// One witness of [`running_gate_evidence`], with what it says about the run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RunningGateWitness {
    /// The human-readable evidence line `running_gate_evidence` reports.
    pub(crate) evidence: String,
    /// The session the witness names: the `<session>` of a
    /// `<session>-<gate>.pid` pidfile, or the `s<session>` worker of an owner
    /// lock's holder line. An owner-lock holder line can be stale, so this
    /// only ever adds reasons to keep, never removes one.
    pub(crate) session_id: Option<i64>,
    pub(crate) checkout: GateWitnessCheckout,
}

impl RunningGateWitness {
    pub(super) fn unknown(evidence: String) -> Self {
        Self {
            evidence,
            session_id: None,
            checkout: GateWitnessCheckout::Unknown,
        }
    }
}
