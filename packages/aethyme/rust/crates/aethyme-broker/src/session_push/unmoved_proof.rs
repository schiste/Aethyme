//! Proving from the remote that the default branch has not moved.

use super::*;

/// Whether a fetch from `remote` reaches the endpoint a push to it reads.
///
/// The push's remote read queries the push URL; the default-branch fetch
/// queries the fetch URL. Only when they are the same string (after Git's own
/// rewrites, before any redaction) does what the push read stand for what the
/// fetch would bring. A `pushurl` that differs, several push URLs, or a URL
/// Git cannot report all mean "not the same".
pub(crate) fn fetch_and_push_share_endpoint(repo: &GitRepo, remote: &str) -> bool {
    let Ok(fetch_url) = repo.remote_url(remote) else {
        return false;
    };
    matches!(
        repo.remote_push_urls(remote).as_deref(),
        Ok([push_url]) if *push_url == fetch_url
    )
}

/// What the push's own remote read says about the default branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum DefaultBranchProof {
    /// The remote default branch was where the tracking ref already is, as
    /// read from the remote at this epoch-millisecond time.
    Unmoved { read_started_at_ms: i64 },
    /// The remote default branch was elsewhere (or absent): only a fetch can
    /// bring the comparison up to date.
    Moved,
    /// Nothing was proven either way; today's rules apply.
    Unavailable,
}

/// Compare what the push read on the remote with the local tracking ref.
pub(super) fn default_branch_proof(
    observation: Option<&crate::operations::RemoteDefaultObservation>,
    remote_ref: &str,
    tracking_oid: Option<&str>,
) -> DefaultBranchProof {
    let Some(observation) = observation.filter(|seen| seen.remote_ref == remote_ref) else {
        return DefaultBranchProof::Unavailable;
    };
    match (observation.oid.as_deref(), tracking_oid) {
        (Some(remote), Some(local)) if remote.eq_ignore_ascii_case(local) => {
            DefaultBranchProof::Unmoved {
                read_started_at_ms: observation.read_started_at_ms,
            }
        }
        _ => DefaultBranchProof::Moved,
    }
}

/// The fetch record to keep after a proof that the tracking ref matched the
/// remote at `proven_at_ms`, or `None` to leave `recorded` as it is.
///
/// A fetch started at some time leaves the tracking ref at least as new as the
/// remote was then; the proof says the same of the read's start, so it counts
/// as a fetch started at that moment. A newer successful record is kept.
pub(super) fn record_after_unmoved_proof(
    recorded: Option<&str>,
    proven_at_ms: i64,
) -> Option<String> {
    match recorded.and_then(|value| value.trim().parse::<i64>().ok()) {
        Some(started_at_ms) if started_at_ms >= proven_at_ms => None,
        _ => Some(proven_at_ms.to_string()),
    }
}
