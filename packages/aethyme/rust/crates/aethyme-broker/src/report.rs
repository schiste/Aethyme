//! Pure, allowlist-only inputs and outputs for local broker reports.
//!
//! The builder deliberately accepts rich broker rows but constructs a new
//! report schema field by field. Sensitive source fields therefore cannot
//! enter a snapshot through generic serialization or JSON pass-through.

use crate::Broker;
use crate::gates::GateRunOutcome;
use crate::types::{
    CoordinatedOperation, Event, GateFailureClass, GateStatus, OperationEffect, OperationProvider,
    OperationStatus, Session, SessionOrigin, SessionStatus,
};
use crate::version::BinaryBuild;
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Write;
use std::path::{Component, Path};

mod builder;
mod collect;
mod document;
mod filings;
mod filters;
mod inventory;
mod kinds;
mod last_failure;
mod naming;
mod safety;
mod slug;
mod write;

use document::inventory_error_message;
use document::read_report;
use document::report_relative_path;
use filings::load_filed_digests;
pub(crate) use filings::load_filing_index;
use filters::gate_failed;
use filters::is_safe_event_kind;
use filters::is_safe_repo_relative;
pub(crate) use inventory::ensure_safe_reports_directory;
pub use inventory::list_reports;
pub use inventory::show_report;
use last_failure::last_known_failure;
use naming::report_filename;
pub(crate) use naming::sha256_hex;
use naming::sync_directory;
use naming::validate_title;
use safety::compare_failure_candidates;
use safety::operation_failed;
use safety::safe_command_surface;
use safety::safe_failure_class;
use slug::gate_observation_from_event;
use slug::title_slug;
pub use write::prepare_report;
pub use write::write_report_atomic;

pub const REPORT_SNAPSHOT_SCHEMA_VERSION: u32 = 1;

pub const REPORT_DOCUMENT_SCHEMA_VERSION: u32 = 1;

pub const REPORT_INVENTORY_SCHEMA_VERSION: u32 = 1;

pub const REPORT_FILINGS_SCHEMA_VERSION: u32 = 1;

pub const REPORT_FILINGS_FILENAME: &str = ".filings.json";

pub const REPORT_MAX_BYTES: u64 = 8 * 1024 * 1024;

pub const REPORT_RECENT_EVENT_LIMIT: usize = 20;

pub const REPORT_RECENT_OPERATION_LIMIT: usize = 20;

pub const REPORT_RECENT_GATE_LIMIT: usize = 20;

/// User-facing report category. The spelling is part of the capture and
/// future filing contract, so it is deliberately narrower than free text.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    Bug,
    Improvement,
}

#[derive(Debug, thiserror::Error)]
pub enum ReportCaptureError {
    #[error("invalid report kind {0:?}; expected bug or improvement")]
    InvalidKind(String),
    #[error("invalid report title: {0}")]
    InvalidTitle(String),
    #[error(
        "invalid report output {0:?}; use a filename or .aethyme/reports/<filename> without subdirectories"
    )]
    InvalidOutput(String),
    #[error("report destination already exists: {0}")]
    DestinationExists(String),
    #[error("captured report not found: {0}")]
    ReportNotFound(String),
    #[error(
        "invalid issue form path {0:?}; use a .yml filename or .github/ISSUE_TEMPLATE/<filename>"
    )]
    InvalidIssueFormPath(String),
    #[error("repository issue form not found: {0}")]
    IssueFormNotFound(String),
    #[error("invalid repository issue form {path}: {reason}")]
    InvalidIssueForm { path: String, reason: String },
    #[error("issue form path must not be a symbolic link: {0}")]
    SymlinkedIssueFormPath(String),
    #[error("invalid captured report {path}: {reason}")]
    InvalidReport { path: String, reason: String },
    #[error("report directory must not be a symbolic link: {0}")]
    SymlinkedReportDirectory(String),
    #[error("report serialization: {0}")]
    Serialize(#[from] serde_json::Error),
    #[error(transparent)]
    Store(#[from] crate::BrokerError),
    #[error("{action} {path}: {source}")]
    Io {
        action: &'static str,
        path: String,
        #[source]
        source: std::io::Error,
    },
}

/// Complete, reviewable offline artifact. The title and kind are explicit
/// user input; all diagnostic data comes through F1's allowlist snapshot.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportDocument {
    pub schema_version: u32,
    pub kind: ReportKind,
    pub title: String,
    /// Unix epoch milliseconds supplied by the capture boundary.
    pub captured_at: i64,
    pub snapshot: ReportSnapshot,
}

