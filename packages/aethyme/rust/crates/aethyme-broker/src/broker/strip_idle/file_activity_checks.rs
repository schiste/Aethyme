//! Whether files of a checkout changed recently.

use super::*;

/// File-system evidence that someone worked in `worktree` since `since`:
/// `HEAD` (a checkout or switch), its reflog (a commit, reset or stash), or a changed file found by the changed-file
/// probe or the modification-time walk; `None` when there is none.
///
/// The Git index and the checkout directory's own modification times are not
/// evidence on their own: a plain `git status` run by an editor or terminal
/// rewrites the index (stat refresh) with no content change, and the
/// directory's time moves when any entry is added or removed (a tool's lock
/// file). Both are counted when they are newer yet nothing changed
/// (`checkout_idle_strip_activity_index_uncorroborated`,
/// `checkout_idle_strip_activity_checkout_directory_uncorroborated`), and a
/// real change still refuses through the probe, which reads a changed file's
/// own time and its parent directory's (so an added or removed tracked file is
/// seen). Tracked top-level directories are no longer read for the same
/// reason.
pub(crate) fn recent_file_activity(
    worktree: &Path,
    since: std::time::SystemTime,
    deadline: Instant,
) -> Option<&'static str> {
    let newer = |path: &Path| {
        std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .is_ok_and(|modified| modified >= since)
    };
    let mut index_newer = false;
    if let Some(admin) = git_admin_dir(worktree) {
        if newer(&admin.join("HEAD")) {
            crate::worktree_status_activity::note_index_head_decides(
                crate::worktree_status_activity::IDLE_STRIP_LOOK,
            );
            return Some("git_head");
        }
        // `git commit`, `reset` and `stash` do not touch `HEAD` but append
        // to its reflog; a plain `git status` (an index refresh) does not.
        // The file's time is only a pre-filter: `git reflog expire`, `gc` or
        // `maintenance` rewrite every reflog without adding an entry, so a
        // recent time counts only when the newest entry is itself recent.
        let reflog = admin.join("logs").join("HEAD");
        if newer(&reflog) && newest_reflog_entry_is_activity(&reflog, since) {
            crate::worktree_status_activity::note_index_head_decides(
                crate::worktree_status_activity::IDLE_STRIP_LOOK,
            );
            return Some("git_reflog");
        }
        index_newer = newer(&admin.join("index"));
    }
    let directory_newer = newer(worktree);
    let evidence = changed_file_activity(worktree, since, deadline);
    if evidence.is_none() {
        if index_newer {
            crate::phase_telemetry::add(
                "checkout_idle_strip_activity_index_uncorroborated",
                Duration::ZERO,
            );
        }
        if directory_newer {
            crate::phase_telemetry::add(
                "checkout_idle_strip_activity_checkout_directory_uncorroborated",
                Duration::ZERO,
            );
        }
    }
    evidence
}

/// The changed-file half of [`recent_file_activity`].
pub(super) fn changed_file_activity(
    worktree: &Path,
    since: std::time::SystemTime,
    deadline: Instant,
) -> Option<&'static str> {
    // The changed files' own times (and their parents'). A probe that could
    // not complete falls back to the walk below; a walk that cannot finish
    // keeps the session: nothing is stripped on evidence that was not read.
    let status_budget = crate::worktree_status_activity::idle_strip_status_budget(
        deadline.saturating_duration_since(Instant::now()),
    );
    let verdict =
        crate::worktree_status_activity::recent_status_activity(worktree, since, status_budget);
    match verdict.activity {
        Some(true) => Some("changed_file"),
        Some(false) => None,
        // `git status` could not finish (a large checkout on a slow
        // volume): a bounded walk of the checkout's modification times
        // decides instead; one that cannot finish keeps the session.
        // Only what the strip catalogue itself accepts as regenerable (its
        // witness) is left out of the walk; within the checkout's deadline.
        None => match crate::worktree_status_activity::recent_mtime_walk(
            worktree,
            since,
            deadline.min(Instant::now() + crate::worktree_status_activity::MTIME_WALK_BUDGET),
            crate::worktree_status_activity::MTIME_WALK_ENTRIES,
            &|path: &Path, name: &str| {
                super::super::strip::StripKind::for_name(name)
                    .is_some_and(|kind| kind.witness(path, &[]).is_ok())
            },
            &crate::worktree_status_activity::DependencyRoots {
                candidate: &|_: &Path, name: &str| {
                    super::super::strip::StripKind::for_name(name).is_some()
                },
                ignored: &|paths: &[PathBuf]| git_ignored_directories(worktree, paths),
            },
        ) {
            Some(true) => Some("changed_file_walk"),
            Some(false) => None,
            None if verdict.timed_out => Some(ACTIVITY_UNKNOWN_STATUS_TIMEOUT),
            None => Some(ACTIVITY_UNKNOWN),
        },
    }
}

/// For each directory of `paths`, whether the checkout's own ignore rules
/// hide it: one `git check-ignore --no-index --stdin -z` for all of them (the
/// rules only, so no index is read or written; NUL-separated, so a name with
/// a space, a newline or non-ASCII bytes is exact). A failed or slow check,
/// or a path outside the checkout, says no, so the walk looks inside.
pub(super) fn git_ignored_directories(worktree: &Path, paths: &[PathBuf]) -> Vec<bool> {
    use std::io::{Seek as _, Write as _};
    use std::os::unix::ffi::OsStrExt as _;
    let _span = crate::phase_telemetry::span("worktree_ignore_check");
    let mut answers = vec![false; paths.len()];
    let relatives: Vec<Option<&Path>> = paths
        .iter()
        .map(|path| path.strip_prefix(worktree).ok())
        .collect();
    let mut input = Vec::new();
    for relative in relatives.iter().flatten() {
        input.extend_from_slice(relative.as_os_str().as_bytes());
        input.push(0);
    }
    if input.is_empty() {
        return answers;
    }
    crate::phase_telemetry::add_keyed("worktree_ignore_check_batch", "idle_strip", Duration::ZERO);
    let Ok(mut file) = tempfile::tempfile() else {
        return answers;
    };
    if file.write_all(&input).and_then(|()| file.rewind()).is_err() {
        return answers;
    }
    let mut command = crate::git::git_command();
    command
        .args([
            "--no-optional-locks",
            "check-ignore",
            "--no-index",
            "--stdin",
            "-z",
        ])
        .current_dir(worktree);
    crate::git::prepare_git_child_io(&mut command);
    let Ok(crate::bounded_output::LimitedOutput::Completed(output)) =
        crate::bounded_output::output_with_input_limited(
            &mut command,
            file,
            Duration::from_secs(5),
            4 * 1024 * 1024,
        )
    else {
        return answers;
    };
    // Exit 0: some path is ignored; 1: none is; anything else is an error.
    if !matches!(output.status.code(), Some(0 | 1)) {
        return answers;
    }
    let ignored: std::collections::BTreeSet<&[u8]> = output
        .stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty())
        .collect();
    for (answer, relative) in answers.iter_mut().zip(&relatives) {
        *answer =
            relative.is_some_and(|relative| ignored.contains(relative.as_os_str().as_bytes()));
    }
    answers
}
