//! The broker keys under which pushes and default-branch fetches are recorded.

use super::*;

/// `meta` key recording the last oid this broker pushed for one session.
pub(crate) fn pushed_oid_key(session_id: i64) -> String {
    format!("session_push.{session_id}.oid")
}

/// `meta` key recording when the default branch was last fetched into
/// `tracking_ref` by [`Broker::fetch_default_branch`]: the start of the last
/// successful fetch in epoch milliseconds, or [`DEFAULT_BRANCH_FETCH_FAILED`]
/// after a failed one. The broker database is shared by every session and
/// command of the repository, so any of them can reuse the record.
pub(crate) fn default_branch_fetch_key(tracking_ref: &str) -> String {
    format!("default_branch_fetch.{tracking_ref}.started_at_ms")
}
