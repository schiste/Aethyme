//! What a plan names as a blocker instead of a candidate, and when it refuses
//! to carry a digest.

use super::*;
use std::os::unix::fs::PermissionsExt;

struct Plan {
    _temporary: tempfile::TempDir,
    _storage: crate::test_storage::TestStorage,
    broker: Broker,
    root: PathBuf,
    session: i64,
}

fn plan_fixture() -> Plan {
    let (temporary, storage, mut broker, root) = closed_artifact_sweep_fixture();
    let (session, _, _) = closed_artifact_cache(&mut broker, "closed checkout");
    Plan {
        _temporary: temporary,
        _storage: storage,
        broker,
        root,
        session,
    }
}

impl Plan {
    fn sql(&mut self, statement: &str) {
        self.broker
            .store()
            .connection()
            .execute_batch(statement)
            .unwrap();
    }

    fn gate_row(&mut self, gate: &str, log: &Path) -> i64 {
        let id = self
            .broker
            .store()
            .record_gate_result(&crate::NewGateResult {
                gate_name: gate.into(),
                tree_hash: "tree".into(),
                definition_hash: "definition".into(),
                status: crate::GateStatus::Pass,
                failure_class: None,
                exit_code: Some(0),
                duration_ms: Some(1),
                wait_duration_ms: None,
                first_output_ms: None,
                output_bytes: None,
                log_path: Some(log.to_string_lossy().into_owned()),
                session_id: Some(self.session),
            })
            .unwrap();
        self.sql("UPDATE gate_results SET created_at = 1");
        id
    }

    fn gate_directory(&self) -> PathBuf {
        let directory = self.broker.main_root().join(".aethyme/logs/gates");
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn deadline_plan(&mut self, deadline: Instant) -> GcPlan {
        self.broker
            .gc_plan_scanned_until_scope(crate::SizeScan::Measure, false, Some(deadline), false)
            .unwrap()
    }
}

fn reasons(plan: &GcPlan, kind: &str) -> Vec<String> {
    plan.blockers
        .iter()
        .filter(|blocker| blocker.kind == kind)
        .map(|blocker| blocker.reason.clone())
        .collect()
}

#[test]
fn a_gate_log_the_broker_does_not_own_is_a_blocker_never_a_candidate() {
    let mut f = plan_fixture();
    let gates = f.gate_directory();
    let shared = gates.join("shared.log");
    std::fs::write(&shared, b"log").unwrap();
    let first = f.gate_row("first", &shared);
    let second = f.gate_row("second", &shared);
    let outside = f.root.parent().unwrap().join("outside.log");
    std::fs::write(&outside, b"log").unwrap();
    f.gate_row("outside", &outside);
    let directory = gates.join("directory.log");
    std::fs::create_dir(&directory).unwrap();
    f.gate_row("directory", &directory);
    let link = gates.join("link.log");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    f.gate_row("link", &link);
    f.gate_row("missing", &gates.join("missing.log"));

    let plan = f.broker.gc_plan().unwrap();

    let logs = plan
        .files
        .iter()
        .filter(|file| file.path.starts_with(".aethyme/logs/gates/"))
        .collect::<Vec<_>>();
    assert_eq!(logs.len(), 1, "{logs:?}");
    assert_eq!(logs[0].path, ".aethyme/logs/gates/shared.log");
    assert_eq!(logs[0].source_row_ids, [first, second]);
    let blocked = reasons(&plan, "gate_log");
    assert_eq!(blocked.len(), 3, "{blocked:?}");
    assert!(
        blocked
            .iter()
            .any(|reason| reason.contains("outside the repository runtime directory"))
    );
    assert_eq!(
        blocked
            .iter()
            .filter(|reason| reason.contains("is not a regular broker-owned gate log"))
            .count(),
        2
    );
    assert!(outside.is_file());
}

#[test]
fn an_unreadable_gate_log_refuses_a_full_plan_and_defers_a_bounded_one() {
    let mut f = plan_fixture();
    let log = f.gate_directory().join("unreadable.log");
    std::fs::write(&log, b"log").unwrap();
    f.gate_row("unreadable", &log);
    let far = Instant::now() + Duration::from_secs(3600);
    let readable = f.deadline_plan(far);
    assert!(
        readable
            .files
            .iter()
            .any(|file| file.path.ends_with("unreadable.log"))
    );
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o000)).unwrap();

    let full = f.broker.gc_plan();
    let bounded = f.deadline_plan(far);
    std::fs::set_permissions(&log, std::fs::Permissions::from_mode(0o600)).unwrap();

    assert!(full.is_err());
    assert!(bounded.digest.is_empty());
    assert!(
        bounded
            .deferred_checks
            .iter()
            .any(|check| check == "gate_log_inventory"),
        "{:?}",
        bounded.deferred_checks
    );
    assert!(reasons(&bounded, "gate_log")[0].contains("cannot read gate log"));
    assert!(
        !bounded
            .files
            .iter()
            .any(|file| file.path.ends_with("unreadable.log"))
    );
}

