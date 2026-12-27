//! Read-only adapter from explicitly approved local project bindings to
//! retained, replay-verified file identity state (experimental D10 profile).
//!
//! ProjectKey names this local archive only. A typed binding can be minted
//! only from the persisted confirmation row plus the exact archived
//! descriptor and anchor. Caller-supplied ProjectIds and FileId maps never
//! establish this association.

use crate::collaboration_archive::{self as archive, CommitOid, ObjectDigest};
use crate::collaboration_capture::OperationId;
use crate::collaboration_gc::{self, ArchiveUse};
use crate::collaboration_state::{CollaborationStore, ProjectKey};
use aethyme_contracts::experimental_v0::{
    BriefReference, ContributionId, ContributionRevision, EntryKind, FileId,
    FileIdentityTransition, FileOperation, ProjectAssociationDescriptor, ProjectDescriptor,
    ProjectFileIdentityState, ProjectId, RecordId, SourceSnapshot, SourceSnapshotId,
    advance_file_identities,
    brief::Brief,
    canonical_json::{Object, Value as CanonicalValue},
    contribution_revision::MAX_CONTRIBUTION_REVISION_BYTES,
    project_association::MAX_PROJECT_ASSOCIATION_BYTES,
    project_identity::{MAX_DESCRIPTOR_BYTES, MAX_DESCRIPTOR_FILES, PROJECT_DESCRIPTOR_PATH},
};
use rusqlite::{OptionalExtension, TransactionBehavior};
use std::collections::{BTreeMap, BTreeSet};
use thiserror::Error;

mod binding_anchors;
mod binding_fields;
mod binding_store;
mod bootstrap;
mod bound_revision;
mod budget;
mod errors;
mod file_state;
mod history;
mod operations;
mod project_binding;
mod project_binding_locked;
mod provenance;
mod replay;
mod replay_reads;
mod replayed_revision;
mod resolved_state;
mod revise;
mod revise_locked;
mod revision_brief;
mod revision_bytes;
mod revision_fields;
mod revision_states;
mod snapshots;
mod state_provenance;
mod state_rows;

use binding_store::require_schema;
use binding_store::validate_binding_store;
use binding_store::validate_committed_binding_files;
pub(crate) use bootstrap::bootstrap_transition_sha256;
use bootstrap::source_file_bytes;
use bootstrap::validate_identity_file_rows;
pub use bound_revision::resolve_bound_contribution_revision;
pub(crate) use bound_revision::resolve_bound_contribution_revision_with_archive_use;
pub use bound_revision::resolve_bound_contribution_revisions;
pub(crate) use bound_revision::resolve_bound_contribution_revisions_with_archive_use;
use budget::ReplayBudget;
pub use errors::IdentityStoreError;
pub use file_state::resolve_project_file_identity_state;
pub(crate) use file_state::resolve_project_file_identity_state_with_archive_use;
use history::load_history;
use operations::explicit_operations;
pub use project_binding::resolve_approved_project_binding;
pub(crate) use project_binding::resolve_approved_project_binding_with_archive_use;
pub(crate) use project_binding::resolve_persisted_project_association_with_archive_use;
use project_binding_locked::resolve_approved_project_binding_locked;
use provenance::provenance_ids;
use provenance::resolved_state;
use provenance::validate_cached_maps;
use replay::replay_history;
use replay_reads::acquire_archive_use;
pub(crate) use replay_reads::base32_lower;
use replay_reads::read_replay_object;
use replay_reads::validate_archive_use;
use replayed_revision::resolve_bound_contribution_revision_from_replay;
pub use replayed_revision::validate_bound_contribution_revision_bytes;
use revise::mint_contribution_id;
pub use revise::revise_contribution_for_operation;
pub(crate) use revise::revise_contribution_for_operation_with_archive_use;
use revise_locked::revise_contribution_for_operation_locked;
use revision_bytes::validate_bound_contribution_revision_bytes_locked;
use snapshots::read_identity_base_ids_for_revision;
use snapshots::read_replay_snapshot;
use snapshots::read_retained_snapshot;
use state_rows::id_fields;
use state_rows::identity_proof_artifacts;
use state_rows::text_field;
use state_rows::unique_state;

