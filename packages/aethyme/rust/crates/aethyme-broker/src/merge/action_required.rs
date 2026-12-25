//! Writing and clearing the action-required drop.

use super::*;

/// Remove a stale action-required drop once the session's work verifies
/// (#41 follow-on, reported by agent A4: the file survived success with
/// outdated blocking info). Best-effort — the worktree may be gone.
pub(super) fn clear_action_required(worktree: &Path) {
    let _ = std::fs::remove_file(worktree.join(ACTION_REQUIRED_RELPATH));
}

pub(super) fn write_action_required(
    worktree: &Path,
    entry: &MergeQueueEntry,
    conflicts: &[SubmissionConflict],
    blocking: &[i64],
    base: &str,
) {
    let blocking_note = if blocking.is_empty() {
        "No live session currently holds leases on these paths.".to_string()
    } else {
        format!(
            "Blocking session(s): {} — coordinate, or wait for their pull requests to merge.",
            blocking
                .iter()
                .map(i64::to_string)
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let body = format!(
        "# Broker: action required — merge conflict\n\n\
         Your submission (commit `{head}`) conflicts with its verification\n\
         base (`{base}`) and was rejected before any CI ran.\n\n\
         Conflicting files:\n{files}\n\n{blocking_note}\n\n\
         To resolve, in this worktree:\n\n\
         1. `git fetch . {base}` (the base is a local commit; no network)\n\
         2. `git rebase {base}` and resolve the conflicts above\n\
            (headless agents: if the rebase pauses, continue with\n\
            `GIT_EDITOR=true git rebase --continue` — never rely on an\n\
            interactive editor)\n\
         3. resubmit: `aethyme broker submit --session {session}`\n\n\
         This file is regenerated on each conflicted submission; it is\n\
         gitignored broker state (delete freely).\n",
        head = entry.head_commit,
        base = base,
        files = conflicts
            .iter()
            .map(|conflict| {
                let integration = if conflict.integration_side_commits.is_empty() {
                    "unknown".to_string()
                } else {
                    conflict.integration_side_commits.join(", ")
                };
                format!(
                    "- `{path}` — session commit `{origin}` ({ownership}); integration commit(s): {integration}",
                    path = conflict.path,
                    origin = conflict.originating_commit,
                    ownership = conflict.ownership.as_str(),
                )
            })
            .collect::<Vec<_>>()
            .join("\n"),
        blocking_note = blocking_note,
        session = entry.session_id,
    );
    // The queue entry already records the conflict; this file is how the
    // agent learns of it, so a failed write is reported rather than dropped.
    let path = worktree.join(ACTION_REQUIRED_RELPATH);
    let written = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(&path, body));
    crate::warn_unrecorded(&format!("write {}", path.display()), written);
}
