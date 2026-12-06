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

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::tombstone;
use crate::ref_backlog::{RuleSummary, run_git};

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

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Self::Snapshot => "snapshot",
            Self::Retired => "retired",
            Self::RecoveryPrerequisite => "recovery_prerequisite",
            Self::Archive => "archive",
            Self::Tombstone => "tombstone",
        }
    }

    fn removed_counter(self) -> &'static str {
        match self {
            Self::Snapshot => "ref_backlog_aethyme_removed_snapshot",
            Self::Retired => "ref_backlog_aethyme_removed_retired",
            Self::RecoveryPrerequisite => "ref_backlog_aethyme_removed_recovery_prerequisite",
            Self::Archive => "ref_backlog_aethyme_removed_archive",
            Self::Tombstone => "ref_backlog_aethyme_removed_tombstone",
        }
    }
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

impl Cursor {
    fn migrating(&self) -> bool {
        self.refs_after.is_some() || self.tombstones_after > 0 || self.archives_after.is_some()
    }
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

impl AethymeRefsReport {
    fn examine(&mut self, kind: Kind) {
        self.rule.examined += 1;
        *self
            .examined_by_kind
            .entry(kind.name().to_string())
            .or_default() += 1;
    }

    fn keep(&mut self, kind: Kind, reason: &'static str) {
        *self
            .rule
            .kept_by_reason
            .entry(format!("{}_{reason}", kind.name()))
            .or_default() += 1;
        crate::phase_telemetry::add(kept_counter(kind.name(), reason), Duration::ZERO);
    }

    fn removed(&mut self, kind: Kind, count: u64) {
        self.rule.removed += count;
        *self
            .removed_by_kind
            .entry(kind.name().to_string())
            .or_default() += count;
        for _ in 0..count {
            crate::phase_telemetry::add(kind.removed_counter(), Duration::ZERO);
        }
    }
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

impl<'a> Sessions<'a> {
    fn new(broker: &'a crate::Broker) -> Self {
        Self {
            broker,
            cache: BTreeMap::new(),
        }
    }

    fn get(&mut self, id: i64) -> Option<&crate::Session> {
        let broker = self.broker;
        self.cache
            .entry(id)
            .or_insert_with(|| broker.store_ref().session(id).ok())
            .as_ref()
    }
}

/// The time the session was cleaned, else closed.
fn cleaned_or_closed_at(session: &crate::Session) -> Option<i64> {
    session.cleanup_completed_at.or(session.closed_at)
}

fn expired(at: i64, now: i64) -> bool {
    now.saturating_sub(at) >= EXPIRY_MS
}

/// Whether a checkout folder of the session exists: anything at its path that
/// is not a tombstone or the leftover of one. A path that cannot be looked at
/// counts as present.
fn checkout_folder_exists(session: &crate::Session) -> bool {
    let path = Path::new(&session.worktree_path);
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => true,
        Ok(_) => {
            !(tombstone::is_checkout_tombstone(path) || tombstone::is_tombstone_leftover(path))
        }
    }
}

/// The session id after `prefix` in `name`, up to the next `/`.
fn session_of(name: &str, prefix: &str) -> Option<i64> {
    name.strip_prefix(prefix)?.split('/').next()?.parse().ok()
}

/// The session id an archive directory name starts with (`<id>-...`).
fn archive_name_session(name: &str) -> Option<i64> {
    name.split('-').next()?.parse().ok()
}

/// Whether the archive at `path` is proven gone: absent from a directory that
/// is there, or an empty directory (removal deletes the manifest last). A
/// path that cannot be looked at proves nothing.
fn archive_gone(path: &Path) -> bool {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) => {
            metadata.is_dir()
                && std::fs::read_dir(path).is_ok_and(|mut entries| entries.next().is_none())
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            path.parent().is_some_and(Path::is_dir)
        }
        Err(_) => false,
    }
}

