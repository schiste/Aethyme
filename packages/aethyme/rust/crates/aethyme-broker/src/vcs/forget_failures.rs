//! The workspace lock and recording a forget that failed.

use super::*;

/// Run `f` holding the JJ workspace lock, waiting at most `wait` for it: the
/// same lock `jj workspace add` holds, so no workspace is materialized while
/// `f` decides and forgets.
pub(crate) fn with_workspace_lock_within<T>(
    repository_root: &Path,
    wait: Duration,
    f: impl FnOnce() -> T,
) -> Result<T, String> {
    let _lock = acquire(
        repository_root,
        "orphan workspace forget",
        Patience::Total(wait),
    )?;
    Ok(f())
}

/// A forget that failed while its checkout was removed anyway: counted and
/// reported, never a reason to keep the checkout. The background orphan
/// lane (`jj_orphan_workspaces`) forgets the workspace on a later pass.
pub(crate) fn record_forget_failure(repository_root: &Path, what: &str, error: &str) {
    crate::phase_telemetry::add("jj_workspace_forget_failed", Duration::ZERO);
    crate::phase_telemetry::add(forget_failure_counter(error), Duration::ZERO);
    record_last_forget_failure(repository_root, what, error);
    crate::jj_orphan_workspaces::request_pass_soon(repository_root);
    eprintln!(
        "warning: aethyme could not forget the JJ workspace of {what}: {error}; the checkout is removed and the background cleanup forgets the workspace later"
    );
}

/// The counter naming a forget failure's kind (never its text).
pub(crate) fn forget_failure_counter(error: &str) -> &'static str {
    if error.contains("JJ workspace lock stayed busy") {
        "jj_workspace_forget_failed_lock_busy"
    } else if error.contains("command limit") {
        "jj_workspace_forget_failed_timed_out"
    } else if error.starts_with("could not run jj") {
        "jj_workspace_forget_failed_not_run"
    } else if error.starts_with("jj ") && error.contains(" failed (") {
        "jj_workspace_forget_failed_jj_error"
    } else {
        "jj_workspace_forget_failed_other"
    }
}

/// Overwrite [`LAST_FORGET_FAILURE_FILE`] with this failure, bounded. Best
/// effort: the counters above already record that it failed.
pub(super) fn record_last_forget_failure(repository_root: &Path, what: &str, error: &str) {
    let mut text = format!("{} {what}: {error}\n", crate::clock::epoch_ms());
    if text.len() > LAST_FORGET_FAILURE_MAX {
        let mut end = LAST_FORGET_FAILURE_MAX;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
    }
    let path = repository_root.join(LAST_FORGET_FAILURE_FILE);
    if let Some(parent) = path.parent()
        && fs::create_dir_all(parent).is_ok()
    {
        crate::warn_unrecorded(
            "record the JJ workspace forget failure",
            fs::write(&path, text),
        );
    }
}
