//! Typed store over `.aethyme/broker.db`.
//!
//! All SQL in the crate lives here and in `schema.rs`. Callers (CLI, TUI,
//! tests) go through these methods only — that is the API-first contract.
//!
//! One `BrokerStore` wraps one connection and is intended per-process
//! (CLI invocations are short-lived). Cross-process safety comes from
//! SQLite WAL + the bounded busy handler of `crate::db_busy`; nothing here
//! assumes in-process locks.

use crate::delivery::{
    DELIVERY_OUTBOX_SCHEMA_VERSION, DeliveryCompletion, DeliveryOutboxItem, DeliveryPolicy,
    DeliveryStatus, DeliverySubscription,
};
use crate::error::BrokerError;
use crate::external_events::{
    ExternalEventRecord, ExternalEventStatus, NewExternalEventRecord,
    aggregate_ownership_candidates,
};
use crate::pr_watch::{
    NewPullRequestWatch, PULL_REQUEST_WATCH_SCHEMA_VERSION, PullRequestActivity,
    PullRequestActivityBatch, PullRequestActivityKind, PullRequestActivityMetadata,
    PullRequestBatchAckOutcome, PullRequestBatchStatus, PullRequestSnapshot, PullRequestWatch,
    PullRequestWatchPollStorageResult, PullRequestWatchStatus,
};
use crate::retention::{GcCheckpointPinRelease, GcPublicationExposureExpiry};
use crate::review::{NewReviewLifecycle, ReviewLifecycle, ReviewLifecycleState};
use crate::review_ledger::{ReviewRequest, ReviewRequestState, ReviewVerdict, ReviewerIdentity};
use crate::review_trigger::ReviewTrigger;
use crate::schema::{self, EVENTS_SCHEMA_VERSION};
use crate::types::{
    Advisory, AdvisoryResolutionState, AdvisorySeverity, CoordinatedOperation,
    EntryExposureResolutionKind, EntryExposureState, EntryPathExposure, Event, GateDef,
    GateEnvironment, GateFailureClass, GateResult, GateStatus, Lease, LeaseKind,
    MAX_OPERATION_HISTORY_LIMIT, MergeQueueEntry, MergeStatus, NewAdvisory,
    NewCoordinatedOperation, NewGateResult, NewPrWatchState, NewSession, OperationEffect,
    OperationHistoryPage, OperationHistoryQuery, OperationIdentityProvenance, OperationProvider,
    OperationStatus, PrWatchState, Session, SessionCleanupState, SessionContext, SessionNote,
    SessionOrigin, SessionStatus,
};
use crate::types::{NewSessionRepresentation, RepresentationDiscovery, SessionRepresentation};
pub(crate) use broker_events::VerifiedTrainSession;
pub(crate) use open::SessionCheckoutRow;
use rusqlite::{
    Connection, OpenFlags, OptionalExtension, Transaction, TransactionBehavior, params,
};
pub(crate) use session_stacks::RemoteBranchDecisionRow;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

mod accepted_checkpoints;
mod activity_writes;
mod advisory_rows;
mod base_incidents;
mod broker_events;
pub(crate) mod cleanup_cohort;
mod coordination;
mod event_insert;
mod exposure_and_external_rows;
pub(crate) mod fresh_database;
pub(crate) mod guarded_exec;
mod knowledge_scope;
mod lease_gate_merge_rows;
mod lease_releases;
mod live_session_sql;
mod metric_window;
mod note_rows;
mod open;
mod open_retries;
mod operation_rows;
mod operation_run;
mod pull_requests;
mod queue;
pub(crate) mod repository_binding;
pub(crate) mod repository_identity;
mod representation_rows;
mod resource_owners;
mod review;
mod review_rows;
pub(crate) mod service_jobs;
mod session_inserts;
mod session_rows;
mod session_stacks;
mod watch_and_delivery_rows;

use accepted_checkpoints::release_checkpoint_pin_in_tx;
use accepted_checkpoints::update_accepted_checkpoint;
pub use activity_writes::PullRequestMilestoneRow;
use activity_writes::close_open_activity_in_tx;
use activity_writes::upsert_pull_request_activity;
use activity_writes::upsert_pull_request_milestone_in_tx;
use advisory_rows::ADVISORY_SELECT;
use advisory_rows::advisory_delivery_metric_from_row;
use advisory_rows::advisory_from_row;
pub(crate) use event_insert::insert_event;
use exposure_and_external_rows::ENTRY_PATH_EXPOSURE_SELECT;
use exposure_and_external_rows::EXTERNAL_EVENT_SELECT;
use exposure_and_external_rows::entry_path_exposure_from_row;
use exposure_and_external_rows::external_event_from_row;
use lease_gate_merge_rows::GATE_RESULT_SELECT;
use lease_gate_merge_rows::LEASE_SELECT;
use lease_gate_merge_rows::MERGE_SELECT;
use lease_gate_merge_rows::gate_result_from_row;
use lease_gate_merge_rows::lease_from_row;
use lease_gate_merge_rows::merge_from_row;
use lease_releases::record_lease_releases_in_tx;
use lease_releases::release_session_leases_in_tx;
use note_rows::AUTOMATION_NOTE_SELECT;
use note_rows::SESSION_NOTE_SELECT;
use note_rows::automation_note_from_row;
use note_rows::session_note_from_row;
use open_retries::OPEN_RETRIES;
use open_retries::is_transient_open_error;
use open_retries::now_ms;
use operation_rows::RowResult;
use operation_rows::coordinated_operation_from_row;
pub(crate) use operation_run::OperationRunBinding;
pub(crate) use operation_run::OperationSettlement;
use representation_rows::PR_WATCH_SELECT;
use representation_rows::SESSION_REPRESENTATION_SELECT;
use representation_rows::pr_watch_from_row;
use representation_rows::session_representation_from_row;
use review_rows::REVIEW_LIFECYCLE_SELECT;
use review_rows::REVIEW_REQUEST_SELECT;
use review_rows::review_lifecycle_from_row;
use review_rows::review_request_from_row;
use session_inserts::insert_planned_explicit_leases;
use session_inserts::insert_session;
use session_inserts::insert_session_context_event;
use session_rows::SESSION_SELECT;
use session_rows::event_from_row;
use session_rows::session_from_row;
use watch_and_delivery_rows::DELIVERY_OUTBOX_SELECT;
use watch_and_delivery_rows::DELIVERY_SUBSCRIPTION_SELECT;
use watch_and_delivery_rows::PULL_REQUEST_WATCH_SELECT;
use watch_and_delivery_rows::delivery_outbox_from_row;
use watch_and_delivery_rows::delivery_subscription_from_row;
use watch_and_delivery_rows::pull_request_activity_from_row;
use watch_and_delivery_rows::pull_request_watch_from_row;

pub(crate) struct SessionReuseOptions<'a> {
    pub(crate) id: i64,
    pub(crate) task: Option<&'a str>,
    pub(crate) diff_base: Option<&'a str>,
    pub(crate) agent_identity: Option<&'a str>,
    pub(crate) context: &'a SessionContext,
    pub(crate) planned_paths: &'a [String],
    pub(crate) base_observation: Option<&'a crate::broker::SessionBaseObservation>,
}