const REQUIRED_SCHEMA: i64 = 26;

const MAX_REPLAY_REVISIONS: usize = 10_000;

const MAX_REPLAY_IDENTITY_EDGES: usize = 10_000;

const MAX_REPLAY_ARCHIVE_BYTES: usize = 64 * 1024 * 1024;

const MAX_REPLAY_IDENTITY_ENTRY_UNITS: usize = MAX_DESCRIPTOR_FILES * 8;

const MAX_SNAPSHOT_MANIFEST_BYTES: usize = 16 * 1024 * 1024;

/// An approved mapping for this exact local store. Fields are private so
/// callers cannot manufacture authority from a descriptor or ProjectId.
#[derive(Debug, Clone)]
pub struct ApprovedProjectBinding {
    store_project: ProjectKey,
    store_dir: std::path::PathBuf,
    project_id: ProjectId,
    descriptor: ProjectDescriptor,
    descriptor_record_id: RecordId,
    descriptor_object: ObjectDigest,
    anchor_commit: CommitOid,
    committed_config_commit: CommitOid,
    bootstrap_snapshot: SourceSnapshotId,
    bootstrap_transition_sha256: String,
}

/// A canonical association row loaded from one local store. This value is
/// crate-private and does not grant mapping authority; each mapping resolution
/// must reload it alongside both independently approved project bindings.
#[derive(Debug, Clone)]
// Reserved for the explicit experimental mapping resolver; T03 does not activate it.
#[allow(dead_code)]
pub(crate) struct PersistedProjectAssociation {
    descriptor: ProjectAssociationDescriptor,
    confirmed: bool,
}

/// Where an exact FileId map came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityStateProvenance {
    DescriptorAnchor {
        descriptor_record_id: RecordId,
        anchor_commit: CommitOid,
        committed_config_commit: CommitOid,
    },
    ProjectBindingBootstrap {
        descriptor_record_id: RecordId,
        bootstrap_snapshot: SourceSnapshotId,
        committed_config_commit: CommitOid,
        transition_sha256: String,
    },
    Replayed {
        revision_record_ids: Vec<RecordId>,
    },
    /// A specific retained revision's candidate result map. This is trusted
    /// for that exact transition from its unique base, but does not assert
    /// that the snapshot has one globally unambiguous FileId map.
    RevisionTransition {
        revision_record_id: RecordId,
        base_revision_record_ids: Vec<RecordId>,
    },
}

/// One exact snapshot and its verified identity map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedProjectFileIdentityState {
    store_project: ProjectKey,
    store_dir: std::path::PathBuf,
    descriptor_record_id: RecordId,
    snapshot: SourceSnapshotId,
    state: ProjectFileIdentityState,
    provenance: IdentityStateProvenance,
}

/// A typed non-success outcome for a snapshot that does not have one
/// unambiguous path from the approved descriptor anchor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityStateUnknownReason {
    SnapshotNotRetained,
    NoValidatedHistory,
    CompetingHistories,
    HistoryDependsOnUnretainedCapture,
}

/// Resolution never treats an unknown or conflicting map as an empty map.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdentityStateResolution {
    Anchor(ResolvedProjectFileIdentityState),
    Bootstrap(ResolvedProjectFileIdentityState),
    Replayed(ResolvedProjectFileIdentityState),
    Unknown {
        snapshot: SourceSnapshotId,
        reason: IdentityStateUnknownReason,
    },
}

/// Inputs for appending one immutable revision to an explicitly selected
/// capture operation. A missing file operation list reuses the current head's
/// validated source changes when revising rationale; a first revision uses
/// the bounded inferred profile.
pub struct ContributionRevisionRequest<'a> {
    pub operation_id: &'a OperationId,
    pub file_operations: Option<&'a [FileOperation]>,
    pub brief: Option<&'a Brief>,
    pub depends_on: Option<&'a [RecordId]>,
}

