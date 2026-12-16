//! The flight lane's shared semantics must not change during a session. The
//! broker owns the check: the directory and the permission to extend come
//! from its configuration, it digests `.lake` itself right before the adapter
//! and again after it, and what the adapter claims decides nothing.

use std::path::{Path, PathBuf};

use super::project_fixtures::{Fixture, write};
use crate::proof_lane::config_lane_check::validate;
use crate::proof_lane::ledger::{LedgerRow, ProofOutcome};
use crate::proof_lane::project_target::ProjectTarget;
use crate::proof_lane::semantics_check::CHANGED_REASON;
use crate::proof_lane::semantics_digest::digest;
use crate::proof_lane::semantics_pin as pin;
use crate::proof_lane::{
    ProjectAction, ProjectLane, ProjectReport, list_projects, repin_semantics, run_project,
};

const FLIGHT: ProjectLane = ProjectLane::Flight;

fn mkfifo(path: &Path) {
    assert!(
        std::process::Command::new("mkfifo")
            .arg(path)
            .status()
            .unwrap()
            .success()
    );
}

fn sem(fixture: &Fixture) -> PathBuf {
    fixture.skill.join("semantics")
}

/// One flight session whose adapter behaves as `mode`.
fn session(fixture: &Fixture, mode: &str) -> ProjectReport {
    fixture.mode(FLIGHT, mode);
    std::fs::write(
        fixture
            .workdir(FLIGHT)
            .join(".code-proof/fake-semantics-dir"),
        sem(fixture).display().to_string(),
    )
    .unwrap();
    run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    )
}

fn refused(report: &ProjectReport, reason: &str) -> LedgerRow {
    let row = report.row.clone().unwrap();
    assert_eq!(row.outcome, ProofOutcome::Error, "{:?}", report.error);
    assert!(
        row.reason.as_deref().unwrap().contains(reason),
        "{:?}",
        row.reason
    );
    assert!(report.error.as_deref().unwrap().contains(reason));
    row
}

#[test]
fn the_digest_covers_every_entry_symlinks_included() {
    let dir = tempfile::tempdir().unwrap();
    let sem = dir.path().canonicalize().unwrap().join("semantics");
    write(&sem.join("Core/Interp.lean"), "def x := 1\n");
    write(&sem.join(".lake/build/lib/Core.olean"), "olean\n");
    let plain = digest(&sem).unwrap();
    // Sources are not build outputs.
    write(&sem.join("Core/Interp.lean"), "def x := 2\n");
    assert_eq!(digest(&sem).unwrap(), plain);
    // A new file, a changed file, a new directory, each move it.
    write(&sem.join(".lake/build/lib/New.trace"), "t\n");
    let added = digest(&sem).unwrap();
    assert_ne!(added, plain);
    write(&sem.join(".lake/build/lib/Core.olean"), "other\n");
    let edited = digest(&sem).unwrap();
    assert_ne!(edited, added);
    std::fs::create_dir(sem.join(".lake/empty")).unwrap();
    let with_dir = digest(&sem).unwrap();
    assert_ne!(with_dir, edited);
    // An .olean swapped for a symlink to a same-content file is a change.
    let olean = sem.join(".lake/build/lib/Core.olean");
    let content = std::fs::read(&olean).unwrap();
    std::fs::remove_file(&olean).unwrap();
    write(
        &dir.path().join("elsewhere.olean"),
        &String::from_utf8(content).unwrap(),
    );
    std::os::unix::fs::symlink(dir.path().join("elsewhere.olean"), &olean).unwrap();
    let linked = digest(&sem).unwrap();
    assert_ne!(linked, with_dir);
    // Retargeting the link is a change too.
    std::fs::remove_file(&olean).unwrap();
    std::os::unix::fs::symlink(dir.path().join("elsewhere2.olean"), &olean).unwrap();
    assert_ne!(digest(&sem).unwrap(), linked);
    // An entry that is neither file, directory nor link is never trusted.
    std::fs::remove_file(&olean).unwrap();
    mkfifo(&sem.join(".lake/s"));
    assert!(digest(&sem).is_err());
    // No `.lake` is the empty listing, not an error.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        digest(empty.path()).unwrap(),
        digest(&empty.path().join("nowhere")).unwrap()
    );
}