pub(crate) struct SessionReplacementOptions<'a> {
    pub(crate) replaced_id: i64,
    pub(crate) new: &'a NewSession,
    pub(crate) context: &'a SessionContext,
    pub(crate) planned_paths: &'a [String],
    pub(crate) base_observation: Option<&'a crate::broker::SessionBaseObservation>,
}

pub struct BrokerStore {
    conn: Connection,
    path: PathBuf,
    /// Keeps a migrated temporary snapshot alive for the connection lifetime.
    _snapshot_dir: Option<tempfile::TempDir>,
    pub(crate) binding_scope: Option<repository_identity::RepositoryBindingScope>,
}

/// One queue-row mutation committed with an integration reconciliation.
/// Kept crate-private so the storage transaction remains a broker detail.
pub(crate) struct ReconciliationQueueUpdate {
    pub queue_entry_id: i64,
    pub status: MergeStatus,
    pub merged_tree: Option<String>,
    pub details_json: String,
    pub classification: String,
    pub old_merge_commit: String,
    pub upstream_landing: Option<String>,
    pub replayed_commit: Option<String>,
}

#[derive(Debug)]
pub(crate) struct PreparedIntegrationReconciliation {
    pub branch: String,
    pub upstream_ref: String,
    pub local_main: String,
    pub old_integration: String,
    pub upstream_commit: String,
    pub new_integration: String,
    pub plan_digest: String,
}

#[cfg(test)]
mod gate_result_clear_metadata_tests {
    use super::*;

    #[test]
    fn gate_result_readback_exposes_clear_time_and_reason() {
        let conn = Connection::open_in_memory().unwrap();
        crate::schema::migrate(&conn).unwrap();
        conn.execute(
            "INSERT INTO gate_results (
                 gate_name, tree_hash, definition_hash, status, failure_class,
                 created_at, cleared_at, cleared_reason
             ) VALUES ('unit', 'tree', 'definition', 'fail', 'test_failure', 1, 2, 'operator review')",
            [],
        )
        .unwrap();