/// A finalized report byte stream. All output modes consume these exact
/// bytes, preventing serialization drift between stdout, disk, and digest.
#[derive(Debug, Clone)]
pub struct PreparedReport {
    pub document: ReportDocument,
    pub bytes: Vec<u8>,
    pub sha256: String,
    pub suggested_filename: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReportCaptureResult {
    /// Repository-relative path. `None` means the report was emitted only
    /// to stdout.
    pub path: Option<String>,
    pub sha256: String,
    pub bytes: usize,
}

/// Stable filed/unfiled state exposed by report inventory commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportFilingState {
    Unfiled,
    Filed,
}

/// Stable v1 summary shared by `report list --json` and `report show --json`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReportSummary {
    pub path: String,
    pub title: String,
    pub captured_at: i64,
    pub kind: ReportKind,
    /// Aethyme binary version recorded in the report snapshot.
    pub version: String,
    pub report_schema_version: u32,
    /// Lowercase SHA-256 of the exact current artifact bytes.
    pub digest: String,
    pub filing_state: ReportFilingState,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct InvalidReportEntry {
    pub path: String,
    pub error: String,
}

/// Stable v1 JSON output of `report list`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReportList {
    pub schema_version: u32,
    pub reports: Vec<ReportSummary>,
    pub invalid: Vec<InvalidReportEntry>,
}

/// Stable v1 JSON output of `report show`.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReportInspection {
    pub schema_version: u32,
    pub summary: ReportSummary,
    pub report: ReportDocument,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub(crate) struct ReportFilingIndex {
    pub(crate) schema_version: u32,
    pub(crate) filings: BTreeMap<String, serde_json::Value>,
}

/// One observed gate result plus event metadata used in the report snapshot.
#[derive(Debug, Clone, Copy)]
pub struct ReportGateObservation<'a> {
    pub outcome: &'a GateRunOutcome,
    /// Unix epoch milliseconds.
    pub recorded_at: i64,
    /// Relevant gate-trigger path, when known. Unsafe or absolute spellings
    /// are omitted by the builder.
    pub triggered_by: Option<&'a str>,
}

