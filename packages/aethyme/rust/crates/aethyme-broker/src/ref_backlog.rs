//! Bounded removal of the Git litter that piles up in busy repositories and
//! that every ref-listing Git command pays for.
//!
//! The detached worker runs this lane once per hour at most (a meta gate per
//! rule, so a worker run that finds nothing due reads two meta keys and ends).
//! Each rule has its own namespace and its own keep conditions, deletes a
//! bounded number of items per pass, and records examined, removed and
//! kept-by-reason counts.
//!
//! Remote-tracking refs: `refs/remotes/<remote>/<branch>` of the repository's
//! tracked remote whose branch no longer exists on that remote. Only the
//! remote that holds the tracked default branch is touched, only when its
//! fetch refspec is the standard `+refs/heads/*:refs/remotes/<remote>/*`,
//! never the default branch's own tracking ref, never a symbolic ref (`HEAD`),
//! and never on an empty or failed remote listing. Every delete names the
//! object the ref was read at, so a ref a concurrent fetch moved stays.
//!
//! Pack temp files: `objects/pack/tmp_*` regular files older than 24 hours
//! ([`crate::pack_temp_files`]).
//!
//! Aethyme's own refs (`aethyme_refs`, in `broker/aethyme_refs.rs`): snapshot,
//! retired and recovery-prerequisite refs, recovery archives and tombstones
//! expire 30 days after their session closed or was cleaned. A
//! recovery-prerequisite ref is never released ahead of its archive: a schema
//! v6 archive's full verification requires those refs to be installed exactly,
//! so the rule removes the archive first and the refs with it, or the refs
//! alone once no archive of the session exists.
//!
//! Local branches of cleaned sessions are already deleted by
//! [`crate::merged_branches`], which keeps a retired spawned session's branch
//! for `recovery_archive_days` on purpose.

use crate::bounded_output::LimitedOutput;
use std::collections::{BTreeMap, BTreeSet};
use std::io::{Seek, Write};
use std::time::{Duration, Instant};

mod lane;
mod listing;
mod ref_checks;
mod remote_prune_removal;
mod report;
mod rules;
mod temp_file_removal;
#[cfg(test)]
mod tests;
mod tracking_ref_removal;

pub(crate) use listing::run_git;
use listing::{list_tracking_refs, standard_fetch_refspec};
pub(crate) use ref_checks::judge_tracking_ref;
use ref_checks::{commit_exists, uncontained_tips, unsafe_remote_name};
use report::attach_summary;
pub(crate) use rules::enabled;
use tracking_ref_removal::delete_tracking_refs;

/// Broker meta key: the earliest epoch-ms the remote-tracking rule runs again.
const REMOTE_PRUNE_DUE_KEY: &str = "ref_backlog.remote_prune.next_due_ms";

/// Broker meta key: the earliest epoch-ms the pack temp file rule runs again.
const PACK_TMP_DUE_KEY: &str = "ref_backlog.pack_tmp.next_due_ms";

/// Broker meta key: the earliest epoch-ms the private index file rule runs again.
const INDEX_TMP_DUE_KEY: &str = "ref_backlog.index_tmp.next_due_ms";

/// Broker meta key: the earliest epoch-ms the Aethyme refs rule runs again.
const AETHYME_REFS_DUE_KEY: &str = crate::broker::AETHYME_REFS_DUE_KEY;

/// Re-run gap of the pack temp file rule.
const PACK_TMP_INTERVAL_MS: i64 = 3_600_000;

/// Broker meta key: the last pass's summary ([`RefBacklogSummary`]).
pub(crate) const SUMMARY_KEY: &str = "ref_backlog.summary";

/// Re-run gap after a pass that failed to read local or remote refs.
const RETRY_INTERVAL_MS: i64 = 15 * 60_000;

/// Re-run gap after a pass that left nothing to do or could not decide.
const IDLE_INTERVAL_MS: i64 = 6 * 3_600_000;

/// Re-run gap after a pass that removed refs or stopped at its cap: more may
/// remain.
const BUSY_INTERVAL_MS: i64 = 3_600_000;

/// Remote-tracking refs one pass removes at most.
const REMOTE_REFS_PER_PASS: usize = 2_000;

/// Wall-clock bound of one pass.
const PASS_BUDGET: Duration = Duration::from_secs(30);

/// Bound of the one `ls-remote` the rule makes.
const LS_REMOTE_BUDGET: Duration = Duration::from_secs(20);

/// Largest ref listing read.
const LISTING_MAX_BYTES: usize = 64 * 1024 * 1024;

/// What the last pass saw and did, as recorded for diagnosis.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RefBacklogSummary {
    pub(crate) at: i64,
    pub(crate) remote_tracking: RuleSummary,
    #[serde(default)]
    pub(crate) pack_tmp: RuleSummary,
    #[serde(default)]
    pub(crate) index_tmp: RuleSummary,
    #[serde(default)]
    pub(crate) aethyme_refs: crate::broker::AethymeRefsReport,
}

/// One rule's counters for one pass.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct RuleSummary {
    pub(crate) ran: bool,
    pub(crate) examined: u64,
    pub(crate) removed: u64,
    pub(crate) kept_by_reason: BTreeMap<String, u64>,
    /// Why the rule did not decide, when it did not.
    pub(crate) skipped: Option<String>,
}

/// A remote-tracking ref as listed: `refs/remotes/<remote>/<name>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct TrackingRef {
    pub(crate) name: String,
    pub(crate) object_id: String,
    pub(crate) symbolic: bool,
}

/// Why one tracking ref is kept, or that it may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Verdict {
    Remove,
    Keep(&'static str),
}
