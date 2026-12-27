//! Whether anything in a worktree was modified recently.

use super::*;

/// Whether the changed files show activity at or after `since`, within
/// `budget`: see [`StatusVerdict`]. When it cannot tell (timeout, failure, or
/// the cap reached without evidence) the caller keeps its previous behaviour.
pub(crate) fn recent_status_activity(
    worktree: &Path,
    since: SystemTime,
    budget: Duration,
) -> StatusVerdict {
    let since_ms = since
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|since| i64::try_from(since.as_millis()).ok())
        .unwrap_or(0);
    let started = Instant::now();
    crate::phase_telemetry::add_keyed("worktree_activity_look_budget", IDLE_STRIP_LOOK, budget);
    let activity = status_activity(worktree, budget, STATUS_ACTIVITY_PATH_CAP);
    note_look(IDLE_STRIP_LOOK, started.elapsed(), activity.timed_out);
    // Asked only once nothing cheaper showed activity.
    if activity.newest_ms.is_some_and(|newest| newest >= since_ms) {
        count_look("worktree_activity_probe_newest", IDLE_STRIP_LOOK);
        note_probe_changed_verdict(IDLE_STRIP_LOOK, activity.complete);
    }
    let verdict = if activity.newest_ms.is_some_and(|newest| newest >= since_ms) {
        Some(true)
    } else if activity.complete {
        Some(false)
    } else {
        crate::phase_telemetry::add("worktree_status_activity_fallback", Duration::ZERO);
        None
    };
    StatusVerdict {
        activity: verdict,
        timed_out: activity.timed_out,
    }
}

/// When `git status` cannot finish in time: walk the checkout (every file
/// and directory, ignored ones included, links not followed) for any
/// modification time at or after `since`, until `deadline` or `cap`
/// entries. Left out: `.git`, the broker's own runtime paths (the same
/// catalogue the status probe excludes), and a directory `regenerable`
/// accepts (the caller passes the strip catalogue's own witness check, so
/// a tracked source directory merely named like a regenerable one is
/// walked) and a directory `dependency_roots` accepts (a catalogued name the
/// checkout's ignore rules hide, with no witness; its own time is still
/// read). `Some(true)`: one found (activity); `Some(false)`: the walk
/// finished and found none, which proves nothing else changed; `None`: it
/// stopped at its deadline or cap (the caller keeps the session).
pub(crate) fn recent_mtime_walk(
    worktree: &Path,
    since: SystemTime,
    deadline: Instant,
    cap: usize,
    regenerable: &dyn Fn(&Path, &str) -> bool,
    dependency_roots: &DependencyRoots<'_>,
) -> Option<bool> {
    let _span = crate::phase_telemetry::span("worktree_mtime_walk");
    let mut read = 0_usize;
    let mut stack = vec![worktree.to_path_buf()];
    // Candidate dependency directories found, not yet entered: asked about
    // together once the stack runs dry (their own time is read already).
    let mut deferred: Vec<PathBuf> = Vec::new();
    let newer =
        |metadata: &std::fs::Metadata| metadata.modified().is_ok_and(|modified| modified >= since);
    let runtime = |path: &Path, directory: bool| {
        path.strip_prefix(worktree).is_ok_and(|relative| {
            let relative = relative.to_string_lossy();
            crate::runtime_paths::is_broker_runtime_path(&relative)
                || (directory
                    && crate::runtime_paths::is_broker_runtime_path(&format!("{relative}/")))
        })
    };
    if std::fs::symlink_metadata(worktree).is_ok_and(|metadata| newer(&metadata)) {
        crate::phase_telemetry::add("worktree_mtime_walk_found_recent", Duration::ZERO);
        return Some(true);
    }
    loop {
        let Some(directory) = stack.pop() else {
            if deferred.is_empty() {
                break;
            }
            let candidates = std::mem::take(&mut deferred);
            let answers = (dependency_roots.ignored)(&candidates);
            for (path, ignored) in candidates.into_iter().zip(answers) {
                if ignored {
                    crate::phase_telemetry::add(
                        "worktree_mtime_walk_skipped_dependency_root",
                        Duration::ZERO,
                    );
                } else {
                    stack.push(path);
                }
            }
            continue;
        };
        let Ok(entries) = std::fs::read_dir(&directory) else {
            crate::phase_telemetry::add("worktree_mtime_walk_incomplete", Duration::ZERO);
            return None;
        };
        for entry in entries {
            read += 1;
            if read > cap || Instant::now() >= deadline {
                crate::phase_telemetry::add("worktree_mtime_walk_incomplete", Duration::ZERO);
                return None;
            }
            let Ok(entry) = entry else {
                crate::phase_telemetry::add("worktree_mtime_walk_incomplete", Duration::ZERO);
                return None;
            };
            let path = entry.path();
            let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            let name = entry.file_name();
            if name == std::ffi::OsStr::new(".git") || runtime(&path, metadata.is_dir()) {
                continue;
            }
            if metadata.is_dir() && name.to_str().is_some_and(|name| regenerable(&path, name)) {
                crate::phase_telemetry::add(
                    "worktree_mtime_walk_skipped_regenerable",
                    Duration::ZERO,
                );
                continue;
            }
            if newer(&metadata) {
                crate::phase_telemetry::add("worktree_mtime_walk_found_recent", Duration::ZERO);
                return Some(true);
            }
            // A dependency directory the checkout's ignore rules hide but
            // that has no strip witness (a workspace package's
            // `node_modules` without its manager's marker): its own time
            // was read above (a fresh install moves it), its contents are
            // not the agent's work, and walking them is what ran the walk
            // out of time (100 000 entries and more per checkout). Whether
            // the rules hide it is asked in one batch (see `deferred`).
            if metadata.is_dir()
                && name
                    .to_str()
                    .is_some_and(|name| (dependency_roots.candidate)(&path, name))
            {
                deferred.push(path);
                continue;
            }
            if metadata.is_dir() {
                stack.push(path);
            }
        }
    }
    crate::phase_telemetry::add("worktree_mtime_walk_complete", Duration::ZERO);
    Some(false)
}