        let result = conn
            .query_row(
                &format!("{GATE_RESULT_SELECT} WHERE id = 1"),
                [],
                gate_result_from_row,
            )
            .unwrap()
            .unwrap();
        assert_eq!(result.cleared_at, Some(2));
        assert_eq!(result.cleared_reason.as_deref(), Some("operator review"));
    }

    #[test]
    fn garbage_collection_can_purge_failed_gate_results_without_opening_delete_to_old_writers() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO gate_results (
                     gate_name, tree_hash, definition_hash, status, failure_class, created_at
                 ) VALUES ('unit', 'tree', 'definition', 'fail', 'test_failure', 1)",
                [],
            )
            .unwrap();
        let id = store.conn.last_insert_rowid();
        let candidate = store
            .gc_row_candidates(2, 2, 2)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.kind == crate::GcRowKind::GateResult && candidate.id == id)
            .expect("old terminal gate result is eligible");

        assert!(
            store
                .conn
                .execute("DELETE FROM gate_results WHERE id = ?1", [id])
                .is_err(),
            "ordinary old-writer deletes remain fenced"
        );
        assert_eq!(store.delete_gc_rows(&[candidate], 2, 2, 2).unwrap(), 1);
        let remaining: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM gate_results WHERE id = ?1",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(remaining, 0);
        let permits: i64 = store
            .conn
            .query_row("SELECT COUNT(*) FROM gate_result_gc_permits", [], |row| {
                row.get(0)
            })
            .unwrap();
        assert_eq!(permits, 0);
    }

    #[test]
    fn health_row_inventory_keeps_candidates_without_reading_content_fingerprints() {
        let directory = tempfile::tempdir().unwrap();
        let store = BrokerStore::open(&directory.path().join("state.db")).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO gate_results (
                     gate_name, tree_hash, definition_hash, status, created_at, log_path
                 ) VALUES ('unit', 'tree', 'definition', 'fail', 1, 'old.log')",
                [],
            )
            .unwrap();

        let planned = store.gc_row_candidates(2, 2, 2).unwrap();
        let health = store.gc_row_candidates_for_health(2, 2, 2).unwrap();
        assert_eq!(health.len(), planned.len());
        assert!(!health.is_empty());
        for health in &health {
            let planned = planned
                .iter()
                .find(|planned| planned.kind == health.kind && planned.id == health.id)
                .expect("health inventory preserves each planned candidate");
            assert_eq!(health.kind, planned.kind);
            assert_eq!(health.id, planned.id);
            assert_eq!(health.recorded_at, planned.recorded_at);
            assert_eq!(health.estimated_bytes, planned.estimated_bytes);
            assert_eq!(health.gate_log_path, planned.gate_log_path);
            assert!(health.content_fingerprint.is_none());
            assert!(planned.content_fingerprint.is_some());
        }
    }

    fn git(repo: &Path, args: &[&str]) {
        let output = std::process::Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(repo)
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@t")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@t")
            .output()
            .unwrap();
        assert!(output.status.success(), "git {args:?}");
    }

    fn init_fixture_repository(repo: &Path) {
        git(repo, &["init", "-q", "-b", "main"]);
    }

    fn insert_gc_fixture_event(store: &mut BrokerStore, kind: &str) -> i64 {
        store
            .conn
            .execute(
                "INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
                 VALUES (1, 1, ?1, NULL, NULL)",
                [kind],
            )
            .unwrap();
        store.conn.last_insert_rowid()
    }

    fn insert_gc_fixture_session(store: &mut BrokerStore, worktree_path: &Path) -> i64 {
        store
            .conn
            .execute(
                "INSERT INTO sessions (
                     worktree_path, branch, origin, status,
                     created_at, updated_at, last_activity_at
                 ) VALUES (?1, 'main', 'spawned', 'active', 1, 1, 1)",
                [worktree_path.to_string_lossy().into_owned()],
            )
            .unwrap();
        store.conn.last_insert_rowid()
    }

    #[test]
    fn session_base_observation_is_removed_when_session_closes() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let session_id = insert_gc_fixture_session(&mut store, &directory.path().join("session"));
        let key = crate::broker::SessionBaseObservation::meta_key(session_id);
        store.meta_set(&key, "fixture observation").unwrap();
        assert_eq!(
            store.meta_get(&key).unwrap().as_deref(),
            Some("fixture observation")
        );

        store
            .set_session_status(session_id, crate::SessionStatus::Closed, None)
            .unwrap();

        assert_eq!(store.meta_get(&key).unwrap(), None);
    }

    fn gc_candidate(store: &BrokerStore, kind: crate::GcRowKind, id: i64) -> crate::GcRowCandidate {
        store
            .gc_row_candidates(2, 2, 2)
            .unwrap()
            .into_iter()
            .find(|candidate| candidate.kind == kind && candidate.id == id)
            .expect("fixture row is an old GC candidate")
    }

    #[test]
    fn gc_row_revalidation_rejects_candidate_metadata_drift() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO gate_results (
                     gate_name, tree_hash, definition_hash, status, created_at
                 ) VALUES ('unit', 'tree', 'definition', 'pass', 1)",
                [],
            )
            .unwrap();
        let id = store.conn.last_insert_rowid();
        let candidate = gc_candidate(&store, crate::GcRowKind::GateResult, id);

        store
            .conn
            .execute(
                "UPDATE gate_results SET gate_name = 'renamed-gate' WHERE id = ?1",
                [id],
            )
            .unwrap();
        let error = store.delete_gc_rows(&[candidate], 2, 2, 2).unwrap_err();
        assert!(matches!(
            error,
            BrokerError::GcRowEligibilityChanged {
                id: changed_id,
                kind
            } if changed_id == id && kind == "gate_results"
        ));
        let present: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM gate_results WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(present);
    }

    #[test]
    fn gc_row_revalidation_rejects_content_drift_with_identical_candidate_metadata() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
                 VALUES (1, 1, 'gc.fixture.payload', NULL, 'old')",
                [],
            )
            .unwrap();
        let id = store.conn.last_insert_rowid();
        let candidate = gc_candidate(&store, crate::GcRowKind::Event, id);

        store
            .conn
            .execute("UPDATE events SET payload_json = 'new' WHERE id = ?1", [id])
            .unwrap();
        let current = gc_candidate(&store, crate::GcRowKind::Event, id);
        assert_eq!(candidate.recorded_at, current.recorded_at);
        assert_eq!(candidate.estimated_bytes, current.estimated_bytes);
        assert_eq!(candidate.gate_log_path, current.gate_log_path);
        assert_ne!(candidate.content_fingerprint, current.content_fingerprint);

        let error = store.delete_gc_rows(&[candidate], 2, 2, 2).unwrap_err();
        assert!(matches!(
            error,
            BrokerError::GcRowEligibilityChanged {
                id: changed_id,
                kind
            } if changed_id == id && kind == "events"
        ));
        let present: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(present);
    }

    #[test]
    fn gc_row_revalidation_rejects_reused_queue_id_with_same_age_and_size() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let session_id = insert_gc_fixture_session(&mut store, &directory.path().join("session"));
        store
            .set_session_status(session_id, crate::SessionStatus::Closed, None)
            .unwrap();
        let queue = store
            .submit(session_id, "fixture-head", "fixture-base")
            .unwrap();
        store
            .set_merge_status(queue.id, crate::MergeStatus::Rejected, None, None)
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE merge_queue SET updated_at = 1 WHERE id = ?1",
                [queue.id],
            )
            .unwrap();
        let candidate = gc_candidate(&store, crate::GcRowKind::MergeQueue, queue.id);

        store
            .conn
            .execute("DELETE FROM merge_queue WHERE id = ?1", [queue.id])
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO merge_queue (
                     id, session_id, head_commit, base_commit, status,
                     merged_tree, details_json, created_at, updated_at
                 ) VALUES (?1, ?2, 'variant-head', 'variant-base', 'rejected', NULL, NULL, 1, 1)",
                params![queue.id, session_id],
            )
            .unwrap();

        let replacement = gc_candidate(&store, crate::GcRowKind::MergeQueue, queue.id);
        assert_eq!(candidate.recorded_at, replacement.recorded_at);
        assert_eq!(candidate.estimated_bytes, replacement.estimated_bytes);
        assert_ne!(
            candidate.content_fingerprint,
            replacement.content_fingerprint
        );
        let error = store.delete_gc_rows(&[candidate], 2, 2, 2).unwrap_err();
        assert!(matches!(
            error,
            BrokerError::GcRowEligibilityChanged {
                id: changed_id,
                kind
            } if changed_id == queue.id && kind == "merge_queue"
        ));
        let present: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM merge_queue WHERE id = ?1)",
                [queue.id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(present);
    }

    #[test]
    fn legacy_gc_row_candidate_fails_closed_when_its_row_is_still_present() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let id = insert_gc_fixture_event(&mut store, "gc.fixture.legacy");
        let current = gc_candidate(&store, crate::GcRowKind::Event, id);

        let mut legacy = serde_json::to_value(current).unwrap();
        legacy
            .as_object_mut()
            .expect("candidate is a JSON object")
            .remove("content_fingerprint");
        let legacy: crate::GcRowCandidate = serde_json::from_value(legacy).unwrap();
        assert_eq!(legacy.content_fingerprint, None);

        let error = store
            .delete_gc_rows(std::slice::from_ref(&legacy), 2, 2, 2)
            .unwrap_err();
        assert!(matches!(
            error,
            BrokerError::GcRowEligibilityChanged {
                id: changed_id,
                kind
            } if changed_id == id && kind == "events"
        ));
        let present: bool = store
            .conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM events WHERE id = ?1)",
                [id],
                |row| row.get(0),
            )
            .unwrap();
        assert!(present);

        store
            .conn
            .execute("DELETE FROM events WHERE id = ?1", [id])
            .unwrap();
        assert_eq!(
            store
                .delete_gc_rows(std::slice::from_ref(&legacy), 2, 2, 2)
                .unwrap(),
            0
        );
    }

    #[test]
    fn gc_row_revalidation_accepts_missing_rows_on_crash_replay() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let first_id = insert_gc_fixture_event(&mut store, "advisory.fixture.first");
        let second_id = insert_gc_fixture_event(&mut store, "advisory.fixture.second");
        let batch = vec![
            gc_candidate(&store, crate::GcRowKind::Event, first_id),
            gc_candidate(&store, crate::GcRowKind::Event, second_id),
        ];

        assert_eq!(store.delete_gc_rows(&batch, 2, 2, 2).unwrap(), 2);
        store
            .record_advisory(&crate::NewAdvisory {
                identity: "gc-fixture-replay-protection".into(),
                audience: crate::AdvisoryAudience::Session,
                producer: crate::AdvisoryProducer::Coordination,
                session_id: None,
                severity: crate::AdvisorySeverity::Warning,
                queue_entry_id: None,
                integration_sha: None,
                paths: Vec::new(),
                evidence: Vec::new(),
            })
            .unwrap();

        assert_eq!(
            store.delete_gc_rows(&batch, 2, 2, 2).unwrap(),
            0,
            "a fully deleted batch remains replayable when protection changes"
        );
    }

    #[test]
    fn gc_row_revalidation_rechecks_global_advisory_and_queue_protection() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let advisory_event_id = insert_gc_fixture_event(&mut store, "advisory.fixture");
        let merge_event_id = insert_gc_fixture_event(&mut store, "merge.fixture");
        let advisory_event = gc_candidate(&store, crate::GcRowKind::Event, advisory_event_id);
        let merge_event = gc_candidate(&store, crate::GcRowKind::Event, merge_event_id);

        store
            .record_advisory(&crate::NewAdvisory {
                identity: "gc-fixture-advisory".into(),
                audience: crate::AdvisoryAudience::Session,
                producer: crate::AdvisoryProducer::Coordination,
                session_id: None,
                severity: crate::AdvisorySeverity::Warning,
                queue_entry_id: None,
                integration_sha: None,
                paths: Vec::new(),
                evidence: Vec::new(),
            })
            .unwrap();
        let error = store
            .delete_gc_rows(&[advisory_event], 2, 2, 2)
            .unwrap_err();
        assert!(matches!(
            error,
            BrokerError::GcRowEligibilityChanged { id, kind }
                if id == advisory_event_id && kind == "events"
        ));

        let session_id = insert_gc_fixture_session(&mut store, &directory.path().join("session"));
        store
            .submit(session_id, "fixture-head", "fixture-base")
            .unwrap();
        let error = store.delete_gc_rows(&[merge_event], 2, 2, 2).unwrap_err();
        assert!(matches!(
            error,
            BrokerError::GcRowEligibilityChanged { id, kind }
                if id == merge_event_id && kind == "events"
        ));

        for id in [advisory_event_id, merge_event_id] {
            let present: bool = store
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE id = ?1)",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(present);
        }
    }

    #[test]
    fn gc_row_revalidation_filters_queue_parent_and_child_candidates() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let session_id = insert_gc_fixture_session(&mut store, &directory.path().join("session"));
        store
            .set_session_status(session_id, crate::SessionStatus::Closed, None)
            .unwrap();
        let queue = store
            .submit(session_id, "fixture-head", "fixture-base")
            .unwrap();
        store
            .set_merge_status(queue.id, crate::MergeStatus::Rejected, None, None)
            .unwrap();
        store
            .conn
            .execute(
                "UPDATE merge_queue SET updated_at = 1 WHERE id = ?1",
                [queue.id],
            )
            .unwrap();
        let advisory = store
            .record_advisory(&crate::NewAdvisory {
                identity: "gc-fixture-child-advisory".into(),
                audience: crate::AdvisoryAudience::Session,
                producer: crate::AdvisoryProducer::Coordination,
                session_id: None,
                severity: crate::AdvisorySeverity::Warning,
                queue_entry_id: Some(queue.id),
                integration_sha: None,
                paths: Vec::new(),
                evidence: Vec::new(),
            })
            .unwrap();
        let resolved = store
            .resolve_entry_advisories_without_active_leases(&[queue.id], "fixture closed")
            .unwrap();
        assert!(resolved.iter().any(|item| item.id == advisory.id));

        let parent = gc_candidate(&store, crate::GcRowKind::MergeQueue, queue.id);
        let child = gc_candidate(&store, crate::GcRowKind::Advisory, advisory.id);
        assert_eq!(store.delete_gc_rows(&[child], 2, 2, 2).unwrap(), 1);
        assert_eq!(store.delete_gc_rows(&[parent], 2, 2, 2).unwrap(), 1);
    }

    #[test]
    fn gc_row_delete_api_rejects_batches_over_the_transaction_limit() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        let id = insert_gc_fixture_event(&mut store, "gc.fixture.oversized");
        let candidate = gc_candidate(&store, crate::GcRowKind::Event, id);
        let rows = vec![candidate; crate::error::GC_ROW_DELETE_BATCH_SIZE + 1];

        assert!(matches!(
            store.delete_gc_rows(&rows, 2, 2, 2),
            Err(BrokerError::GcRowBatchTooLarge { requested, max })
                if requested == rows.len() && max == crate::error::GC_ROW_DELETE_BATCH_SIZE
        ));
    }

    #[test]
    fn gc_journal_resume_rechecks_session_protection_before_deleting_a_batch() {
        let fixture = tempfile::tempdir().unwrap();
        let repo = fixture.path().join("repository");
        std::fs::create_dir_all(&repo).unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        std::fs::write(repo.join("README.md"), "fixture\n").unwrap();
        std::fs::write(repo.join(".gitignore"), "/.aethyme/\n").unwrap();
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-qm", "init"]);
        std::fs::create_dir(repo.join(".aethyme")).unwrap();
        std::fs::write(
            repo.join(".aethyme/broker.toml"),
            "[retention]\nartifact_sweep_budget_ms = 0\n",
        )
        .unwrap();
        // Private host coordination: the host's real worktree registry must not
        // decide whether this plan is complete, and a missing registry would.
        let database = fixture.path().join("host-state/host-operations.db");
        let mut broker = crate::Broker::open_for_compatibility_backfill(&repo)
            .unwrap()
            .with_host_operation_database(&database)
            .with_worktree_root(fixture.path().join("current-root"));
        let live_root = fixture.path().join("live-root");
        std::fs::create_dir(&live_root).unwrap();
        let live_marker = crate::broker::WorktreeRootMarker {
            schema_version: crate::broker::WORKTREE_ROOT_SCHEMA_VERSION,
            repository_key: "live-root".into(),
            repository_root: repo.clone(),
        };
        std::fs::write(
            live_root.join(crate::broker::WORKTREE_ROOT_MARKER),
            serde_json::to_vec(&live_marker).unwrap(),
        )
        .unwrap();
        crate::worktree_registry::register(
            &database,
            &live_root,
            &live_marker,
            crate::WorktreeRootSource::LibraryOverride,
        )
        .unwrap();

        let session_id =
            insert_gc_fixture_session(broker.store(), &fixture.path().join("session-worktree"));
        broker
            .store()
            .set_session_status(session_id, crate::SessionStatus::Closed, None)
            .unwrap();

        let unassociated_event_id =
            insert_gc_fixture_event(broker.store(), "gc.fixture.unassociated");
        broker
            .store()
            .conn
            .execute(
                "INSERT INTO events (schema_version, ts, kind, session_id, payload_json)
                 VALUES (1, 1, 'gc.fixture.session', ?1, NULL)",
                [session_id],
            )
            .unwrap();
        let protected_event_id = broker.store().conn.last_insert_rowid();

        let plan = broker.gc_plan().unwrap();
        assert!(
            plan.rows.iter().any(|row| {
                row.kind == crate::GcRowKind::Event && row.id == unassociated_event_id
            })
        );
        assert!(
            plan.rows
                .iter()
                .any(|row| { row.kind == crate::GcRowKind::Event && row.id == protected_event_id })
        );
        assert!(
            !broker
                .gc_apply_bounded(&plan.digest, Some(0))
                .unwrap()
                .complete,
            "zero budget must leave the plan in its durable journal"
        );

        // The public lifecycle API reopens cleanup_state after planning. The
        // older journal still names both event rows, but only the unassociated
        // row remains eligible. Validation must reject the whole batch before
        // that first row can be deleted.
        broker
            .store()
            .set_session_status(session_id, crate::SessionStatus::Active, None)
            .unwrap();
        let error = broker.gc_apply_bounded(&plan.digest, None).unwrap_err();
        assert!(
            matches!(
                &error,
                crate::BrokerOpError::Store(crate::BrokerError::GcRowEligibilityChanged {
                    id,
                    kind
                }) if *id == protected_event_id && kind.as_str() == "events"
            ),
            "unexpected resume error: {error}"
        );

        for id in [unassociated_event_id, protected_event_id] {
            let present: bool = broker
                .store()
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE id = ?1)",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(present, "event {id} must survive the rejected batch");
        }
        let journal_path = repo.join(".aethyme/gc-journal.json");
        let journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
        let remaining_rows: Vec<crate::GcRowCandidate> =
            serde_json::from_value(journal["remaining_rows"].clone()).unwrap();
        assert_eq!(
            remaining_rows, plan.rows,
            "failed batch must not advance the journal cursor"
        );

        // Explicitly abandon the frozen authorization after current session
        // protection changed. This archives the exact journal and leaves both
        // rows in place; a newly reviewed plan has a different candidate set.
        let exact_journal_bytes = std::fs::read(&journal_path).unwrap();
        let abandoned = broker.gc_abandon_pending(&plan.digest).unwrap();
        assert_eq!(abandoned.digest, plan.digest);
        assert!(!journal_path.exists());
        assert_eq!(
            std::fs::read(repo.join(&abandoned.archive_path)).unwrap(),
            exact_journal_bytes
        );
        for id in [unassociated_event_id, protected_event_id] {
            let present: bool = broker
                .store()
                .conn
                .query_row(
                    "SELECT EXISTS(SELECT 1 FROM events WHERE id = ?1)",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert!(present, "event {id} must survive journal abandonment");
        }
        let fresh_plan = broker.gc_plan().unwrap();
        assert_ne!(fresh_plan.digest, plan.digest);
        assert!(
            fresh_plan.rows.iter().any(|row| {
                row.kind == crate::GcRowKind::Event && row.id == unassociated_event_id
            })
        );
        assert!(
            !fresh_plan
                .rows
                .iter()
                .any(|row| { row.kind == crate::GcRowKind::Event && row.id == protected_event_id })
        );
        assert!(matches!(
            broker.gc_apply_bounded(&plan.digest, None),
            Err(crate::BrokerOpError::GcConfirmationMismatch { .. })
        ));
        assert!(
            !journal_path.exists(),
            "the abandoned confirmation cannot recreate its old journal"
        );
    }

    #[test]
    fn a_cleared_latest_failure_prevents_falling_back_to_an_older_pass() {
        let directory = tempfile::tempdir().unwrap();
        init_fixture_repository(directory.path());
        let mut store = BrokerStore::open_in_repo(directory.path()).unwrap();
        store
            .conn
            .execute(
                "INSERT INTO gate_results (
                     gate_name, tree_hash, definition_hash, status, created_at
                 ) VALUES ('unit', 'tree', 'definition', 'pass', 1)",
                [],
            )
            .unwrap();
        store
            .conn
            .execute(
                "INSERT INTO gate_results (
                     gate_name, tree_hash, definition_hash, status,
                     failure_class, created_at
                 ) VALUES ('unit', 'tree', 'definition', 'fail', 'test_failure', 2)",
                [],
            )
            .unwrap();

        assert_eq!(
            store
                .clear_cached_test_failures("unit", "tree", "operator review")
                .unwrap(),
            vec![2]
        );
        assert!(
            store
                .cached_gate_result_for_definition("unit", "tree", "definition")
                .unwrap()
                .is_none(),
            "clearing the newest failure must invalidate earlier cached proof"
        );
        assert!(
            store.cached_gate_result("unit", "tree").unwrap().is_none(),
            "the definition-agnostic lookup must also require a fresh run"
        );
    }
}

