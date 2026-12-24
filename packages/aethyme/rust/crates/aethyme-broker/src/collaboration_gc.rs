//! Reference-safe reclamation of retained collaboration data (#659, plan
//! §6.3, §6.16, §10.1, §10.9; D20, D25, D29; T45, T46).
//!
//! - **Roots.** Live `contribution` retention roots (unreleased and not past
//!   their `until`), live reader leases and live object pins. Everything they
//!   reach is kept: contribution → lineage record → base and result snapshots
//!   → manifests and snapshot records → blobs, plus the receipt of every
//!   operation whose root is live. A root that cannot be resolved blocks all
//!   reclamation instead of shrinking what is kept.
//! - **Grace.** An unrooted object, snapshot or contribution is kept until its
//!   newest object has been unwritten for the grace period; the archive
//!   refreshes an object's time when a capture reuses it. Unrecognised files
//!   are never removed, only reported.
//! - **Plan and apply.** A plan is recorded under a digest. `apply` takes the
//!   archive exclusively (captures, recovery, reconstruction, leases and pins
//!   hold it shared), recomputes eligibility, and removes only what the plan
//!   named and is still eligible; anything else is skipped and reported.
//! - **Generations.** One apply is one generation: a transaction records what
//!   it will remove and marks reclaimed snapshots and contributions; files then
//!   move into `spool/gc/<generation>/` and are deleted. An interrupted
//!   generation is resumed by [`resume`], which revalidates every file first,
//!   so nothing a later capture came to rely on is removed.
//! - **Authority.** Only this module reclaims collaboration data. Legacy
//!   broker cleanup cannot reach the root (#656) and is not wired here.

use crate::collaboration_archive::{
    ObjectDigest, hash_file, object_path, objects_dir, parse_manifest, read_object,
    read_object_bounded, spool_dir,
};
use crate::collaboration_state::{CollaborationStateError, CollaborationStore, sync_directory};
use crate::file_lock::open_lock_file;
use aethyme_contracts::experimental_v0::{RecordId, SourceSnapshotId};
use rusqlite::{OptionalExtension, TransactionBehavior};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
#[cfg(test)]
use std::sync::mpsc::Sender;

mod apply;
mod archive_use;
mod checks;
mod closure;
mod closure_contribution;
mod closure_identity;
mod directories;
mod errors;
mod exclusive;
mod files;
mod hooks;
mod leases;
mod locks;
mod options;
mod plan;
mod resume;
mod roots;
mod survey;
mod trash;
mod views;

pub use apply::apply;
pub(crate) use apply::apply_with;
pub use archive_use::archive_use;
pub(crate) use archive_use::archive_use_read_only;
pub use archive_use::try_archive_use;
use checks::check_holder;
use checks::intact;
use checks::intact_at;
use checks::snapshot_is_retained;
use closure::Closure;
use directories::modified_ms;
use directories::real_dir;
use directories::real_dir_entries;
pub use errors::GcError;
use errors::io;
pub(crate) use exclusive::try_admin_exclusive;
use exclusive::try_exclusive;
use files::object_digest;
use files::object_relpath;
use files::parse_hex_digest;
pub use files::release_retention;
pub(crate) use hooks::GcHooks;
pub use leases::acquire_lease;
pub use leases::pin_object;
pub use leases::release_lease;
pub use leases::release_pin;
pub(crate) use locks::lock_path;
pub(crate) use locks::now_ms;
use locks::open_archive_lock;
use locks::open_existing_archive_lock_read_only;
use plan::StoredPlan;
use plan::kind_name;
pub use plan::plan;
use resume::prepare_trash;
pub use resume::resume;
use resume::unlink_operation_lock;
use roots::collect_live_roots;
use roots::live_closure;
pub(crate) use roots::live_identity_revision_roots;
use survey::survey;
use trash::finish_generation;
use trash::move_to_trash;
use trash::trash_dir;
use trash::trash_path;
use views::ViewClock;
use views::survey_views;

/// How long a recorded plan may be applied.
pub const PLAN_TTL_MS: i64 = 24 * 60 * 60 * 1000;

/// How long an unrooted object is kept after it was last written. Coupled to
/// [`PLAN_TTL_MS`]: grace is never shorter than a plan's lifetime, so an
/// object a plan names cannot be reused by a new index entry and still look
/// old when that plan is applied.
pub const DEFAULT_GRACE_MS: i64 = PLAN_TTL_MS;

/// The most files one generation removes; the rest wait for the next plan.
/// Bounds how long apply holds the archive exclusively.
pub const MAX_ITEMS_PER_GENERATION: usize = 10_000;

const MAX_IDENTITY_REVISIONS: usize = 10_000;

const MAX_IDENTITY_PROOF_EDGES: usize = 10_000;

const MAX_IDENTITY_ROOTS: usize = 20_000;

const MAX_IDENTITY_MANIFEST_BYTES: usize = 64 * 1024 * 1024;

const MAX_IDENTITY_SINGLE_MANIFEST_BYTES: usize = 16 * 1024 * 1024;

const NATIVE_LIVE_ROOTS_SQL: &str = "SELECT roots.kind,roots.reference FROM local_native_gate_roots AS roots JOIN local_native_gate_jobs AS jobs ON jobs.id=roots.job WHERE jobs.roots_released_ms IS NULL UNION ALL SELECT kind,reference FROM local_controller_completion_roots";

// ------------------------------------------------------------ archive lock

