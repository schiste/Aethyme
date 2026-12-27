//! Expiry of the refs, recovery archives and tombstones the checkout
//! lifecycle leaves behind (rule `aethyme_refs` of the ref-backlog lane).
//!
//! The owner's decision: snapshot refs, retired and recovery refs and
//! tombstone folders expire 30 days after the session they belong to was
//! closed or cleaned. Every ref-listing Git command pays for a ref that stays,
//! and on the busiest repository that was 12,701 recovery-prerequisite refs,
//! 1,131 retired refs and 115 tombstones.
//!
//! What goes, and what never goes:
//!
//! - **Snapshot** (`refs/aethyme/snapshots/<session>`): 30 days after the
//!   session closed, and only once no checkout folder of it exists. Never for
//!   an open session (parked or not: the snapshot may be the live copy of its
//!   work), never while the folder is there, never for a session the broker
//!   does not record (a reset database must not read as "everything is old").
//! - **Retired** (`refs/aethyme/retired/<session>/<commit>`): 30 days after
//!   the session was cleaned.
//! - **Recovery archive** (a directory the broker owns, proven in full under
//!   the lifecycle claim): older than 30 days, unless its session is open, a
//!   tombstone younger than 30 days names it, its owner marked it kept, or its
//!   own minimum retention is longer. Removed with the tree remover the GC
//!   uses (paced, holding the host deleter slot), manifest last; the
//!   prerequisite refs are released after it.
//! - **Recovery-prerequisite** (`refs/aethyme/recovery-prerequisites/v1/...`):
//!   released with their archive. A ref whose archive directory no longer
//!   exists at all is an orphan: it goes 30 days after its session was cleaned
//!   (or closed); when neither time is known, only if the session is cleaned.
//!   Not while any archive directory of the session is listed, and not while
//!   an archive root cannot be read.
//! - **Tombstone** (the lone `ARCHIVED-SESSION.txt` folder of a cleaned
//!   session): 30 days after the session was cleaned, or once the archive it
//!   names and the session's snapshot are both gone. A tombstone is two
//!   entries, so it is removed in place with
//!   [`tombstone::remove_checkout_tombstone_holding`] and not moved to a trash.
//!
//! Mechanics: refs are deleted in batches of at most [`BATCH_REFS`] per
//! `update-ref --stdin` transaction, each line `delete <ref> <old-oid>` so a
//! ref that moved since it was read stays. Every batch waits for memory
//! pressure to clear and holds the host deleter slot. A pass that removed refs
//! ends with `git pack-refs --all` within its own deadline. A cursor in the
//! broker meta (the last ref judged, the last session whose tombstone was
//! looked at, the archive listing's resume point) lets the one-off migration
//! of a large backlog finish over a few hourly passes.

use super::tombstone;
use crate::ref_backlog::{RuleSummary, run_git};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

mod archive_expiry_removal;
mod expiry_pass;
mod ref_delete;
mod ref_expiry_removal;
mod ref_kinds;
mod ref_listing;
mod ref_name_checks;
mod ref_verdict;
mod report_counts;
mod session_checks;
#[cfg(test)]
mod tests;
mod tombstone_expiry_removal;
mod tombstone_session_checks;

use ref_delete::delete_refs;
use ref_listing::list_refs;
use ref_name_checks::archive_gone;
use ref_name_checks::archive_name_session;
use ref_name_checks::checkout_folder_exists;
use ref_name_checks::session_of;
use session_checks::cleaned_or_closed_at;
use session_checks::expired;

/// Days after which these refs, archives and tombstones expire.
pub(crate) const EXPIRY_DAYS: u32 = 30;

const EXPIRY_MS: i64 = EXPIRY_DAYS as i64 * 86_400_000;

/// How long after the cleaned time a tombstone's "nothing left" counts.
const SETTLED_MS: i64 = 3 * 86_400_000;

/// Refs one `update-ref --stdin` transaction deletes at most.
pub(crate) const BATCH_REFS: usize = 2_000;

/// Refs one pass removes at most: the migration of ~13,800 refs takes three.
pub(crate) const REFS_PER_PASS: usize = 6_000;

/// Archives one pass removes at most.
pub(crate) const ARCHIVES_PER_PASS: usize = 300;

/// Cleaned sessions whose tombstone one pass looks at.
pub(crate) const TOMBSTONE_SESSIONS_PER_PASS: usize = 5_000;

/// Wall-clock bound of the whole rule.
pub(crate) const PASS_BUDGET: Duration = Duration::from_secs(90);

/// Share of the pass the archive step may use.
const ARCHIVE_STEP_BUDGET: Duration = Duration::from_secs(45);

/// Grace the removal of an archive already proven gets past its step.
const ARCHIVE_REMOVAL_GRACE: Duration = Duration::from_secs(30);

/// Bound of `git pack-refs --all`.
const PACK_REFS_BUDGET: Duration = Duration::from_secs(60);

/// Bound of one ref listing.
const LIST_BUDGET: Duration = Duration::from_secs(60);

/// Broker meta key: the earliest epoch-ms the rule runs again.
pub(crate) const DUE_KEY: &str = "ref_backlog.aethyme_refs.next_due_ms";

