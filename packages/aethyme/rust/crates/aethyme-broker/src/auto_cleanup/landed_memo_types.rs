//! The types and limits of the likely-landed lane.

use super::*;

/// Meta key of remembered landed-lane declines that cannot change while the
/// session head, the fetched default-branch tip and the session's pull
/// request and representation evidence stay the same.
pub(super) const LANDED_DECLINE_MEMO_KEY: &str = "auto_cleanup.landed_decline_memo";

pub(super) const LANDED_DECLINE_MEMO_MAX_ENTRIES: usize = 4096;

/// The checkout worker's rest from its session lane ([`SessionLaneRest`]).
pub(super) const SESSION_LANE_REST_KEY: &str = "auto_cleanup.session_lane_rest";

/// How long that lane rests after a whole round over the open sessions: the
/// worker's own retry, so each worker run asks every session once.
pub(super) const SESSION_LANE_REST_MS: i64 = 10 * 60_000;

/// What the round before the rest put off. A resting pass reports it again,
/// so the cleanup request stays pending and is retried, and `broker status`
/// keeps the reasons.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct SessionLaneRest {
    pub(super) until_ms: i64,
    pub(super) deferred: usize,
    pub(super) reasons: Vec<SessionRetirementDeferredReason>,
}

/// Where the likely-landed queue resumes, so one session whose proof keeps
/// running out of budget cannot hold the front of the queue.
pub(super) const LIKELY_LANDED_CURSOR_KEY: &str = "auto_cleanup.likely_landed_after";

/// Likely-landed sessions one pass may take, before the oldest-first cursor.
pub(super) const LIKELY_LANDED_PASS_LIMIT: usize = 64;

/// Landed-lane declines (`no_session_commits`, `no_landing_evidence`) keyed
/// by everything their proof read. A remembered decline only skips the
/// landed lane; it never closes anything, and the abandonment window still
/// applies.
/// What a landed-lane decline depended on. `full` carries the default-branch
/// tip. `tipless` is set only for a session with no representation record:
/// its `no_session_commits` decline (head equal to the diff base, no merged
/// pull request) reads nothing the tip can change, and carries `*` where the
/// tip would be. With a representation record the decision does read the tip
/// (its representing commit may land on a later tip), so there is no tipless
/// key.
#[derive(Debug)]
pub(super) struct DeclineMemoKey {
    pub(super) full: String,
    pub(super) tipless: Option<String>,
}

#[derive(Debug, Default)]
pub(super) struct LandedDeclineMemo {
    pub(super) entries: std::collections::BTreeMap<i64, (String, String)>,
    /// Local branch tips from one `for-each-ref` listing, so a memo key
    /// reads a checkout's HEAD from its files instead of two Git processes.
    pub(super) branch_tips: Option<std::collections::BTreeMap<String, String>>,
    /// Each registered worktree's checked-out branch or detached commit
    /// from one `git worktree list` (a child at ordinary disk priority), so
    /// a memo key reads no file in the checkout: in the throttled worker
    /// (`IOPOL_THROTTLE`) every cold file read waited ~110 ms on the worktree
    /// volume, 30 to 130 times a pass.
    pub(super) worktree_heads: Option<std::collections::HashMap<PathBuf, ListedHead>>,
}

/// What `git worktree list` says a worktree has checked out.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ListedHead {
    /// A branch ref (`refs/heads/...`), resolved against the pass's tips as
    /// a checkout's `HEAD` file would be.
    Branch(String),
    /// A detached `HEAD` commit.
    Detached(String),
}

impl ListedHead {
    pub(crate) fn from_inventory(
        entries: Vec<crate::git::GitWorktreeInfo>,
    ) -> std::collections::HashMap<PathBuf, ListedHead> {
        entries
            .into_iter()
            .filter(|entry| !entry.bare)
            .filter_map(|entry| {
                let listed = match (entry.branch, entry.head) {
                    (Some(branch), _) => ListedHead::Branch(branch),
                    (None, Some(head)) if entry.detached => ListedHead::Detached(head),
                    _ => return None,
                };
                Some((entry.path, listed))
            })
            .collect()
    }
}

/// A checkout's HEAD commit from the pass's worktree listing and branch
/// tips, the same value [`head_from_checkout_files`] reads from the files
/// (a branch resolves through `tips`, a detached `HEAD` is its hex id).
/// `None` when the worktree is not listed under exactly this path or
/// anything is unusual, so the caller reads the files.
pub(crate) fn head_from_worktree_listing(
    worktree: &Path,
    listing: &std::collections::HashMap<PathBuf, ListedHead>,
    tips: Option<&std::collections::BTreeMap<String, String>>,
) -> Option<String> {
    match listing.get(worktree)? {
        ListedHead::Branch(reference) => tips?.get(reference.as_str()).cloned(),
        ListedHead::Detached(head)
            if head.len() >= 40 && head.bytes().all(|byte| byte.is_ascii_hexdigit()) =>
        {
            Some(head.clone())
        }
        ListedHead::Detached(_) => None,
    }
}
