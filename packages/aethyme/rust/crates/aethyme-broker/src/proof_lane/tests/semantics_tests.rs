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
use crate::proof_lane::semantics_pin::{self as pin, PinState, SemanticsPin};
use crate::proof_lane::{
    ProjectAction, ProjectLane, ProjectReport, list_projects, repin_semantics, run_project,
};

const FLIGHT: ProjectLane = ProjectLane::Flight;

fn pinned(root: &Path) -> SemanticsPin {
    match pin::load(root) {
        PinState::Valid(pin) => pin,
        other => panic!("no valid pin: {other:?}"),
    }
}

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
    let pin = pinned(&fixture.root);
    assert_eq!(pin.digest, digest(&sem(&fixture)).unwrap());
    assert_eq!(pin.tainted, None);
}

#[test]
fn an_adapter_that_claims_nothing_and_plants_build_outputs_is_an_error_and_taints() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-omit");
    refused(&report, CHANGED_REASON);
    assert!(pinned(&fixture.root).tainted.is_some());
    // The claims of a lying adapter change nothing.
    let lying = Fixture::new();
    refused(&session(&lying, "semantics-modify"), CHANGED_REASON);
}

#[test]
fn an_adapter_unavailable_at_zero_tokens_cannot_hide_a_changed_lake() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-unavailable");
    refused(&report, CHANGED_REASON);
    assert!(pinned(&fixture.root).tainted.is_some());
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
    assert_eq!(pinned(&fixture.root).tainted, None);
}

#[test]
fn a_tampered_lake_between_sessions_taints_and_blocks_every_flight_session() {
    let mut fixture = Fixture::new();
    // Every build appends a line: none may run over a tampered `.lake`.
    let runs = fixture.root.join("lake-runs");
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        format!("echo built >> '{}'", runs.display()),
    ]);
    assert_eq!(session(&fixture, "plain").error, None);
    let builds = |runs: &Path| std::fs::read_to_string(runs).unwrap().lines().count();
    assert_eq!(builds(&runs), 1);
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
    assert_eq!(builds(&runs), 1, "no build ran over the tampered state");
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
    // The whole `.lake` is deleted (packages included); the build restores it.
    write(
        &sem(&fixture).join(".lake/packages/dep/Evil.olean"),
        "evil\n",
    );
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        "mkdir -p .lake/build && printf built > .lake/build/Core.olean".into(),
    ]);
    let repinned = repin_semantics(&fixture.config, &fixture.root);
    assert_eq!(repinned.status, "repinned", "{:?}", repinned.error);
    assert!(repinned.cleared.is_some());
    let pin = pinned(&fixture.root);
    assert_eq!(pin.tainted, None);
    assert_eq!(pin.digest, digest(&sem(&fixture)).unwrap());
    assert!(
        !sem(&fixture).join(".lake/packages").exists(),
        "packages deleted"
    );
    assert!(!sem(&fixture).join(".lake/build/Planted.trace").exists());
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
    let first = pinned(&fixture.root).digest;
    // A new toolchain is a new key, and the broker's build changes the outputs.
    write(
        &sem(&fixture).join("lean-toolchain"),
        "leanprover/lean4:v9\n",
    );
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        "mkdir -p .lake/build && printf rebuilt > .lake/build/Core.olean".into(),
    ]);
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(report.error, None);
    let pin = pinned(&fixture.root);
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
    // A pipe under `.lake` cannot be digested (and no build runs over it).
    let fixture = Fixture::new();
    assert_eq!(session(&fixture, "plain").error, None);
    mkfifo(&sem(&fixture).join(".lake/s"));
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(report.status, "semantics_unavailable");
    assert!(report.error.unwrap().contains("unsupported entry"));
}

#[test]
fn a_missing_pin_is_pinned_only_from_a_clean_path_that_deletes_packages() {
    let mut fixture = Fixture::new();
    // A dependency tampered with before the first session.
    write(
        &sem(&fixture).join(".lake/packages/dep/Evil.olean"),
        "evil\n",
    );
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        "test ! -e .lake/packages && mkdir -p .lake/build && printf built > .lake/build/Core.olean"
            .into(),
    ]);
    let report = session(&fixture, "stop");
    assert_eq!(report.error, None, "the build saw a clean tree");
    assert!(!sem(&fixture).join(".lake/packages").exists());
    assert_eq!(
        pinned(&fixture.root).digest,
        digest(&sem(&fixture)).unwrap()
    );
}

