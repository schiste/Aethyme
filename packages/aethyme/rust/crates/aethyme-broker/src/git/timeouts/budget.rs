//! What is left of the deadline and the bound.

use super::*;

pub(crate) fn active_git_deadline() -> Option<Instant> {
    GIT_DEADLINE.with(std::cell::Cell::get)
}

pub(in super::super) fn effective_git_deadline(
    args: &str,
    budget: Duration,
    started: Instant,
) -> Result<Instant, GitError> {
    let requested = started.checked_add(budget).ok_or_else(|| GitError::Spawn {
        args: args.to_string(),
        source: std::io::Error::other("git deadline overflow"),
    })?;
    let deadline = active_git_deadline().map_or(requested, |outer| requested.min(outer));
    if Instant::now() >= deadline {
        note_git_timeout();
        return Err(GitError::timed_out_before_start(
            args.to_string(),
            None,
            Duration::ZERO,
        ));
    }
    Ok(deadline)
}

pub(in super::super) fn remaining_git_budget(
    args: &str,
    deadline: Instant,
) -> Result<Duration, GitError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        note_git_timeout();
        return Err(GitError::timed_out_before_start(
            args.to_string(),
            None,
            Duration::ZERO,
        ));
    }
    Ok(remaining)
}
