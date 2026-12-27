//! Reconciling a prior outcome.

use super::*;

/// Which record describes a session's last preparation when both the
/// repository's record and a fallback journal exist.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(in super::super) enum ReconciledRecord {
    Primary,
    Fallback,
}

/// The fallback journal wins when the repository's record is missing or
/// unreadable, when it is from a later run, or when it records the end of
/// the same run the repository's record still calls in progress.
pub(in super::super) fn reconcile_choice(
    primary: Option<&PreparationRecord>,
    fallback: &PreparationRecord,
) -> ReconciledRecord {
    let Some(primary) = primary else {
        return ReconciledRecord::Fallback;
    };
    if primary.session_id != fallback.session_id {
        return ReconciledRecord::Primary;
    }
    let later_run = fallback.started_at > primary.started_at;
    let same_run_ended = fallback.started_at == primary.started_at
        && fallback.digest == primary.digest
        && primary.state == PreparationState::InProgress
        && fallback.state != PreparationState::InProgress;
    if later_run || same_run_ended {
        ReconciledRecord::Fallback
    } else {
        ReconciledRecord::Primary
    }
}

/// What a preparation does about a prior run whose outcome was never
/// recorded (`interrupted`: the record says in progress, its preparer is
/// gone).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(in super::super) enum UncertainVerdict {
    /// Not an interrupted run, or nothing of it can be trusted: run every
    /// step.
    RunAll,
    /// Every step finished, verified its outputs and was recorded before
    /// the run was interrupted: accept the install without running anything.
    AcceptComplete,
    /// The leading steps named here finished and were recorded: run only
    /// the rest.
    Resume(BTreeSet<String>),
}

/// Judge an interrupted run against the checkout as it is now.
///
/// A step counts only when the run recorded it as finished (exit 0, outputs
/// verified) before it was interrupted, its inputs still hash to the same
/// key, and no declared output is missing or was stripped since. A step whose
/// own exit was never observed is run again even when its outputs exist: a
/// package manager stopped mid-import leaves `node_modules` present and
/// incomplete, and accepting that would hand an agent a broken checkout.
/// Only a leading run of finished steps is skipped, so a later step never
/// runs on an earlier one that did not finish.
pub(in super::super) fn uncertain_outcome_verdict(
    state: PreparationState,
    record: Option<&PreparationRecord>,
    source_digest: &str,
    missing_outputs: &[String],
    stripped: bool,
    steps: &[&str],
) -> UncertainVerdict {
    if state != PreparationState::Interrupted {
        return UncertainVerdict::RunAll;
    }
    let Some(record) = record else {
        return UncertainVerdict::RunAll;
    };
    if record.source_digest != source_digest || !missing_outputs.is_empty() || stripped {
        return UncertainVerdict::RunAll;
    }
    let finished: BTreeSet<&str> = record
        .steps
        .iter()
        .filter(|timing| timing.outcome == "ok")
        .map(|timing| timing.name.as_str())
        .collect();
    let completed: BTreeSet<String> = steps
        .iter()
        .take_while(|step| finished.contains(**step))
        .map(|step| (*step).to_owned())
        .collect();
    if completed.is_empty() {
        UncertainVerdict::RunAll
    } else if completed.len() == steps.len() {
        UncertainVerdict::AcceptComplete
    } else {
        UncertainVerdict::Resume(completed)
    }
}