/// One exact immutable revision pin; the logical ContributionId is checked
/// against both the row and archived revision bytes.
#[derive(Debug, Clone, Copy)]
pub struct ContributionRevisionPin<'a> {
    pub revision_record_id: &'a RecordId,
    pub object_digest: ObjectDigest,
    pub contribution_id: &'a ContributionId,
}

/// An exact retained D10 revision, validated against the approved binding and
/// replayed identity history.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedContributionRevision {
    revision: ContributionRevision,
    record_id: RecordId,
    operation_id: Option<String>,
    object_digest: ObjectDigest,
    brief_object_digest: Option<ObjectDigest>,
    brief: Option<Brief>,
    brief_record_bytes: Option<Vec<u8>>,
    capture_record_id: RecordId,
    base_state: ResolvedProjectFileIdentityState,
    result_state: ResolvedProjectFileIdentityState,
    identity_transition: FileIdentityTransition,
    identity_proof_revision_ids: BTreeSet<RecordId>,
    identity_proof_object_digests: BTreeSet<ObjectDigest>,
}

#[derive(Debug, Clone)]
struct RevisionRow {
    record_id: RecordId,
    operation_id: String,
    object_digest: ObjectDigest,
    lineage_record_id: RecordId,
    revision: ContributionRevision,
    brief_object_digest: Option<ObjectDigest>,
    brief: Option<Brief>,
    brief_record_bytes: Option<Vec<u8>>,
    identity_base_revision_ids: BTreeSet<RecordId>,
    source_retained: bool,
}

#[derive(Debug, Clone)]
struct SnapshotState {
    state: ProjectFileIdentityState,
    provenance: BTreeSet<RecordId>,
}

#[derive(Debug, Default)]
struct ReplayIndex {
    states: BTreeMap<SourceSnapshotId, SnapshotState>,
    conflicts: BTreeSet<SourceSnapshotId>,
    rows: BTreeMap<RecordId, RevisionRow>,
    transitions: BTreeMap<RecordId, FileIdentityTransition>,
    applied: BTreeSet<RecordId>,
    blocked_by_unretained: BTreeSet<SourceSnapshotId>,
}

#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RevisionWriterStage {
    BeforeLock,
    AfterLock,
    PreflightStarted,
    AfterPreflight,
}

#[cfg(test)]
type RevisionWriterTestHook =
    std::sync::Arc<dyn Fn(RevisionWriterStage, &str) + Send + Sync + 'static>;

#[cfg(test)]
static REVISION_WRITER_TEST_HOOK: std::sync::OnceLock<
    std::sync::Mutex<Option<RevisionWriterTestHook>>,
> = std::sync::OnceLock::new();

#[cfg(test)]
fn report_revision_writer_stage(stage: RevisionWriterStage, operation_id: &str) {
    let hook = REVISION_WRITER_TEST_HOOK
        .get_or_init(|| std::sync::Mutex::new(None))
        .lock()
        .expect("revision writer test hook mutex")
        .clone();
    if let Some(hook) = hook {
        hook(stage, operation_id);
    }
}

#[cfg(test)]
fn replace_revision_writer_test_hook(
    hook: Option<RevisionWriterTestHook>,
) -> Option<RevisionWriterTestHook> {
    std::mem::replace(
        &mut *REVISION_WRITER_TEST_HOOK
            .get_or_init(|| std::sync::Mutex::new(None))
            .lock()
            .expect("revision writer test hook mutex"),
        hook,
    )
}

#[cfg(test)]
mod identity_store_tests {
    use super::{
        ContributionRevisionRequest, IdentityStoreError, MAX_DESCRIPTOR_FILES, ReplayBudget,
        RevisionWriterStage, RevisionWriterTestHook, replace_revision_writer_test_hook,
        revise_contribution_for_operation,
    };
    use crate::collaboration_capture::OperationId;
    use crate::collaboration_cli::project_test_support::BoundProjectFixture;
    use crate::collaboration_state::{CollaborationRoot, CollaborationStore};
    use std::path::PathBuf;
    use std::sync::{Arc, Condvar, Mutex, mpsc};
    use std::thread;
    use std::time::Duration;

