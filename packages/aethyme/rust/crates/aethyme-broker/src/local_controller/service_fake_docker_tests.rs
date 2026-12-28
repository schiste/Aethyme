//! The service loop and one dispatch with a real store, broker and local bare
//! repository, and a fake Docker CLI that only answers the probe. What must
//! hold: nothing is created in Docker, and an interrupted dispatch is never
//! run again.

use super::*;
use crate::Broker;
use crate::collaboration_archive::{self as archive, CommitOid};
use crate::execution_supervisor::fake_docker::{FakeDocker, pinned_image};
use crate::execution_verifier::{
    self as verifier, AssertionCase, AssertionInventory, VerifierPolicy,
};
use crate::local_budget as budget;
use crate::local_controller::drive::tests::policy;
use crate::local_target::tests::{Fixture, git};
use crate::local_wave as wave;
use crate::native_gates::run_in_clean_git_child;

const TARGET: &str = "fake-controller";

struct Setup {
    f: Fixture,
    fake: FakeDocker,
    executor: DockerExecutor,
    owner: ControllerOwner,
    permit: ProducerPermit,
    drive: DrivePolicy,
    broker: Broker,
    carrier: GitCarrier,
    _remote: tempfile::TempDir,
}

fn digest(bytes: &[u8]) -> String {
    format!("sha256:{}", ObjectDigest::of(bytes).hex())
}

fn setup() -> Setup {
    let mut f = Fixture::new();
    let fake = FakeDocker::new();
    let executor = fake.executor();
    let owner = target::acquire_controller(&mut f.store, TARGET, "operator").unwrap();
    let repo = f._repo.path().to_path_buf();
    let inventory = AssertionInventory::new(vec![AssertionCase {
        id: "retained-one".into(),
        arguments: vec![],
        stdin_hex: String::new(),
        exit_code: 0,
        stdout: digest(b"A\n"),
        stderr: digest(b""),
    }])
    .unwrap();
    std::fs::create_dir_all(repo.join("harness")).unwrap();
    std::fs::write(
        repo.join("harness/inventory.json"),
        inventory.canonical_bytes(),
    )
    .unwrap();
    git(&repo, &["add", "harness/inventory.json"]);
    git(&repo, &["commit", "-qm", "behavior inventory"]);
    let head = CommitOid::parse(&git(&repo, &["rev-parse", "HEAD"])).unwrap();
    let harness = archive::retain_snapshot(&mut f.store, &repo, &head).unwrap();

    let mut drive = policy();
    drive.execution.harness = harness.snapshot_id.to_string();
    drive.execution.assertion_inventory = inventory.id().to_string();
    drive.execution.profile.build_image = pinned_image();
    drive.execution.profile.verifier_image = pinned_image();
    drive.execution.profile.runtime_profile = executor.runtime().id();
    drive.execution.profile.architecture = "amd64".into();
    drive.wave_policy.batch_width = 1;
    let verifier_policy = VerifierPolicy {
        profile: verifier::PROFILE.into(),
        runtime: executor.runtime().id(),
        image: pinned_image(),
        harness: harness.snapshot_id.to_string(),
        inventory: inventory.id().to_string(),
        command: drive.execution.verify.clone(),
        max_age_ms: 300000,
    };
    let mut selected = f.spec();
    selected.acceptance_policy = verifier_policy.record().unwrap().id().to_string();
    let revision = target::propose_revision(&mut f.store, &owner, selected).unwrap();
    target::select_revision(&mut f.store, &owner, &revision.id).unwrap();
    let permit =
        verifier::configure(&mut f.store, &owner, "fake-native", None, verifier_policy).unwrap();
    let cap = budget::Units {
        time_ms: 1_000_000_000,
        memory_bytes: 64 * 1024 * 1024 * 1024,
        disk_bytes: 64 * 1024 * 1024 * 1024,
        slots: 100,
        ..Default::default()
    };
    budget::configure_project(
        &mut f.store,
        &owner,
        budget::ProjectPolicy {
            authorization: digest(b"authorization"),
            price_profile: digest(b"unpriced"),
            cap,
            recovery_headroom: Default::default(),
            mandatory_headroom: Default::default(),
            max_root_reservations: 32,
        },
    )
    .unwrap();
    budget::authorize_objective(&mut f.store, &owner, cap).unwrap();

    let remote = tempfile::tempdir().unwrap();
    git(remote.path(), &["init", "--bare", "-q"]);
    let url = remote.path().to_str().unwrap().to_string();
    git(&repo, &["remote", "add", "accepted", &url]);
    let base = format!("{}:refs/heads/accepted", f.a.base.commit.as_str());
    git(&repo, &["push", "-q", "accepted", &base]);
    let mut broker = Broker::open(&repo)
        .unwrap()
        .with_host_operation_database(f._host.path().join("operations.db"))
        .with_worktree_root(f._host.path().join("worktrees"));
    let session = broker.adopt(&repo, Some("disposable controller")).unwrap();
    let carrier = GitCarrier::new(
        &mut broker,
        session.id,
        "accepted",
        "refs/heads/accepted",
        30,
        "test operator authorizes this disposable bare repository",
        true,
    )
    .unwrap();
    Setup {
        f,
        fake,
        executor,
        owner,
        permit,
        drive,
        broker,
        carrier,
        _remote: remote,
    }
}