/// Delete `refs` (full name, expected object) in one transaction with an
/// old-value check per ref; when it is refused (a ref moved since it was
/// read) retry one at a time and keep the ones that still refuse. Returns the
/// names removed and how many were refused.
fn delete_refs(root: &Path, refs: &[&RefEntry], deadline: Instant) -> (Vec<String>, u64) {
    let refs = refs
        .iter()
        .copied()
        .filter(|entry| {
            !entry.name.is_empty()
                && !entry.name.contains(char::is_whitespace)
                && entry.oid.len() >= 40
        })
        .collect::<Vec<_>>();
    if refs.is_empty() {
        return (Vec::new(), 0);
    }
    let budget = || {
        deadline
            .saturating_duration_since(Instant::now())
            .min(crate::git::git_timeout())
    };
    let mut input = String::from("start\noption no-deref\n");
    for entry in &refs {
        input.push_str(&format!("delete {} {}\n", entry.name, entry.oid));
    }
    input.push_str("prepare\ncommit\n");
    if !budget().is_zero()
        && run_git(
            root,
            &["-c", "core.fsync=reference", "update-ref", "--stdin"],
            Some(input.as_bytes()),
            budget(),
        )
        .is_ok()
    {
        return (refs.iter().map(|entry| entry.name.clone()).collect(), 0);
    }
    let mut removed = Vec::new();
    let mut refused = 0u64;
    for entry in refs {
        if budget().is_zero() {
            break;
        }
        match run_git(
            root,
            &["update-ref", "--no-deref", "-d", &entry.name, &entry.oid],
            None,
            budget(),
        ) {
            Ok(_) => removed.push(entry.name.clone()),
            Err(_) => refused += 1,
        }
    }
    (removed, refused)
}

/// Every ref of the three namespaces, in name order.
fn list_refs(root: &Path) -> Result<Vec<RefEntry>, String> {
    let output = run_git(
        root,
        &[
            "for-each-ref",
            "--sort=refname",
            "--format=%(objectname) %(refname) %(creatordate:unix)",
            PREREQUISITE_PREFIX,
            RETIRED_PREFIX,
            SNAPSHOT_PREFIX,
        ],
        None,
        LIST_BUDGET,
    )?;
    let text =
        std::str::from_utf8(&output.stdout).map_err(|_| "ref listing was not UTF-8".to_string())?;
    let mut entries = Vec::new();
    for line in text.lines() {
        let mut fields = line.splitn(3, ' ');
        let (Some(oid), Some(name)) = (fields.next(), fields.next()) else {
            return Err("ref listing line was malformed".into());
        };
        let created_ms = fields
            .next()
            .and_then(|seconds| seconds.trim().parse::<i64>().ok())
            .map(|seconds| seconds.saturating_mul(1000));
        let kind = if name.starts_with(PREREQUISITE_PREFIX) {
            Kind::RecoveryPrerequisite
        } else if name.starts_with(RETIRED_PREFIX) {
            Kind::Retired
        } else if name.starts_with(SNAPSHOT_PREFIX) {
            Kind::Snapshot
        } else {
            return Err("ref listing returned a ref outside its namespaces".into());
        };
        entries.push(RefEntry {
            name: name.to_string(),
            oid: oid.to_string(),
            kind,
            created_ms,
        });
    }
    entries.sort_by(|left, right| left.name.cmp(&right.name));
    Ok(entries)
}

impl crate::Broker {
    /// One pass of the `aethyme_refs` rule with the production limits.
    pub(crate) fn expire_aethyme_refs(&self) -> (AethymeRefsReport, i64) {
        self.expire_aethyme_refs_with(Limits::PRODUCTION, Instant::now() + PASS_BUDGET)
    }