#[test]
fn a_session_that_leaves_the_semantics_alone_keeps_its_result_and_pins_it() {
    let fixture = Fixture::new();
    let report = session(&fixture, "stop");
    assert_eq!(report.error, None);
    let row = report.row.unwrap();
    assert_ne!(row.outcome, ProofOutcome::Error);
    assert!(!row.semantics_extended);
    let pin = pin::load(&fixture.root).unwrap();
    assert_eq!(pin.digest, digest(&sem(&fixture)).unwrap());
    assert_eq!(pin.tainted, None);
}

#[test]
fn an_adapter_that_claims_nothing_and_plants_build_outputs_is_an_error_and_taints() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-omit");
    refused(&report, CHANGED_REASON);
    assert!(pin::load(&fixture.root).unwrap().tainted.is_some());
    // The claims of a lying adapter change nothing.
    let lying = Fixture::new();
    refused(&session(&lying, "semantics-modify"), CHANGED_REASON);
}

#[test]
fn an_adapter_unavailable_at_zero_tokens_cannot_hide_a_changed_lake() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-unavailable");
    refused(&report, CHANGED_REASON);
    assert!(pin::load(&fixture.root).unwrap().tainted.is_some());
}

#[test]
fn a_symlink_swapped_in_for_an_olean_is_an_error() {
    let fixture = Fixture::new();
    refused(&session(&fixture, "semantics-symlink"), CHANGED_REASON);
}

#[test]
fn claiming_an_extension_the_configuration_does_not_allow_is_an_error_without_a_taint() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-claim-extended");
    let row = refused(&report, "does not allow");
    assert!(!row.semantics_extended);
    assert_eq!(
        report.adapter_claims.unwrap().semantics_extended,
        Some(true)
    );
    assert_eq!(pin::load(&fixture.root).unwrap().tainted, None);
}

#[test]
fn a_tampered_lake_between_sessions_taints_and_blocks_every_flight_session() {
    let fixture = Fixture::new();
    assert_eq!(session(&fixture, "plain").error, None);
    assert_eq!(fixture.invocations(FLIGHT), 1);
    // Between sessions the agent (or anyone) plants a trace file.
    write(&sem(&fixture).join(".lake/build/Planted.trace"), "x\n");
    let resumed = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(resumed.status, "semantics_tainted", "{:?}", resumed.error);
    assert!(resumed.semantics_tainted.is_some());
    assert_eq!(fixture.invocations(FLIGHT), 1, "the adapter never ran");
    // The next resume is refused at the gate, without even building.
    let again = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(again.status, "semantics_tainted");
    assert!(again.error.unwrap().contains("repin-semantics"));
    // `proof status` shows it, and so does the status advice.
    let listed = list_projects(&fixture.config, &fixture.root, FLIGHT);
    assert!(listed.semantics_tainted.is_some());
    write(
        &fixture.root.join(".aethyme/config.toml"),
        "[proof.flight]\nenabled = true\n",
    );
    let advice = crate::proof_lane::status_advice(&fixture.root, 0);
    assert!(advice.iter().any(|row| row.id == "proof.semantics-tainted"));
}

#[test]
fn repin_semantics_cleans_rebuilds_and_clears_the_block() {
    let mut fixture = Fixture::new();
    assert_eq!(session(&fixture, "plain").error, None);
    write(&sem(&fixture).join(".lake/build/Planted.trace"), "x\n");
    assert_eq!(
        run_project(
            &fixture.config,
            &fixture.request(FLIGHT, ProjectAction::Resume)
        )
        .status,
        "semantics_tainted"
    );
    // The clean step removes what was planted; the build restores the rest.
    fixture.config.flight.semantics_clean = Some(vec![
        "sh".into(),
        "-c".into(),
        "rm -f .lake/build/Planted.trace".into(),
    ]);
    let repinned = repin_semantics(&fixture.config, &fixture.root);
    assert_eq!(repinned.status, "repinned", "{:?}", repinned.error);
    assert!(repinned.cleared.is_some());
    let pin = pin::load(&fixture.root).unwrap();
    assert_eq!(pin.tainted, None);
    assert_eq!(pin.digest, digest(&sem(&fixture)).unwrap());
    let resumed = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(resumed.status, "completed", "{:?}", resumed.error);
    assert_eq!(fixture.invocations(FLIGHT), 2);
}