    #[test]
    fn refuses_identity_map_allocation_before_advancing_over_budget() {
        let mut budget = ReplayBudget::new();
        budget
            .admit_transition(MAX_DESCRIPTOR_FILES, MAX_DESCRIPTOR_FILES)
            .expect("one maximum-sized transition fits the bounded profile");
        assert!(matches!(
            budget.admit_transition(1, 1),
            Err(IdentityStoreError::ReplayByteLimit)
        ));
    }

    struct ResetWriterHook(Option<RevisionWriterTestHook>);

    impl Drop for ResetWriterHook {
        fn drop(&mut self) {
            replace_revision_writer_test_hook(self.0.take());
        }
    }

    struct ReleasePausedWriter(Arc<(Mutex<bool>, Condvar)>);

    impl ReleasePausedWriter {
        fn release(&self) {
            let (released, condition) = &*self.0;
            *released.lock().expect("release mutex") = true;
            condition.notify_all();
        }
    }

    impl Drop for ReleasePausedWriter {
        fn drop(&mut self) {
            self.release();
        }
    }

    fn revise_from_host(
        host: PathBuf,
        project: crate::collaboration_state::ProjectKey,
        operation: &str,
    ) -> Result<String, IdentityStoreError> {
        let root = CollaborationRoot::under_host_state(&host);
        let mut store = CollaborationStore::open(&root, &project, &[])
            .expect("reopen the actual approved project store");
        let binding = super::resolve_approved_project_binding(&store)
            .expect("resolve persisted approved binding")
            .expect("binding exists");
        let operation_id = OperationId::parse(operation).expect("valid capture operation ID");
        revise_contribution_for_operation(
            &mut store,
            &binding,
            ContributionRevisionRequest {
                operation_id: &operation_id,
                file_operations: None,
                brief: None,
                depends_on: None,
            },
        )
        .map(|revision| revision.record_id().as_str().to_string())
    }