/// The archive held shared: reclamation cannot apply until it drops.
#[derive(Debug)]
pub struct ArchiveUse {
    project_dir: PathBuf,
    /// Closing the file releases the lock.
    _file: std::fs::File,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArchiveUseProbeEvent {
    Acquired,
    Blocked,
    Finished,
}

#[cfg(test)]
std::thread_local! {
    static ARCHIVE_USE_PROBE: std::cell::RefCell<Option<Sender<ArchiveUseProbeEvent>>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub(crate) struct ArchiveUseProbe;

#[cfg(test)]
impl Drop for ArchiveUseProbe {
    fn drop(&mut self) {
        ARCHIVE_USE_PROBE.with(|probe| *probe.borrow_mut() = None);
    }
}

#[cfg(test)]
pub(crate) fn observe_archive_use(sender: Sender<ArchiveUseProbeEvent>) -> ArchiveUseProbe {
    ARCHIVE_USE_PROBE.with(|probe| *probe.borrow_mut() = Some(sender));
    ArchiveUseProbe
}

#[cfg(test)]
fn probe_archive_use(file: &std::fs::File) -> std::io::Result<Option<bool>> {
    let sender = ARCHIVE_USE_PROBE.with(|probe| probe.borrow().clone());
    let Some(sender) = sender else {
        return Ok(None);
    };
    match file.try_lock_shared() {
        Ok(()) => {
            let _ = sender.send(ArchiveUseProbeEvent::Acquired);
            Ok(Some(true))
        }
        Err(std::fs::TryLockError::WouldBlock) => {
            let _ = sender.send(ArchiveUseProbeEvent::Blocked);
            Ok(Some(false))
        }
        Err(std::fs::TryLockError::Error(source)) => Err(source),
    }
}

#[cfg(test)]
fn report_archive_use_acquired() {
    ARCHIVE_USE_PROBE.with(|probe| {
        if let Some(sender) = probe.borrow().as_ref() {
            let _ = sender.send(ArchiveUseProbeEvent::Acquired);
        }
    });
}

#[cfg(test)]
pub(crate) fn exclusive_available_for_test(store: &CollaborationStore) -> Result<bool, GcError> {
    Ok(try_exclusive(store)?.is_some())
}

// ------------------------------------------------------------------ types

/// Why an object is kept, or what it was.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RetentionClass {
    /// Blobs and snapshot manifests.
    Source,
    /// Snapshot and lineage records.
    Record,
    /// Capture receipts.
    Receipt,
    /// Pinned by an analysis view (placeholder until L3/AQ producers pin).
    AnalysisView,
    /// Pinned as cited evidence (placeholder until L6 cites).
    CitedEvidence,
    /// Named by nothing: a failed capture's leftovers or a temporary file.
    Orphan,
    /// Analysis view generations and build directories under `views/`
    /// (#684): derived, so rebuildable from retained source.
    View,
}

/// What one plan item removes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Object,
    /// An abandoned archive temporary under `spool/archive`.
    SpoolTemporary,
    /// The lock file of an operation that has ended.
    OperationLock,
    /// A retired or superseded analysis view generation (a directory).
    ViewGeneration,
    /// An abandoned analysis view build directory.
    ViewBuild,
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub struct GcItem {
    pub kind: ItemKind,
    /// Relative to the project directory.
    pub relpath: String,
    pub bytes: u64,
    pub class: RetentionClass,
}

/// An index entry that is marked reclaimed when its objects go.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "snake_case", tag = "kind", content = "id")]
pub enum GcEntity {
    Snapshot(String),
    Contribution(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GcBlocker {
    /// `capture_in_progress`, `unrecovered_capture`, `live_capture_intent`,
    /// `dangling_root` or `interrupted_gc`.
    pub kind: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct ClassTotal {
    pub objects: u64,
    pub bytes: u64,
}

/// What a reclamation would do, recorded under its digest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GcPlan {
    pub digest: String,
    pub created_ms: i64,
    pub grace_ms: i64,
    /// Kept because a live root reaches it, by class.
    pub retained: BTreeMap<RetentionClass, ClassTotal>,
    /// Unrooted but inside the grace period, or held by a young entry.
    pub protected_bytes: u64,
    /// Files under `objects/`, `spool/` or `views/` that are not archive
    /// objects or temporaries. Never removed.
    pub unknown: Vec<String>,
    pub reclaimable: Vec<GcItem>,
    pub reclaimable_bytes: u64,
    pub entities: Vec<GcEntity>,
    /// Any blocker empties `reclaimable`.
    pub blockers: Vec<GcBlocker>,
    pub next_action: String,
}

/// What one apply did.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct GcReport {
    pub generation: Option<i64>,
    pub reclaimed: Vec<GcItem>,
    pub reclaimed_bytes: u64,
    pub entities: Vec<GcEntity>,
    /// Planned items no longer eligible, with the reason; left in place.
    pub skipped: Vec<(GcItem, &'static str)>,
}

/// What [`resume`] did with an interrupted generation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Resumed {
    pub generation: i64,
    /// Files removed as planned.
    pub removed: usize,
    /// Files put back because something came to rely on them.
    pub restored: usize,
}

/// Expiry and grace are always judged against the real clock: there is no
/// way to evaluate "later", which would reclaim live `until` roots, leases
/// and pins early.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GcOptions {
    /// At least [`PLAN_TTL_MS`]; anything shorter is refused.
    pub grace_ms: i64,
}

/// What a reader lease keeps.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaseTarget {
    Snapshot(SourceSnapshotId),
    /// A contribution's lineage record ID.
    Contribution(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PinClass {
    AnalysisView,
    CitedEvidence,
}

// ------------------------------------------------------- leases and pins

// ----------------------------------------------------------------- survey

// ------------------------------------------------------------------ apply

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_archive::{CommitOid, pin_commit, reconstruct, retained};
    use crate::collaboration_capture::{
        CaptureOutcome, CapturePolicy, CaptureReceipt, CaptureRequest, FaultPoint, Hooks,
        OperationId, RetentionBoundary, capture, capture_with, recover,
    };
    use crate::collaboration_state::{CollaborationRoot, ProjectKey};
    use std::io::BufRead;
    use std::process::Command;
    use std::sync::{Arc, Mutex};

    fn git_in(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// Base `a`, `b`; result changes `a` and adds `c` (`b` is shared).
    fn repo(tag: &str) -> (tempfile::TempDir, CommitOid, CommitOid) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git_in(repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), format!("{tag} base a\n")).unwrap();
        std::fs::write(repo.join("b.txt"), format!("{tag} shared b\n")).unwrap();
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-qm", "base"]);
        let base = pin_commit(repo, "HEAD").unwrap();
        std::fs::write(repo.join("a.txt"), format!("{tag} result a\n")).unwrap();
        std::fs::write(repo.join("c.txt"), format!("{tag} result c\n")).unwrap();
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-qm", "result"]);
        let result = pin_commit(repo, "HEAD").unwrap();
        (dir, base, result)
    }

    fn open(host: &Path) -> CollaborationStore {
        CollaborationStore::open(
            &CollaborationRoot::under_host_state(host),
            &ProjectKey::parse("proj-a").unwrap(),
            &[],
        )
        .unwrap()
    }

    fn request(
        repo: &Path,
        id: &str,
        base: &CommitOid,
        result: &CommitOid,
        retention: RetentionBoundary,
    ) -> CaptureRequest {
        CaptureRequest {
            operation_id: OperationId::parse(id).unwrap(),
            repository: repo.to_path_buf(),
            base: base.clone(),
            result: result.clone(),
            policy: CapturePolicy::Advisory,
            retention,
        }
    }

