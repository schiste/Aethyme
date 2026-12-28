//! Crash-safe local capture: intent, retained source, record and receipt
//! (#658, plan §6.4, §10.1 CAP, §10.9; D09, D18, D20, D26; INV01).
//!
//! | State | Durable point | After a crash |
//! |---|---|---|
//! | `intent` | Operation row, request digest, byte reservation and a `capture_intent` retention root, in one short transaction. | Retry the same operation, or [`abort`]. Nothing is promised yet. |
//! | `copying` | The archive copies and verifies source (#657); each object is flushed before it is published. | Copied objects are orphans the intent root protects; a retry reuses them. |
//! | `sealed` | Every object is published and indexed; the lineage record ID is on the operation row. | A retry commits without reading the source again, so it completes even if the contributor's repository is gone. |
//! | `committed` | One transaction: receipt row, `contribution` retention root, released intent root, outbox row. | The contribution is recoverable; a retry answers with the same receipt. |
//! | `acknowledged` | Set after the receipt is built for the caller. | Identical to `committed` for every reader; a lost acknowledgement changes nothing. |
//!
//! Failures end the operation in a state that says what a retry can do:
//! `incomplete` (the source was missing or did not match: a fuller clone may
//! succeed), `failed` (a local error such as a full disk: retry), `refused`
//! (nothing a retry changes), or `aborted` (explicit). Only the first two are
//! retried by calling [`capture`] again with the same operation.
//!
//! - **The operation ID is the retry key.** The same ID with the same
//!   request returns the same receipt; the same ID with a different request
//!   is refused. One worker at a time holds a lock file per operation, so
//!   concurrent deliveries of one operation produce exactly one receipt, and
//!   [`recover`] can tell a dead worker from a live one.
//! - **A different ID for the same content** is a separate operation with its
//!   own receipt, retention root and outbox row, naming the same contribution
//!   (the lineage record ID is content-derived). Releasing one operation's
//!   root never removes source another still roots.
//! - **No cross-store transaction.** Objects are published before the commit
//!   transaction that names them; a crash in between leaves orphans, never a
//!   receipt without bytes. Nothing touches `broker.db`, and the outbox row is
//!   only a local intent to tell someone: no delivery is implied (D26).
//! - **Capture is separate from submit.** Nothing here runs from, or changes
//!   the verdict of, legacy submit (integration is #660).
//!
//! **Contract for reclamation (#659).** An archive object may be reclaimed
//! only when no unreleased `retention_roots` row reaches it (a
//! `capture_intent` root protects everything an operation in `intent`,
//! `copying` or `sealed` may have written, including unindexed orphans), no
//! operation is in one of those states, and the operation's lock file is not
//! held.

use crate::collaboration_archive::{
    ArchiveError, CommitOid, ObjectDigest, RetainedContribution, git as archive_git, has_object,
    put_object, read_object, refuse_partial_clone,
};
use crate::collaboration_state::{CollaborationStateError, CollaborationStore};
use crate::file_lock::{ExclusiveFileLock, open_lock_file};
use aethyme_contracts::experimental_v0::canonical_json::{Object, Value};
use aethyme_contracts::experimental_v0::{
    FieldKind, FieldSpec, Record, RecordId, RecordSchema, SourceSnapshotId,
};
use rusqlite::{OptionalExtension, TransactionBehavior};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

#[cfg(test)]
macro_rules! fault {
    ($hooks:expr, $point:expr) => {
        $hooks.hit($point)?
    };
}

#[cfg(not(test))]
macro_rules! fault {
    ($hooks:expr, $point:expr) => {
        $hooks.hit(())?
    };
}

mod abort;
mod begin;
mod capture;
mod commit;
mod errors;
mod locked;
mod operation;
mod policy;
mod receipt;
mod recovery;
mod release;
mod retention;
mod rows;
mod space;

pub use abort::abort;
use abort::stored_request;
use begin::begin;
use begin::now_ms;
use begin::record_id;
use begin::snapshot_id;
use capture::acknowledge;
use capture::answer;
pub use capture::capture;
pub use capture::try_capture;
use commit::archive_failure;
use commit::commit;
use commit::is_refusal;
use commit::receipt_record;
pub use errors::CaptureError;
use locked::capture_locked;
pub(crate) use locked::capture_with;
use locked::commit_or_fail;
use operation::archive_use;
use operation::lock_operation;
pub(crate) use operation::locks_dir;
use receipt::CaptureReleaseBinding;
use receipt::object;
pub use receipt::receipt;
use receipt::text;
pub use recovery::RecoveryReport;
use recovery::reap_crashed;
pub use recovery::recover;
pub use release::release_retention;
#[cfg(test)]
use rows::MAX_DETAIL_BYTES;
use rows::OperationRow;
use rows::bounded;
use rows::load_operation;
use rows::set_state;
use space::Begun;
use space::estimate_bytes;
use space::free_bytes;
use space::preflight_failure;

pub const CAPTURE_RECEIPT_SCHEMA_NAME: &str = "aethyme.capture-receipt/experimental-v0";

const fn field(name: &'static str, kind: FieldKind) -> FieldSpec {
    FieldSpec {
        name,
        required: true,
        kind,
        capability: None,
    }
}

/// A local capture receipt. It names the operation, the contribution and its
/// two snapshots, what the receipt promises and for how long.
pub static CAPTURE_RECEIPT_SCHEMA: RecordSchema = RecordSchema {
    name: CAPTURE_RECEIPT_SCHEMA_NAME,
    fields: &[
        field("operation", FieldKind::String),
        field("status", FieldKind::String),
        field("durability", FieldKind::String),
        field("contribution", FieldKind::String),
        field("base", FieldKind::String),
        field("result", FieldKind::String),
        field("retention", FieldKind::Opaque),
    ],
    capabilities: &[],
};

/// Free space a capture must leave on the store's filesystem after its own
/// and every active reservation.
pub const RESERVATION_FLOOR_BYTES: u64 = 256 * 1024 * 1024;

