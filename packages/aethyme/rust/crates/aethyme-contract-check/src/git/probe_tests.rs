//! The porcelain probe against stand-ins that each misbehave in one way.

use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;

use crate::git_porcelain_probe::{PorcelainProbe, porcelain_probe};

/// A `git` that runs `rule` first and the real one for everything else.
fn stand_in(rule: &str) -> (tempfile::TempDir, PathBuf) {
    let real = super::trusted_program().expect("a trusted git is needed for this test");
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("git");
    let script = format!(
        "#!/bin/sh\nREAL='{}'\ncase \"$*\" in\n{rule}\nesac\nexec \"$REAL\" \"$@\"\n",
        real.display()
    );
    std::fs::write(&path, script).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    (dir, path)
}

fn probe(rule: &str) -> PorcelainProbe {
    let (_dir, path) = stand_in(rule);
    porcelain_probe(&path)
}

fn unusable(rule: &str, expected: &str) {
    match probe(rule) {
        PorcelainProbe::Unusable { reason } => {
            assert!(reason.contains(expected), "{rule}: {reason}")
        }
        other => panic!("{rule}: {other:?}"),
    }
}

fn rewritten(rule: &str, expected: &str) {
    match probe(rule) {
        PorcelainProbe::StatusRewritten { detail } => {
            assert!(detail.contains(expected), "{rule}: {detail}")
        }
        other => panic!("{rule}: {other:?}"),
    }
}

#[test]
fn an_honest_git_is_undecorated() {
    assert_eq!(probe("unused) ;;"), PorcelainProbe::Undecorated);
}

#[test]
fn a_program_that_does_not_exist_is_unusable() {
    let dir = tempfile::tempdir().unwrap();
    assert!(matches!(
        porcelain_probe(&dir.path().join("git")),
        PorcelainProbe::Unusable { reason } if reason.contains("could not execute it")
    ));
}

#[test]
fn a_failing_step_makes_the_candidate_unusable() {
    unusable("init*) exit 3 ;;", "git init exited");
    unusable("status*) exit 3 ;;", "git status exited");
    unusable("'add probe.txt') exit 3 ;;", "git add probe.txt exited");
    unusable(
        "'commit -q -m probe') exit 3 ;;",
        "git commit -q -m probe exited",
    );
    unusable(
        "'commit -q -m probe-changed') exit 3 ;;",
        "git commit -q -m probe-changed exited",
    );
    unusable(
        "'diff --name-only'*) exit 3 ;;",
        "git diff --name-only exited",
    );
    unusable("'diff --quiet'*) kill -9 $$ ;;", "without an exit code");
}

#[test]
fn a_candidate_that_vanishes_part_way_is_unusable() {
    unusable(
        "init*) \"$REAL\" \"$@\"; rm \"$0\"; exit 0 ;;",
        "could not execute git status",
    );
    unusable(
        "status*) rm \"$0\"; exit 0 ;;",
        "could not execute git add probe.txt",
    );
    unusable(
        "'commit -q -m probe') \"$REAL\" \"$@\"; rm \"$0\"; exit 0 ;;",
        "could not execute git diff --quiet",
    );
    unusable(
        "'diff --quiet'*) if grep -q after probe.txt; then rm \"$0\"; exit 1; fi ;;",
        "could not execute git add probe.txt",
    );
    unusable(
        "'commit -q -m probe-changed') \"$REAL\" \"$@\"; rm \"$0\"; exit 0 ;;",
        "could not execute git diff --name-only",
    );
    unusable(
        "'diff --name-only -z HEAD~1'*) rm \"$0\"; printf 'probe.txt\\0'; exit 0 ;;",
        "could not execute git diff --name-only",
    );
}

#[test]
fn a_probe_file_that_cannot_be_written_is_unusable() {
    unusable(
        "status*) chmod a-w .; exit 0 ;;",
        "could not write the probe file",
    );
    unusable(
        "'diff --quiet'*) chmod a-w probe.txt; exit 0 ;;",
        "could not modify the probe file",
    );
}

#[test]
fn printed_output_marks_the_candidate_decorated() {
    for rule in [
        "status*) echo banner; exit 0 ;;",
        "'diff --quiet'*) echo banner; exit 0 ;;",
        "'diff --name-only -z HEAD HEAD'*) echo banner; exit 0 ;;",
    ] {
        assert_eq!(
            probe(rule),
            PorcelainProbe::Decorated { bytes: 7 },
            "{rule}"
        );
    }
}

#[test]
fn a_rewritten_answer_is_refused() {
    rewritten("'diff --quiet'*) exit 1 ;;", "exited 1 on an unmodified");
    rewritten("'diff --quiet'*) exit 0 ;;", "exited 0 on a modified");
    rewritten(
        "'diff --name-only'*) exit 0 ;;",
        "differing only in probe.txt",
    );
}