#[cfg(test)]
mod snapshot_tests {
    use super::*;

    #[test]
    fn readable_old_schema_is_migrated_only_in_a_temporary_snapshot() {
        let repo = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(repo.path().join(".aethyme")).unwrap();
        let database = repo.path().join(crate::BROKER_DB_RELPATH);
        let source = Connection::open(&database).unwrap();
        source
            .execute_batch(&format!(
                "CREATE TABLE meta (key TEXT PRIMARY KEY, value TEXT NOT NULL);\n\
                 INSERT INTO meta (key, value) VALUES ('schema_version', '1');\n{}",
                crate::schema::MIGRATION_V1
            ))
            .unwrap();
        drop(source);

        // The legacy fixture owns this database; an outer gate's
        // AETHYME_BROKER_DB override must not redirect the snapshot.
        let snapshot = BrokerStore::open_snapshot_at(&database).unwrap();
        assert!(snapshot.live_sessions().unwrap().is_empty());
        assert_eq!(
            schema::current_version(&snapshot.conn).unwrap(),
            crate::SCHEMA_VERSION
        );
        drop(snapshot);

        let source =
            Connection::open_with_flags(&database, OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap();
        assert_eq!(schema::current_version(&source).unwrap(), 1);
        let adoption_base_exists = source
            .prepare("PRAGMA table_info(sessions)")
            .unwrap()
            .query_map([], |row| row.get::<_, String>(1))
            .unwrap()
            .any(|column| column.unwrap() == "adoption_base");
        assert!(!adoption_base_exists);
    }
}

#[cfg(test)]
mod operation_history_tests {
    use super::*;

