//! The flight lane's shared semantics must not change during a session: the
//! broker recomputes the digest of `.lake` and does not trust a result whose
//! build outputs moved, whatever the adapter claimed.

use std::path::{Path, PathBuf};

use super::project_fixtures::{Fixture, write};
use crate::proof_lane::adapter::AdapterClaims;
use crate::proof_lane::ledger::ProofOutcome;
use crate::proof_lane::semantics_check::{CHANGED_REASON, Verdict, digest, verify};
use crate::proof_lane::{ProjectAction, ProjectLane, run_project};

const FLIGHT: ProjectLane = ProjectLane::Flight;

/// A semantics tree with a built `.lake`, outside the project workdir.
fn semantics(root: &Path) -> PathBuf {
    let sem = root.join("skill-semantics");
    write(&sem.join("Core/Interp.lean"), "def x := 1\n");
    write(&sem.join(".lake/build/lib/Core.olean"), "olean\n");
    write(&sem.join(".lake/build/lib/Core.trace"), "trace\n");
    sem
}

fn claims(dir: &Path, before: &str) -> AdapterClaims {
    AdapterClaims {
        semantics_dir: Some(dir.display().to_string()),
        semantics_digest_before: Some(before.into()),
        semantics_digest_after: Some(before.into()),
        ..AdapterClaims::default()
    }
}

/// Point the fake adapter at `sem`, with the digest it should claim.
fn arm(fixture: &Fixture, mode: &str, sem: &Path) {
    fixture.mode(FLIGHT, mode);
    let code_proof = fixture.workdir(FLIGHT).join(".code-proof");
    std::fs::write(
        code_proof.join("fake-semantics-dir"),
        sem.display().to_string(),
    )
    .unwrap();
    std::fs::write(
        code_proof.join("fake-semantics-digest"),
        digest(sem).unwrap(),
    )
    .unwrap();
}

#[test]
fn the_digest_follows_the_build_outputs_and_nothing_else() {
    let dir = tempfile::tempdir().unwrap();
    let sem = semantics(&dir.path().canonicalize().unwrap());
    let before = digest(&sem).unwrap();
    // Sources are not build outputs; the agent's denied writes there are the
    // sandbox's business, the digest covers what later sessions trust.
    write(&sem.join("Core/Interp.lean"), "def x := 2\n");
    assert_eq!(digest(&sem).unwrap(), before);
    write(&sem.join(".lake/build/lib/Core.olean"), "planted\n");
    assert_ne!(digest(&sem).unwrap(), before);
    let changed = digest(&sem).unwrap();
    std::fs::remove_file(sem.join(".lake/build/lib/Core.olean")).unwrap();
    assert_ne!(digest(&sem).unwrap(), changed);
    // No `.lake` at all is the digest of an empty listing, not an error.
    let empty = tempfile::tempdir().unwrap();
    assert_eq!(
        digest(empty.path()).unwrap(),
        crate::proof_lane::owner_digest::aggregate(&Default::default())
    );
}

#[test]
fn the_digest_is_the_one_the_shell_adapter_computes() {
    if !super::project_adapter_tests::on_path("jq") {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let sem = semantics(&dir.path().canonicalize().unwrap());
    write(
        &sem.join(".lake/packages/dep/.lake/build/Dep.olean"),
        "dep\n",
    );
    write(&sem.join(".lake/a b.txt"), "space\n");
    let snippet = format!("cp_tree_digest '{}' .lake", sem.display());
    let (code, stdout) =
        super::project_adapter_tests::lib(&snippet, &super::project_adapter_tests::system_path());
    assert_eq!(code, 0);
    assert_eq!(stdout.trim(), digest(&sem).unwrap());
}

#[test]
fn a_changed_digest_or_an_unclaimed_run_is_judged_by_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let sem = semantics(&dir.path().canonicalize().unwrap());
    let before = digest(&sem).unwrap();
    assert_eq!(verify(None), Verdict::Unclaimed);
    assert_eq!(verify(Some(&AdapterClaims::default())), Verdict::Unclaimed);
    assert_eq!(verify(Some(&claims(&sem, &before))), Verdict::Intact);
    let extended = AdapterClaims {
        semantics_extended: Some(true),
        ..AdapterClaims::default()
    };
    assert_eq!(verify(Some(&extended)), Verdict::Extended);
    // The adapter itself saw the outputs move.
    let mut moved = claims(&sem, &before);
    moved.semantics_digest_after = Some("other".into());
    assert_eq!(verify(Some(&moved)), Verdict::Changed);
    // The adapter claims no change, the disk disagrees.
    write(&sem.join(".lake/build/lib/Planted.olean"), "x\n");
    assert_eq!(verify(Some(&claims(&sem, &before))), Verdict::Changed);
    // A missing tree digests as the empty listing, unlike any real build.
    assert_eq!(
        verify(Some(&claims(&dir.path().join("gone"), &before))),
        Verdict::Changed
    );
}

#[test]
fn a_session_that_leaves_the_semantics_alone_keeps_its_result() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let sem = semantics(&dir.path().canonicalize().unwrap());
    arm(&fixture, "semantics-intact", &sem);
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(report.error, None);
    let row = report.row.unwrap();
    assert_ne!(row.outcome, ProofOutcome::Error);
    assert!(!row.semantics_extended);
}

#[test]
fn planted_build_outputs_make_the_result_an_error_even_when_the_adapter_denies_it() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let sem = semantics(&dir.path().canonicalize().unwrap());
    arm(&fixture, "semantics-tamper", &sem);
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    let row = report.row.unwrap();
    assert_eq!(row.outcome, ProofOutcome::Error);
    assert_eq!(row.reason.as_deref(), Some(CHANGED_REASON));
    assert_eq!(report.error.as_deref(), Some(CHANGED_REASON));
}

#[test]
fn an_allowed_extension_is_marked_in_the_ledger_row() {
    let fixture = Fixture::new();
    let dir = tempfile::tempdir().unwrap();
    let sem = semantics(&dir.path().canonicalize().unwrap());
    arm(&fixture, "semantics-extended", &sem);
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    let row = report.row.unwrap();
    assert!(row.semantics_extended);
    assert_ne!(row.outcome, ProofOutcome::Error);
    // A session that was not allowed to extend it leaves the field out.
    let plain = serde_json::to_value(&row).unwrap();
    assert_eq!(plain["semantics_extended"], true);
}