    #[test]
    fn revision_writers_serialize_preflight_and_refuse_a_stale_dependent_capture() {
        let mut fixture = BoundProjectFixture::new().expect("real project enrollment and binding");
        let base = fixture.bootstrap_commit.clone();
        let first_result = fixture
            .commit_file(
                "new.txt",
                b"first result
",
            )
            .expect("first committed result");
        let second_result = fixture
            .commit_file(
                "second.txt",
                b"second result
",
            )
            .expect("second committed result");
        fixture
            .capture_operation("op-race-pair-a", &base, &first_result)
            .expect("first operation for the repeated pair");
        fixture
            .capture_operation("op-race-pair-b", &base, &first_result)
            .expect("competing operation for the repeated pair");
        fixture
            .capture_operation("op-race-dependent", &first_result, &second_result)
            .expect("operation based on the competing result");

        let first_operation = OperationId::parse("op-race-pair-a").unwrap();
        let first = revise_contribution_for_operation(
            &mut fixture.store,
            &fixture.binding,
            ContributionRevisionRequest {
                operation_id: &first_operation,
                file_operations: None,
                brief: None,
                depends_on: None,
            },
        )
        .expect("seed first exact identity history");
        let first_revision_id = first.record_id().as_str().to_string();
        let first_contribution_id = first.revision().contribution_id().as_str().to_string();

        let (competing_preflight_tx, competing_preflight_rx) = mpsc::channel();
        let (dependent_before_lock_tx, dependent_before_lock_rx) = mpsc::channel();
        let release = Arc::new((Mutex::new(false), Condvar::new()));
        let release_in_hook = Arc::clone(&release);
        let stage_trace = Arc::new(Mutex::new(Vec::new()));
        let stage_trace_in_hook = Arc::clone(&stage_trace);
        let writer_lock_path = fixture
            .store
            .project_dir()
            .join("spool/contribution-revision-writer.lock");
        let hook: RevisionWriterTestHook = Arc::new(move |stage, operation| {
            stage_trace_in_hook
                .lock()
                .expect("revision writer stage trace")
                .push((operation.to_string(), stage));
            match (stage, operation) {
                (RevisionWriterStage::AfterPreflight, "op-race-pair-b") => {
                    competing_preflight_tx
                        .send(())
                        .expect("signal competing writer preflight");
                    let (released, condition) = &*release_in_hook;
                    let mut released = released.lock().expect("release mutex");
                    while !*released {
                        released = condition.wait(released).expect("wait for release");
                    }
                }
                (RevisionWriterStage::BeforeLock, "op-race-dependent") => {
                    let file = crate::file_lock::open_lock_file(&writer_lock_path)
                        .expect("open the competing writer lock for a nonblocking probe");
                    let probe = crate::file_lock::ExclusiveFileLock::try_acquire(file)
                        .expect("probe the writer lock without blocking");
                    assert!(
                        probe.is_none(),
                        "the competing writer must own the lock while paused after preflight"
                    );
                    dependent_before_lock_tx
                        .send(())
                        .expect("signal that the dependent observed lock contention");
                }
                _ => {}
            }
        });
        let previous_hook = replace_revision_writer_test_hook(Some(hook));
        let no_previous_hook = previous_hook.is_none();
        let _reset_hook = ResetWriterHook(previous_hook);
        assert!(no_previous_hook, "no other writer hook is installed");
        let release_guard = ReleasePausedWriter(Arc::clone(&release));

        let host = fixture.host.path().to_path_buf();
        let project = fixture.store.project().clone();
        let competing_host = host.clone();
        let competing_project = project.clone();
        let competing = thread::spawn(move || {
            revise_from_host(competing_host, competing_project, "op-race-pair-b")
        });
        competing_preflight_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("competing writer pauses after preflight and before its transaction");

        let dependent_host = host.clone();
        let dependent_project = project.clone();
        let dependent = thread::spawn(move || {
            revise_from_host(dependent_host, dependent_project, "op-race-dependent")
        });
        dependent_before_lock_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("dependent writer observed the paused competitor holding the writer lock");

        release_guard.release();
        let competing_revision_id = competing
            .join()
            .expect("competing revision thread")
            .expect("the competing exact capture is a valid immutable revision");
        assert_ne!(competing_revision_id, first_revision_id);

        let dependent_result = dependent.join().expect("dependent revision thread");
        let dependent_stages: Vec<_> = stage_trace
            .lock()
            .expect("revision writer stage trace")
            .iter()
            .filter_map(|(operation, stage)| (operation == "op-race-dependent").then_some(*stage))
            .collect();
        assert_eq!(
            dependent_stages,
            [
                RevisionWriterStage::BeforeLock,
                RevisionWriterStage::AfterLock,
                RevisionWriterStage::PreflightStarted
            ],
            "the dependent must acquire the held lock before it can preflight"
        );
        assert!(matches!(
            dependent_result,
            Err(IdentityStoreError::UnknownSnapshot {
                reason: super::IdentityStateUnknownReason::CompetingHistories,
                ..
            })
        ));

        let operation_rows: i64 = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM local_logical_contributions
             WHERE operation_id='op-race-dependent'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let revision_rows: i64 = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT count(*) FROM contribution_revisions
             WHERE operation_id='op-race-dependent'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        let first_head: String = fixture
            .store
            .read_connection()
            .query_row(
                "SELECT revision_record_id FROM contribution_revision_heads
             WHERE contribution_id=?1",
                [&first_contribution_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(
            operation_rows, 0,
            "refused operation has no logical mapping"
        );
        assert_eq!(
            revision_rows, 0,
            "refused operation has no durable revision"
        );
        assert_eq!(
            first_head, first_revision_id,
            "the rejected dependent operation cannot alter the existing logical head"
        );
    }
}