    fn store() -> BrokerStore {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate(&conn).unwrap();
        conn.execute_batch(
            "INSERT INTO sessions (
                 id, worktree_path, branch, origin, status,
                 created_at, updated_at, last_activity_at
             ) VALUES
                 (1, '/repo/one', 'agent/one', 'adopted', 'active', 1, 1, 1),
                 (2, '/repo/two', 'agent/two', 'adopted', 'active', 1, 1, 1);",
        )
        .unwrap();
        BrokerStore {
            conn,
            path: PathBuf::from(":memory:"),
            _snapshot_dir: None,
            binding_scope: None,
        }
    }

    fn operation(
        store: &mut BrokerStore,
        session_id: i64,
        provider: OperationProvider,
        repository: &str,
        status: OperationStatus,
    ) -> i64 {
        operation_with_identity(
            store,
            session_id,
            provider,
            repository,
            status,
            OperationIdentityProvenance::VerifiedCanonical,
        )
    }

    fn operation_with_identity(
        store: &mut BrokerStore,
        session_id: i64,
        provider: OperationProvider,
        repository: &str,
        status: OperationStatus,
        identity_provenance: OperationIdentityProvenance,
    ) -> i64 {
        let operation = store
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id,
                provider,
                repository: repository.into(),
                scope: "repository".into(),
                effect: OperationEffect::Write,
                authorization_reason: None,
                command_json: "[]".into(),
                pid: 1,
                host_operation_id: None,
                identity_provenance,
            })
            .unwrap();
        if status != OperationStatus::Prepared {
            store
                .transition_coordinated_operation(operation.id, status, None, None)
                .unwrap();
        }
        operation.id
    }

    #[test]
    fn remote_inspection_refuses_stale_operation_and_preserves_operator_decision() {
        let mut store = store();
        let id = operation(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/a",
            OperationStatus::OutcomeUnknown,
        );
        let observed = store.coordinated_operation(id).unwrap().unwrap();
        let decided = store
            .transition_coordinated_operation(
                id,
                OperationStatus::ReconciledSucceeded,
                Some(0),
                Some("{\"operator\":true}"),
            )
            .unwrap();
        assert!(
            store
                .record_unknown_operation_inspection(&observed, "{\"stale\":true}")
                .unwrap()
                .is_none()
        );
        let current = store.coordinated_operation(id).unwrap().unwrap();
        assert_eq!(
            serde_json::to_value(current).unwrap(),
            serde_json::to_value(decided).unwrap()
        );
        let inspected: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = 'operation.inspected'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(inspected, 0);
    }

    #[test]
    fn remote_inspection_preserves_newer_evidence_and_original_completion_time() {
        let mut store = store();
        let id = operation(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/a",
            OperationStatus::OutcomeUnknown,
        );
        let observed = store.coordinated_operation(id).unwrap().unwrap();
        let updated = store
            .record_unknown_operation_inspection(&observed, "{\"inspection\":1}")
            .unwrap()
            .unwrap();
        assert_eq!(updated.status, OperationStatus::OutcomeUnknown);
        assert_eq!(updated.finished_at, observed.finished_at);
        assert_eq!(updated.exit_code, observed.exit_code);
        assert!(
            store
                .record_unknown_operation_inspection(&observed, "{\"inspection\":2}")
                .unwrap()
                .is_none()
        );
        assert_eq!(
            store
                .coordinated_operation(id)
                .unwrap()
                .unwrap()
                .details_json,
            updated.details_json
        );
        let inspected: i64 = store
            .conn
            .query_row(
                "SELECT COUNT(*) FROM events WHERE kind = 'operation.inspected'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(inspected, 1);
    }

    fn ids(page: OperationHistoryPage) -> Vec<i64> {
        page.operations
            .into_iter()
            .map(|operation| operation.id)
            .collect()
    }

    #[test]
    fn operation_history_is_stably_paged_and_filters_every_selector() {
        let mut store = store();
        operation(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/a",
            OperationStatus::Succeeded,
        );
        operation(
            &mut store,
            2,
            OperationProvider::Github,
            "github.com/owner/b",
            OperationStatus::Failed,
        );
        operation(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/a",
            OperationStatus::Failed,
        );
        operation(
            &mut store,
            1,
            OperationProvider::Github,
            "github.com/owner/a",
            OperationStatus::Succeeded,
        );
        operation(
            &mut store,
            2,
            OperationProvider::Git,
            "github.com/owner/a",
            OperationStatus::Succeeded,
        );
        operation(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/b",
            OperationStatus::Running,
        );

        let first = store
            .operation_history(&OperationHistoryQuery {
                limit: 2,
                ..OperationHistoryQuery::default()
            })
            .unwrap();
        assert_eq!(ids(first.clone()), vec![6, 5]);
        assert_eq!(first.next_before_id, Some(5));
        let second = store
            .operation_history(&OperationHistoryQuery {
                limit: 2,
                before_id: first.next_before_id,
                ..OperationHistoryQuery::default()
            })
            .unwrap();
        assert_eq!(ids(second.clone()), vec![4, 3]);
        assert_eq!(second.next_before_id, Some(3));
        let last = store
            .operation_history(&OperationHistoryQuery {
                limit: 2,
                before_id: second.next_before_id,
                ..OperationHistoryQuery::default()
            })
            .unwrap();
        assert_eq!(ids(last.clone()), vec![2, 1]);
        assert_eq!(last.next_before_id, None);

        let cases = [
            (
                OperationHistoryQuery {
                    session_id: Some(1),
                    ..OperationHistoryQuery::default()
                },
                vec![6, 4, 3, 1],
            ),
            (
                OperationHistoryQuery {
                    status: Some(OperationStatus::Failed),
                    ..OperationHistoryQuery::default()
                },
                vec![3, 2],
            ),
            (
                OperationHistoryQuery {
                    repository: Some("github.com/owner/a".into()),
                    ..OperationHistoryQuery::default()
                },
                vec![5, 4, 3, 1],
            ),
            (
                OperationHistoryQuery {
                    provider: Some(OperationProvider::Github),
                    ..OperationHistoryQuery::default()
                },
                vec![4, 2],
            ),
        ];
        for (query, expected) in cases {
            assert_eq!(ids(store.operation_history(&query).unwrap()), expected);
        }

        let combined = store
            .operation_history(&OperationHistoryQuery {
                session_id: Some(1),
                status: Some(OperationStatus::Succeeded),
                repository: Some("github.com/owner/a".into()),
                provider: Some(OperationProvider::Github),
                ..OperationHistoryQuery::default()
            })
            .unwrap();
        assert_eq!(ids(combined), vec![4]);
    }

    /// Counts the virtual-machine steps SQLite takes, so the test sees the
    /// plan the bundled library really runs rather than one it describes.
    #[test]
    fn operation_history_reads_one_session_without_walking_its_provider() {
        let mut store = store();
        operation(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/a",
            OperationStatus::Succeeded,
        );
        store
            .conn
            .execute_batch(
                "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM n WHERE i < 20000)
                 INSERT INTO coordinated_operations
                     (session_id, provider, repository, scope, effect, status, command_json,
                      pid, created_at, updated_at)
                 SELECT 2, provider, repository, scope, effect, status, command_json,
                        pid, created_at, updated_at
                 FROM coordinated_operations, n WHERE id = 1;",
            )
            .unwrap();
        let steps = std::sync::Arc::new(std::sync::atomic::AtomicU64::new(0));
        let counter = steps.clone();
        store.conn.progress_handler(
            100,
            Some(move || {
                counter.fetch_add(100, std::sync::atomic::Ordering::Relaxed);
                false
            }),
        );
        let page = store
            .operation_history(&OperationHistoryQuery {
                session_id: Some(1),
                provider: Some(OperationProvider::Git),
                status: Some(OperationStatus::Succeeded),
                repository: Some("github.com/owner/a".into()),
                ..OperationHistoryQuery::default()
            })
            .unwrap();
        store.conn.progress_handler(0, None::<fn() -> bool>);
        assert_eq!(ids(page), vec![1]);
        let steps = steps.load(std::sync::atomic::Ordering::Relaxed);
        assert!(
            steps < 2_000,
            "read far more than one session: {steps} steps"
        );
    }

    #[test]
    fn operation_history_refuses_unbounded_limits() {
        let store = store();
        for limit in [0, MAX_OPERATION_HISTORY_LIMIT + 1] {
            assert!(matches!(
                store.operation_history(&OperationHistoryQuery {
                    limit,
                    ..OperationHistoryQuery::default()
                }),
                Err(BrokerError::InvalidOperationHistoryLimit { .. })
            ));
        }
    }

    #[test]
    fn operation_history_filters_legacy_and_canonical_identity_rows_by_persisted_values() {
        let mut store = store();
        operation_with_identity(
            &mut store,
            1,
            OperationProvider::Git,
            "github.com/owner/repo",
            OperationStatus::Succeeded,
            OperationIdentityProvenance::LegacyUnverifiedIdentity,
        );
        operation_with_identity(
            &mut store,
            2,
            OperationProvider::Git,
            "github.com/owner/repo",
            OperationStatus::Succeeded,
            OperationIdentityProvenance::VerifiedCanonical,
        );

        let page = store
            .operation_history(&OperationHistoryQuery {
                status: Some(OperationStatus::Succeeded),
                repository: Some("github.com/owner/repo".into()),
                provider: Some(OperationProvider::Git),
                ..OperationHistoryQuery::default()
            })
            .unwrap();
        assert_eq!(ids(page.clone()), vec![2, 1]);
        assert_eq!(
            page.operations[0].identity_provenance,
            OperationIdentityProvenance::VerifiedCanonical
        );
        assert_eq!(
            page.operations[1].identity_provenance,
            OperationIdentityProvenance::LegacyUnverifiedIdentity
        );
    }
}