#[test]
fn a_new_key_is_pinned_only_after_the_clean_path() {
    let mut fixture = Fixture::new();
    assert_eq!(session(&fixture, "plain").error, None);
    write(
        &sem(&fixture).join(".lake/packages/dep/Evil.olean"),
        "evil\n",
    );
    write(
        &sem(&fixture).join("lean-toolchain"),
        "leanprover/lean4:v9\n",
    );
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        "test ! -e .lake/packages && mkdir -p .lake/build && printf v9 > .lake/build/Core.olean"
            .into(),
    ]);
    let report = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Resume),
    );
    assert_eq!(report.error, None);
    assert_eq!(
        pinned(&fixture.root).toolchain.as_deref(),
        Some("leanprover/lean4:v9")
    );
}

#[test]
fn an_unparseable_pin_fails_closed() {
    let mut fixture = Fixture::new();
    let runs = fixture.root.join("lake-runs");
    fixture.config.flight.semantics_build = Some(vec![
        "sh".into(),
        "-c".into(),
        format!("echo built >> '{}'", runs.display()),
    ]);
    write(
        &fixture
            .root
            .join(".aethyme/proof-projects/flight/semantics.pin.json"),
        "{ not json",
    );
    let report = session(&fixture, "stop");
    assert_eq!(report.status, "semantics_tainted", "{:?}", report.error);
    assert!(report.error.unwrap().contains("unreadable"));
    assert!(
        !runs.exists(),
        "no build ran, and the pin was not taken as missing"
    );
    assert_eq!(fixture.invocations(FLIGHT), 0);
    // And the gate holds until a repin.
    let again = run_project(
        &fixture.config,
        &fixture.request(FLIGHT, ProjectAction::Start),
    );
    assert_eq!(again.status, "semantics_tainted");
}

#[test]
fn a_changed_lake_is_a_taint_even_when_the_adapter_claims_an_extension() {
    let fixture = Fixture::new();
    let report = session(&fixture, "semantics-modify-claim");
    let row = refused(&report, CHANGED_REASON);
    assert!(
        row.reason.unwrap().contains("does not allow"),
        "both reported"
    );
    assert!(
        pinned(&fixture.root).tainted.is_some(),
        "tainted all the same"
    );
}

#[test]
fn the_key_is_the_tree_hash_of_the_semantics_directory_itself() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args([
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@t",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .current_dir(&root)
            .status()
            .unwrap();
        assert!(status.success(), "{args:?}");
    };
    write(&root.join("parent.txt"), "1\n");
    write(&root.join("semantics/Core.lean"), "def x := 1\n");
    git(&["init", "-q"]);
    git(&["add", "-A"]);
    git(&["commit", "-q", "-m", "one"]);
    let key = |root: &Path| crate::proof_lane::semantics_build::key(&root.join("semantics")).0;
    let first = key(&root);
    assert!(first.is_some());
    // A parent-repository commit that leaves the semantics alone keeps the key.
    write(&root.join("parent.txt"), "2\n");
    git(&["commit", "-q", "-am", "two"]);
    assert_eq!(key(&root), first);
    // A semantics change moves it; an uncommitted one marks it dirty.
    write(&root.join("semantics/Core.lean"), "def x := 2\n");
    assert_ne!(key(&root), first);
    assert!(key(&root).unwrap().ends_with("-dirty"));
    git(&["commit", "-q", "-am", "three"]);
    assert_ne!(key(&root), first);
    assert!(!key(&root).unwrap().ends_with("-dirty"));
    // No repository: no revision.
    let plain = tempfile::tempdir().unwrap();
    write(&plain.path().join("semantics/lean-toolchain"), "v\n");
    assert_eq!(
        crate::proof_lane::semantics_build::key(&plain.path().join("semantics")),
        (None, Some("v".to_string()))
    );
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

#[test]
fn the_cert_target_names_every_existing_spec_module_for_the_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let work = dir.path().canonicalize().unwrap();
    let state = work.join(".code-proof/cert");
    for relative in ["Ring/RingSpec.lean", "RingMemSpec.lean", "Ring/Proof.lean"] {
        write(&state.join(relative), "x\n");
    }
    write(&state.join(".lake/build/CacheSpec.lean"), "cache\n");
    let fixture = Fixture::new();
    let target = ProjectTarget::new(
        (
            ProjectLane::Cert,
            &fixture.config.cert,
            &fixture.config.cert.project[0],
        ),
        &work,
        "abc",
        ProjectAction::Start,
    );
    let named = |relative: &str| {
        target
            .owner_only
            .contains(&format!("{}/{relative}", state.display()))
    };
    assert!(named("Ring/RingSpec.lean") && named("RingMemSpec.lean"));
    assert!(!named("Ring/Proof.lean") && !named(".lake/build/CacheSpec.lean"));
    assert!(named("statements.txt") && named("pinned") && named("Props"));
}