    /// [`Self::expire_aethyme_refs`] with explicit limits and deadline.
    pub(crate) fn expire_aethyme_refs_with(
        &self,
        limits: Limits,
        deadline: Instant,
    ) -> (AethymeRefsReport, i64) {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_pass");
        let mut report = AethymeRefsReport::default();
        report.rule.ran = true;
        let root = self.main_root().to_path_buf();
        let mut cursor = self.aethyme_cursor();
        let now = limits.now_ms.unwrap_or_else(crate::clock::epoch_ms);
        let mut sessions = Sessions::new(self);

        let listed = {
            let _span = crate::phase_telemetry::span("ref_backlog_aethyme_list");
            list_refs(&root)
        };
        let Ok(mut refs) = listed else {
            report.rule.skip("listing_failed");
            report.cursor = cursor;
            return (report, RETRY_GAP_MS);
        };
        let snapshot_sessions = refs
            .iter()
            .filter(|entry| entry.kind == Kind::Snapshot)
            .filter_map(|entry| session_of(&entry.name, SNAPSHOT_PREFIX))
            .collect::<BTreeSet<_>>();

        // Tombstones first: they also say which archives a young one holds.
        self.expire_tombstones(
            &snapshot_sessions,
            &mut cursor,
            limits,
            now,
            deadline,
            &mut report,
        );
        let young = self.young_tombstone_archives(now);

        let archives_removed = self.expire_archives(
            young.as_ref(),
            &mut cursor,
            limits,
            now,
            deadline,
            &mut sessions,
            &mut report,
        );
        let mut refs_usable = true;
        if archives_removed > 0 {
            // The release of their prerequisite refs changed the namespace.
            match list_refs(&root) {
                Ok(again) => refs = again,
                Err(_) => {
                    report.rule.skip("relisting_failed");
                    refs_usable = false;
                }
            }
        }

        if refs_usable {
            let archive_sessions = self.archive_directory_sessions();
            self.judge_and_delete_refs(
                &refs,
                archive_sessions.as_ref(),
                &mut cursor,
                limits,
                now,
                deadline,
                &mut sessions,
                &mut report,
            );
        }

        let removed_refs = report
            .removed_by_kind
            .iter()
            .filter(|(kind, _)| {
                kind.as_str() != Kind::Archive.name() && kind.as_str() != Kind::Tombstone.name()
            })
            .map(|(_, count)| *count)
            .sum::<u64>();
        if removed_refs > 0 || archives_removed > 0 {
            let _span = crate::phase_telemetry::span("ref_backlog_aethyme_pack_refs");
            let packed = run_git(&root, &["pack-refs", "--all"], None, PACK_REFS_BUDGET).is_ok();
            report.pack_refs = Some(packed);
            if !packed {
                report.rule.skip("pack_refs_failed");
            }
        }

        crate::warn_unrecorded(
            "record the aethyme_refs cursor",
            serde_json::to_string(&cursor)
                .map_err(|error| error.to_string())
                .and_then(|text| {
                    self.store_ref()
                        .meta_set(CURSOR_KEY, &text)
                        .map_err(|error| error.to_string())
                }),
        );
        report.migrating = cursor.migrating();
        let busy = report.migrating || report.rule.removed > 0 || report.rule.skipped.is_some();
        report.cursor = cursor;
        (report, if busy { BUSY_GAP_MS } else { IDLE_GAP_MS })
    }

    fn aethyme_cursor(&self) -> Cursor {
        self.store_ref()
            .meta_get(CURSOR_KEY)
            .ok()
            .flatten()
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    /// Wait for memory pressure and take the host deleter slot for one
    /// batch; `Err` names why the pass must stop.
    fn deletion_gate(
        &self,
        deadline: Instant,
    ) -> Result<crate::gc::unattended_pacing::HostDeleterPin, &'static str> {
        if matches!(
            crate::gc::unattended_pacing::unattended_pressure_check(Some(deadline)),
            crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff
        ) {
            return Err("memory_pressure");
        }
        crate::gc::unattended_pacing::pin_host_deleter_slot_briefly().ok_or("host_deleter_busy")
    }