/// Pure builder for a redacted report snapshot.
///
/// It performs no filesystem, environment, database, Git, or network access.
/// Capture layers gather rows and platform strings; this type only projects
/// them through the explicit report allowlist.
pub struct ReportSnapshotBuilder<'a> {
    build: &'a BinaryBuild,
    os: &'a str,
    arch: &'a str,
    session: Option<&'a Session>,
    events: &'a [Event],
    operations: &'a [CoordinatedOperation],
    gates: &'a [ReportGateObservation<'a>],
    include_task: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportSnapshot {
    pub schema_version: u32,
    pub includes_task: bool,
    pub build: ReportBuild,
    pub platform: ReportPlatform,
    pub session: Option<ReportSession>,
    pub recent_event_types: Vec<ReportEventType>,
    pub operations: Vec<ReportOperation>,
    pub gates: Vec<ReportGateProvenance>,
    #[serde(default)]
    pub graph_integrity: Vec<ReportGraphIntegrity>,
    pub last_known_failure: Option<ReportLastFailure>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportGraphIntegrity {
    pub session_id: Option<i64>,
    pub status: crate::GraphIntegrityStatus,
    pub tree_hash: String,
    pub policy_digest: String,
    pub engine_version: Option<String>,
    pub changed_paths: Vec<String>,
    pub recorded_at: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportBuild {
    pub version: String,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportPlatform {
    pub os: String,
    pub arch: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportSession {
    pub id: i64,
    pub branch: String,
    pub origin: SessionOrigin,
    pub status: SessionStatus,
    pub diff_base: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub task: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportEventType {
    pub id: i64,
    pub recorded_at: i64,
    pub kind: String,
    pub session_id: Option<i64>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportOperation {
    pub id: i64,
    pub session_id: i64,
    pub provider: OperationProvider,
    pub repository: String,
    pub effect: OperationEffect,
    pub status: OperationStatus,
    pub exit_code: Option<i64>,
    pub started_at: i64,
    pub finished_at: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub authorization_reason: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportGateCacheSource {
    Executed,
    CacheHit,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ReportGateProvenance {
    pub gate: String,
    pub tree_hash: String,
    pub status: GateStatus,
    pub failure_class: Option<GateFailureClass>,
    pub cache_source: ReportGateCacheSource,
    pub exit_code: Option<i64>,
    pub duration_ms: Option<i64>,
    pub recorded_at: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub triggered_by: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum ReportLastFailure {
    BrokerCommand {
        command_surface: String,
        failure_class: String,
        session_id: Option<i64>,
        operation_id: Option<i64>,
        queue_entry_id: Option<i64>,
        recorded_at: i64,
        exit_code: u8,
    },
    Session {
        session_id: i64,
        recorded_at: i64,
        exit_code: i64,
    },
    Operation {
        operation_id: i64,
        recorded_at: i64,
        status: OperationStatus,
        exit_code: Option<i64>,
    },
    Gate {
        gate: String,
        tree_hash: String,
        recorded_at: i64,
        status: GateStatus,
        failure_class: Option<GateFailureClass>,
        exit_code: Option<i64>,
        cache_source: ReportGateCacheSource,
    },
}

struct FailureCandidate {
    recorded_at: i64,
    source_rank: u8,
    stable_key: String,
    failure: ReportLastFailure,
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::process::Command;

    use super::*;

    fn build() -> BinaryBuild {
        BinaryBuild {
            version: "0.1.5".into(),
            revision: Some("abcdef0123456789".into()),
            describe: Some("v0.1.5-1-gabc".into()),
            commit: Some("abcdef0123456789".into()),
            path: Some("/private/bin/aethyme-BINARY-PATH-SECRET".into()),
        }
    }

    fn session() -> Session {
        Session {
            id: 42,
            worktree_path: "/private/repo/WORKTREE-PATH-SECRET".into(),
            branch: "agent/report-capture".into(),
            origin: SessionOrigin::Adopted,
            status: SessionStatus::Exited,
            cleanup_state: crate::SessionCleanupState::Open,
            closed_at: None,
            cleanup_completed_at: None,
            task: Some("TASK-TEXT-SECRET".into()),
            diff_base: Some("0123456789abcdef".into()),
            adoption_base: Some("0123456789abcdef".into()),
            adopted_head: Some("0123456789abcdef".into()),
            accepted_session_head: None,
            accepted_integration_commit: None,
            accepted_integration_tree: None,
            accepted_queue_entry_id: None,
            accepted_at: None,
            repository_contract: None,
            pid: Some(999),
            command: Some("COMMAND-SECRET --token TOKEN-SECRET".into()),
            log_path: Some("/private/log/SESSION-LOG-SECRET".into()),
            exit_code: Some(17),
            created_at: 100,
            updated_at: 500,
            last_activity_at: 490,
            agent_identity: None,
            repository_name: None,
            tab_name: None,
            ai_provider: None,
            short_name: None,
        }
    }

    fn event(id: i64, kind: &str, payload: &str) -> Event {
        Event {
            id,
            schema_version: 1,
            ts: id * 10,
            kind: kind.into(),
            session_id: Some(42),
            payload_json: Some(payload.into()),
        }
    }

    fn operation() -> CoordinatedOperation {
        CoordinatedOperation {
            id: 7,
            session_id: 42,
            provider: OperationProvider::Github,
            repository: "owner/repo".into(),
            scope: "/private/repo/OPERATION-SCOPE-PATH-SECRET".into(),
            effect: OperationEffect::Write,
            status: OperationStatus::Failed,
            authorization_reason: Some("OPERATION-REASON-SECRET".into()),
            command_json: r#"["issue","create","FILE-CONTENT-SECRET"]"#.into(),
            pid: 1234,
            exit_code: Some(2),
            details_json: Some(r#"{"diff":"DIFF-SECRET","hunk":"HUNK-SECRET"}"#.into()),
            created_at: 200,
            updated_at: 300,
            finished_at: Some(300),
            host_operation_id: None,
            identity_provenance: crate::OperationIdentityProvenance::LegacyUnverifiedIdentity,
            agent_provenance: None,
        }
    }

    fn gate() -> GateRunOutcome {
        GateRunOutcome {
            gate: "cargo-test".into(),
            run_id: None,
            tree_hash: "fedcba9876543210".into(),
            definition_hash: "test-definition".into(),
            cache_provenance: None,
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            wait_duration_ms: Some(5),
            first_output_ms: Some(10),
            output_bytes: Some(20),
            status: GateStatus::Fail,
            failure_class: Some(GateFailureClass::TestFailure),
            cached: false,
            exit_code: Some(101),
            duration_ms: Some(1200),
            log_path: Some("/private/log/GATE-LOG-SECRET".into()),
            environment: crate::GateEnvironment::default(),
            host_fault: false,
            environment_text_test_failure: false,
        }
    }

    #[test]
    fn default_snapshot_is_an_explicit_forbidden_field_boundary() {
        let build = build();
        let session = session();
        let events = vec![
            event(
                8,
                "gate.failed",
                r#"{"content":"FILE-CONTENT-SECRET","diff":"DIFF-SECRET","hunk":"HUNK-SECRET"}"#,
            ),
            event(
                9,
                crate::events::GRAPH_INTEGRITY_CHECKED,
                r#"{"status":"stale","enforced":true,"tree":"graph-tree","policy":"graph-policy","engine_version":"0.7.3","changed_paths":[".aethyme/graph/src/lib.rs.bin","/private/repo/ABSOLUTE-GRAPH-PATH-SECRET"],"reason":"GRAPH-REASON-SECRET"}"#,
            ),
        ];
        let operations = vec![operation()];
        let gate = gate();
        let gates = vec![ReportGateObservation {
            outcome: &gate,
            recorded_at: 400,
            triggered_by: Some("/private/repo/ABSOLUTE-TRIGGER-PATH-SECRET"),
        }];

        let snapshot = ReportSnapshotBuilder::new(&build, "linux", "x86_64")
            .session(&session)
            .recent_events(&events)
            .operations(&operations)
            .gate_observations(&gates)
            .build();
        let json = serde_json::to_string_pretty(&snapshot).unwrap();
        let value = serde_json::to_value(&snapshot).unwrap();

        for forbidden in [
            "BINARY-PATH-SECRET",
            "WORKTREE-PATH-SECRET",
            "TASK-TEXT-SECRET",
            "COMMAND-SECRET",
            "TOKEN-SECRET",
            "SESSION-LOG-SECRET",
            "OPERATION-SCOPE-PATH-SECRET",
            "OPERATION-REASON-SECRET",
            "FILE-CONTENT-SECRET",
            "DIFF-SECRET",
            "HUNK-SECRET",
            "GATE-LOG-SECRET",
            "ABSOLUTE-TRIGGER-PATH-SECRET",
            "ABSOLUTE-GRAPH-PATH-SECRET",
            "GRAPH-REASON-SECRET",
        ] {
            assert!(
                !json.contains(forbidden),
                "leaked forbidden value {forbidden}"
            );
        }
        assert!(!snapshot.includes_task);
        assert_eq!(snapshot.session.as_ref().unwrap().task, None);
        assert_eq!(snapshot.operations[0].authorization_reason, None);
        assert_eq!(snapshot.gates[0].triggered_by, None);
        assert_eq!(snapshot.graph_integrity.len(), 1);
        assert_eq!(snapshot.graph_integrity[0].tree_hash, "graph-tree");
        assert_eq!(
            snapshot.graph_integrity[0].changed_paths,
            vec![".aethyme/graph/src/lib.rs.bin"]
        );

        let root_keys = value
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            root_keys,
            BTreeSet::from([
                "build",
                "gates",
                "graph_integrity",
                "includes_task",
                "last_known_failure",
                "operations",
                "platform",
                "recent_event_types",
                "schema_version",
                "session",
            ])
        );
        let session_keys = value["session"]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            session_keys,
            BTreeSet::from(["branch", "diff_base", "id", "origin", "status"])
        );
        let operation_keys = value["operations"][0]
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect::<BTreeSet<_>>();
        assert_eq!(
            operation_keys,
            BTreeSet::from([
                "effect",
                "exit_code",
                "finished_at",
                "id",
                "provider",
                "repository",
                "session_id",
                "started_at",
                "status",
            ])
        );
    }

    #[test]
    fn include_task_is_the_only_task_and_reason_opt_in() {
        let build = build();
        let session = session();
        let operations = vec![operation()];
        let snapshot = ReportSnapshotBuilder::new(&build, "macos", "aarch64")
            .session(&session)
            .operations(&operations)
            .include_task(true)
            .build();

        assert!(snapshot.includes_task);
        assert_eq!(
            snapshot.session.unwrap().task.as_deref(),
            Some("TASK-TEXT-SECRET")
        );
        assert_eq!(
            snapshot.operations[0].authorization_reason.as_deref(),
            Some("OPERATION-REASON-SECRET")
        );
    }

    #[test]
    fn snapshot_is_bounded_and_deterministic_with_relative_paths_only() {
        let build = build();
        let events = (1..=REPORT_RECENT_EVENT_LIMIT as i64 + 5)
            .rev()
            .map(|id| event(id, "gate.passed", "PAYLOAD-SECRET"))
            .collect::<Vec<_>>();
        let first_gate = GateRunOutcome {
            status: GateStatus::Pass,
            cached: true,
            exit_code: Some(0),
            ..gate()
        };
        let second_gate = GateRunOutcome {
            gate: "lint".into(),
            run_id: None,
            tree_hash: "aaaaaaaaaaaaaaaa".into(),
            definition_hash: "lint-definition".into(),
            cache_provenance: None,
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            wait_duration_ms: Some(0),
            first_output_ms: Some(1),
            output_bytes: Some(2),
            status: GateStatus::Pass,
            failure_class: None,
            cached: false,
            exit_code: Some(0),
            duration_ms: Some(10),
            log_path: None,
            environment: crate::GateEnvironment::default(),
            host_fault: false,
            environment_text_test_failure: false,
        };
        let gates = vec![
            ReportGateObservation {
                outcome: &first_gate,
                recorded_at: 100,
                triggered_by: Some("src/lib.rs"),
            },
            ReportGateObservation {
                outcome: &second_gate,
                recorded_at: 100,
                triggered_by: Some("../outside.rs"),
            },
        ];

        let make = || {
            ReportSnapshotBuilder::new(&build, "linux", "x86_64")
                .recent_events(&events)
                .gate_observations(&gates)
                .build()
        };
        let first = make();
        let second = make();

        assert_eq!(first, second);
        assert_eq!(first.recent_event_types.len(), REPORT_RECENT_EVENT_LIMIT);
        assert_eq!(first.recent_event_types[0].id, 25);
        assert_eq!(first.recent_event_types.last().unwrap().id, 6);
        assert_eq!(first.gates[0].gate, "cargo-test");
        assert_eq!(first.gates[0].triggered_by.as_deref(), Some("src/lib.rs"));
        assert_eq!(first.gates[1].triggered_by, None);
    }

    #[test]
    fn last_known_failure_uses_latest_timestamp_without_failure_text() {
        let build = build();
        let session = session();
        let operations = vec![operation()];
        let gate = gate();
        let gates = vec![ReportGateObservation {
            outcome: &gate,
            recorded_at: 400,
            triggered_by: None,
        }];

        let snapshot = ReportSnapshotBuilder::new(&build, "linux", "x86_64")
            .session(&session)
            .operations(&operations)
            .gate_observations(&gates)
            .build();

        assert_eq!(
            snapshot.last_known_failure,
            Some(ReportLastFailure::Session {
                session_id: 42,
                recorded_at: 500,
                exit_code: 17,
            })
        );
    }

    #[test]
    fn successful_command_outcome_supersedes_the_same_redacted_failure() {
        let build = build();
        let failed = event(
            60,
            crate::events::BROKER_COMMAND_FAILED,
            r#"{"command_surface":"broker.submit","exit_code":1,"failure_class":"submission_failed","operation_id":null,"queue_entry_id":null}"#,
        );
        let recovered = event(
            61,
            crate::events::BROKER_COMMAND_SUCCEEDED,
            r#"{"command_surface":"broker.submit","exit_code":0,"failure_class":null,"operation_id":null,"queue_entry_id":12}"#,
        );
        let events = [failed, recovered];
        let snapshot = ReportSnapshotBuilder::new(&build, "linux", "x86_64")
            .recent_events(&events)
            .build();
        assert_eq!(snapshot.last_known_failure, None);
    }

    fn init_repo(path: &Path) {
        let status = Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .current_dir(path)
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[test]
    fn prepared_bytes_have_stable_sha256_and_atomic_no_clobber_output() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let mut broker = Broker::open(tmp.path()).unwrap();
        let report = prepare_report(
            &mut broker,
            ReportKind::Bug,
            "Gate failed",
            None,
            false,
            1_234,
        )
        .unwrap();

        assert_eq!(report.sha256, sha256_hex(&report.bytes));
        assert_eq!(report.bytes.last(), Some(&b'\n'));
        assert_eq!(report.suggested_filename, "1234-bug-gate-failed.json");

        let first =
            write_report_atomic(tmp.path(), Some(Path::new("review.json")), &report).unwrap();
        assert_eq!(first.path.as_deref(), Some(".aethyme/reports/review.json"));
        assert_eq!(
            std::fs::read(tmp.path().join(first.path.unwrap())).unwrap(),
            report.bytes
        );
        assert!(matches!(
            write_report_atomic(tmp.path(), Some(Path::new("review.json")), &report),
            Err(ReportCaptureError::DestinationExists(_))
        ));
        assert!(
            std::fs::read_dir(tmp.path().join(".aethyme/reports"))
                .unwrap()
                .all(|entry| !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".report-"))
        );

        let default_first = write_report_atomic(tmp.path(), None, &report).unwrap();
        let default_second = write_report_atomic(tmp.path(), None, &report).unwrap();
        assert_eq!(
            default_first.path.as_deref(),
            Some(".aethyme/reports/1234-bug-gate-failed.json")
        );
        assert_eq!(
            default_second.path.as_deref(),
            Some(".aethyme/reports/1234-bug-gate-failed-1.json")
        );
    }

    #[test]
    fn preparation_preserves_cached_gate_provenance_from_events() {
        let tmp = tempfile::tempdir().unwrap();
        init_repo(tmp.path());
        let mut broker = Broker::open(tmp.path()).unwrap();
        broker
            .store()
            .append_event(
                crate::events::GATE_CACHED,
                None,
                Some(&crate::events::gate_cached_payload(
                    "cargo-test",
                    "0123456789abcdef",
                    42,
                    GateStatus::Pass,
                    None,
                    7,
                    &crate::GateCacheProvenance {
                        execution_profile_digest: Some("sha256:profile".into()),
                        profile_scope: "fixture profile scope".into(),
                    },
                )),
            )
            .unwrap();

        let report = prepare_report(
            &mut broker,
            ReportKind::Improvement,
            "Cache provenance",
            None,
            false,
            2_000,
        )
        .unwrap();
        let gate = &report.document.snapshot.gates[0];
        assert_eq!(gate.gate, "cargo-test");
        assert_eq!(gate.tree_hash, "0123456789abcdef");
        assert_eq!(gate.cache_source, ReportGateCacheSource::CacheHit);
        assert_eq!(gate.duration_ms, Some(42));
    }

    #[test]
    fn report_output_is_confined_and_titles_are_single_line() {
        for unsafe_path in [
            Path::new("../report.json"),
            Path::new("/tmp/report.json"),
            Path::new("nested/report.json"),
            Path::new(".aethyme/reports/nested/report.json"),
            Path::new(".filings.json"),
            Path::new(".report-temporary"),
        ] {
            assert!(matches!(
                report_filename(unsafe_path),
                Err(ReportCaptureError::InvalidOutput(_))
            ));
        }
        assert_eq!(
            report_filename(Path::new(".aethyme/reports/review.json")).unwrap(),
            "review.json"
        );
        assert!(validate_title("Useful title").is_ok());
        assert!(validate_title("line one\nline two").is_err());
        assert!(validate_title("  ").is_err());
    }

    #[test]
    fn sha256_matches_the_standard_empty_vector() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
    }
}