impl Setup {
    fn appointment(&self, nonce: &str) -> ServicePolicy {
        ServicePolicy {
            nonce: nonce.into(),
            drive: self.drive.clone(),
            max_ticks: 3,
            max_completions: 1,
            poll_ms: 10,
            max_elapsed_ms: 600_000,
        }
    }

    fn serve(
        &mut self,
        policy: &ServicePolicy,
        cancel: &AtomicBool,
    ) -> Result<ServiceReport, ControllerError> {
        serve(
            &mut self.f.store,
            &self.owner,
            &mut self.broker,
            &self.carrier,
            &self.executor,
            &self.permit,
            policy,
            cancel,
        )
    }

    fn drive(
        &mut self,
        policy: &DrivePolicy,
        cancel: &AtomicBool,
    ) -> Result<super::super::DriveResult, ControllerError> {
        super::super::drive::drive(
            &mut self.f.store,
            &self.owner,
            &mut self.broker,
            &self.carrier,
            &self.executor,
            &self.permit,
            policy,
            cancel,
            now().unwrap(),
        )
    }

    fn rows(&self, table: &str) -> Vec<(String, String)> {
        let connection = self.f.store.read_connection();
        let column = if table == "local_controller_runs" {
            "observation"
        } else {
            "report"
        };
        let mut statement = connection
            .prepare(&format!("SELECT state,{column} FROM {table}"))
            .unwrap();
        statement
            .query_map([], |row| {
                let detail: Option<Vec<u8>> = row.get(1)?;
                Ok((
                    row.get(0)?,
                    String::from_utf8(detail.unwrap_or_default()).unwrap(),
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Make every appointment write outlast a millisecond, so that a one
    /// millisecond allowance has always passed before the first tick.
    fn slow_down_appointments(&mut self) {
        let rows: Vec<String> = (0..100).map(|n| format!("({n})")).collect();
        self.f
            .store
            .connection()
            .execute_batch(&format!(
                "CREATE TEMP TABLE pause(n);
                 INSERT INTO pause VALUES{};
                 CREATE TEMP TRIGGER slow_appointment AFTER INSERT ON local_controller_services
                 BEGIN SELECT count(*) FROM pause a, pause b, pause c; END;",
                rows.join(",")
            ))
            .unwrap();
    }

    /// The probe is all that ever reached Docker.
    fn assert_only_probed(&self) {
        for call in self.fake.calls() {
            let verb = call.split(' ').nth(2).unwrap_or_default();
            assert!(["version", "info", "image"].contains(&verb), "{call}");
        }
    }
}

#[test]
fn a_service_with_no_arrivals_stops_at_its_allowance_and_records_why() {
    if run_in_clean_git_child(
        "local_controller::service::fake_docker_tests::a_service_with_no_arrivals_stops_at_its_allowance_and_records_why",
    ) {
        return;
    }
    let mut s = setup();
    let go = AtomicBool::new(false);
    let report = s.serve(&s.appointment("first"), &go).unwrap();
    assert_eq!(
        (
            report.outcome.clone(),
            report.ticks,
            report.completions.len()
        ),
        (ServiceOutcome::TickAllowance, 3, 0)
    );
    assert_eq!(report.target, TARGET);
    let rows = s.rows("local_controller_services");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].0, "completed");
    let stored: ServiceReport = serde_json::from_str(&rows[0].1).unwrap();
    assert_eq!(stored, report);
    assert!(s.rows("local_controller_runs").is_empty());

    assert!(
        matches!(
            s.serve(&s.appointment("first"), &go),
            Err(ControllerError::Sqlite(_))
        ),
        "a nonce appoints once"
    );
    s.slow_down_appointments();
    let mut brief = s.appointment("second");
    brief.max_elapsed_ms = 1;
    let report = s.serve(&brief, &go).unwrap();
    assert_eq!(
        (report.outcome, report.ticks),
        (ServiceOutcome::Deadline, 0)
    );
    s.assert_only_probed();
}

#[test]
fn a_service_is_not_appointed_when_cancelled_or_bound_to_something_else() {
    if run_in_clean_git_child(
        "local_controller::service::fake_docker_tests::a_service_is_not_appointed_when_cancelled_or_bound_to_something_else",
    ) {
        return;
    }
    let mut s = setup();
    let stop = AtomicBool::new(true);
    let go = AtomicBool::new(false);
    let appointment = s.appointment("cancelled");
    assert!(matches!(
        s.serve(&appointment, &stop),
        Err(ControllerError::Mismatch)
    ));
    let mut other_runtime = s.appointment("other-runtime");
    other_runtime.drive.execution.profile.runtime_profile = pinned_image();
    assert!(matches!(
        s.serve(&other_runtime, &go),
        Err(ControllerError::Mismatch)
    ));
    assert!(s.rows("local_controller_services").is_empty());
}

#[test]
fn a_dispatch_that_is_not_allowed_leaves_no_run_behind() {
    if run_in_clean_git_child(
        "local_controller::service::fake_docker_tests::a_dispatch_that_is_not_allowed_leaves_no_run_behind",
    ) {
        return;
    }
    let mut s = setup();
    let go = AtomicBool::new(false);
    let waiting = s.drive(&s.drive.clone(), &go).unwrap();
    assert!(
        matches!(&waiting, super::super::DriveResult::Waiting(_)),
        "{waiting:?}"
    );
    wave::available(&mut s.f.store, &s.owner, "A", 0).unwrap();
    assert!(matches!(
        s.drive(&s.drive.clone(), &AtomicBool::new(true)),
        Err(ControllerError::Mismatch)
    ));
    let mut other = s.drive.clone();
    other.execution.harness = pinned_image();
    assert!(matches!(
        s.drive(&other, &go),
        Err(ControllerError::Mismatch)
    ));
    assert!(s.rows("local_controller_runs").is_empty());
    s.assert_only_probed();
}

#[test]
fn a_dispatch_that_fails_stays_unknown_and_is_never_run_again() {
    if run_in_clean_git_child(
        "local_controller::service::fake_docker_tests::a_dispatch_that_fails_stays_unknown_and_is_never_run_again",
    ) {
        return;
    }
    let mut s = setup();
    let go = AtomicBool::new(false);
    wave::available(&mut s.f.store, &s.owner, "A", 0).unwrap();
    // The executor has no host resource policy, so the run cannot build.
    let policy = s.drive.clone();
    let failed = s.drive(&policy, &go).unwrap_err().to_string();
    assert!(
        failed.contains("explicit host resource policy required"),
        "{failed}"
    );
    let rows = s.rows("local_controller_runs");
    assert_eq!(rows.len(), 1, "{rows:?}");
    assert_eq!(rows[0].0, "unknown");
    assert!(
        rows[0].1.contains("explicit host resource policy required"),
        "{rows:?}"
    );
    assert!(matches!(
        s.drive(&policy, &go),
        Err(ControllerError::DispatchHeld(state)) if state == "unknown"
    ));

    let report = s.serve(&s.appointment("after-failure"), &go).unwrap();
    assert_eq!(report.outcome, ServiceOutcome::Held);
    assert_eq!(report.ticks, 1);
    assert_eq!(
        report.detail.as_deref(),
        Some("controller dispatch is held: unknown; explicit reconciliation is required")
    );
    assert_eq!(s.rows("local_controller_services")[0].0, "held");
    assert_eq!(s.rows("local_controller_runs").len(), 1);
    s.assert_only_probed();
}