    /// Judge `refs` from the cursor on and delete the doomed ones in batches.
    #[allow(clippy::too_many_arguments)]
    fn judge_and_delete_refs(
        &self,
        refs: &[RefEntry],
        archive_sessions: Option<&BTreeSet<i64>>,
        cursor: &mut Cursor,
        limits: Limits,
        now: i64,
        deadline: Instant,
        sessions: &mut Sessions<'_>,
        report: &mut AethymeRefsReport,
    ) {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_judge");
        let root = self.main_root().to_path_buf();
        let start = cursor.refs_after.as_deref().map_or(0, |after| {
            refs.partition_point(|entry| entry.name.as_str() <= after)
        });
        let mut pending: Vec<&RefEntry> = Vec::new();
        // The ref judged just before the first pending one: where a stop
        // with refs still pending resumes.
        let mut before_pending: Option<String> = cursor.refs_after.clone();
        let mut last_judged: Option<String> = cursor.refs_after.clone();
        let mut stopped = false;
        let mut capped = false;
        let mut removed_this_pass = 0usize;
        let order = (start..refs.len()).chain(0..start);
        for index in order {
            if Instant::now() >= deadline {
                report.rule.skip("deadline");
                stopped = true;
                break;
            }
            if removed_this_pass + pending.len() >= limits.refs_per_pass {
                capped = true;
                break;
            }
            let entry = &refs[index];
            report.examine(entry.kind);
            let verdict = self.judge_ref(entry, archive_sessions, now, sessions);
            match verdict {
                Verdict::Keep(reason) => report.keep(entry.kind, reason),
                Verdict::Remove => {
                    if pending.is_empty() {
                        before_pending.clone_from(&last_judged);
                    }
                    pending.push(entry);
                }
            }
            last_judged = Some(entry.name.clone());
            if pending.len() >= limits.batch_refs {
                match self.flush_batch(&root, &mut pending, deadline, report) {
                    Ok(removed) => removed_this_pass += removed,
                    Err(why) => {
                        report.rule.skip(why);
                        stopped = true;
                        break;
                    }
                }
            }
        }
        if !pending.is_empty() && !stopped {
            match self.flush_batch(&root, &mut pending, deadline, report) {
                Ok(_) => {}
                Err(why) => {
                    report.rule.skip(why);
                    stopped = true;
                }
            }
        }
        if stopped && !pending.is_empty() {
            // Resume at the first ref that was not deleted.
            cursor.refs_after.clone_from(&before_pending);
            if cursor.refs_after.is_none() {
                cursor.refs_after = Some(String::new());
            }
        } else if stopped || capped {
            cursor.refs_after.clone_from(&last_judged);
        } else {
            cursor.refs_after = None;
        }
        // An empty cursor means "from the start" and is not unfinished work
        // unless the pass stopped.
        if cursor.refs_after.as_deref() == Some("") && !stopped {
            cursor.refs_after = None;
        }
    }