#[test]
fn a_plan_whose_budget_is_spent_carries_no_digest_and_no_pass_verdict() {
    let mut f = plan_fixture();
    let spent = Instant::now();

    let plan = f.deadline_plan(spent);

    assert!(plan.digest.is_empty());
    assert!(plan.rows.is_empty() && plan.artifacts.is_empty());
    assert_ne!(plan.budget_verdict, crate::BudgetVerdict::Within);
    assert!(!plan.clears_retained_bytes_budget);
    for check in ["gc_rows", "live_sessions", "plan_deadline"] {
        assert!(
            plan.deferred_checks
                .iter()
                .any(|deferred| deferred == check),
            "{check}: {:?}",
            plan.deferred_checks
        );
    }
}

#[test]
fn unpublished_and_unresolved_state_is_named_with_its_age() {
    let mut f = plan_fixture();
    let session = f.session;
    f.sql(&format!(
        "INSERT INTO merge_queue (id, session_id, head_commit, base_commit, created_at, updated_at)
             VALUES (71, {session}, 'head-a', 'base', 5, 5), (72, {session}, 'head-b', 'base', 1, 1);
         UPDATE sessions SET accepted_queue_entry_id = 71 WHERE id = {session};
         INSERT INTO entry_path_exposures (id, queue_entry_id, promotion_sha, paths_json, created_at)
             VALUES (1, 71, 'sha', '[\"a\"]', 5000), (2, 72, 'sha', '[\"b\"]', 1000);
         INSERT INTO coordinated_operations (
             id, session_id, provider, repository, scope, effect, status,
             command_json, pid, created_at, updated_at
         ) VALUES (9, {session}, 'git', 'r', 's', 'write', 'outcome_unknown', '[]', 1, 4, 4);"
    ));

    let named = f.broker.gc_plan().unwrap();

    assert_eq!(reasons(&named, "publication_exposure").len(), 2);
    assert_eq!(reasons(&named, "unresolved_operation").len(), 1);
    assert_eq!(named.publication_exposure_expiries.len(), 2);
    let exposure = named
        .blocker_summary
        .iter()
        .find(|summary| summary.kind == "publication_exposure")
        .unwrap();
    assert_eq!(exposure.count, 2);
    assert_eq!(exposure.oldest_id, Some(2));
    assert!(exposure.age_exceeded);

    // A closed session's pin is releasable, and is listed once.
    assert_eq!(named.checkpoint_pin_releases.len(), 1);
    let pinned = reasons(&named, "accepted_checkpoint");
    assert_eq!(pinned.len(), 1, "{pinned:?}");
    assert!(pinned[0].starts_with(&format!("session {session}: ")));

    // Once released, the session still names the entry as its provenance.
    f.sql(&format!(
        "INSERT INTO gc_checkpoint_pin_releases (session_id, queue_entry_id, released_at)
             VALUES ({session}, 71, 1)"
    ));
    let released = f.broker.gc_plan().unwrap();
    assert!(released.checkpoint_pin_releases.is_empty());
    let pinned = reasons(&released, "accepted_checkpoint");
    assert_eq!(pinned.len(), 1, "{pinned:?}");
    assert!(pinned[0].contains("accepted provenance"), "{pinned:?}");
}