/// Added to each estimate for manifests, records and filesystem overhead.
const RESERVATION_OVERHEAD_BYTES: u64 = 1024 * 1024;

/// The retry key of one capture. Opaque: 1-128 ASCII letters, digits, `.`,
/// `_`, `:` or `-`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct OperationId(String);

/// Whether a failed capture may stop the workflow that asked for it. Only
/// recorded here: #660 decides what each policy does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CapturePolicy {
    Advisory,
    Required,
}

/// How long acknowledged source is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RetentionBoundary {
    /// Until an explicit release (#659).
    UntilReleased,
    /// Until this time (milliseconds since the Unix epoch).
    UntilMs(i64),
}

/// One capture request. The repository is a locator, not part of identity:
/// the commits are.
#[derive(Debug, Clone)]
pub struct CaptureRequest {
    pub operation_id: OperationId,
    pub repository: PathBuf,
    pub base: CommitOid,
    pub result: CommitOid,
    pub policy: CapturePolicy,
    pub retention: RetentionBoundary,
}

/// What an acknowledged capture promises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CaptureReceipt {
    pub operation_id: OperationId,
    /// `retained_local` while a live retention root holds the contribution:
    /// the bytes and record survived the store's durability profile on this
    /// host (never an off-host promise). `released` once the operation's
    /// root is released or past its boundary, and `reclaimed` once
    /// reclamation (#659) removed its source; neither still promises source.
    pub status: &'static str,
    /// The store's receipt label: `local_durable` only on the supported
    /// profile, `local_unverified` otherwise.
    pub durability: String,
    /// The contribution's lineage record ID.
    pub contribution: RecordId,
    pub base: SourceSnapshotId,
    pub result: SourceSnapshotId,
    pub retention: RetentionBoundary,
    /// The ID of the receipt record stored in the archive.
    pub receipt_record_id: RecordId,
}

/// The outcome of a capture that did not fail locally.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CaptureOutcome {
    Acknowledged(CaptureReceipt),
    /// The source was missing or did not match. Nothing was promised; a retry
    /// with the same operation, from a fuller clone, may succeed.
    Incomplete {
        operation_id: OperationId,
        code: String,
        detail: String,
    },
}

/// What [`recover`] did with one operation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Recovery {
    pub operation_id: OperationId,
    pub from: String,
    pub to: String,
}

/// The exact contribution root released for a committed capture operation.
/// Other roots may still retain the same source objects.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RetentionRelease {
    pub operation_id: OperationId,
    pub receipt_record_id: RecordId,
    pub released_now: bool,
}

/// Where a test stops a capture as if the process had died there.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    AfterIntent,
    /// Before the n-th blob of the base snapshot is copied.
    DuringCopy(usize),
    /// Every object is published, before the operation is marked sealed.
    AfterCopy,
    AfterSealed,
    /// Inside the commit transaction, before it commits.
    BeforeCommit,
    /// The transaction committed; the caller never hears back.
    AfterCommit,
    /// The disk fills while the n-th blob is copied.
    NoSpaceDuringCopy(usize),
}

/// Test seams. Production passes the default.
#[cfg(test)]
pub(crate) type BeforeCopyWriteCallback = Box<dyn Fn(&CommitOid, u64) + Send + Sync>;

#[cfg(test)]
pub(crate) type CopyErrorCallback = Box<dyn Fn(&ArchiveError) + Send + Sync>;

#[derive(Default)]
pub(crate) struct Hooks {
    #[cfg(test)]
    pub fault: Option<FaultPoint>,
    /// Pause immediately before copying a blob of a chosen retained commit.
    #[cfg(test)]
    pub before_copy_write: Option<BeforeCopyWriteCallback>,
    /// Observe and optionally pause after a real archive copy I/O error.
    #[cfg(test)]
    pub on_copy_error: Option<CopyErrorCallback>,
    /// Free bytes to report instead of asking the filesystem.
    pub free_bytes: Option<u64>,
}

impl Hooks {
    #[cfg(test)]
    fn hit(&self, point: FaultPoint) -> Result<(), CaptureError> {
        if self.fault == Some(point) {
            return Err(CaptureError::Injected(point));
        }
        Ok(())
    }

    #[cfg(not(test))]
    #[inline]
    fn hit(&self, _point: ()) -> Result<(), CaptureError> {
        Ok(())
    }
}

/// Hold `operation_id`'s lock, as a concurrent capture would.
#[cfg(test)]
pub(crate) fn hold_operation_lock(
    store: &CollaborationStore,
    operation_id: &OperationId,
) -> Option<ExclusiveFileLock> {
    lock_operation(store, operation_id, true).unwrap()
}

