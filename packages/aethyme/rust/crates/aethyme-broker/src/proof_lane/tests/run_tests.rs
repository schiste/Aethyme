use std::os::unix::fs::PermissionsExt as _;
use std::path::Path;

use super::{FAKE_ADAPTER, NOON_MS, repo_with};
use crate::proof_lane::config::ProofConfig;
use crate::proof_lane::execute::execute;
use crate::proof_lane::ledger::{self, ProofOutcome};
use crate::proof_lane::plan::{Candidate, PLAN_SCHEMA, ProofPlan, SkipReason, Skipped};
use crate::proof_lane::run::{ProofRequest, run};

fn with_adapter(root: &Path) -> ProofConfig {
    let path = root.join("fake-adapter.sh");
    std::fs::write(&path, FAKE_ADAPTER).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    let mut config = ProofConfig {
        enabled: true,
        adapter: "fake-adapter.sh".into(),
        risk_paths: vec!["src/**".into()],
        ..ProofConfig::default()
    };
    config.budget.max_wall_seconds_per_target = 1;
    config
}

fn target(mode: &str) -> Candidate {
    Candidate {
        node_ref: format!("function:{mode}"),
        path: "src/a.py".into(),
        symbol_identity: Some(mode.into()),
        kind: "function".into(),
        start_line: 2,
        end_line: 3,
        content_digest: format!("digest-{mode}"),
    }
}

fn plan_of(targets: Vec<Candidate>, skipped: Vec<Skipped>) -> ProofPlan {
    ProofPlan {
        schema: PLAN_SCHEMA,
        enabled: true,
        session_id: Some(7),
        pr: Some(70),
        base: Some("base".into()),
        head: Some("head".into()),
        units_revision: None,
        changed_symbols_status: "ok".into(),
        explanation: String::new(),
        targets,
        skipped,
        usage: Default::default(),
    }
}

fn request(root: &Path) -> ProofRequest {
    ProofRequest {
        main_root: root.to_path_buf(),
        checkout: root.to_path_buf(),
        session_id: Some(7),
        pr: None,
        session_base: Some("HEAD".into()),
        base: None,
        head: "HEAD".into(),
        scratch: root.join("scratch"),
    }
}

#[test]
fn fake_adapter_outcomes_become_ledger_rows() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = with_adapter(&root);
    let refused = Skipped {
        reason: SkipReason::BudgetDayTokens,
        candidate: Some(target("refused")),
        detail: None,
    };
    let plan = plan_of(
        vec![
            target("proved"),
            target("refuted_replayed"),
            target("invalid"),
            target("crash"),
        ],
        vec![refused],
    );
    let rows = execute(
        &config,
        &root,
        &plan,
        &root,
        &root.join("out"),
        &mut Vec::new(),
    );
    let outcomes: Vec<(ProofOutcome, bool)> =
        rows.iter().map(|row| (row.outcome, row.replayed)).collect();
    assert_eq!(
        outcomes,
        [
            (ProofOutcome::SkippedBudget, false),
            (ProofOutcome::Proved, false),
            (ProofOutcome::Refuted, true),
            (ProofOutcome::Error, false),
            (ProofOutcome::Error, false),
        ]
    );
    assert_eq!(rows[0].budget.as_deref(), Some("max_tokens_per_day"));
    assert_eq!(
        rows[1].assumptions,
        ["callee contract: helper returns >= 0"]
    );
    assert_eq!(
        (
            rows[1].tokens.input,
            rows[1].tokens.output,
            rows[1].compiles
        ),
        (100, 20, 3)
    );
    // The Lean build cache is dropped; the proof itself is kept.
    let proved_dir = Path::new(rows[1].report_path.as_deref().unwrap());
    assert!(proved_dir.join("proof/Proof.lean").is_file());
    assert!(!proved_dir.join(".lake").exists());
    assert_eq!(rows[2].report_path.as_deref(), Some("REPORT.md"));
    assert!(
        rows[3]
            .reason
            .as_deref()
            .unwrap()
            .contains("invalid result.json")
    );
    assert!(
        rows[4]
            .reason
            .as_deref()
            .unwrap()
            .contains("no result.json")
    );
    // Every row is durable, in order, with the session and PR.
    let (stored, invalid) = ledger::load(&root);
    assert_eq!((stored.len(), invalid), (5, 0));
    assert_eq!(stored, rows);
    assert!(
        stored
            .iter()
            .all(|row| row.session_id == Some(7) && row.pr == Some(70))
    );
}