    /// Delete the pending refs as one gated batch. Returns how many went.
    fn flush_batch(
        &self,
        root: &Path,
        pending: &mut Vec<&RefEntry>,
        deadline: Instant,
        report: &mut AethymeRefsReport,
    ) -> Result<usize, &'static str> {
        if pending.is_empty() {
            return Ok(0);
        }
        let _pin = self.deletion_gate(deadline)?;
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_delete");
        let (removed, refused) = delete_refs(root, pending, deadline);
        report.batches += 1;
        let removed_names = removed.iter().map(String::as_str).collect::<BTreeSet<_>>();
        let mut per_kind: BTreeMap<Kind, u64> = BTreeMap::new();
        for entry in pending.iter() {
            if removed_names.contains(entry.name.as_str()) {
                *per_kind.entry(entry.kind).or_default() += 1;
            }
        }
        for (kind, count) in per_kind {
            report.removed(kind, count);
        }
        let mut refused_left = refused;
        for entry in pending.iter() {
            if refused_left == 0 {
                break;
            }
            if !removed_names.contains(entry.name.as_str()) {
                report.keep(entry.kind, "delete_refused");
                refused_left -= 1;
            }
        }
        let count = removed.len();
        pending.clear();
        Ok(count)
    }

    /// The rule for one ref.
    fn judge_ref(
        &self,
        entry: &RefEntry,
        archive_sessions: Option<&BTreeSet<i64>>,
        now: i64,
        sessions: &mut Sessions<'_>,
    ) -> Verdict {
        use crate::SessionCleanupState as State;
        let prefix = match entry.kind {
            Kind::Snapshot => SNAPSHOT_PREFIX,
            Kind::Retired => RETIRED_PREFIX,
            _ => PREREQUISITE_PREFIX,
        };
        let Some(id) = session_of(&entry.name, prefix) else {
            return Verdict::Keep("unparseable_name");
        };
        match entry.kind {
            Kind::Snapshot => {
                let Some(session) = sessions.get(id) else {
                    return Verdict::Keep("session_unknown");
                };
                if session.cleanup_state == State::Open {
                    return Verdict::Keep("session_open");
                }
                if checkout_folder_exists(session) {
                    return Verdict::Keep("checkout_exists");
                }
                // Aged from the snapshot's own creation, and from the time
                // its checkout went (a cleaned session's time), never from
                // the close alone: a session closed 100 days ago is
                // snapshotted when it is retired, and that snapshot may be
                // the only copy of its work. Unreadable: kept.
                let Some(created) = entry.created_ms else {
                    return Verdict::Keep("created_time_unknown");
                };
                let Some(closed) = session.closed_at.or(session.cleanup_completed_at) else {
                    return Verdict::Keep("close_time_unknown");
                };
                let anchor = created
                    .max(closed)
                    .max(session.cleanup_completed_at.unwrap_or(i64::MIN));
                if expired(anchor, now) {
                    Verdict::Remove
                } else {
                    Verdict::Keep("young")
                }
            }
            Kind::Retired => {
                let Some(session) = sessions.get(id) else {
                    return Verdict::Keep("session_unknown");
                };
                if session.cleanup_state != State::Cleaned {
                    return Verdict::Keep("session_not_cleaned");
                }
                match cleaned_or_closed_at(session) {
                    Some(at) if expired(at, now) => Verdict::Remove,
                    _ => Verdict::Keep("young"),
                }
            }
            _ => {
                let Some(archive_sessions) = archive_sessions else {
                    return Verdict::Keep("archive_listing_incomplete");
                };
                if archive_sessions.contains(&id) {
                    return Verdict::Keep("archive_present");
                }
                let Some(session) = sessions.get(id) else {
                    return Verdict::Keep("session_unknown");
                };
                if session.cleanup_state == State::Open {
                    return Verdict::Keep("session_open");
                }
                match cleaned_or_closed_at(session) {
                    Some(at) if expired(at, now) => Verdict::Remove,
                    Some(_) => Verdict::Keep("young"),
                    // No time to judge by: never removed.
                    None => Verdict::Keep("age_unknown"),
                }
            }
        }
    }

    /// The session ids that have an archive directory (owned or not,
    /// finished or partial) in any archive root of this repository, from
    /// names alone. `None` when any root an archive may be in cannot be
    /// resolved or read: a pool whose volume is away, an unverifiable
    /// binding, an unreachable storage root. A missing root counts as empty
    /// only when it is plainly absent (`CheckedArchiveRoot::plainly_absent`).
    pub(crate) fn archive_directory_sessions(&self) -> Option<BTreeSet<i64>> {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_archive_names");
        let roots = self.checked_recovery_archive_roots()?;
        let mut found = BTreeSet::new();
        for root in roots {
            let Some(entries) = root.read().ok()? else {
                continue;
            };
            for entry in entries {
                let entry = entry.ok()?;
                if let Some(id) = entry.file_name().to_str().and_then(archive_name_session) {
                    found.insert(id);
                }
            }
        }
        Some(found)
    }

    /// The archives named by tombstones of sessions cleaned in the last 30
    /// days. `None` when the sessions cannot be read: no archive then goes.
    fn young_tombstone_archives(&self, now: i64) -> Option<BTreeSet<PathBuf>> {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_young_tombstones");
        let recent = self
            .store_ref()
            .cleaned_spawned_sessions_since(now.saturating_sub(EXPIRY_MS), usize::MAX / 2)
            .ok()?;
        let mut named = BTreeSet::new();
        for session in recent {
            match tombstone::read_checkout_tombstone(Path::new(&session.worktree_path)) {
                Ok(Some(note)) => named.extend(tombstone::note_archive(&note)),
                Ok(None) => {}
                // A tombstone that cannot be read may name any archive.
                Err(_) => return None,
            }
        }
        Some(named)
    }

    /// Remove the tombstones of cleaned sessions that have expired, a page of
    /// sessions per pass from the cursor.
    fn expire_tombstones(
        &self,
        snapshot_sessions: &BTreeSet<i64>,
        cursor: &mut Cursor,
        limits: Limits,
        now: i64,
        deadline: Instant,
        report: &mut AethymeRefsReport,
    ) {
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_tombstones");
        let Ok(page) = self
            .store_ref()
            .cleaned_spawned_sessions_after(cursor.tombstones_after, limits.tombstone_sessions)
        else {
            report.rule.skip("tombstone_sessions_unreadable");
            return;
        };
        let full_page = page.len() >= limits.tombstone_sessions;
        let mut last = cursor.tombstones_after;
        let mut interrupted = false;
        for session in &page {
            if Instant::now() >= deadline {
                interrupted = true;
                break;
            }
            last = session.id;
            let path = Path::new(&session.worktree_path);
            let note = match tombstone::read_checkout_tombstone(path) {
                Ok(Some(note)) => note,
                Ok(None) => continue,
                Err(_) => {
                    report.examine(Kind::Tombstone);
                    report.keep(Kind::Tombstone, "unreadable");
                    continue;
                }
            };
            report.examine(Kind::Tombstone);
            let aged = cleaned_or_closed_at(session).is_some_and(|at| expired(at, now));
            let archive_is_gone =
                tombstone::note_archive(&note).is_none_or(|archive| archive_gone(&archive));
            let snapshot_is_gone = !snapshot_sessions.contains(&session.id);
            // Nothing left to name is not enough on its own right after the
            // retirement: a snapshot that failed or is not written yet looks
            // the same. The retirement deadline's three days must have passed.
            let settled = cleaned_or_closed_at(session)
                .is_some_and(|at| now.saturating_sub(at) >= SETTLED_MS);
            if !(aged || (archive_is_gone && snapshot_is_gone && settled)) {
                let reason = if !archive_is_gone {
                    "archive_present"
                } else if !snapshot_is_gone {
                    "snapshot_present"
                } else {
                    "young"
                };
                report.keep(Kind::Tombstone, reason);
                continue;
            }
            if tombstone::remove_checkout_tombstone_holding(path, &note) {
                report.removed(Kind::Tombstone, 1);
            } else {
                report.keep(Kind::Tombstone, "remove_failed");
            }
        }
        cursor.tombstones_after = if full_page || interrupted { last } else { 0 };
    }

    /// Remove the recovery archives older than 30 days that nothing holds,
    /// and release their prerequisite refs. Returns how many went.
    #[allow(clippy::too_many_arguments)]
    fn expire_archives(
        &self,
        young_tombstone_archives: Option<&BTreeSet<PathBuf>>,
        cursor: &mut Cursor,
        limits: Limits,
        now: i64,
        deadline: Instant,
        sessions: &mut Sessions<'_>,
        report: &mut AethymeRefsReport,
    ) -> usize {
        use crate::SessionCleanupState as State;
        let _span = crate::phase_telemetry::span("ref_backlog_aethyme_archives");
        let step_deadline = deadline.min(Instant::now() + ARCHIVE_STEP_BUDGET);
        let resume = cursor.archives_after.as_deref().map(Path::new);
        let scan = match self.recovery_archive_listing(step_deadline, resume, &|_| true) {
            Ok(scan) => scan,
            Err(_) => {
                report.rule.skip("archive_listing_failed");
                return 0;
            }
        };
        cursor.archives_after = (scan.skipped_by_budget > 0)
            .then_some(scan.last_listed.as_ref())
            .flatten()
            .map(|path| path.to_string_lossy().into_owned());
        let mut removed = 0usize;
        let mut stopped = false;
        for archive in &scan.owned {
            report.examine(Kind::Archive);
            if !expired(archive.created_at_ms, now) {
                report.keep(Kind::Archive, "young");
                continue;
            }
            if archive
                .minimum_archive_retention_ms
                .is_some_and(|minimum| minimum > EXPIRY_MS as u64)
            {
                report.keep(Kind::Archive, "minimum_retention");
                continue;
            }
            match sessions.get(archive.session_id) {
                None => {
                    report.keep(Kind::Archive, "session_unknown");
                    continue;
                }
                Some(session) if session.cleanup_state == State::Open => {
                    report.keep(Kind::Archive, "session_open");
                    continue;
                }
                Some(_) => {}
            }
            if crate::storage_ledger::keep_marker(&archive.path).exists() {
                report.keep(Kind::Archive, "kept_by_owner");
                continue;
            }
            // Unknown tombstones: none may be skipped, so the archive stays.
            if young_tombstone_archives.is_none_or(|named| named.contains(&archive.path)) {
                report.keep(Kind::Archive, "tombstone_young");
                continue;
            }
            if stopped || removed >= limits.archives_per_pass || Instant::now() >= step_deadline {
                report.keep(Kind::Archive, "pass_cap");
                stopped = true;
                continue;
            }
            let gate = match self.deletion_gate(deadline) {
                Ok(gate) => gate,
                Err(why) => {
                    report.rule.skip(why);
                    stopped = true;
                    report.keep(Kind::Archive, "pass_cap");
                    continue;
                }
            };
            match self.expire_archive(archive, deadline) {
                Ok(()) => {
                    removed += 1;
                    report.removed(Kind::Archive, 1);
                }
                Err(_) => report.keep(Kind::Archive, "proof_failed"),
            }
            drop(gate);
        }
        removed
    }

    /// Remove one archive: re-proved in full under the lifecycle claim (a
    /// reuse restoring from it waits for the claim, then finds it gone and
    /// recreates from the branch), the manifest last, then its prerequisite
    /// refs.
    fn expire_archive(
        &self,
        archive: &crate::cleanup_resolve::OwnedRecoveryArchive,
        deadline: Instant,
    ) -> Result<(), String> {
        let Some(_claim) = self
            .try_claim_worktree_lifecycle("retire")
            .map_err(|error| error.to_string())?
        else {
            return Err("another checkout lifecycle operation is running".into());
        };
        if crate::storage_ledger::keep_marker(&archive.path).exists() {
            return Err("kept by the owner's marker".into());
        }
        let current = self.owned_recovery_archive_with(
            &archive.path,
            &self.inspected_recovery_archive_roots(),
            crate::cleanup_resolve::ArchiveProof::Full {
                deadline: Some(deadline),
            },
        )?;
        if current.session_id != archive.session_id || current.head != archive.head {
            return Err("names a different session or head than the listing".into());
        }
        if self
            .store_ref()
            .session(current.session_id)
            .is_ok_and(|session| session.cleanup_state == crate::SessionCleanupState::Open)
        {
            return Err("its session is open".into());
        }
        match crate::gc::remove_condemned_tree(
            &current.path,
            Some(crate::cleanup_resolve::MANIFEST_FILE),
            Some(deadline.max(Instant::now() + ARCHIVE_REMOVAL_GRACE)),
        ) {
            Ok(crate::gc::TreeRemoval::Complete) => {}
            Ok(crate::gc::TreeRemoval::Interrupted) => {
                return Err("removal interrupted at the deadline".into());
            }
            Err(error) => return Err(error.to_string()),
        }
        if std::fs::symlink_metadata(&current.path).is_ok() {
            return Err("archive removal could not be verified".into());
        }
        self.release_recovery_archive_prerequisite_refs_after_removal(&current)
    }
}

#[cfg(test)]
mod tests;