#[test]
fn a_new_semantics_revision_is_repinned_by_the_brokers_own_build_only() {
    let mut fixture = Fixture::new();
    assert_eq!(session(&fixture, "plain").error, None);
    let first = pin::load(&fixture.root).unwrap().digest;
    // A new toolchain is a new key, and the broker's build changes the outputs.
    write(
        &sem(&fixture).join("lean-toolchain"),
        "leanprover/lean4:v9\n",
    );
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        "printf rebuilt > .lake/build/Core.olean".into(),
    ]);
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(report.error, None);
    let pin = pin::load(&fixture.root).unwrap();
    assert_ne!(pin.digest, first);
    assert_eq!(pin.toolchain.as_deref(), Some("leanprover/lean4:v9"));
    assert_eq!(pin.tainted, None);
}

#[test]
fn a_failed_build_a_missing_semantics_or_no_skill_dir_starts_nothing() {
    let mut fixture = Fixture::new();
    fixture.config.flight.semantics_build = Some(vec!["false".into()]);
    let report = session(&fixture, "stop");
    assert_eq!(report.status, "semantics_build_failed");
    assert_eq!(fixture.invocations(FLIGHT), 0);
    let mut missing = Fixture::new();
    missing.config.flight.skill_dir = Some(missing.skill.join("missing").display().to_string());
    let report = session(&missing, "stop");
    assert_eq!(report.status, "semantics_unavailable");
    assert!(report.error.unwrap().contains("is missing"));
    let mut bare = Fixture::new();
    bare.config.flight.skill_dir = None;
    if std::env::var_os("CODE_PROOF_SKILL_DIR").is_none() {
        assert_eq!(session(&bare, "stop").status, "semantics_unavailable");
    }
    // A pipe under `.lake` cannot be digested.
    let fixture = Fixture::new();
    mkfifo(&sem(&fixture).join(".lake/s"));
    let report = session(&fixture, "stop");
    assert_eq!(report.status, "semantics_unavailable");
    assert!(report.error.unwrap().contains("unsupported entry"));
}

#[test]
fn an_allowed_extension_is_marked_in_the_row_and_its_outputs_are_not_pinned() {
    let mut fixture = Fixture::new();
    fixture.config.flight.allow_semantics_extension = true;
    let report = session(&fixture, "semantics-omit");
    assert_eq!(report.error, None);
    let row = report.row.unwrap();
    assert!(row.semantics_extended);
    assert_ne!(row.outcome, ProofOutcome::Error);
    assert_eq!(
        serde_json::to_value(&row).unwrap()["semantics_extended"],
        true
    );
}

#[test]
fn the_skill_dir_is_validated_and_handed_to_the_adapter() {
    let mut fixture = Fixture::new();
    fixture.config.flight.budget = Default::default();
    fixture.config.cert.budget = Default::default();
    validate(FLIGHT, &fixture.config.flight).unwrap();
    fixture.config.flight.skill_dir = Some("relative/skill".into());
    assert!(
        validate(FLIGHT, &fixture.config.flight)
            .unwrap_err()
            .contains("absolute")
    );
    fixture.config.cert.skill_dir = Some(Path::new("/abs").display().to_string());
    assert!(validate(ProjectLane::Cert, &fixture.config.cert).is_err());
    let target = ProjectTarget::new(
        (
            FLIGHT,
            &Fixture::new().config.flight,
            &Fixture::new().config.flight.project[0],
        ),
        Path::new("/w"),
        "abc",
        ProjectAction::Start,
    );
    assert!(target.skill_dir.is_some());
}
