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
use crate::proof_lane::{ProjectAction, ProjectLane, ProjectReport, run_project};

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
fn the_digest_is_the_one_the_shell_adapter_computes() {
    if !super::project_adapter_tests::on_path("python3") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let sem = dir.path().canonicalize().unwrap().join("semantics");
    write(&sem.join(".lake/build/lib/Core.olean"), "olean\n");
    write(
        &sem.join(".lake/packages/dep/.lake/build/Dep.olean"),
        "dep\n",
    );
    write(&sem.join(".lake/a b.txt"), "space\n");
    std::fs::create_dir(sem.join(".lake/empty")).unwrap();
    std::os::unix::fs::symlink("../elsewhere", sem.join(".lake/link")).unwrap();
    let check = || {
        let snippet = format!("cp_tree_digest '{}'", sem.display());
        let (code, stdout) = super::project_adapter_tests::lib(
            &snippet,
            &super::project_adapter_tests::system_path(),
        );
        assert_eq!(code, 0);
        assert_eq!(stdout.trim(), digest(&sem).unwrap());
    };
    check();
    std::fs::remove_dir_all(sem.join(".lake")).unwrap();
    check();
}

#[test]
fn a_session_that_leaves_the_semantics_alone_keeps_its_result() {
    let fixture = Fixture::new();
    let report = session(&fixture, "stop");
    assert_eq!(report.error, None);
    let row = report.row.unwrap();
    assert_ne!(row.outcome, ProofOutcome::Error);
    assert!(!row.semantics_extended);
}

#[test]
fn an_adapter_that_claims_nothing_and_plants_build_outputs_is_an_error() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-omit");
    refused(&report, CHANGED_REASON);
    // The same when it claims the semantics directory but not a digest.
    let again = session(&Fixture::new(), "semantics-modify");
    refused(&again, CHANGED_REASON);
}

#[test]
fn a_symlink_swapped_in_for_an_olean_is_an_error() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-symlink");
    refused(&report, CHANGED_REASON);
}

#[test]
fn claiming_an_extension_the_configuration_does_not_allow_is_an_error() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-claim-extended");
    let row = refused(&report, "does not allow");
    assert!(!row.semantics_extended);
    // Still recorded, only as what the adapter said.
    assert_eq!(
        report.adapter_claims.unwrap().semantics_extended,
        Some(true)
    );
}

#[test]
fn a_semantics_the_broker_cannot_digest_is_never_trusted() {
    let mut fixture = Fixture::new();
    fixture.config.flight.skill_dir = Some(fixture.skill.join("missing").display().to_string());
    refused(&session(&fixture, "stop"), "is missing");
    // Without a skill directory (and none in the environment) neither.
    let mut bare = Fixture::new();
    bare.config.flight.skill_dir = None;
    if std::env::var_os("CODE_PROOF_SKILL_DIR").is_none() {
        refused(&session(&bare, "stop"), "no skill directory");
    }
    // A pipe under `.lake` cannot be digested.
    let fixture = Fixture::new();
    mkfifo(&sem(&fixture).join(".lake/s"));
    refused(&session(&fixture, "stop"), "unsupported entry");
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
