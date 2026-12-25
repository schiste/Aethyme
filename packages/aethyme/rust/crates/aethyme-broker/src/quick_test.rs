//! Built-in broker smoke test for first-run confidence checks.

mod chau7_detection;
mod fixture_ownership_checks;
mod fixture_removal;
mod fixture_repo;
mod gate_fixture;
mod report_detail;
mod smoke_run;

#[cfg(test)]
use std::path::Path;
use std::path::PathBuf;

pub use chau7_detection::detect_chau7_environment;
pub use smoke_run::{run_broker_quick_test, run_broker_quick_test_with_options};

use crate::BrokerOpError;
#[cfg(test)]
use crate::gates::GateRunOutcome;
use crate::types::{GateFailureClass, GateStatus, MergeStatus};
#[cfg(test)]
use chau7_detection::detect_chau7_from_pairs;
use fixture_repo::git;
use gate_fixture::{find_gate_outcome, gate_outcomes, install_gate_fixture};
use report_detail::{describe_unverified, short_commit, step};

const CHAU7_SKIP_MESSAGE: &str = "this test is designed to run in Chau7";
const FIXTURE_GATE_NAME: &str = "quick-test-fixture";

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum QuickTestMode {
    Generic,
    Chau7,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct Chau7Probe {
    pub detected: bool,
    /// Environment marker names only; values can contain session ids.
    pub markers: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct QuickTestStep {
    pub name: &'static str,
    pub status: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct QuickTestOptions {
    pub with_gate: bool,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct QuickTestGateOutcome {
    pub gate: String,
    pub tree_hash: String,
    pub status: GateStatus,
    pub failure_class: Option<GateFailureClass>,
    pub cached: bool,
    pub exit_code: Option<i64>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct QuickTestGateReport {
    pub gate_name: String,
    pub passing_entry_id: i64,
    pub passing_outcomes: Vec<QuickTestGateOutcome>,
    pub failing_entry_id: i64,
    pub failing_entry_status: MergeStatus,
    pub failing_outcomes: Vec<QuickTestGateOutcome>,
}

#[derive(Debug, serde::Serialize)]
pub struct QuickTestReport {
    pub ok: bool,
    pub skipped: bool,
    pub mode: QuickTestMode,
    pub with_gate: bool,
    pub message: String,
    pub temp_repo: String,
    pub temp_repo_removed: bool,
    pub chau7: Chau7Probe,
    pub session_id: Option<i64>,
    pub queue_entry_id: Option<i64>,
    pub integration_head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gate_fixture: Option<QuickTestGateReport>,
    pub steps: Vec<QuickTestStep>,
}

#[derive(Debug, thiserror::Error)]
pub enum QuickTestError {
    #[error("io: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Broker(#[from] BrokerOpError),
    #[error("git {args} failed: {stderr}")]
    Git { args: String, stderr: String },
    #[error("aethyme init did not certify the temporary repo")]
    InitNotCertified,
    #[error(
        "quick-test broker database escaped its owned fixture: expected {expected}, resolved {resolved}"
    )]
    BrokerDatabaseRedirected {
        expected: PathBuf,
        resolved: PathBuf,
    },
    #[error("broker submit did not verify the smoke commit: {reason}")]
    SubmitNotVerified { reason: String },
    #[error("broker gated quick test did not run the fixture gate")]
    GateNotRun,
    #[error("broker gated quick test fixture gate did not pass")]
    GateDidNotPass,
    #[error("broker gated quick test failing fixture was not rejected")]
    GateFailureNotRejected,
    #[error("broker gated quick test fixture gate did not fail")]
    GateDidNotFail,
}

struct TempRepo {
    path: PathBuf,
    storage: Option<crate::test_storage::TestStorage>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_chau7_without_exposing_marker_values() {
        let probe = detect_chau7_from_pairs([
            ("CHAU7_SESSION_ID", "secret-session"),
            ("TERM_PROGRAM", "Chau7"),
            ("OTHER", "X-Chau7-Session: secret"),
        ]);

        assert!(probe.detected);
        assert_eq!(probe.markers, vec!["CHAU7_SESSION_ID", "TERM_PROGRAM"]);
        assert!(!probe.markers.iter().any(|marker| marker.contains("secret")));
    }

    #[test]
    fn generic_quick_test_verifies_in_disposable_repo() {
        let report = run_broker_quick_test(QuickTestMode::Generic).unwrap();

        assert!(report.ok);
        assert!(!report.skipped);
        assert!(!report.with_gate);
        assert!(report.temp_repo_removed);
        assert!(report.session_id.is_some());
        assert!(report.queue_entry_id.is_some());
        assert!(report.integration_head.is_some());
        assert!(report.gate_fixture.is_none());
        assert!(report.steps.iter().any(|step| step.name == "broker-submit"));
        assert_fixture_container_removed(&report);
    }

    #[test]
    fn gated_quick_test_verifies_pass_and_rejects_fail() {
        let report = run_broker_quick_test_with_options(
            QuickTestMode::Generic,
            QuickTestOptions { with_gate: true },
        )
        .unwrap();

        assert!(report.ok);
        assert!(report.with_gate);
        assert!(report.temp_repo_removed);
        assert_fixture_container_removed(&report);
        let gate = report.gate_fixture.expect("gate fixture report");
        assert_eq!(gate.gate_name, FIXTURE_GATE_NAME);
        assert!(
            gate.passing_outcomes
                .iter()
                .any(|outcome| outcome.gate == FIXTURE_GATE_NAME
                    && outcome.status == GateStatus::Pass
                    && !outcome.cached)
        );
        assert_eq!(gate.failing_entry_status, MergeStatus::Rejected);
        assert!(
            gate.failing_outcomes
                .iter()
                .any(|outcome| outcome.gate == FIXTURE_GATE_NAME
                    && outcome.status == GateStatus::Fail
                    && !outcome.cached)
        );
        assert!(
            report
                .steps
                .iter()
                .any(|step| step.name == "broker-submit-failing-gate")
        );
    }

    #[test]
    fn early_quick_test_failure_removes_the_owned_fixture_container() {
        let temp_repo = TempRepo::create().unwrap();
        let owner = temp_repo.storage().root().to_path_buf();
        let failure = git(temp_repo.path(), &["not-a-real-git-subcommand"]);
        assert!(matches!(failure, Err(QuickTestError::Git { .. })));

        drop(temp_repo);

        assert!(!owner.exists());
    }

    #[test]
    fn hostile_broker_database_child_environment_is_refused_before_database_creation() {
        const CHILD_MARKER: &str = "AETHYME_TEST_QUICK_TEST_BROKER_DB_CHILD";
        if std::env::var(CHILD_MARKER).is_ok_and(|value| value == "child") {
            let external_database = PathBuf::from(std::env::var_os(crate::BROKER_DB_ENV).unwrap());
            let result = run_broker_quick_test(QuickTestMode::Generic);
            assert!(
                matches!(
                    &result,
                    Err(QuickTestError::BrokerDatabaseRedirected { resolved, .. })
                        if resolved == &external_database
                ),
                "unexpected quick-test result: {result:?}"
            );
            assert!(!external_database.exists());
            return;
        }

        let parent = tempfile::tempdir().unwrap();
        let external_database = parent.path().join("external-broker.db");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg("--exact")
            .arg(
                "quick_test::tests::hostile_broker_database_child_environment_is_refused_before_database_creation",
            )
            .arg("--nocapture")
            .env(CHILD_MARKER, "child")
            .env(crate::BROKER_DB_ENV, &external_database)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "child test failed: stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(!external_database.exists());
    }

    #[test]
    fn failure_after_trust_and_broker_creation_removes_the_owned_container() {
        let temp_repo = TempRepo::create().unwrap();
        let owner = temp_repo.storage().root().to_path_buf();
        git(temp_repo.path(), &["init", "-q", "-b", "main"]).unwrap();
        git(
            temp_repo.path(),
            &["config", "user.email", "smoke@example.invalid"],
        )
        .unwrap();
        git(temp_repo.path(), &["config", "user.name", "Aethyme Smoke"]).unwrap();
        std::fs::write(temp_repo.path().join("README.md"), "hello\n").unwrap();
        git(temp_repo.path(), &["add", "README.md"]).unwrap();
        git(temp_repo.path(), &["commit", "-q", "-m", "initial commit"]).unwrap();

        temp_repo.ensure_broker_database_is_owned().unwrap();
        let init = crate::init::guided_init(temp_repo.path()).unwrap();
        assert!(init.certified());
        install_gate_fixture(temp_repo.path()).unwrap();
        git(
            temp_repo.path(),
            &["add", ".aethyme/gates.toml", "PASS_GATE"],
        )
        .unwrap();
        git(
            temp_repo.path(),
            &["commit", "-q", "-m", "test: add broker gate fixture"],
        )
        .unwrap();

        let policy = crate::broker::gate_trust::policy_at_root(temp_repo.path()).unwrap();
        let record = crate::broker::gate_trust::record_path_for_host_state(
            temp_repo.path(),
            &temp_repo.storage().host_state_dir(),
        )
        .unwrap();
        crate::broker::gate_trust::record_trust_at_path(
            temp_repo.path(),
            &record,
            &[&policy.policy_sha256],
            "quick_test",
        )
        .unwrap();
        assert!(record.is_file());

        let failure = (|| -> Result<(), QuickTestError> {
            let _broker = temp_repo.open_broker()?;
            Err(QuickTestError::GateDidNotPass)
        })();
        assert!(matches!(failure, Err(QuickTestError::GateDidNotPass)));

        drop(temp_repo);

        assert!(!owner.exists());
    }

    fn assert_fixture_container_removed(report: &QuickTestReport) {
        let repository = Path::new(&report.temp_repo);
        let owner = repository.parent().expect("repository is inside its owner");
        assert!(!repository.exists());
        assert!(!owner.exists());
    }
}

#[cfg(test)]
mod not_verified_tests {
    use super::*;

    fn gate(name: &str, status: GateStatus, class: Option<GateFailureClass>) -> GateRunOutcome {
        GateRunOutcome {
            gate: name.to_string(),
            run_id: None,
            tree_hash: "t".into(),
            definition_hash: "d".into(),
            cache_provenance: None,
            resource_lease: None,
            managed_cache: None,
            broker_database: None,
            status,
            failure_class: class,
            cached: false,
            exit_code: None,
            duration_ms: None,
            wait_duration_ms: None,
            first_output_ms: None,
            output_bytes: None,
            log_path: Some("/logs/gate.log".into()),
            environment: crate::GateEnvironment::default(),
            host_fault: false,
            environment_text_test_failure: false,
        }
    }

    /// The case that cost the diagnosis: a gate refused before spawning because
    /// the disk was under the headroom the gates enforce. Reported as a bare
    /// "did not verify", that is indistinguishable from a gate that ran and
    /// failed the change (#270).
    #[test]
    fn a_gate_that_refused_to_start_is_named_with_its_class() {
        let reason = describe_unverified(
            &[],
            &[gate(
                "cargo-test",
                GateStatus::Error,
                Some(GateFailureClass::ResourceContention),
            )],
        );
        assert!(reason.contains("cargo-test"), "{reason}");
        assert!(reason.contains("error"), "{reason}");
        assert!(
            reason.contains("resource_contention"),
            "the class is what distinguishes a starved machine from a bad diff: {reason}"
        );
        assert!(reason.contains("/logs/gate.log"), "{reason}");
    }

    #[test]
    fn conflicts_are_reported_and_passing_gates_are_not_noise() {
        let reason = describe_unverified(
            &["src/a.rs".to_string()],
            &[
                gate("fast", GateStatus::Pass, None),
                gate(
                    "slow",
                    GateStatus::Fail,
                    Some(GateFailureClass::TestFailure),
                ),
            ],
        );
        assert!(reason.contains("conflicts: src/a.rs"), "{reason}");
        assert!(reason.contains("slow"), "{reason}");
        assert!(
            !reason.contains("fast"),
            "a gate that passed is not a reason for refusal: {reason}"
        );
    }

    /// Never silently empty: an unexplained refusal must still say that the
    /// evidence was missing, rather than printing nothing after the colon.
    #[test]
    fn an_outcome_with_no_evidence_still_says_so() {
        let reason = describe_unverified(&[], &[]);
        assert!(reason.contains("no conflict or gate evidence"), "{reason}");
    }
}