    fn captured(store: &mut CollaborationStore, request: &CaptureRequest) -> CaptureReceipt {
        match capture(store, request).unwrap() {
            CaptureOutcome::Acknowledged(receipt) => receipt,
            other => panic!("{other:?}"),
        }
    }

    /// The production settings: real clock, default grace.
    fn defaults() -> GcOptions {
        GcOptions::default()
    }

    /// Make every archive and spool file three days old, as if the grace
    /// period had passed. Nothing is followed through a link.
    fn age(store: &CollaborationStore) {
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400);
        let mut pending = vec![
            store.project_dir().join("objects"),
            store.project_dir().join("spool"),
        ];
        while let Some(dir) = pending.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(metadata) = std::fs::symlink_metadata(&path) else {
                    continue;
                };
                if metadata.is_dir() {
                    pending.push(path);
                } else if metadata.is_file() {
                    std::fs::File::open(&path)
                        .unwrap()
                        .set_modified(then)
                        .unwrap();
                }
            }
        }
    }

    fn objects(plan: &GcPlan) -> Vec<&GcItem> {
        plan.reclaimable
            .iter()
            .filter(|item| item.kind == ItemKind::Object)
            .collect()
    }

    /// INV01: every receipt whose root is live rebuilds both ends.
    fn assert_reconstructs(store: &CollaborationStore, receipt: &CaptureReceipt) {
        for id in [&receipt.base, &receipt.result] {
            let dest = tempfile::tempdir().unwrap();
            let rebuilt = reconstruct(store, id, &dest.path().join("tree")).unwrap();
            assert_eq!(&rebuilt.id(), id);
        }
    }

    fn object_files(store: &CollaborationStore) -> usize {
        std::fs::read_dir(objects_dir(store))
            .map(|dirs| {
                dirs.flatten()
                    .map(|dir| std::fs::read_dir(dir.path()).map_or(0, |files| files.count()))
                    .sum()
            })
            .unwrap_or(0)
    }

    #[test]
    fn identity_root_discovery_budget_is_shared_and_stops_enumeration() {
        let mut budget = Some(2);
        assert_eq!(
            collect_live_roots([Ok(1)].into_iter(), &mut budget).unwrap(),
            [1]
        );
        let mut visited = 0;
        let rows = (2..).map(|value| {
            visited += 1;
            assert!(visited <= 2, "enumerated beyond the first refused root");
            Ok(value)
        });
        assert!(matches!(
            collect_live_roots(rows, &mut budget),
            Err(GcError::IdentityRootLimit)
        ));
        assert_eq!(visited, 2);
        assert_eq!(budget, Some(0));
        assert_eq!(
            collect_live_roots([Ok(1), Ok(2), Ok(3)].into_iter(), &mut None).unwrap(),
            [1, 2, 3]
        );
    }

    #[test]
    fn identity_snapshot_manifest_budget_is_cumulative_and_precedes_parsing() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("identity-budget");
        let mut store = open(host.path());
        let receipt = captured(
            &mut store,
            &request(
                source.path(),
                "identity-budget",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let digest = ObjectDigest::of_snapshot(&receipt.base);
        let length = std::fs::metadata(object_path(&store, &digest))
            .unwrap()
            .len() as usize;
        let mut closure = Closure::with_identity_revision_limit(&store, Some(10));
        closure.identity_manifest_bytes_remaining = Some(length);
        closure.snapshot(&receipt.base.to_string()).unwrap();
        assert_eq!(closure.identity_manifest_bytes_remaining, Some(0));
        // Duplicate source is already admitted and costs no second allocation.
        closure.snapshot(&receipt.base.to_string()).unwrap();
        assert!(matches!(
            closure.snapshot(&receipt.result.to_string()),
            Err(GcError::IdentityManifestLimit)
        ));
        let mut too_small = Closure::with_identity_revision_limit(&store, Some(10));
        too_small.identity_manifest_bytes_remaining = Some(length - 1);
        assert!(matches!(
            too_small.snapshot(&receipt.base.to_string()),
            Err(GcError::IdentityManifestLimit)
        ));
        let mut ordinary = Closure::new(&store);
        ordinary.snapshot(&receipt.base.to_string()).unwrap();
        ordinary.snapshot(&receipt.result.to_string()).unwrap();
        assert!(ordinary.problems.is_empty());
    }

    #[test]
    fn identity_native_root_query_streams_before_the_collector_limit() {
        let host = tempfile::tempdir().unwrap();
        let store = open(host.path());
        let query = format!("EXPLAIN QUERY PLAN {NATIVE_LIVE_ROOTS_SQL}");
        let details: Vec<String> = store
            .read_connection()
            .prepare(&query)
            .unwrap()
            .query_map([], |row| row.get(3))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        assert!(
            details.iter().any(|detail| detail.contains("UNION ALL")),
            "native roots must stream: {details:?}"
        );
        assert!(
            !details.iter().any(|detail| detail.contains("TEMP B-TREE")),
            "root discovery must not materialize an unbounded union: {details:?}"
        );
    }

    #[test]
    fn identity_corrupt_manifest_is_charged_and_stops_discovery() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("identity-corrupt-budget");
        let mut store = open(host.path());
        let receipt = captured(
            &mut store,
            &request(
                source.path(),
                "identity-corrupt-budget",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let path = object_path(&store, &ObjectDigest::of_snapshot(&receipt.base));
        let mut bytes = std::fs::read(&path).unwrap();
        let length = bytes.len();
        bytes[0] ^= 1;
        std::fs::write(path, bytes).unwrap();
        let mut closure = Closure::with_identity_revision_limit(&store, Some(10));
        closure.identity_manifest_bytes_remaining = Some(length);
        assert!(
            matches!(
                closure.snapshot(&receipt.base.to_string()),
                Err(GcError::Blocked(_))
            ),
            "a corrupt proof aborts identity discovery"
        );
        assert_eq!(
            closure.identity_manifest_bytes_remaining,
            Some(0),
            "failed reads still consume the admitted budget"
        );
        assert!(matches!(
            closure.snapshot(&receipt.result.to_string()),
            Err(GcError::IdentityManifestLimit)
        ));
        // Ordinary GC keeps its existing problem-collection behavior.
        let mut ordinary = Closure::new(&store);
        ordinary.snapshot(&receipt.base.to_string()).unwrap();
        assert_eq!(ordinary.problems.len(), 1);
    }

    #[test]
    fn rooted_source_is_never_reclaimed_and_every_receipt_reconstructs() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        let one = captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert!(objects(&plan).is_empty(), "{:?}", plan.reclaimable);
        assert!(plan.entities.is_empty());
        let retained_classes: Vec<_> = plan.retained.keys().copied().collect();
        assert_eq!(
            retained_classes,
            [
                RetentionClass::Source,
                RetentionClass::Record,
                RetentionClass::Receipt
            ]
        );
        // The ended operation's lock file is the only thing to reclaim.
        assert!(
            plan.reclaimable
                .iter()
                .all(|item| item.kind == ItemKind::OperationLock)
        );
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert_reconstructs(&store, &one);
    }

    #[test]
    fn confirmed_and_revoked_project_associations_remain_roots_after_grace() {
        use aethyme_contracts::experimental_v0::{
            ProjectAssociationDescriptor, ProjectAssociationNonce, ProjectId, RecordId,
            SourceSnapshotId,
        };

        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        assert!(store.schema_version() >= 31);
        let association = |nonce: char| {
            ProjectAssociationDescriptor::new(
                "proj-a",
                "proj-b",
                ProjectId::parse("proj:aaaaaaaaaaaaaaaaaaaaaaaaaa").unwrap(),
                ProjectId::parse("proj:bbbbbbbbbbbbbbbbbbbbbbbbba").unwrap(),
                RecordId::parse(&format!("sha256:{}", "1".repeat(64))).unwrap(),
                RecordId::parse(&format!("sha256:{}", "2".repeat(64))).unwrap(),
                SourceSnapshotId::parse(&format!("sha256:{}", "3".repeat(64))).unwrap(),
                SourceSnapshotId::parse(&format!("sha256:{}", "4".repeat(64))).unwrap(),
                ProjectAssociationNonce::parse(format!("sha256:{}", nonce.to_string().repeat(64)))
                    .unwrap(),
            )
            .unwrap()
        };

        let confirmed = association('5');
        let revoked = association('6');
        // Include an expired orphan so the planner records an applyable plan;
        // the association objects themselves must stay rooted after grace.
        let unrooted_digest =
            crate::collaboration_archive::put_object(&store, b"unrooted association GC candidate")
                .unwrap();
        let mut rooted_objects = Vec::new();
        for (descriptor, status, revoked_ms) in [
            (&confirmed, "confirmed", None),
            (&revoked, "revoked", Some(2_i64)),
        ] {
            let (bytes, record_id) = descriptor.to_record();
            let digest = crate::collaboration_archive::put_object(&store, &bytes).unwrap();
            store
                .connection()
                .execute(
                    "INSERT INTO local_project_associations
                     (association_record_id,association_object_sha256,local_project_key,
                      local_project_id,peer_project_id,local_descriptor_record_id,
                      peer_descriptor_record_id,peer_project_key,status,confirmed_ms,revoked_ms)
                     VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,1,?10)",
                    rusqlite::params![
                        record_id.as_str(),
                        digest.hex(),
                        descriptor.local_project_key(),
                        descriptor.local_project_id().as_str(),
                        descriptor.peer_project_id().as_str(),
                        descriptor.local_descriptor_record_id().as_str(),
                        descriptor.peer_descriptor_record_id().as_str(),
                        descriptor.peer_project_key(),
                        status,
                        revoked_ms,
                    ],
                )
                .unwrap();
            rooted_objects.push((record_id, digest));
        }

        age(&store);
        for (_, digest) in &rooted_objects {
            let grace_elapsed = std::time::SystemTime::now()
                .duration_since(
                    std::fs::metadata(object_path(&store, digest))
                        .unwrap()
                        .modified()
                        .unwrap(),
                )
                .unwrap();
            assert!(grace_elapsed > std::time::Duration::from_millis(DEFAULT_GRACE_MS as u64));
        }

        let plan = plan(&mut store, &defaults()).unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert_eq!(plan.retained[&RetentionClass::Record].objects, 2);
        let unrooted_path = object_relpath(&unrooted_digest);
        assert!(
            objects(&plan)
                .iter()
                .any(|item| item.relpath == unrooted_path),
            "expired orphan should make the plan applyable: {:?}",
            plan.reclaimable
        );
        for (_, digest) in &rooted_objects {
            let path = object_relpath(digest);
            assert!(
                objects(&plan).iter().all(|item| item.relpath != path),
                "association object {path} became reclaimable: {:?}",
                plan.reclaimable
            );
        }
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(
            !object_path(&store, &unrooted_digest).exists(),
            "expired orphan should be reclaimed by the applyable plan"
        );
        for (record_id, digest) in rooted_objects {
            let bytes = crate::collaboration_archive::read_object(&store, &digest).unwrap();
            let (_, observed_record_id) =
                ProjectAssociationDescriptor::from_record(&bytes).unwrap();
            assert_eq!(observed_record_id, record_id);
        }
    }

    #[test]
    fn a_released_contribution_is_reclaimed_as_a_unit_and_can_be_captured_again() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        let one = captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        assert!(release_retention(&mut store, "op-1").unwrap());
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        // 4 blobs, 2 manifests, 2 snapshot records, the lineage and the receipt.
        assert_eq!(objects(&plan).len(), 10, "{:?}", plan.reclaimable);
        assert_eq!(plan.entities.len(), 3);
        let report = apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        assert_eq!(object_files(&store), 0);
        for id in [&one.base, &one.result] {
            assert!(retained(&store, id).unwrap().is_none());
            let dest = tempfile::tempdir().unwrap();
            assert_eq!(
                reconstruct(&store, id, dest.path()).unwrap_err().code(),
                "not_retained"
            );
            assert_eq!(
                acquire_lease(
                    &mut store,
                    &LeaseTarget::Snapshot(id.clone()),
                    "t",
                    i64::MAX
                )
                .unwrap_err()
                .code(),
                "not_retained"
            );
        }
        // The same content again: a new receipt, fully retained.
        let two = captured(
            &mut store,
            &request(
                source.path(),
                "op-2",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        assert_eq!(two.contribution, one.contribution);
        assert_reconstructs(&store, &two);
        age(&store);
        let plan = super::plan(&mut store, &defaults()).unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert!(
            objects(&plan)
                .iter()
                .all(|item| item.class == RetentionClass::Receipt)
        );
    }

    #[test]
    fn releasing_capture_root_does_not_reclaim_a_target_rooted_contribution() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("target-root");
        let mut store = open(host.path());
        let request = request(
            source.path(),
            "op-target-root",
            &base,
            &result,
            RetentionBoundary::UntilReleased,
        );
        let receipt = captured(&mut store, &request);

        let owner =
            crate::local_target::acquire_controller(&mut store, "target", "issuer").unwrap();
        let spec = crate::local_target::TargetSpec {
            objective_authorization: format!("sha256:{}", "1".repeat(64)),
            objective: "retain captured contribution".into(),
            baseline: receipt.base.as_str().into(),
            contributions: vec![crate::local_target::RequestedContribution {
                id: "captured".into(),
                lineage: receipt.contribution.as_str().into(),
                requires: vec![],
                atomic_group: None,
                revision_of: None,
                derived_from: vec![],
            }],
            selected: vec!["captured".into()],
            requirements: vec![],
            acceptance_policy: format!("sha256:{}", "2".repeat(64)),
            composer_profile: crate::composer::PROVISIONAL_TEXT_PROFILE.into(),
        };
        let revision = crate::local_target::propose_revision(&mut store, &owner, spec).unwrap();
        crate::local_target::select_revision(&mut store, &owner, &revision.id).unwrap();

        let released = crate::collaboration_capture::release_retention(
            &mut store,
            &receipt.operation_id,
            &receipt.receipt_record_id,
        )
        .unwrap();
        assert!(released.released_now);
        let target_roots: i64 = store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_target_roots WHERE revision=?1 AND kind='contribution' AND reference=?2",
                rusqlite::params![revision.id.as_str(), receipt.contribution.as_str()],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(target_roots, 1);

        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert!(plan.entities.is_empty());
        assert_eq!(plan.reclaimable.len(), 2, "{:?}", plan.reclaimable);
        let objects = objects(&plan);
        assert_eq!(objects.len(), 1, "{:?}", plan.reclaimable);
        assert_eq!(objects[0].class, RetentionClass::Receipt);
        let operation_lock = plan
            .reclaimable
            .iter()
            .find(|item| item.kind == ItemKind::OperationLock)
            .unwrap();
        assert_eq!(operation_lock.relpath, "spool/capture/op-target-root.lock");
        assert_eq!(operation_lock.class, RetentionClass::Orphan);
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert_reconstructs(&store, &receipt);
    }

    /// An attached brief is part of its contribution: kept while the
    /// contribution is live, reclaimed with it, and its row never breaks
    /// the foreign key. A superseded brief is an orphan.
    #[test]
    fn an_attached_brief_lives_and_goes_with_its_contribution() {
        use crate::collaboration_context::{LocalProject, attach_brief};
        use aethyme_contracts::experimental_v0::brief::{Brief, Decision};
        let brief = |reason: &str| Brief {
            intent: "Keep keyboard search working".into(),
            decisions: vec![Decision {
                scope_ref: "a.txt".into(),
                choice: "kept the id".into(),
                reason: reason.into(),
            }],
            ..Brief::default()
        };
        let relpath = |brief: &Brief| object_relpath(&ObjectDigest::of(&brief.to_record().0));
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        let one = captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let (old, new) = (brief("old"), brief("new"));
        attach_brief(&mut store, &one.contribution, &old).unwrap();
        attach_brief(&mut store, &one.contribution, &new).unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let listed: Vec<&str> = objects(&plan)
            .iter()
            .map(|item| item.relpath.as_str())
            .collect();
        assert_eq!(
            listed,
            [relpath(&old).as_str()],
            "only the superseded brief"
        );
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(store.project_dir().join(relpath(&new)).is_file());
        let context = crate::collaboration_context::retrieve(
            &mut store,
            &crate::collaboration_context::ContextQuery {
                scope: vec![b"a.txt".to_vec()],
                source: None,
                analysis: Vec::new(),
                budget: Default::default(),
            },
            &LocalProject,
        )
        .unwrap();
        assert_eq!(
            context.contributions,
            [one.contribution.as_str().to_string()]
        );
        assert!(context.selection.items[0].brief_included == Some(true));

        assert!(release_retention(&mut store, "op-1").unwrap());
        age(&store);
        let plan = super::plan(&mut store, &defaults()).unwrap();
        assert!(
            objects(&plan)
                .iter()
                .any(|item| item.relpath == relpath(&new)),
            "{:?}",
            plan.reclaimable
        );
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(!store.project_dir().join(relpath(&new)).exists());
        let rows: i64 = store
            .read_connection()
            .query_row("SELECT count(*) FROM contribution_briefs", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(rows, 1, "index rows stay behind the reclaimed marker");
        let violations: i64 = store
            .read_connection()
            .query_row("SELECT count(*) FROM pragma_foreign_key_check", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(violations, 0);
    }

    /// T46: another root keeps shared source when one root is released.
    #[test]
    fn releasing_one_root_keeps_what_another_root_reaches() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let two = captured(
            &mut store,
            &request(
                source.path(),
                "op-2",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let classes: Vec<_> = objects(&plan).iter().map(|item| item.class).collect();
        assert_eq!(
            classes,
            [RetentionClass::Receipt],
            "only op-1's receipt goes"
        );
        assert!(plan.entities.is_empty());
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert_reconstructs(&store, &two);
    }

    /// T46: a reader lease keeps source past its root's expiry; releasing the
    /// lease lets it go.
    #[test]
    fn a_live_reader_lease_outlasts_an_expired_root() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        // A boundary already in the past: the root is expired from the start.
        let expired = now_ms() - 1;
        let receipt = captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilMs(expired),
            ),
        );
        let lease = acquire_lease(
            &mut store,
            &LeaseTarget::Snapshot(receipt.result.clone()),
            "reader",
            now_ms() + 3_600_000,
        )
        .unwrap();
        let after_expiry = defaults();
        age(&store);
        let plan = plan(&mut store, &after_expiry).unwrap();
        // The base snapshot and its unshared blob, the lineage and the receipt.
        assert!(
            plan.entities
                .contains(&GcEntity::Snapshot(receipt.base.to_string()))
        );
        assert!(
            !plan
                .entities
                .contains(&GcEntity::Snapshot(receipt.result.to_string()))
        );
        apply(&mut store, &plan.digest, &after_expiry).unwrap();
        let dest = tempfile::tempdir().unwrap();
        reconstruct(&store, &receipt.result, &dest.path().join("tree")).unwrap();
        assert!(retained(&store, &receipt.base).unwrap().is_none());

        assert!(release_lease(&mut store, lease).unwrap());
        age(&store);
        let plan = super::plan(&mut store, &after_expiry).unwrap();
        assert!(
            plan.entities
                .contains(&GcEntity::Snapshot(receipt.result.to_string()))
        );
        apply(&mut store, &plan.digest, &after_expiry).unwrap();
        assert_eq!(object_files(&store), 0);
    }

    #[test]
    fn a_pin_keeps_one_object_as_cited_evidence() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let evidence = ObjectDigest::of(b"x shared b\n");
        pin_object(
            &mut store,
            PinClass::CitedEvidence,
            &evidence,
            "verifier",
            None,
        )
        .unwrap();
        assert_eq!(
            pin_object(
                &mut store,
                PinClass::AnalysisView,
                &ObjectDigest::of(b"never stored"),
                "view",
                None
            )
            .unwrap_err()
            .code(),
            "not_retained"
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        assert_eq!(
            plan.retained.get(&RetentionClass::CitedEvidence),
            Some(&ClassTotal {
                objects: 1,
                bytes: 11
            })
        );
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert_eq!(read_object(&store, &evidence).unwrap(), b"x shared b\n");
        assert_eq!(object_files(&store), 1);
    }

    #[test]
    fn young_orphans_and_unrecognised_files_are_protected() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let orphan = crate::collaboration_archive::put_object(&store, b"orphan").unwrap();
        let stray_dir = objects_dir(&store).join("zz");
        std::fs::create_dir_all(&stray_dir).unwrap();
        std::fs::write(stray_dir.join("notes.txt"), "mine").unwrap();
        let misnamed = object_path(&store, &orphan).with_file_name("0".repeat(62));
        std::fs::write(&misnamed, "not what the name says").unwrap();

        let fresh = plan(&mut store, &GcOptions::default()).unwrap();
        assert!(fresh.reclaimable.is_empty(), "{:?}", fresh.reclaimable);
        assert!(fresh.protected_bytes > 0);
        assert_eq!(fresh.unknown, ["objects/sha256/zz"]);
        age(&store);

        let old = plan(&mut store, &defaults()).unwrap();
        let paths: Vec<_> = old
            .reclaimable
            .iter()
            .map(|item| item.relpath.clone())
            .collect();
        assert_eq!(paths.len(), 2, "{paths:?}");
        assert!(
            old.reclaimable
                .iter()
                .all(|item| item.class == RetentionClass::Orphan)
        );
        let report = apply(&mut store, &old.digest, &defaults()).unwrap();
        // A file that does not hash to its name is not reclaimed.
        assert_eq!(report.reclaimed.len(), 1);
        assert_eq!(report.skipped[0].1, "corrupt_object");
        assert!(misnamed.exists());
        assert!(stray_dir.join("notes.txt").exists());
        assert!(!object_path(&store, &orphan).exists());
    }

    /// State that changes between plan and apply wins: newly rooted source is
    /// skipped, never removed.
    #[test]
    fn a_stale_plan_skips_what_became_rooted() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let two = captured(
            &mut store,
            &request(
                source.path(),
                "op-2",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let report = apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(report.entities.is_empty(), "{:?}", report.entities);
        assert_eq!(
            report
                .reclaimed
                .iter()
                .filter(|item| item.kind == ItemKind::Object)
                .map(|item| item.class)
                .collect::<Vec<_>>(),
            [RetentionClass::Receipt]
        );
        assert_eq!(report.skipped.len(), 9, "{:?}", report.skipped);
        assert_reconstructs(&store, &two);
    }

    #[test]
    fn apply_needs_the_archive_to_itself_and_a_current_plan() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        crate::collaboration_archive::put_object(&store, b"orphan").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        {
            let _reader = archive_use(&store).unwrap();
            assert_eq!(
                apply(&mut store, &plan.digest, &defaults())
                    .unwrap_err()
                    .code(),
                "archive_in_use"
            );
        }
        assert_eq!(
            apply(&mut store, &"0".repeat(64), &defaults())
                .unwrap_err()
                .code(),
            "unknown_plan"
        );
        let set_created = |store: &mut CollaborationStore, ms: i64| {
            store
                .connection()
                .execute(
                    "UPDATE gc_plans SET created_ms = ?2 WHERE digest = ?1",
                    rusqlite::params![plan.digest, ms],
                )
                .unwrap();
        };
        set_created(&mut store, now_ms() - PLAN_TTL_MS - 1);
        assert_eq!(
            apply(&mut store, &plan.digest, &defaults())
                .unwrap_err()
                .code(),
            "stale_plan"
        );
        set_created(&mut store, now_ms());
        apply(&mut store, &plan.digest, &defaults()).unwrap();
    }

    #[test]
    fn a_capture_without_an_outcome_blocks_reclamation_until_recovered() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        crate::collaboration_archive::put_object(&store, b"orphan").unwrap();
        let hooks = Hooks {
            fault: Some(FaultPoint::DuringCopy(1)),
            ..Hooks::default()
        };
        capture_with(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
            &hooks,
        )
        .unwrap_err();
        age(&store);
        let blocked = plan(&mut store, &defaults()).unwrap();
        assert_eq!(blocked.blockers[0].kind, "unrecovered_capture");
        assert!(blocked.reclaimable.is_empty());
        assert!(blocked.next_action.contains("recover"));
        recover(&mut store).unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        assert!(plan.blockers.is_empty(), "{:?}", plan.blockers);
        assert!(!plan.reclaimable.is_empty());
    }

    /// T45: apply fails part way (a full disk, say). The decision is durable,
    /// nothing retained is lost, a capture of the same content meanwhile is
    /// honoured, and resume finishes the rest.
    #[test]
    fn a_failure_mid_apply_resumes_without_losing_retained_source() {
        let host = tempfile::tempdir().unwrap();
        let (one_repo, one_base, one_result) = repo("one");
        let (two_repo, two_base, two_result) = repo("two");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                one_repo.path(),
                "op-1",
                &one_base,
                &one_result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let kept = captured(
            &mut store,
            &request(
                two_repo.path(),
                "op-2",
                &two_base,
                &two_result,
                RetentionBoundary::UntilReleased,
            ),
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let hooks = GcHooks {
            fail_after_moves: Some(3),
            ..GcHooks::default()
        };
        assert_eq!(
            apply_with(&mut store, &plan.digest, &defaults(), &hooks)
                .unwrap_err()
                .code(),
            "injected"
        );
        assert_reconstructs(&store, &kept);
        age(&store);
        let blocked = super::plan(&mut store, &defaults()).unwrap();
        assert_eq!(blocked.blockers[0].kind, "interrupted_gc");

        // Captured again while the generation is interrupted.
        let again = captured(
            &mut store,
            &request(
                one_repo.path(),
                "op-3",
                &one_base,
                &one_result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let resumed = resume(&mut store, &defaults()).unwrap();
        assert_eq!(resumed.len(), 1);
        assert!(resumed[0].restored > 0, "{resumed:?}");
        assert_reconstructs(&store, &kept);
        assert_reconstructs(&store, &again);
        age(&store);
        assert!(
            super::plan(&mut store, &defaults())
                .unwrap()
                .blockers
                .is_empty()
        );
    }

    /// A capture that starts while apply holds the archive waits, then writes
    /// its objects afresh: it can never name an object being removed.
    #[test]
    fn a_capture_racing_an_apply_waits_and_keeps_its_source() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();

        let racer = Arc::new(Mutex::new(None));
        let started = Arc::clone(&racer);
        let (host_path, repo_path) = (host.path().to_path_buf(), source.path().to_path_buf());
        let (b, r) = (base.clone(), result.clone());
        let hooks = GcHooks {
            after_moves: Some((
                2,
                Box::new(move || {
                    let (host_path, repo_path, b, r) =
                        (host_path.clone(), repo_path.clone(), b.clone(), r.clone());
                    *started.lock().unwrap() = Some(std::thread::spawn(move || {
                        let mut store = open(&host_path);
                        captured(
                            &mut store,
                            &request(&repo_path, "op-2", &b, &r, RetentionBoundary::UntilReleased),
                        )
                    }));
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }),
            )),
            ..GcHooks::default()
        };
        let report = apply_with(&mut store, &plan.digest, &defaults(), &hooks).unwrap();
        let receipt = racer.lock().unwrap().take().unwrap().join().unwrap();
        let removed = report
            .reclaimed
            .iter()
            .filter(|item| item.kind == ItemKind::Object)
            .count();
        assert_eq!(removed, 10);
        assert_reconstructs(&store, &receipt);
    }

    /// The archive refreshes an object a capture reuses, so an old orphan
    /// that a capture is about to name is inside the grace period again.
    #[test]
    fn reusing_an_object_restarts_its_grace_period() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let digest = crate::collaboration_archive::put_object(&store, b"reused").unwrap();
        let path = object_path(&store, &digest);
        let two_days_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(172_800);
        std::fs::File::open(&path)
            .unwrap()
            .set_modified(two_days_ago)
            .unwrap();
        assert_eq!(
            plan(&mut store, &GcOptions::default())
                .unwrap()
                .reclaimable
                .len(),
            1
        );
        crate::collaboration_archive::put_object(&store, b"reused").unwrap();
        assert!(
            plan(&mut store, &GcOptions::default())
                .unwrap()
                .reclaimable
                .is_empty()
        );
    }

    /// Reconstruction holds the archive shared, so it waits for an apply
    /// instead of reading a half-removed snapshot.
    #[test]
    fn a_reader_waits_for_an_apply_to_finish() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        let receipt = captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let exclusive = try_exclusive(&store).unwrap().unwrap();
        let (done, finished) = std::sync::mpsc::channel();
        let host_path = host.path().to_path_buf();
        let id = receipt.result.clone();
        let reader = std::thread::spawn(move || {
            let store = open(&host_path);
            let dest = tempfile::tempdir().unwrap();
            let result = reconstruct(&store, &id, &dest.path().join("tree")).map(|_| ());
            done.send(()).unwrap();
            result
        });
        assert!(
            finished
                .recv_timeout(std::time::Duration::from_millis(400))
                .is_err(),
            "the reader did not wait"
        );
        drop(exclusive);
        reader.join().unwrap().unwrap();
    }

    /// Advisory capture never waits for a reclamation (#660): while an apply
    /// holds the archive, `try_capture` steps aside, and it captures once the
    /// apply is done.
    #[test]
    fn a_non_blocking_capture_steps_aside_for_an_apply() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        let request = request(
            source.path(),
            "op-1",
            &base,
            &result,
            RetentionBoundary::UntilReleased,
        );
        let exclusive = try_exclusive(&store).unwrap().unwrap();
        assert!(
            crate::collaboration_capture::try_capture(&mut store, &request)
                .unwrap()
                .is_none()
        );
        drop(exclusive);
        assert!(matches!(
            crate::collaboration_capture::try_capture(&mut store, &request).unwrap(),
            Some(CaptureOutcome::Acknowledged(_))
        ));
    }

    /// Grace is never shorter than a plan's lifetime.
    #[test]
    fn a_grace_shorter_than_a_plan_is_refused() {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        for grace_ms in [-1, 0, PLAN_TTL_MS - 1] {
            assert_eq!(
                plan(&mut store, &GcOptions { grace_ms })
                    .unwrap_err()
                    .code(),
                "invalid_grace"
            );
        }
    }

    /// An index entry that appears after the plan keeps what it names, even
    /// when file times say otherwise; it is not marked, and stays whole.
    #[test]
    fn an_entry_created_after_the_plan_keeps_what_it_names() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, _) = repo("x");
        let mut store = open(host.path());
        let shared = crate::collaboration_archive::put_object(&store, b"x shared b\n").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        assert_eq!(objects(&plan).len(), 1);
        let snapshot =
            crate::collaboration_archive::retain_snapshot(&mut store, source.path(), &base)
                .unwrap();
        // As if the clock or file times were unreliable.
        age(&store);
        let report = apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(
            report
                .skipped
                .iter()
                .any(|(item, reason)| *reason == "named_by_index"
                    && item.relpath == object_relpath(&shared)),
            "{:?}",
            report.skipped
        );
        assert!(intact(&store, &shared));
        let dest = tempfile::tempdir().unwrap();
        reconstruct(&store, &snapshot.snapshot_id, &dest.path().join("tree")).unwrap();
    }

    /// A symlinked directory is reported as unknown and never followed.
    #[test]
    fn symlinked_directories_are_never_followed() {
        let outside = tempfile::tempdir().unwrap();
        let victim_name = "1".repeat(62);
        std::fs::write(outside.path().join(&victim_name), "not the store's").unwrap();
        std::fs::write(outside.path().join(".object-x"), "not the store's").unwrap();
        for link in ["objects/sha256/ab", "objects/sha256", "spool/archive"] {
            let host = tempfile::tempdir().unwrap();
            let mut store = open(host.path());
            crate::collaboration_archive::put_object(&store, b"keeps dirs").unwrap();
            let path = store.project_dir().join(link);
            if path.exists() {
                std::fs::remove_dir_all(&path).unwrap();
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::os::unix::fs::symlink(outside.path(), &path).unwrap();
            age(&store);
            let plan = plan(&mut store, &defaults()).unwrap();
            assert!(
                plan.unknown.contains(&link.to_string()),
                "{link}: {:?}",
                plan.unknown
            );
            assert!(
                plan.reclaimable
                    .iter()
                    .all(|item| !item.relpath.starts_with(link)),
                "{link}: {:?}",
                plan.reclaimable
            );
            if !plan.reclaimable.is_empty() {
                apply(&mut store, &plan.digest, &defaults()).unwrap();
            }
            assert!(outside.path().join(&victim_name).exists(), "{link}");
            assert!(outside.path().join(".object-x").exists(), "{link}");
        }
        // A pin never hashes through a link either.
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let digest = ObjectDigest::of(b"not the store's");
        let path = object_path(&store, &digest);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(outside.path().join(&victim_name), &path).unwrap();
        assert_eq!(
            pin_object(&mut store, PinClass::CitedEvidence, &digest, "t", None)
                .unwrap_err()
                .code(),
            "not_retained"
        );
    }

    /// Resume keeps whichever copy matches its name: a corrupt original
    /// written after the interruption is set aside, and the good trashed
    /// copy is put back for the receipt that now relies on it.
    #[test]
    fn resume_keeps_the_copy_that_matches_its_name() {
        use std::os::unix::fs::PermissionsExt;

        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let hooks = GcHooks {
            fail_after_moves: Some(objects(&plan).len()),
            ..GcHooks::default()
        };
        apply_with(&mut store, &plan.digest, &defaults(), &hooks).unwrap_err();
        // Captured again: every moved object is written afresh.
        let again = captured(
            &mut store,
            &request(
                source.path(),
                "op-2",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let digest = ObjectDigest::of(b"x shared b\n");
        let original = object_path(&store, &digest);
        std::fs::set_permissions(&original, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::fs::write(&original, "damaged after the interruption").unwrap();

        resume(&mut store, &defaults()).unwrap();
        assert!(intact(&store, &digest));
        let mut aside = original.file_name().unwrap().to_os_string();
        aside.push(".corrupt-1-original");
        assert!(original.with_file_name(aside).exists());
        assert_reconstructs(&store, &again);
    }

    /// A receipt answered again never claims retained source it no longer has.
    #[test]
    fn a_receipt_reports_release_and_reclamation() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        let request = request(
            source.path(),
            "op-1",
            &base,
            &result,
            RetentionBoundary::UntilReleased,
        );
        assert_eq!(captured(&mut store, &request).status, "retained_local");
        release_retention(&mut store, "op-1").unwrap();
        assert_eq!(captured(&mut store, &request).status, "released");
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert_eq!(captured(&mut store, &request).status, "reclaimed");
    }

    /// A lock file goes only while GC holds its flock, and only for an
    /// operation no retry can resume.
    #[test]
    fn lock_files_go_only_when_held_by_gc_and_not_retryable() {
        let host = tempfile::tempdir().unwrap();
        let (source, base, result) = repo("x");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                source.path(),
                "op-1",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let hooks = Hooks {
            fault: Some(FaultPoint::DuringCopy(0)),
            ..Hooks::default()
        };
        capture_with(
            &mut store,
            &request(
                source.path(),
                "op-2",
                &base,
                &result,
                RetentionBoundary::UntilReleased,
            ),
            &hooks,
        )
        .unwrap_err();
        recover(&mut store).unwrap(); // op-2 is now `failed`: retryable.
        let lock = crate::collaboration_capture::locks_dir(&store).join("op-1.lock");
        let held = open_lock_file(&lock).unwrap();
        held.lock().unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let locks: Vec<_> = plan
            .reclaimable
            .iter()
            .filter(|item| item.kind == ItemKind::OperationLock)
            .map(|item| item.relpath.as_str())
            .collect();
        assert_eq!(locks, ["spool/capture/op-1.lock"]);
        let report = apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(
            report
                .skipped
                .iter()
                .any(|(_, reason)| *reason == "lock_held")
        );
        assert!(lock.exists());
        assert!(
            crate::collaboration_capture::locks_dir(&store)
                .join("op-2.lock")
                .exists()
        );
        drop(held);
        age(&store);
        let plan = super::plan(&mut store, &defaults()).unwrap();
        apply(&mut store, &plan.digest, &defaults()).unwrap();
        assert!(!lock.exists());
    }

    const STALL_CHILD: &str = "AETHYME_GC_STALL_CHILD";

    #[test]
    #[ignore = "child process of a_killed_apply_is_resumed"]
    fn gc_child_stalls_mid_apply() {
        let Some(spec) = std::env::var_os(STALL_CHILD) else {
            return;
        };
        let spec = spec.to_string_lossy().into_owned();
        let (host, digest) = spec.split_once('\n').unwrap();
        let mut store = open(Path::new(host));
        let hooks = GcHooks {
            stall_after_moves: Some(4),
            ..GcHooks::default()
        };
        apply_with(&mut store, digest, &defaults(), &hooks).unwrap();
    }

    /// An apply killed between moves leaves a durable generation that resume
    /// finishes; live receipts are untouched throughout.
    #[test]
    fn a_killed_apply_is_resumed() {
        let host = tempfile::tempdir().unwrap();
        let (one_repo, one_base, one_result) = repo("one");
        let (two_repo, two_base, two_result) = repo("two");
        let mut store = open(host.path());
        captured(
            &mut store,
            &request(
                one_repo.path(),
                "op-1",
                &one_base,
                &one_result,
                RetentionBoundary::UntilReleased,
            ),
        );
        let kept = captured(
            &mut store,
            &request(
                two_repo.path(),
                "op-2",
                &two_base,
                &two_result,
                RetentionBoundary::UntilReleased,
            ),
        );
        release_retention(&mut store, "op-1").unwrap();
        age(&store);
        let plan = plan(&mut store, &defaults()).unwrap();
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "collaboration_gc::tests::gc_child_stalls_mid_apply",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(
                STALL_CHILD,
                format!("{}\n{}", host.path().display(), plan.digest),
            )
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            if line.unwrap().contains("stalled") {
                break;
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();

        assert_reconstructs(&store, &kept);
        age(&store);
        assert_eq!(
            super::plan(&mut store, &defaults()).unwrap().blockers[0].kind,
            "interrupted_gc"
        );
        let resumed = resume(&mut store, &defaults()).unwrap();
        // Lock files are unlinked before the generation, so only objects remain.
        assert_eq!(resumed[0].removed, objects(&plan).len(), "{resumed:?}");
        assert_reconstructs(&store, &kept);
        age(&store);
        let after = super::plan(&mut store, &defaults()).unwrap();
        assert!(
            after.blockers.is_empty() && objects(&after).is_empty(),
            "{after:?}"
        );
    }
}
