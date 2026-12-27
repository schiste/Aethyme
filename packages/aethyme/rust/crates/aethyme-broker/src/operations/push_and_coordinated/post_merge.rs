//! Upstreams and deferred post-merge cleanup.

use super::*;

pub(super) fn tracking_upstream_parts(upstream: &str) -> Option<(&str, &str)> {
    upstream
        .strip_prefix("refs/remotes/")
        .unwrap_or(upstream)
        .split_once('/')
        .filter(|(remote, branch)| !remote.is_empty() && !branch.is_empty())
}

pub(super) fn deferred_post_merge_cleanup(
    upstream_ref: Option<String>,
    fetch_operation_id: Option<i64>,
    explanation: &str,
    next_action: Option<String>,
) -> PostMergeCleanupReport {
    PostMergeCleanupReport {
        state: PostMergeCleanupState::Deferred,
        upstream_ref,
        fetch_operation_id,
        cleanup: None,
        explanation: explanation.into(),
        next_action,
    }
}
