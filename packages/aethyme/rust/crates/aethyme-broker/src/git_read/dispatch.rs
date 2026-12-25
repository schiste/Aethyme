//! Answering a read in-process, or with the fallback.

use super::*;

/// Answer `kind` in-process when possible, else through `program`. Every
/// fallback is counted under its reason and then answered by Git.
pub(crate) fn answer<T>(
    root: &Path,
    kind: ReadKind,
    in_process: impl FnOnce(&InProcess) -> Result<T, Fallback>,
    program: impl FnOnce() -> Result<T, GitError>,
) -> Result<T, GitError> {
    match attempt(root, kind, in_process) {
        Ok(value) => Ok(value),
        Err(_) => program(),
    }
}

fn attempt<T>(
    root: &Path,
    kind: ReadKind,
    query: impl FnOnce(&InProcess) -> Result<T, Fallback>,
) -> Result<T, Fallback> {
    let started = Instant::now();
    let outcome = {
        let _span = crate::phase_telemetry::span("git_read_inprocess");
        preconditions().and_then(|()| in_process(root, kind, query))
    };
    let key = match &outcome {
        Ok(_) => format!("{}.answered", kind.as_str()),
        Err(reason) => format!("{}.fallback.{}", kind.as_str(), reason.as_str()),
    };
    crate::phase_telemetry::add_keyed("git_read", &key, started.elapsed());
    outcome
}

/// Open the repository and run `query` against it, a panic included in the
/// fallbacks.
pub(super) fn in_process<T>(
    root: &Path,
    kind: ReadKind,
    query: impl FnOnce(&InProcess) -> Result<T, Fallback>,
) -> Result<T, Fallback> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        InProcess::open(root, kind)?.guarded(query)
    }))
    .unwrap_or(Err(Fallback::Panic))
}

/// Process-wide reasons to leave every query to Git.
pub(crate) fn preconditions() -> Result<(), Fallback> {
    if disabled_by_environment(std::env::var(IN_PROCESS_ENV).ok().as_deref()) {
        return Err(Fallback::Disabled);
    }
    if crate::git::in_process_git_environment_refused() {
        return Err(Fallback::Environment);
    }
    if crate::git::active_git_deadline().is_some_and(|deadline| deadline <= Instant::now()) {
        return Err(Fallback::Deadline);
    }
    Ok(())
}