#[test]
fn a_target_past_its_wall_budget_is_killed_as_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = with_adapter(&root);
    let started = std::time::Instant::now();
    let rows = execute(
        &config,
        &root,
        &plan_of(vec![target("sleep")], Vec::new()),
        &root,
        &root.join("out"),
        &mut Vec::new(),
    );
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    assert_eq!(rows[0].outcome, ProofOutcome::Unknown);
    assert_eq!(rows[0].reason.as_deref(), Some("timeout"));
}

#[test]
fn a_second_run_reports_already_running() {
    let (dir, _) = repo_with(&[("src/a.py", "x = 1\n")]);
    let root = dir.path().canonicalize().unwrap();
    let config = with_adapter(&root);
    let run_dir = crate::file_lock::repository_run_directory(&root).unwrap();
    let held = crate::file_lock::ExclusiveFileLock::try_acquire(
        crate::file_lock::open_lock_file(&run_dir.join("proof-run.lock")).unwrap(),
    )
    .unwrap()
    .unwrap();
    assert_eq!(
        run(&config, &request(&root), false).status,
        "already_running"
    );
    drop(held);
    let report = run(&config, &request(&root), true);
    assert_eq!(report.status, "dry_run");
    assert!(report.rows.is_empty());
}

#[test]
fn a_disabled_lane_does_no_work_and_records_only_the_config_read() {
    let (dir, head) = repo_with(&[
        (".aethyme/config.toml", "[review]\n"),
        ("src/a.py", "x = 1\n"),
    ]);
    let root = dir.path().canonicalize().unwrap();
    let recorder = crate::phase_telemetry::Recorder::default();
    {
        let _installed = crate::phase_telemetry::install(recorder.clone());
        let config = ProofConfig::load(&root).unwrap();
        assert!(!config.enabled);
        assert_eq!(run(&config, &request(&root), false).status, "disabled");
        assert!(
            crate::proof_lane::plan(&config, &request(&root), NOON_MS)
                .targets
                .is_empty()
        );
        assert!(crate::proof_lane::check(&config, &root, &root, &head).passed);
        assert!(
            crate::proof_lane::status(&config, &root, &root, "HEAD", None)
                .symbols
                .is_empty()
        );
        assert!(crate::proof_lane::status_advice(&root, NOON_MS).is_empty());
        assert_eq!(
            crate::proof_lane::on_push(&root, 7, &head)["status"],
            "disabled"
        );
    }
    assert!(!root.join(".aethyme/run").exists());
    assert!(!ledger::ledger_path(&root).exists());
    let spans: Vec<String> = recorder.totals().1.into_keys().collect();
    assert!(
        spans.iter().all(|name| name == "proof_config_load"),
        "{spans:?}"
    );
}

#[test]
fn a_repeated_budget_refusal_is_recorded_once_per_target_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = with_adapter(&root);
    let refused = Skipped {
        reason: SkipReason::BudgetDayRuns,
        candidate: Some(target("refused")),
        detail: None,
    };
    let plan = plan_of(Vec::new(), vec![refused]);
    let first = execute(
        &config,
        &root,
        &plan,
        &root,
        &root.join("out"),
        &mut Vec::new(),
    );
    let second = execute(
        &config,
        &root,
        &plan,
        &root,
        &root.join("out"),
        &mut Vec::new(),
    );
    assert_eq!((first.len(), second.len()), (1, 0));
    let (stored, _) = ledger::load(&root);
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].outcome, ProofOutcome::SkippedBudget);
    // The same target at other bytes is a new fact.
    let mut changed = plan.clone();
    changed.skipped[0]
        .candidate
        .as_mut()
        .unwrap()
        .content_digest = "digest-other".into();
    assert_eq!(
        execute(
            &config,
            &root,
            &changed,
            &root,
            &root.join("out"),
            &mut Vec::new()
        )
        .len(),
        1
    );
}

#[test]
fn a_ledger_row_that_cannot_be_appended_is_reported_not_dropped() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let config = with_adapter(&root);
    let ledger_file = ledger::ledger_path(&root);
    std::fs::create_dir_all(&ledger_file).unwrap();
    let mut errors = Vec::new();
    let plan = plan_of(vec![target("proved")], Vec::new());
    let rows = execute(&config, &root, &plan, &root, &root.join("out"), &mut errors);
    assert_eq!(rows.len(), 1, "the attempt still produces its row");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].contains("cannot append 1 proof ledger row"),
        "{errors:?}"
    );
}