/// Broker meta key: where an unfinished pass resumes ([`Cursor`]).
pub(crate) const CURSOR_KEY: &str = "ref_backlog.aethyme_refs.cursor";

/// Re-run gap after a pass that removed something or stopped early.
pub(crate) const BUSY_GAP_MS: i64 = 3_600_000;

/// Re-run gap after a pass that could not list the refs.
const RETRY_GAP_MS: i64 = 15 * 60_000;

/// Re-run gap after a pass that found nothing to do.
pub(crate) const IDLE_GAP_MS: i64 = 6 * 3_600_000;

const SNAPSHOT_PREFIX: &str = "refs/aethyme/snapshots/";

const RETIRED_PREFIX: &str = "refs/aethyme/retired/";

const PREREQUISITE_PREFIX: &str = "refs/aethyme/recovery-prerequisites/v1/";

/// What one entry of the rule is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Kind {
    Snapshot,
    Retired,
    RecoveryPrerequisite,
    Archive,
    Tombstone,
}

/// Declares every (kind, reason) a keep can have, with its counter name.
macro_rules! kept_counters {
    ($($kind:literal / $reason:literal),* $(,)?) => {
        fn kept_counter(kind: &str, reason: &str) -> &'static str {
            match (kind, reason) {
                $(($kind, $reason) => concat!("ref_backlog_aethyme_kept_", $kind, "_", $reason),)*
                _ => "ref_backlog_aethyme_kept_unlisted",
            }
        }
    };
}

kept_counters! {
    "snapshot" / "session_open",
    "snapshot" / "session_unknown",
    "snapshot" / "checkout_exists",
    "snapshot" / "close_time_unknown",
    "snapshot" / "created_time_unknown",
    "snapshot" / "young",
    "snapshot" / "unparseable_name",
    "snapshot" / "delete_refused",
    "retired" / "session_not_cleaned",
    "retired" / "session_unknown",
    "retired" / "young",
    "retired" / "unparseable_name",
    "retired" / "delete_refused",
    "recovery_prerequisite" / "archive_present",
    "recovery_prerequisite" / "archive_listing_incomplete",
    "recovery_prerequisite" / "session_open",
    "recovery_prerequisite" / "session_unknown",
    "recovery_prerequisite" / "age_unknown",
    "recovery_prerequisite" / "young",
    "recovery_prerequisite" / "unparseable_name",
    "recovery_prerequisite" / "delete_refused",
    "archive" / "young",
    "archive" / "session_open",
    "archive" / "session_unknown",
    "archive" / "tombstone_young",
    "archive" / "kept_by_owner",
    "archive" / "minimum_retention",
    "archive" / "proof_failed",
    "archive" / "pass_cap",
    "tombstone" / "young",
    "tombstone" / "archive_present",
    "tombstone" / "snapshot_present",
    "tombstone" / "unreadable",
    "tombstone" / "remove_failed",
}

/// Per-pass limits; production values are the constants above.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) batch_refs: usize,
    pub(crate) refs_per_pass: usize,
    pub(crate) archives_per_pass: usize,
    pub(crate) tombstone_sessions: usize,
    /// The clock the ages are read against; `None` is the wall clock.
    pub(crate) now_ms: Option<i64>,
}

impl Limits {
    pub(crate) const PRODUCTION: Self = Self {
        batch_refs: BATCH_REFS,
        refs_per_pass: REFS_PER_PASS,
        archives_per_pass: ARCHIVES_PER_PASS,
        tombstone_sessions: TOMBSTONE_SESSIONS_PER_PASS,
        now_ms: None,
    };
}

/// Where an unfinished pass resumes.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Cursor {
    /// The last ref judged; the next pass starts after it (and wraps).
    #[serde(default)]
    pub(crate) refs_after: Option<String>,
    /// The last cleaned session whose tombstone was looked at.
    #[serde(default)]
    pub(crate) tombstones_after: i64,
    /// The last archive the listing reached.
    #[serde(default)]
    pub(crate) archives_after: Option<String>,
}

/// What one pass saw and did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct AethymeRefsReport {
    /// Counters in the lane's shape: `kept_by_reason` is keyed `<kind>_<reason>`.
    pub(crate) rule: RuleSummary,
    pub(crate) removed_by_kind: BTreeMap<String, u64>,
    pub(crate) examined_by_kind: BTreeMap<String, u64>,
    /// `update-ref --stdin` transactions run.
    pub(crate) batches: u64,
    /// Whether `git pack-refs --all` ran (after a pass that removed refs).
    pub(crate) pack_refs: Option<bool>,
    /// The cursor the pass left.
    pub(crate) cursor: Cursor,
    /// Whether the cursor shows more to do.
    pub(crate) migrating: bool,
}

/// One ref of the three namespaces, as listed.
#[derive(Debug, Clone)]
struct RefEntry {
    name: String,
    oid: String,
    kind: Kind,
    /// When the commit the ref names was created (its committer date), when
    /// readable: a snapshot's own age.
    created_ms: Option<i64>,
}

/// A ref's verdict.
enum Verdict {
    Remove,
    Keep(&'static str),
}

/// Sessions read once per pass.
struct Sessions<'a> {
    broker: &'a crate::Broker,
    cache: BTreeMap<i64, Option<crate::Session>>,
}
