//! What a close lane observes about a checkout and its processes.

use super::*;

impl SessionCloseLane {
    /// The lane's part of an activity look's telemetry key.
    pub(super) const fn look_name(self) -> &'static str {
        match self {
            Self::Abandonment => "abandonment",
            Self::Landed => "landed",
            Self::MergedPullRequest => "merged_pull_request",
            Self::NoWork => "no_work",
        }
    }
}

/// The phase counter one `worktree_unclean` landed decline adds, per kind.
pub(super) fn worktree_unclean_counter(code: &str) -> &'static str {
    match code {
        "uncommitted_changes" => "landed_worktree_unclean_uncommitted_changes",
        "unmarked_tracked_deletions" => "landed_worktree_unclean_unmarked_tracked_deletions",
        "strict_tracked_deletions" => "landed_worktree_unclean_strict_tracked_deletions",
        "ignored_content" => "landed_worktree_unclean_ignored_content",
        "ignored_content_unverified" => "landed_worktree_unclean_ignored_content_unverified",
        "operation_in_progress" => "landed_worktree_unclean_operation_in_progress",
        "stash" => "landed_worktree_unclean_stash",
        _ => "landed_worktree_unclean_other",
    }
}

/// Why the open-file observation keeps the session, or `None` when it shows
/// no process using `worktree` (besides `exempt_holder`). A landed-lane
/// session that cannot get a fresh observation this pass because of the
/// per-pass throttle is `budget_exhausted` and retried next pass.
pub(super) fn process_use_verdict(
    process_table: &mut crate::session_holder::RecordedHolderProcessTable,
    root: &std::path::Path,
    worktree: &std::path::Path,
    deadline: Option<std::time::Instant>,
    exempt_holder: Option<i64>,
    require_landed: bool,
) -> Option<AbandonedSessionCloseOutcome> {
    let _span = crate::phase_telemetry::span("session_close_process_use");
    let Some(open_files) = process_table.process_use_snapshot_for_retirement(root, deadline) else {
        let throttled = process_table.process_use_throttled();
        process_table.note_keep_reason(if throttled {
            AbandonmentKeepReason::OpenFilesThrottled
        } else {
            AbandonmentKeepReason::OpenFilesUnavailable
        });
        return Some(if require_landed && throttled {
            AbandonedSessionCloseOutcome::LandedDeclined(LandedSessionDecline::BudgetExhausted)
        } else {
            AbandonedSessionCloseOutcome::OperationEvidenceUnavailable
        });
    };
    // The broker's own state files under the primary checkout's `.aethyme/`
    // (its database, locks, logs and runtime records, open in every broker
    // process) are not anyone using the checkout: without this, a session
    // adopted on the primary checkout could never close. Nothing else there
    // is excluded (review checkouts live under `.aethyme/reviews/`), never a
    // working directory, and nothing at all when the session's own checkout
    // is under the state directory.
    let state_dir = root.join(".aethyme");
    let checkout_in_state_dir = worktree.starts_with(&state_dir)
        || std::fs::canonicalize(worktree).is_ok_and(|real| real.starts_with(&state_dir));
    let without_broker_state;
    let open_files = match open_files {
        crate::reclaim::OpenFileSnapshot::Complete(uses)
            if !checkout_in_state_dir
                && uses
                    .iter()
                    .any(|open| is_broker_state_file(open, &state_dir)) =>
        {
            without_broker_state = crate::reclaim::OpenFileSnapshot::Complete(
                uses.iter()
                    .filter(|open| !is_broker_state_file(open, &state_dir))
                    .cloned()
                    .collect(),
            );
            &without_broker_state
        }
        other => other,
    };
    let verdict = match open_files {
        crate::reclaim::OpenFileSnapshot::Complete(_) => {
            crate::reclaim::open_file_snapshot_blocker_for_session_worktree(
                open_files,
                worktree,
                exempt_holder,
            )
            .map(|_| {
                (
                    AbandonmentKeepReason::OpenFilesInCheckout,
                    AbandonedSessionCloseOutcome::OperationActive,
                )
            })
        }
        crate::reclaim::OpenFileSnapshot::Incomplete { .. } => Some((
            AbandonmentKeepReason::OpenFilesUnavailable,
            AbandonedSessionCloseOutcome::OperationEvidenceUnavailable,
        )),
    };
    verdict.map(|(reason, outcome)| keep_with(process_table, reason, outcome))
}

/// Whether `open` is one of the broker's own state files under `state_dir`
/// (the primary checkout's `.aethyme/`): the database and its siblings
/// (`broker.db`, `-wal`, `-shm`, `-journal`, its bootstrap lock), a lock file
/// directly in it, or anything under `run/`, `logs/` or `locks/`. A working
/// directory never is.
pub(crate) fn is_broker_state_file(
    open: &crate::reclaim::OpenFileUse,
    state_dir: &std::path::Path,
) -> bool {
    if open.descriptor == "cwd" {
        return false;
    }
    let Ok(relative) = open.path.strip_prefix(state_dir) else {
        return false;
    };
    let mut components = relative.components();
    let Some(first) = components.next() else {
        return false;
    };
    let first = first.as_os_str().to_string_lossy();
    if components.next().is_some() {
        return matches!(first.as_ref(), "run" | "logs" | "locks");
    }
    first.starts_with("broker.db") || first.ends_with(".lock")
}
