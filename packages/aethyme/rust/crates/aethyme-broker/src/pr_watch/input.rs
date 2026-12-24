//! Validating what a new watch asks for.

use super::*;

pub(super) fn validate_watch_input(
    pr_number: i64,
    event_kinds: &[PullRequestActivityKind],
    poll_interval_seconds: u64,
) -> Result<(), PullRequestWatchError> {
    if pr_number <= 0 {
        return Err(PullRequestWatchError::Invalid(
            "PR number must be positive".into(),
        ));
    }
    if event_kinds.is_empty() {
        return Err(PullRequestWatchError::Invalid(
            "at least one event kind is required".into(),
        ));
    }
    if !(15..=3600).contains(&poll_interval_seconds) {
        return Err(PullRequestWatchError::Invalid(
            "poll interval must be between 15 and 3600 seconds".into(),
        ));
    }
    Ok(())
}

pub(super) fn normalize_event_kinds(
    mut kinds: Vec<PullRequestActivityKind>,
) -> Vec<PullRequestActivityKind> {
    kinds.sort();
    kinds.dedup();
    kinds
}
