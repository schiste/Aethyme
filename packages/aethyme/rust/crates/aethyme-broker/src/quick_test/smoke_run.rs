//! The quick-test scenario, run end to end in a disposable repository.

use std::io::Write;

use super::*;

pub fn run_broker_quick_test(mode: QuickTestMode) -> Result<QuickTestReport, QuickTestError> {
    run_broker_quick_test_with_options(mode, QuickTestOptions::default())
}

pub fn run_broker_quick_test_with_options(
    mode: QuickTestMode,
    options: QuickTestOptions,
) -> Result<QuickTestReport, QuickTestError> {
    let chau7 = detect_chau7_environment();
    if mode == QuickTestMode::Chau7 && !chau7.detected {
        return Ok(QuickTestReport {
            ok: false,
            skipped: true,
            mode,
            with_gate: options.with_gate,
            message: CHAU7_SKIP_MESSAGE.into(),
            temp_repo: String::new(),
            temp_repo_removed: false,
            chau7,
            session_id: None,
            queue_entry_id: None,
            integration_head: None,
            gate_fixture: None,
            steps: Vec::new(),
        });
    }

    // Every Git command below belongs to this disposable smoke-test repo.
    // Keep inherited repository selectors and config from redirecting those
    // commands into the invoking process's repository.
    let _git_environment = crate::git::graph_verification_git_guard();

    let temp_repo = TempRepo::create()?;
    let mut steps = Vec::new();
    steps.push(step(
        "create-temp-repo",
        "pass",
        temp_repo.path().display().to_string(),
    ));

    git(temp_repo.path(), &["init", "-q", "-b", "main"])?;
    git(
        temp_repo.path(),
        &["config", "user.email", "smoke@example.invalid"],
    )?;
    git(temp_repo.path(), &["config", "user.name", "Aethyme Smoke"])?;
    std::fs::write(temp_repo.path().join("README.md"), "hello\n")?;
    git(temp_repo.path(), &["add", "README.md"])?;
    git(temp_repo.path(), &["commit", "-q", "-m", "initial commit"])?;
    steps.push(step("git-bootstrap", "pass", "initial commit on main"));

    temp_repo.ensure_broker_database_is_owned()?;
    let init = crate::init::guided_init(temp_repo.path())?;
    temp_repo.ensure_broker_database_is_owned()?;
    if !init.certified() {
        return Err(QuickTestError::InitNotCertified);
    }
    git(temp_repo.path(), &["add", "-A"])?;
    git(
        temp_repo.path(),
        &["commit", "-q", "-m", "chore: initialize aethyme broker"],
    )?;
    steps.push(step("aethyme-init", "pass", "scaffold committed"));

    if options.with_gate {
        install_gate_fixture(temp_repo.path())?;
        git(
            temp_repo.path(),
            &["add", ".aethyme/gates.toml", "PASS_GATE"],
        )?;
        git(
            temp_repo.path(),
            &["commit", "-q", "-m", "test: add broker gate fixture"],
        )?;
        steps.push(step(
            "gate-fixture",
            "pass",
            format!("installed {FIXTURE_GATE_NAME}"),
        ));
    }

    // The quick test wrote this repository's policy itself, so it approves
    // it itself; the trust record lives in the owned fixture storage.
    let policy = crate::broker::gate_trust::policy_at_root(temp_repo.path())?;
    if policy.runs_commands() {
        let record = crate::broker::gate_trust::record_path_for_host_state(
            temp_repo.path(),
            &temp_repo.storage().host_state_dir(),
        )?;
        crate::broker::gate_trust::record_trust_at_path(
            temp_repo.path(),
            &record,
            &[&policy.policy_sha256],
            "quick_test",
        )?;
    }

    let mut broker = temp_repo.open_broker()?;
    let session = broker.adopt(temp_repo.path(), Some("broker quick test"))?;
    steps.push(step(
        "broker-adopt",
        "pass",
        format!("session {}", session.id),
    ));
    let baseline_head = broker.integration_head()?.1;
    steps.push(step(
        "integration-baseline",
        "pass",
        format!("baseline {}", short_commit(&baseline_head)),
    ));

    std::fs::OpenOptions::new()
        .append(true)
        .open(temp_repo.path().join("README.md"))?
        .write_all(b"world\n")?;
    git(temp_repo.path(), &["add", "README.md"])?;
    git(
        temp_repo.path(),
        &["commit", "-q", "-m", "test: broker quick change"],
    )?;
    steps.push(step(
        "smoke-commit",
        "pass",
        "committed one broker-owned change",
    ));

    let outcome = broker.submit(session.id)?;
    if outcome.entry.status != MergeStatus::Verified || !outcome.conflicts.is_empty() {
        return Err(QuickTestError::SubmitNotVerified {
            reason: describe_unverified(&outcome.conflicts, &outcome.gate_outcomes),
        });
    }
    if options.with_gate {
        let gate = find_gate_outcome(&outcome.gate_outcomes).ok_or(QuickTestError::GateNotRun)?;
        if gate.status != GateStatus::Pass {
            return Err(QuickTestError::GateDidNotPass);
        }
    }
    let integration_head = broker.integration_head()?.1;
    steps.push(step(
        "broker-submit",
        "pass",
        if options.with_gate {
            format!(
                "entry {} verified after {FIXTURE_GATE_NAME} pass",
                outcome.entry.id
            )
        } else {
            format!("entry {} verified", outcome.entry.id)
        },
    ));

    let gate_fixture = if options.with_gate {
        std::fs::remove_file(temp_repo.path().join("PASS_GATE"))?;
        std::fs::OpenOptions::new()
            .append(true)
            .open(temp_repo.path().join("README.md"))?
            .write_all(b"gate failure variant\n")?;
        git(temp_repo.path(), &["add", "README.md"])?;
        git(temp_repo.path(), &["rm", "-q", "PASS_GATE"])?;
        git(
            temp_repo.path(),
            &["commit", "-q", "-m", "test: broker quick gate failure"],
        )?;
        steps.push(step(
            "failing-gate-commit",
            "pass",
            "committed a change that makes the fixture gate fail",
        ));

        let failing = broker.submit(session.id)?;
        if !failing.conflicts.is_empty() || failing.entry.status != MergeStatus::Rejected {
            return Err(QuickTestError::GateFailureNotRejected);
        }
        let failing_gate =
            find_gate_outcome(&failing.gate_outcomes).ok_or(QuickTestError::GateNotRun)?;
        if failing_gate.status != GateStatus::Fail {
            return Err(QuickTestError::GateDidNotFail);
        }
        steps.push(step(
            "broker-submit-failing-gate",
            "pass",
            format!("entry {} rejected by {FIXTURE_GATE_NAME}", failing.entry.id),
        ));

        Some(QuickTestGateReport {
            gate_name: FIXTURE_GATE_NAME.into(),
            passing_entry_id: outcome.entry.id,
            passing_outcomes: gate_outcomes(&outcome.gate_outcomes),
            failing_entry_id: failing.entry.id,
            failing_entry_status: failing.entry.status,
            failing_outcomes: gate_outcomes(&failing.gate_outcomes),
        })
    } else {
        None
    };

    let temp_path = temp_repo.path().display().to_string();
    drop(broker);
    temp_repo.remove()?;

    Ok(QuickTestReport {
        ok: true,
        skipped: false,
        mode,
        with_gate: options.with_gate,
        message: "broker quick test passed".into(),
        temp_repo: temp_path,
        temp_repo_removed: true,
        chau7,
        session_id: Some(session.id),
        queue_entry_id: Some(outcome.entry.id),
        integration_head: Some(integration_head),
        gate_fixture,
        steps,
    })
}