#[cfg(test)]
fn store_spool_hint() -> PathBuf {
    PathBuf::from("spool/archive")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::collaboration_archive::{pin_commit, reconstruct};
    use crate::collaboration_state::{CollaborationRoot, ProjectKey};
    use std::io::BufRead;
    use std::process::Command;

    #[test]
    fn sensitive_capture_error_codes_distinguish_quarantine_from_other_errors() {
        assert_eq!(
            CaptureError::Sensitive(crate::collaboration_sensitive::SensitiveError::Quarantined)
                .code(),
            "quarantined"
        );
        assert_eq!(
            CaptureError::Sensitive(crate::collaboration_sensitive::SensitiveError::Mismatch)
                .code(),
            "sensitive_response"
        );
    }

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
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    /// A repository with a base commit and a result commit on top of it.
    fn repo() -> (tempfile::TempDir, CommitOid, CommitOid) {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path();
        git_in(repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("a.txt"), "base a\n").unwrap();
        std::fs::write(repo.join("b.txt"), "base b\n").unwrap();
        git_in(repo, &["add", "-A"]);
        git_in(repo, &["commit", "-qm", "base"]);
        let base = pin_commit(repo, "HEAD").unwrap();
        std::fs::write(repo.join("a.txt"), "result a\n").unwrap();
        std::fs::write(repo.join("c.txt"), "result c\n").unwrap();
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

    fn request(repo: &Path, id: &str, base: &CommitOid, result: &CommitOid) -> CaptureRequest {
        CaptureRequest {
            operation_id: OperationId::parse(id).unwrap(),
            repository: repo.to_path_buf(),
            base: base.clone(),
            result: result.clone(),
            policy: CapturePolicy::Advisory,
            retention: RetentionBoundary::UntilReleased,
        }
    }

    fn acknowledged(outcome: CaptureOutcome) -> CaptureReceipt {
        match outcome {
            CaptureOutcome::Acknowledged(receipt) => receipt,
            other => panic!("expected a receipt, got {other:?}"),
        }
    }

    fn faulted(fault: FaultPoint) -> Hooks {
        Hooks {
            fault: Some(fault),
            ..Hooks::default()
        }
    }

    fn count(store: &mut CollaborationStore, sql: &str) -> i64 {
        store
            .connection()
            .query_row(sql, [], |row| row.get(0))
            .unwrap()
    }

    fn state(store: &mut CollaborationStore, id: &str) -> String {
        store
            .connection()
            .query_row(
                "SELECT state FROM capture_operations WHERE operation_id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn live_roots(store: &mut CollaborationStore, kind: &str) -> i64 {
        store
            .connection()
            .query_row(
                "SELECT count(*) FROM retention_roots WHERE kind = ?1 AND released_ms IS NULL",
                [kind],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// INV01: every acknowledged receipt rebuilds both ends from the archive.
    fn assert_reconstructs(store: &CollaborationStore, receipt: &CaptureReceipt) {
        for id in [&receipt.base, &receipt.result] {
            let dest = tempfile::tempdir().unwrap();
            let rebuilt = reconstruct(store, id, &dest.path().join("tree")).unwrap();
            assert_eq!(&rebuilt.id(), id);
        }
    }

    /// The receipt a clean run produces for this operation; deterministic.
    fn reference_receipt(
        repo: &Path,
        id: &str,
        base: &CommitOid,
        result: &CommitOid,
    ) -> CaptureReceipt {
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        acknowledged(capture(&mut store, &request(repo, id, base, result)).unwrap())
    }

    #[test]
    fn operation_ids_are_opaque_retry_keys() {
        for good in ["a", "cap-0f", "op:1.2_3", &"x".repeat(128)] {
            assert!(OperationId::parse(good).is_ok(), "{good}");
        }
        for bad in ["", "a b", "a/b", "é", &"x".repeat(129)] {
            assert_eq!(
                OperationId::parse(bad).unwrap_err().code(),
                "invalid_operation_id"
            );
        }
        let minted = OperationId::mint().unwrap();
        assert!(minted.as_str().starts_with("cap-") && minted.as_str().len() == 36);
        assert_ne!(minted, OperationId::mint().unwrap());
    }

    #[test]
    fn a_capture_commits_receipt_root_and_outbox_together() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let receipt = acknowledged(
            capture(&mut store, &request(repo.path(), "op-1", &base, &result)).unwrap(),
        );
        assert_eq!(receipt.status, "retained_local");
        assert_eq!(receipt.durability, store.durability().receipt_label());
        assert_eq!(receipt.retention, RetentionBoundary::UntilReleased);
        assert_eq!(state(&mut store, "op-1"), "acknowledged");
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_receipts"),
            1
        );
        assert_eq!(count(&mut store, "SELECT count(*) FROM outbox"), 1);
        assert_eq!(live_roots(&mut store, "contribution"), 1);
        assert_eq!(
            live_roots(&mut store, "capture_intent"),
            0,
            "the intent root is released"
        );
        assert_eq!(
            count(
                &mut store,
                "SELECT COALESCE(SUM(reserved_bytes), 0) FROM capture_operations
                 WHERE state IN ('intent', 'copying', 'sealed')"
            ),
            0,
            "no reservation outlives its capture"
        );
        assert_reconstructs(&store, &receipt);

        // T10: the contributor's repository is gone; the receipt still holds.
        drop(repo);
        assert_reconstructs(&store, &receipt);
    }

    #[test]
    fn contribution_root_release_requires_exact_committed_receipt_and_is_idempotent() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let captured = acknowledged(
            capture(
                &mut store,
                &request(repo.path(), "op-release", &base, &result),
            )
            .unwrap(),
        );
        let (_epoch, authority_guard) = crate::local_authority::acquire(&mut store).unwrap();
        drop(authority_guard);

        let wrong = RecordId::parse(&format!("sha256:{}", "0".repeat(64))).unwrap();
        assert!(matches!(
            release_retention(&mut store, &captured.operation_id, &wrong),
            Err(CaptureError::ConfirmationMismatch { .. })
        ));
        assert_eq!(live_roots(&mut store, "contribution"), 1);

        let released = release_retention(
            &mut store,
            &captured.operation_id,
            &captured.receipt_record_id,
        )
        .unwrap();
        assert!(released.released_now);
        assert_eq!(released.receipt_record_id, captured.receipt_record_id);
        assert_eq!(live_roots(&mut store, "contribution"), 0);

        let repeated = release_retention(
            &mut store,
            &captured.operation_id,
            &captured.receipt_record_id,
        )
        .unwrap();
        assert!(!repeated.released_now);
        assert_eq!(live_roots(&mut store, "contribution"), 0);
    }

    #[test]
    fn contribution_root_release_refuses_missing_or_uncommitted_receipts() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let request = request(repo.path(), "op-pending", &base, &result);
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterIntent)).unwrap_err();
        let (_epoch, authority_guard) = crate::local_authority::acquire(&mut store).unwrap();
        drop(authority_guard);
        let confirmation = RecordId::parse(&format!("sha256:{}", "1".repeat(64))).unwrap();

        assert!(matches!(
            release_retention(&mut store, &request.operation_id, &confirmation),
            Err(CaptureError::NoCommittedReceipt { .. })
        ));
        assert!(matches!(
            release_retention(
                &mut store,
                &OperationId::parse("missing-operation").unwrap(),
                &confirmation,
            ),
            Err(CaptureError::UnknownOperation { .. })
        ));
        assert_eq!(live_roots(&mut store, "capture_intent"), 1);
    }

    #[test]
    fn a_retry_returns_the_same_receipt_and_a_changed_request_is_refused() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let first = acknowledged(
            capture(&mut store, &request(repo.path(), "op-1", &base, &result)).unwrap(),
        );
        let again = acknowledged(
            capture(&mut store, &request(repo.path(), "op-1", &base, &result)).unwrap(),
        );
        assert_eq!(first, again);
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_receipts"),
            1
        );
        assert_eq!(count(&mut store, "SELECT count(*) FROM outbox"), 1);

        let mut changed = request(repo.path(), "op-1", &base, &result);
        changed.retention = RetentionBoundary::UntilMs(1);
        assert_eq!(
            capture(&mut store, &changed).unwrap_err().code(),
            "conflicting_operation"
        );
        // The repository path is a locator, not part of the request.
        let moved = request(Path::new("/elsewhere"), "op-1", &base, &result);
        assert_eq!(acknowledged(capture(&mut store, &moved).unwrap()), first);
    }

    /// A second operation for the same content is its own receipt and root,
    /// naming the same contribution.
    #[test]
    fn another_operation_for_the_same_content_names_the_same_contribution() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let one = acknowledged(
            capture(&mut store, &request(repo.path(), "op-1", &base, &result)).unwrap(),
        );
        let two = acknowledged(
            capture(&mut store, &request(repo.path(), "op-2", &base, &result)).unwrap(),
        );
        assert_eq!(one.contribution, two.contribution);
        assert_ne!(one.receipt_record_id, two.receipt_record_id);
        assert_eq!(live_roots(&mut store, "contribution"), 2);
        assert_eq!(count(&mut store, "SELECT count(*) FROM outbox"), 2);
    }

    /// T08: a crash at every state boundary recovers to the receipt a clean
    /// run produces, exactly once, with its bytes.
    #[test]
    fn a_crash_at_every_boundary_recovers_to_one_receipt_with_its_bytes() {
        let (repo, base, result) = repo();
        let reference = reference_receipt(repo.path(), "op-1", &base, &result);
        for fault in [
            FaultPoint::AfterIntent,
            FaultPoint::DuringCopy(0),
            FaultPoint::DuringCopy(1),
            FaultPoint::AfterCopy,
            FaultPoint::AfterSealed,
            FaultPoint::BeforeCommit,
            FaultPoint::AfterCommit,
        ] {
            let host = tempfile::tempdir().unwrap();
            let request = request(repo.path(), "op-1", &base, &result);
            {
                let mut store = open(host.path());
                let error = capture_with(&mut store, &request, &faulted(fault)).unwrap_err();
                assert_eq!(error.code(), "injected", "{fault:?}");
                let interrupted = state(&mut store, "op-1");
                if matches!(interrupted.as_str(), "intent" | "copying" | "sealed") {
                    assert_eq!(
                        live_roots(&mut store, "capture_intent"),
                        1,
                        "{fault:?}: an in-flight capture protects what it wrote"
                    );
                }
                // A receipt exists exactly when the commit landed.
                assert_eq!(
                    receipt(&mut store, &request.operation_id)
                        .unwrap()
                        .is_some(),
                    fault == FaultPoint::AfterCommit,
                    "{fault:?}"
                );
            }
            // Restart: recover, then deliver the same request again.
            let mut store = open(host.path());
            recover(&mut store).unwrap();
            assert!(
                !matches!(
                    state(&mut store, "op-1").as_str(),
                    "intent" | "copying" | "sealed"
                ),
                "{fault:?}: recovery leaves nothing in flight"
            );
            let receipt = acknowledged(capture(&mut store, &request).unwrap());
            assert_eq!(receipt, reference, "{fault:?}");
            assert_eq!(
                count(&mut store, "SELECT count(*) FROM capture_receipts"),
                1
            );
            assert_eq!(
                count(&mut store, "SELECT count(*) FROM outbox"),
                1,
                "{fault:?}"
            );
            assert_eq!(live_roots(&mut store, "contribution"), 1, "{fault:?}");
            assert_eq!(live_roots(&mut store, "capture_intent"), 0, "{fault:?}");
            assert_reconstructs(&store, &receipt);
        }
    }

    /// Sealed means retained: recovery commits it even after the
    /// contributor's repository is deleted.
    #[test]
    fn a_sealed_capture_commits_after_its_source_is_gone() {
        let (repo, base, result) = repo();
        let reference = reference_receipt(repo.path(), "op-1", &base, &result);
        let host = tempfile::tempdir().unwrap();
        let request = request(repo.path(), "op-1", &base, &result);
        let mut store = open(host.path());
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterSealed)).unwrap_err();
        drop(repo);
        let actions = recover(&mut store).unwrap().recovered;
        assert_eq!(actions.len(), 1);
        assert_eq!(
            (actions[0].from.as_str(), actions[0].to.as_str()),
            ("sealed", "committed")
        );
        let receipt = receipt(&mut store, &request.operation_id).unwrap().unwrap();
        assert_eq!(receipt, reference);
        assert_reconstructs(&store, &receipt);

        // The same through a retried delivery instead of recovery.
        let (repo, base, result) = self::repo();
        let host = tempfile::tempdir().unwrap();
        let request = self::request(repo.path(), "op-1", &base, &result);
        let mut store = open(host.path());
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterSealed)).unwrap_err();
        drop(repo);
        let receipt = acknowledged(capture(&mut store, &request).unwrap());
        assert_reconstructs(&store, &receipt);
    }

    /// The commit transaction is idempotent on its own: committing a sealed
    /// operation twice still leaves one receipt, root and outbox row.
    #[test]
    fn committing_twice_adds_nothing() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let request = request(repo.path(), "op-1", &base, &result);
        let mut store = open(host.path());
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterSealed)).unwrap_err();
        let lineage: String = store
            .connection()
            .query_row(
                "SELECT lineage_record_id FROM capture_operations WHERE operation_id = 'op-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let first = commit(&mut store, &request, &lineage, &Hooks::default()).unwrap();
        let second = commit(&mut store, &request, &lineage, &Hooks::default()).unwrap();
        assert_eq!(first, second);
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_receipts"),
            1
        );
        assert_eq!(count(&mut store, "SELECT count(*) FROM outbox"), 1);
        assert_eq!(live_roots(&mut store, "contribution"), 1);
    }

    /// A sealed operation whose retained manifest has gone is not committed.
    #[test]
    fn a_sealed_capture_missing_its_bytes_is_never_committed() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let request = request(repo.path(), "op-1", &base, &result);
        let mut store = open(host.path());
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterSealed)).unwrap_err();
        let result_snapshot: String = store
            .connection()
            .query_row(
                "SELECT result_snapshot FROM retained_contributions",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let digest =
            ObjectDigest::of_snapshot(&SourceSnapshotId::parse(&result_snapshot).unwrap()).hex();
        std::fs::remove_file(
            store
                .project_dir()
                .join("objects/sha256")
                .join(&digest[..2])
                .join(&digest[2..]),
        )
        .unwrap();
        assert_eq!(
            capture(&mut store, &request).unwrap_err().code(),
            "corrupt_receipt"
        );
        assert!(
            receipt(&mut store, &request.operation_id)
                .unwrap()
                .is_none()
        );
        // It can never commit, so it stops protecting and reserving; a retry
        // copies the source again and completes.
        assert_eq!(state(&mut store, "op-1"), "failed");
        assert_eq!(live_roots(&mut store, "capture_intent"), 0);
        let receipt = acknowledged(capture(&mut store, &request).unwrap());
        assert_reconstructs(&store, &receipt);
    }

    /// A receipt from an unsupported filesystem never reads like one from
    /// the supported profile.
    #[test]
    fn an_unsupported_filesystem_labels_its_receipt_differently() {
        let (repo, base, result) = repo();
        let supported = reference_receipt(repo.path(), "op-1", &base, &result);
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        store.set_durability_for_test(crate::collaboration_state::DurabilityProfile {
            filesystem: "exfat".into(),
            local: true,
            journal_mode: "wal".into(),
            synchronous: 2,
            full_fsync: true,
            supported: false,
            limitation: Some("exfat is not a supported filesystem".into()),
        });
        let receipt = acknowledged(
            capture(&mut store, &request(repo.path(), "op-1", &base, &result)).unwrap(),
        );
        assert_eq!(receipt.durability, "local_unverified");
        assert_ne!(receipt.receipt_record_id, supported.receipt_record_id);
        if store_is_supported() {
            assert_eq!(supported.durability, "local_durable");
        }
    }

    fn store_is_supported() -> bool {
        let host = tempfile::tempdir().unwrap();
        open(host.path()).durability().supported
    }

    fn no_rows(store: &mut CollaborationStore) -> bool {
        count(store, "SELECT count(*) FROM capture_operations") == 0
    }

    fn incomplete_code(outcome: CaptureOutcome) -> String {
        match outcome {
            CaptureOutcome::Incomplete { code, .. } => code,
            other => panic!("expected incomplete, got {other:?}"),
        }
    }

    /// A partial clone is answered before estimating, so the estimate never
    /// asks Git for blobs the clone lacks; nothing is reserved or recorded.
    #[test]
    fn a_partial_clone_is_answered_before_anything_is_reserved() {
        let (source, base, result) = repo();
        git_in(source.path(), &["config", "uploadpack.allowfilter", "true"]);
        let clone = tempfile::tempdir().unwrap();
        let url = format!("file://{}", source.path().display());
        git_in(
            source.path(),
            &[
                "clone",
                "-q",
                "--filter=blob:none",
                "--no-checkout",
                &url,
                clone.path().to_str().unwrap(),
            ],
        );
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let outcome = capture(&mut store, &request(clone.path(), "op-1", &base, &result)).unwrap();
        assert_eq!(incomplete_code(outcome), "partial_clone");
        assert!(no_rows(&mut store));
    }

    /// A tree Git cannot list is not a small estimate that slips past
    /// admission: it is answered before anything is reserved.
    #[test]
    fn a_tree_git_cannot_list_is_not_a_small_estimate() {
        let (repo, base, _) = repo();
        let missing = CommitOid::parse(&"ab".repeat(20)).unwrap();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let outcome = capture(&mut store, &request(repo.path(), "op-1", &base, &missing)).unwrap();
        assert_eq!(incomplete_code(outcome), "source_unavailable");
        assert!(no_rows(&mut store));
    }

    const ENV_CHILD: &str = "AETHYME_CAPTURE_ENV_CHILD";

    #[test]
    #[ignore = "child process of caller_git_variables_do_not_redirect_the_capture"]
    fn env_child_captures_with_hostile_git_variables() {
        let Some(spec) = std::env::var_os(ENV_CHILD) else {
            return;
        };
        let spec = spec.to_string_lossy().into_owned();
        let parts: Vec<&str> = spec.split('\n').collect();
        let mut store = open(Path::new(parts[0]));
        let request = request(
            Path::new(parts[1]),
            "op-env",
            &CommitOid::parse(parts[2]).unwrap(),
            &CommitOid::parse(parts[3]).unwrap(),
        );
        match capture(&mut store, &request) {
            Ok(CaptureOutcome::Acknowledged(_)) => println!("RESULT ok"),
            Ok(CaptureOutcome::Incomplete { code, .. }) => println!("RESULT incomplete {code}"),
            Err(error) => println!("RESULT err {}", error.code()),
        }
    }

    /// A caller's `GIT_DIR` or object-directory variables never point the
    /// estimate (or the copy) at another repository.
    #[test]
    fn caller_git_variables_do_not_redirect_the_capture() {
        let (repo, base, result) = repo();
        let (other, _, _) = self::repo();
        let host = tempfile::tempdir().unwrap();
        let output = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "collaboration_capture::tests::env_child_captures_with_hostile_git_variables",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(
                ENV_CHILD,
                format!(
                    "{}\n{}\n{}\n{}",
                    host.path().display(),
                    repo.path().display(),
                    base.as_str(),
                    result.as_str()
                ),
            )
            .env("GIT_DIR", other.path().join(".git"))
            .env("GIT_OBJECT_DIRECTORY", other.path().join(".git/objects"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("RESULT ok"), "{stdout}");
    }

    /// One operation recovery cannot resolve does not stop the others.
    #[test]
    fn recovery_continues_past_an_operation_it_cannot_resolve() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let broken = request(repo.path(), "op-a", &base, &result);
        capture_with(&mut store, &broken, &faulted(FaultPoint::AfterSealed)).unwrap_err();
        store
            .connection()
            .execute(
                "UPDATE capture_operations SET base_commit = 'not-an-oid'
                 WHERE operation_id = 'op-a'",
                [],
            )
            .unwrap();
        let crashed = request(repo.path(), "op-b", &base, &result);
        capture_with(&mut store, &crashed, &faulted(FaultPoint::AfterIntent)).unwrap_err();

        let report = recover(&mut store).unwrap();
        assert_eq!(report.errors.len(), 1);
        assert_eq!(report.errors[0].0.as_str(), "op-a");
        assert_eq!(report.recovered.len(), 1);
        assert_eq!(report.recovered[0].operation_id.as_str(), "op-b");
        assert_eq!(state(&mut store, "op-b"), "failed");
    }

    /// Recovery moves a sealed operation whose bytes are gone to a terminal
    /// state, releasing what it held.
    #[test]
    fn recovery_fails_a_sealed_operation_whose_bytes_are_gone() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let request = request(repo.path(), "op-1", &base, &result);
        let mut store = open(host.path());
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterSealed)).unwrap_err();
        let manifest: String = store
            .connection()
            .query_row(
                "SELECT base_snapshot FROM retained_contributions",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let digest = ObjectDigest::of_snapshot(&SourceSnapshotId::parse(&manifest).unwrap()).hex();
        std::fs::remove_file(
            store
                .project_dir()
                .join("objects/sha256")
                .join(&digest[..2])
                .join(&digest[2..]),
        )
        .unwrap();
        let report = recover(&mut store).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.recovered[0].to, "failed");
        assert_eq!(live_roots(&mut store, "capture_intent"), 0);
        assert_eq!(
            count(
                &mut store,
                "SELECT COALESCE(SUM(reserved_bytes), 0) FROM capture_operations
                 WHERE state IN ('intent', 'copying', 'sealed')"
            ),
            0
        );
    }

    /// A crashed capture's reservation does not starve the next capture
    /// until someone calls `recover`.
    #[test]
    fn a_crashed_reservation_is_reaped_by_the_next_capture() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let first = request(repo.path(), "op-1", &base, &result);
        capture_with(&mut store, &first, &faulted(FaultPoint::AfterIntent)).unwrap_err();
        let room_for_one = Hooks {
            free_bytes: Some(RESERVATION_FLOOR_BYTES + estimate_bytes(&first).unwrap()),
            ..Hooks::default()
        };
        let second = request(repo.path(), "op-2", &base, &result);
        acknowledged(capture_with(&mut store, &second, &room_for_one).unwrap());
        assert_eq!(state(&mut store, "op-1"), "failed");
    }

    #[test]
    fn malformed_source_is_a_refusal() {
        assert!(is_refusal(&ArchiveError::MalformedSource {
            oid: "ab".repeat(20),
            kind: "commit",
        }));
    }

    /// A transforming attribute from this clone's own configuration is
    /// retryable from another clone; one the commit sets is refused for good.
    #[test]
    fn a_clone_local_filter_is_retryable_and_a_committed_one_is_not() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let request = request(repo.path(), "op-1", &base, &result);
        std::fs::write(
            repo.path().join(".git/info/attributes"),
            "*.txt filter=lfs\n",
        )
        .unwrap();
        assert_eq!(
            incomplete_code(capture(&mut store, &request).unwrap()),
            "unsupported_filter"
        );
        std::fs::remove_file(repo.path().join(".git/info/attributes")).unwrap();
        acknowledged(capture(&mut store, &request).unwrap());

        std::fs::write(repo.path().join(".gitattributes"), "*.txt filter=lfs\n").unwrap();
        git_in(repo.path(), &["add", "-A"]);
        git_in(repo.path(), &["commit", "-qm", "filter"]);
        let filtered = pin_commit(repo.path(), "HEAD").unwrap();
        let committed = self::request(repo.path(), "op-2", &base, &filtered);
        for _ in 0..2 {
            match capture(&mut store, &committed).unwrap_err() {
                CaptureError::Refused { code, .. } => assert_eq!(code, "unsupported_filter"),
                other => panic!("{other}"),
            }
        }
    }

    /// Failure details come from repository-controlled Git output.
    #[test]
    fn stored_failure_details_are_bounded() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let request = request(repo.path(), "op-1", &base, &result);
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterIntent)).unwrap_err();
        let huge = "é".repeat(100_000);
        set_state(
            &mut store,
            &request.operation_id,
            "failed",
            Some(("git", &huge)),
        )
        .unwrap();
        let stored: String = store
            .connection()
            .query_row(
                "SELECT outcome_detail FROM capture_operations WHERE operation_id = 'op-1'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert!(stored.len() <= MAX_DETAIL_BYTES + 32, "{}", stored.len());
        assert!(stored.ends_with("[truncated]"));
    }

    /// A lock path unlinked and recreated while a waiter blocks on the old
    /// file never yields two holders.
    #[test]
    fn an_unlinked_lock_path_cannot_produce_two_holders() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::time::Duration;

        let host = tempfile::tempdir().unwrap();
        let store = open(host.path());
        let id = OperationId::parse("op-1").unwrap();
        let path = locks_dir(&store).join("op-1.lock");
        let holder = lock_operation(&store, &id, false).unwrap().unwrap();

        let acquired = Arc::new(AtomicBool::new(false));
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let waiter = {
            let acquired = Arc::clone(&acquired);
            let host = host.path().to_path_buf();
            let id = id.clone();
            std::thread::spawn(move || {
                let store = open(&host);
                let lock = lock_operation(&store, &id, true).unwrap().unwrap();
                acquired.store(true, Ordering::SeqCst);
                release_rx.recv().unwrap();
                drop(lock);
            })
        };
        std::thread::sleep(Duration::from_millis(300));
        // The holder unlinks the path (allowed once the operation is final);
        // a newcomer creates a new file there and locks it.
        std::fs::remove_file(&path).unwrap();
        let newcomer = lock_operation(&store, &id, false).unwrap().unwrap();
        drop(holder);
        std::thread::sleep(Duration::from_millis(500));
        assert!(
            !acquired.load(Ordering::SeqCst),
            "the waiter holds the old file while the newcomer holds the new one"
        );
        drop(newcomer);
        for _ in 0..100 {
            if acquired.load(Ordering::SeqCst) {
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(
            acquired.load(Ordering::SeqCst),
            "the waiter never acquired the lock"
        );
        release_tx.send(()).unwrap();
        waiter.join().unwrap();
    }

    #[test]
    fn recovery_leaves_an_operation_a_live_worker_holds() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let request = request(repo.path(), "op-1", &base, &result);
        let mut store = open(host.path());
        capture_with(&mut store, &request, &faulted(FaultPoint::AfterIntent)).unwrap_err();
        let held = lock_operation(&store, &request.operation_id, false)
            .unwrap()
            .unwrap();
        let mut other = open(host.path());
        assert!(recover(&mut other).unwrap().recovered.is_empty());
        assert_eq!(state(&mut other, "op-1"), "intent");
        drop(held);
        assert_eq!(recover(&mut other).unwrap().recovered.len(), 1);
        assert_eq!(state(&mut other, "op-1"), "failed");
    }

    /// T07: a branch moving after the commits were pinned changes nothing; a
    /// blob missing at copy time is incomplete, and a retry from a repaired
    /// clone completes.
    #[test]
    fn a_moved_branch_is_ignored_and_a_missing_blob_is_incomplete() {
        let (repo, base, result) = repo();
        let reference = reference_receipt(repo.path(), "op-1", &base, &result);
        std::fs::write(repo.path().join("a.txt"), "moved on\n").unwrap();
        git_in(repo.path(), &["commit", "-qam", "later"]);
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let request = request(repo.path(), "op-1", &base, &result);
        assert_eq!(
            acknowledged(capture(&mut store, &request).unwrap()),
            reference
        );

        // A fresh store and a blob only the result has, removed from the clone.
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let oid = git_in(
            repo.path(),
            &["rev-parse", &format!("{}:c.txt", result.as_str())],
        );
        let loose = repo
            .path()
            .join(".git/objects")
            .join(&oid[..2])
            .join(&oid[2..]);
        let saved = std::fs::read(&loose).unwrap();
        std::fs::remove_file(&loose).unwrap();
        match capture(&mut store, &request).unwrap() {
            CaptureOutcome::Incomplete { code, .. } => assert_eq!(code, "source_unavailable"),
            other => panic!("{other:?}"),
        }
        assert_eq!(state(&mut store, "op-1"), "incomplete");
        assert!(
            receipt(&mut store, &request.operation_id)
                .unwrap()
                .is_none()
        );
        assert_eq!(live_roots(&mut store, "capture_intent"), 0);
        std::fs::write(&loose, saved).unwrap();
        assert_eq!(
            acknowledged(capture(&mut store, &request).unwrap()),
            reference
        );
    }

    /// T45 (partial): reservations count against free space, and a full disk
    /// mid-copy is a retryable failure, never a partial success.
    #[test]
    fn reservations_refuse_before_writing_and_a_full_disk_is_retryable() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let tiny = Hooks {
            free_bytes: Some(RESERVATION_FLOOR_BYTES),
            ..Hooks::default()
        };
        let first = request(repo.path(), "op-1", &base, &result);
        assert_eq!(
            capture_with(&mut store, &first, &tiny).unwrap_err().code(),
            "insufficient_space"
        );
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_operations"),
            0
        );

        // One in-flight capture's reservation leaves no room for a second.
        let estimate = estimate_bytes(&first).unwrap();
        capture_with(&mut store, &first, &faulted(FaultPoint::AfterIntent)).unwrap_err();
        // Its worker is still alive: it holds the operation's lock.
        let live = lock_operation(&store, &first.operation_id, false)
            .unwrap()
            .unwrap();
        let room_for_one = Hooks {
            free_bytes: Some(RESERVATION_FLOOR_BYTES + 2 * estimate - 1),
            ..Hooks::default()
        };
        let second = request(repo.path(), "op-2", &base, &result);
        assert_eq!(
            capture_with(&mut store, &second, &room_for_one)
                .unwrap_err()
                .code(),
            "insufficient_space"
        );
        drop(live);
        abort(&mut store, &first.operation_id).unwrap();
        acknowledged(capture_with(&mut store, &second, &room_for_one).unwrap());

        // ENOSPC while copying.
        let third = request(repo.path(), "op-3", &base, &result);
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        let error = capture_with(
            &mut store,
            &third,
            &faulted(FaultPoint::NoSpaceDuringCopy(1)),
        )
        .unwrap_err();
        assert_eq!(error.code(), "failed");
        assert_eq!(state(&mut store, "op-3"), "failed");
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_receipts"),
            0
        );
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM retained_contributions"),
            0
        );
        let receipt = acknowledged(capture(&mut store, &third).unwrap());
        assert_reconstructs(&store, &receipt);
    }

    #[test]
    fn refusals_and_aborts_are_final() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let mut store = open(host.path());
        // Reversed: the base is not an ancestor of the result.
        let backwards = request(repo.path(), "op-r", &result, &base);
        assert_eq!(
            capture(&mut store, &backwards).unwrap_err().code(),
            "refused"
        );
        assert_eq!(state(&mut store, "op-r"), "refused");
        match capture(&mut store, &backwards).unwrap_err() {
            CaptureError::Refused { code, .. } => assert_eq!(code, "base_not_ancestor"),
            other => panic!("{other}"),
        }

        let pending = request(repo.path(), "op-a", &base, &result);
        capture_with(&mut store, &pending, &faulted(FaultPoint::AfterCopy)).unwrap_err();
        abort(&mut store, &pending.operation_id).unwrap();
        assert_eq!(live_roots(&mut store, "capture_intent"), 0);
        assert_eq!(capture(&mut store, &pending).unwrap_err().code(), "aborted");

        let done = request(repo.path(), "op-d", &base, &result);
        acknowledged(capture(&mut store, &done).unwrap());
        assert_eq!(
            abort(&mut store, &done.operation_id).unwrap_err().code(),
            "already_committed"
        );
        assert_eq!(
            abort(&mut store, &OperationId::parse("nope").unwrap())
                .unwrap_err()
                .code(),
            "unknown_operation"
        );
    }

    /// Repeated delivery: one operation sent concurrently yields one receipt.
    #[test]
    fn concurrent_deliveries_of_one_operation_produce_one_receipt() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        drop(open(host.path()));
        let receipts: Vec<CaptureReceipt> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..8)
                .map(|_| {
                    let request = request(repo.path(), "op-1", &base, &result);
                    let host = host.path();
                    scope.spawn(move || {
                        let mut store = open(host);
                        acknowledged(capture(&mut store, &request).unwrap())
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|handle| handle.join().unwrap())
                .collect()
        });
        assert!(receipts.windows(2).all(|pair| pair[0] == pair[1]));
        let mut store = open(host.path());
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_receipts"),
            1
        );
        assert_eq!(count(&mut store, "SELECT count(*) FROM outbox"), 1);
        assert_eq!(live_roots(&mut store, "contribution"), 1);
    }

    const CRASH_CHILD: &str = "AETHYME_CAPTURE_CRASH_CHILD";

    /// Run only as the child of the SIGKILL test: capture numbered
    /// operations and report each receipt after `capture` returned it.
    #[test]
    #[ignore = "child process of a_killed_capture_process_keeps_every_acknowledged_receipt"]
    fn crash_child_captures_until_killed() {
        let Some(spec) = std::env::var_os(CRASH_CHILD) else {
            return;
        };
        let spec = spec.to_string_lossy().into_owned();
        let mut parts = spec.split('\n');
        let (host, repo, base, result) = (
            parts.next().unwrap(),
            parts.next().unwrap(),
            CommitOid::parse(parts.next().unwrap()).unwrap(),
            CommitOid::parse(parts.next().unwrap()).unwrap(),
        );
        let mut store = open(Path::new(host));
        let stdout = std::io::stdout();
        for n in 1..=u32::MAX {
            let id = format!("op-{n}");
            let receipt = acknowledged(
                capture(&mut store, &request(Path::new(repo), &id, &base, &result)).unwrap(),
            );
            let mut out = stdout.lock();
            std::io::Write::write_all(
                &mut out,
                format!("ack {id} {}\n", receipt.receipt_record_id.as_str()).as_bytes(),
            )
            .unwrap();
            std::io::Write::flush(&mut out).unwrap();
        }
    }

    /// T08 with a real process death: every receipt the child reported
    /// survives with its bytes; anything in flight recovers and retries to
    /// exactly one receipt.
    #[test]
    fn a_killed_capture_process_keeps_every_acknowledged_receipt() {
        let (repo, base, result) = repo();
        let host = tempfile::tempdir().unwrap();
        let spec = format!(
            "{}\n{}\n{}\n{}",
            host.path().display(),
            repo.path().display(),
            base.as_str(),
            result.as_str()
        );
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "collaboration_capture::tests::crash_child_captures_until_killed",
                "--ignored",
                "--nocapture",
                "--test-threads=1",
            ])
            .env(CRASH_CHILD, spec)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let mut acked = Vec::new();
        for line in std::io::BufReader::new(child.stdout.take().unwrap()).lines() {
            let line = line.unwrap();
            if let Some(rest) = line.split_once("ack ").map(|(_, rest)| rest.to_string()) {
                let (id, receipt) = rest.split_once(' ').unwrap();
                acked.push((id.to_string(), receipt.to_string()));
                if acked.len() >= 12 {
                    break;
                }
            }
        }
        child.kill().unwrap();
        child.wait().unwrap();
        assert!(acked.len() >= 12, "the child stopped early");

        let mut store = open(host.path());
        recover(&mut store).unwrap();
        for (id, receipt_id) in &acked {
            let found = receipt(&mut store, &OperationId::parse(id).unwrap())
                .unwrap()
                .unwrap_or_else(|| panic!("acknowledged {id} lost its receipt"));
            assert_eq!(found.receipt_record_id.as_str(), receipt_id);
            assert_reconstructs(&store, &found);
        }
        let in_flight: Vec<String> = store
            .connection()
            .prepare(
                "SELECT operation_id FROM capture_operations
                 WHERE state NOT IN ('committed', 'acknowledged')",
            )
            .unwrap()
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        for id in in_flight {
            let request = request(repo.path(), &id, &base, &result);
            acknowledged(capture(&mut store, &request).unwrap());
        }
        let operations = count(&mut store, "SELECT count(*) FROM capture_operations");
        assert_eq!(
            count(&mut store, "SELECT count(*) FROM capture_receipts"),
            operations
        );
        assert_eq!(count(&mut store, "SELECT count(*) FROM outbox"), operations);
    }
}