#[cfg(test)]
mod review_ledger_tests {
    use super::*;

    fn store() -> BrokerStore {
        let conn = Connection::open_in_memory().unwrap();
        schema::migrate(&conn).unwrap();
        BrokerStore {
            conn,
            path: PathBuf::from(":memory:"),
            _snapshot_dir: None,
            binding_scope: None,
        }
    }

    /// The `created` flag, not the row, is what the executor acts on: it is how
    /// a re-run after a crash tells "I am the one who asked for this" from "it
    /// was already asked for". Losing that distinction is the difference
    /// between a missed review and two reviewers on one pull request.
    #[test]
    fn recording_the_same_head_twice_reports_the_second_as_not_created() {
        let mut store = store();
        let (first, created) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        assert!(created);
        let (second, created_again) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 200)
            .unwrap();
        assert!(!created_again);
        assert_eq!(first.id, second.id);
        assert_eq!(
            second.requested_at,
            Some(100),
            "the first request keeps its time"
        );
    }

    /// A new head is a new review. The router asks again when the change it was
    /// reviewing has moved, and the ledger must not read that as a duplicate.
    #[test]
    fn a_new_head_is_a_new_request() {
        let mut store = store();
        let (first, _) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        let (second, created) = store
            .record_review_request("o/r", 7, "security", "def", None, "chau7", 200)
            .unwrap();
        assert!(created);
        assert_ne!(first.id, second.id);
        assert_eq!(store.review_requests_for_pr("o/r", 7).unwrap().len(), 2);
    }

    #[test]
    fn a_state_change_is_readable_and_stamped() {
        let mut store = store();
        let (request, _) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        assert_eq!(request.state, ReviewRequestState::Requested);
        let updated = store
            .set_review_request_state(request.id, ReviewRequestState::Failed, Some("no tab"), 300)
            .unwrap();
        assert_eq!(updated.state, ReviewRequestState::Failed);
        assert_eq!(updated.detail.as_deref(), Some("no tab"));
        assert_eq!(updated.updated_at, 300);
        assert_eq!(updated.requested_at, Some(100));
        let reread = store.review_request(request.id).unwrap().unwrap();
        assert_eq!(reread.state, ReviewRequestState::Failed);
    }

    #[test]
    fn completion_keeps_request_and_provider_facts_separate() {
        let mut store = store();
        let (request, _) = store
            .record_review_request_with_trigger(
                "o/r",
                7,
                "security",
                "requested-commit",
                Some("base-commit"),
                "chau7",
                Some(ReviewTrigger::AdditionalCommit),
                100,
            )
            .unwrap();

        let completed = store
            .complete_review_request(
                request.id,
                "completed-commit",
                ReviewVerdict::ChangesRequested,
                "github",
                Some("reviewer-model"),
                Some("found a blocking issue"),
                200,
            )
            .unwrap();
        assert_eq!(completed.head_commit, "requested-commit");
        assert_eq!(
            completed.requested_for_commit.as_deref(),
            Some("requested-commit")
        );
        assert_eq!(completed.trigger, Some(ReviewTrigger::AdditionalCommit));
        assert_eq!(completed.requested_at, Some(100));
        assert_eq!(completed.completed_at, Some(200));
        assert_eq!(
            completed.completed_for_commit.as_deref(),
            Some("completed-commit")
        );
        assert_eq!(completed.verdict, Some(ReviewVerdict::ChangesRequested));
        assert_eq!(
            completed.reviewer,
            Some(ReviewerIdentity {
                provider: "github".into(),
                model: Some("reviewer-model".into()),
            })
        );
        assert_eq!(completed.detail.as_deref(), Some("found a blocking issue"));
    }

    #[test]
    fn an_unsolicited_completion_is_a_first_class_row() {
        let mut store = store();
        let (completion, created) = store
            .record_unsolicited_review_completion(
                "o/r",
                7,
                "security",
                "provider-commit",
                ReviewVerdict::Pass,
                "github",
                Some("reviewer-model"),
                Some("no findings"),
                200,
            )
            .unwrap();
        assert!(created);
        assert_eq!(completion.head_commit, "provider-commit");
        assert_eq!(completion.requested_for_commit, None);
        assert_eq!(completion.requested_at, None);
        assert_eq!(completion.trigger, Some(ReviewTrigger::Unsolicited));
        assert_eq!(completion.completed_at, Some(200));
        assert_eq!(
            completion.completed_for_commit.as_deref(),
            Some("provider-commit")
        );
        assert_eq!(completion.verdict, Some(ReviewVerdict::Pass));
        assert_eq!(completion.backend, "unsolicited");
        assert_eq!(
            completion
                .reviewer
                .as_ref()
                .map(|reviewer| reviewer.provider.as_str()),
            Some("github")
        );

        let (updated, duplicate) = store
            .record_unsolicited_review_completion(
                "o/r",
                7,
                "security",
                "provider-commit",
                ReviewVerdict::Commented,
                "github",
                None,
                None,
                300,
            )
            .unwrap();
        assert!(!duplicate);
        assert_eq!(updated.id, completion.id);
        assert_eq!(updated.verdict, Some(ReviewVerdict::Commented));
        assert_eq!(updated.completed_at, Some(300));
        assert_eq!(updated.reviewer.unwrap().model, None);
    }

    #[test]
    fn a_late_request_reconciles_an_unsolicited_completion_without_overwriting_it() {
        let mut store = store();
        let (completion, _) = store
            .record_unsolicited_review_completion(
                "o/r",
                7,
                "security",
                "same-commit",
                ReviewVerdict::Pass,
                "github",
                Some("reviewer-model"),
                Some("no findings"),
                200,
            )
            .unwrap();
        let (request, created) = store
            .record_review_request_with_trigger(
                "o/r",
                7,
                "security",
                "same-commit",
                None,
                "provider_comment",
                Some(ReviewTrigger::Scheduled),
                300,
            )
            .unwrap();
        assert!(!created);
        assert_eq!(request.id, completion.id);
        assert_eq!(request.requested_for_commit.as_deref(), Some("same-commit"));
        assert_eq!(request.requested_at, Some(300));
        assert_eq!(request.trigger, Some(ReviewTrigger::Scheduled));
        assert_eq!(request.backend, "provider_comment");
        assert_eq!(request.completed_at, Some(200));
        assert_eq!(request.verdict, Some(ReviewVerdict::Pass));
        assert_eq!(
            request
                .reviewer
                .as_ref()
                .and_then(|reviewer| reviewer.model.as_deref()),
            Some("reviewer-model")
        );
    }

    /// The dimension most worth waiving is usually the one with no row at all
    /// -- a provider that refused on quota, a dispatch that never happened. If
    /// waiving needed an existing request it would be unavailable exactly
    /// there, which is where #172 leaves the operator stuck.
    #[test]
    fn a_dimension_nobody_requested_can_still_be_waived() {
        let mut store = store();
        assert!(store.review_requests_for_pr("o/r", 7).unwrap().is_empty());

        let waived = store
            .waive_review_request("o/r", 7, "security", "abc", "waived by Ada: hotfix", 100)
            .unwrap();
        assert_eq!(waived.state, ReviewRequestState::Waived);
        assert_eq!(waived.detail.as_deref(), Some("waived by Ada: hotfix"));
        assert_eq!(
            waived.backend, "waiver",
            "no backend performed this, and naming one would credit a reviewer \
             who never looked"
        );
        assert_eq!(store.review_requests_for_pr("o/r", 7).unwrap().len(), 1);
    }

    /// One line per review per head, as everywhere else in this table. A second
    /// row would break the unique index, and duplicating the dimension in the
    /// ledger would make spend count it twice.
    #[test]
    fn waiving_a_requested_review_reuses_its_row() {
        let mut store = store();
        let (request, _) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();

        let waived = store
            .waive_review_request("o/r", 7, "security", "abc", "waived by Ada: hotfix", 300)
            .unwrap();
        assert_eq!(waived.id, request.id);
        assert_eq!(waived.state, ReviewRequestState::Waived);
        assert_eq!(
            waived.requested_at,
            Some(100),
            "when the review was asked for is history, not something a waiver rewrites"
        );
        assert_eq!(waived.updated_at, 300);
        assert_eq!(store.review_requests_for_pr("o/r", 7).unwrap().len(), 1);
    }

    /// The scope claim, at the storage layer: waiving one dimension at one head
    /// leaves every other row exactly as it was.
    #[test]
    fn waiving_one_dimension_leaves_the_others_untouched() {
        let mut store = store();
        store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        store
            .record_review_request("o/r", 7, "code", "abc", None, "chau7", 100)
            .unwrap();
        store
            .record_review_request("o/r", 7, "code", "def", None, "chau7", 100)
            .unwrap();

        store
            .waive_review_request("o/r", 7, "code", "abc", "waived by Ada: hotfix", 300)
            .unwrap();

        let states: Vec<(String, String, ReviewRequestState)> = store
            .review_requests_for_pr("o/r", 7)
            .unwrap()
            .into_iter()
            .map(|row| (row.review_type, row.head_commit, row.state))
            .collect();
        assert_eq!(
            states,
            vec![
                (
                    "security".to_string(),
                    "abc".to_string(),
                    ReviewRequestState::Requested
                ),
                (
                    "code".to_string(),
                    "abc".to_string(),
                    ReviewRequestState::Waived
                ),
                (
                    "code".to_string(),
                    "def".to_string(),
                    ReviewRequestState::Requested
                ),
            ]
        );
    }

    /// One pull request's ledger is one pull request's ledger. The scheduler
    /// reads spend per pull request, so a query that leaked a neighbour's rows
    /// would silently stop asking for reviews.
    #[test]
    fn requests_are_scoped_to_their_pull_request_and_repository() {
        let mut store = store();
        store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        store
            .record_review_request("o/r", 8, "security", "abc", None, "chau7", 100)
            .unwrap();
        store
            .record_review_request("o/other", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        assert_eq!(store.review_requests_for_pr("o/r", 7).unwrap().len(), 1);
    }

    /// The unique index makes a row permanent for its head, so without revival
    /// one failed `gh` call would settle a dimension forever: the next tick
    /// would find the row, count it as spend, and skip. Reviving reuses the row
    /// rather than inserting beside it, so the ledger keeps one line per review.
    #[test]
    fn a_review_nobody_was_asked_for_can_be_asked_for_again() {
        let mut store = store();
        let (first, _) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        store
            .set_review_request_state(
                first.id,
                ReviewRequestState::Abandoned,
                Some("the mention did not post"),
                150,
            )
            .unwrap();

        let (revived, created) = store
            .record_review_request("o/r", 7, "security", "abc", None, "provider_comment", 200)
            .unwrap();
        assert!(
            created,
            "reviving is the executor asking for the review, so it must read as created"
        );
        assert_eq!(revived.id, first.id, "one line per review, not two");
        assert_eq!(revived.state, ReviewRequestState::Requested);
        assert_eq!(
            revived.detail, None,
            "the old failure is not the new attempt"
        );
        assert_eq!(
            revived.backend, "provider_comment",
            "policy may have moved since the attempt"
        );
        assert_eq!(revived.requested_at, Some(200));
        assert_eq!(store.review_requests_for_pr("o/r", 7).unwrap().len(), 1);
    }

    /// Every other terminal state is an answer. Asking again would either
    /// duplicate work already done or re-run something that already produced no
    /// verdict for this exact head.
    #[test]
    fn a_settled_review_is_not_revived() {
        for settled in [
            ReviewRequestState::Satisfied,
            ReviewRequestState::Failed,
            ReviewRequestState::Recorded,
        ] {
            let mut store = store();
            let (first, _) = store
                .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
                .unwrap();
            if settled == ReviewRequestState::Satisfied {
                store
                    .complete_review_request(
                        first.id,
                        "abc",
                        ReviewVerdict::Pass,
                        "test-provider",
                        Some("test-model"),
                        None,
                        150,
                    )
                    .unwrap();
            } else {
                store
                    .set_review_request_state(first.id, settled, None, 150)
                    .unwrap();
            }
            let (again, created) = store
                .record_review_request("o/r", 7, "security", "abc", None, "chau7", 200)
                .unwrap();
            assert!(!created, "{settled:?} is an answer, not a retry");
            assert_eq!(again.state, settled);
        }
    }

    /// `max_concurrent` is a per-repository budget. Reading it from one pull
    /// request's rows multiplies the cap by the number of open pull requests,
    /// which is the exact failure a cap exists to prevent.
    #[test]
    fn in_flight_is_counted_across_the_repository() {
        let mut store = store();
        store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        store
            .record_review_request("o/r", 8, "security", "def", None, "chau7", 100)
            .unwrap();
        store
            .record_review_request("o/other", 9, "security", "ghi", None, "chau7", 100)
            .unwrap();
        let (settled, _) = store
            .record_review_request("o/r", 10, "security", "jkl", None, "chau7", 100)
            .unwrap();
        store
            .complete_review_request(
                settled.id,
                "jkl",
                ReviewVerdict::Pass,
                "test-provider",
                Some("test-model"),
                None,
                200,
            )
            .unwrap();

        let open = store.review_requests_in_flight("o/r").unwrap();
        assert_eq!(
            open.len(),
            2,
            "both open pull requests in this repository hold a slot, the neighbouring repository holds none, and a settled review holds nothing"
        );
        assert!(open.iter().all(|row| row.repository == "o/r"));
    }

    /// A reviewer reporting back names the review, not the row. Newest wins so
    /// a report that arrives now lands on what was most recently asked for;
    /// naming a head is how a late report about a superseded commit lands on
    /// the row it is actually about.
    #[test]
    fn the_latest_request_is_the_one_a_reviewer_reports_against() {
        let mut store = store();
        let (old, _) = store
            .record_review_request("o/r", 7, "security", "abc", None, "chau7", 100)
            .unwrap();
        let (current, _) = store
            .record_review_request("o/r", 7, "security", "def", None, "chau7", 200)
            .unwrap();

        let latest = store
            .latest_review_request("o/r", 7, "security", None)
            .unwrap()
            .unwrap();
        assert_eq!(latest.id, current.id);
        let named = store
            .latest_review_request("o/r", 7, "security", Some("abc"))
            .unwrap()
            .unwrap();
        assert_eq!(named.id, old.id);
        assert!(
            store
                .latest_review_request("o/r", 7, "performance", None)
                .unwrap()
                .is_none(),
            "a review nobody requested has no row to report against"
        );
    }

    /// An unsolicited completion has no request timestamp, but it is still a
    /// newer review fact when its completion arrived after the last request.
    /// The default reporting path must not attach a later provider result to an
    /// older requested row merely because that row has a non-null timestamp.
    #[test]
    fn the_latest_review_fact_includes_unsolicited_completions() {
        let mut store = store();
        store
            .record_review_request("o/r", 7, "security", "requested", None, "chau7", 100)
            .unwrap();
        store
            .record_unsolicited_review_completion(
                "o/r",
                7,
                "security",
                "completed",
                ReviewVerdict::Pass,
                "github",
                None,
                None,
                200,
            )
            .unwrap();

        let latest = store
            .latest_review_request("o/r", 7, "security", None)
            .unwrap()
            .unwrap();
        assert_eq!(latest.head_commit, "completed");
        assert_eq!(latest.requested_at, None);
        assert_eq!(latest.completed_at, Some(200));
    }
}
