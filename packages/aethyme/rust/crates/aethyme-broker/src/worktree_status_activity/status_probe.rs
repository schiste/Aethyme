//! Asking Git status what changed and when.

use super::*;

/// The changed paths `git status --porcelain=v1 -z` printed: modified,
/// staged, deleted (whose parent still tells), renamed (the new name) and
/// untracked entries.
pub(crate) fn changed_paths(stdout: &[u8]) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    let mut fields = stdout
        .split(|byte| *byte == 0)
        .filter(|field| !field.is_empty());
    while let Some(field) = fields.next() {
        if field.len() < 4 {
            continue;
        }
        let status = &field[..2];
        // Bytes, not UTF-8: a path need not be valid UTF-8.
        let mut path = &field[3..];
        while let [rest @ .., b'/'] = path {
            path = rest;
        }
        if !path.is_empty() {
            paths.push(PathBuf::from(std::ffi::OsStr::from_bytes(path)));
        }
        // A rename or copy is followed by its source path.
        if status.contains(&b'R') || status.contains(&b'C') {
            fields.next();
        }
    }
    paths
}

/// Read the activity evidence of `worktree` (see the module documentation),
/// within `budget` and `cap` paths.
pub(crate) fn status_activity(worktree: &Path, budget: Duration, cap: usize) -> StatusActivity {
    let _span = crate::phase_telemetry::span("worktree_status_activity");
    let started = Instant::now();
    let mut command = crate::git::git_command();
    command
        .args([
            "--no-optional-locks",
            // A user's fsmonitor setting must not start a daemon for each of
            // hundreds of checkouts; the answer is the same without it.
            "-c",
            "core.fsmonitor=false",
            "status",
            "--porcelain=v1",
            "-z",
            "--untracked-files=all",
        ])
        .current_dir(worktree);
    // A read-only child of the throttled worker runs at ordinary disk
    // priority, like the other read-only Git children: at the throttle the
    // idle strip's status answered in 1.3 s or not at all, against 0.06 to
    // 0.2 s standalone on the same checkouts.
    crate::git::prepare_git_child_io(&mut command);
    // A checkout whose status call already ran out of time in this process
    // gets the same answer at once: the worker's lanes ask about the same
    // checkouts several times a run, and on the busiest repository the
    // repeats cost 52 to 59 s of 2 s timeouts per run.
    if timed_out_before(worktree) {
        crate::phase_telemetry::add(
            "worktree_status_activity_unavailable_remembered",
            Duration::ZERO,
        );
        return StatusActivity {
            timed_out: true,
            ..StatusActivity::default()
        };
    }
    #[cfg(test)]
    if STATUS_UNAVAILABLE_FOR_TEST.with(std::cell::Cell::get) {
        crate::phase_telemetry::add("worktree_status_activity_unavailable", started.elapsed());
        return StatusActivity::default();
    }
    let output = match crate::bounded_output::output_limited(
        &mut command,
        budget,
        STATUS_ACTIVITY_MAX_BYTES,
    ) {
        Ok(crate::bounded_output::LimitedOutput::Completed(output)) if output.status.success() => {
            remember_probe(worktree, false);
            output.stdout
        }
        Ok(crate::bounded_output::LimitedOutput::Deadline) => {
            remember_timeout(worktree);
            remember_probe(worktree, true);
            crate::phase_telemetry::add("worktree_status_activity_unavailable", started.elapsed());
            return StatusActivity {
                timed_out: true,
                ..StatusActivity::default()
            };
        }
        _ => {
            crate::phase_telemetry::add("worktree_status_activity_unavailable", started.elapsed());
            return StatusActivity::default();
        }
    };
    // The broker's own runtime files (its database, logs, run state, the
    // notices it writes) are not the agent's work.
    let paths: Vec<PathBuf> = changed_paths(&output)
        .into_iter()
        .filter(|path| !crate::runtime_paths::is_broker_runtime_path(&path.to_string_lossy()))
        .collect();
    let mut activity = StatusActivity {
        complete: paths.len() <= cap,
        ..StatusActivity::default()
    };
    for relative in paths.iter().take(cap) {
        let path = worktree.join(relative);
        let parent = path.parent().and_then(mtime_ms);
        for ms in [mtime_ms(&path), parent].into_iter().flatten() {
            activity.newest_ms = Some(activity.newest_ms.map_or(ms, |known| known.max(ms)));
        }
        activity.paths_examined += 1;
    }
    if !activity.complete {
        crate::phase_telemetry::add("worktree_status_activity_capped", Duration::ZERO);
    }
    // No `add("worktree_status_activity", ..)` here: the span at the top
    // already counts this call and times it, and an `add` on top of it counted
    // every completed call twice (count and time).
    activity
}
