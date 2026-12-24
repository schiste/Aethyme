//! An absent declaration destroys shared environments, so it must never be
//! confused with one that Git could not read.

use super::*;
use std::process::Command;

fn git_in(dir: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(["-c", "commit.gpgsign=false", "-c", "gc.auto=0"])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}: {output:?}");
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn repository(file: &str) -> tempfile::TempDir {
    let repo = tempfile::tempdir().unwrap();
    git_in(repo.path(), &["init", "-q", "-b", "main"]);
    std::fs::create_dir(repo.path().join(".aethyme")).unwrap();
    std::fs::write(repo.path().join(file), "schema = 1\n").unwrap();
    git_in(repo.path(), &["add", "-A"]);
    git_in(repo.path(), &["commit", "-q", "-m", "declare"]);
    repo
}

#[test]
fn only_a_file_absent_from_the_branch_reads_as_undeclared() {
    let declared = repository(ENVIRONMENTS_FILE);
    assert!(declared_file(declared.path()).unwrap().is_some());

    let absent = repository(".aethyme/config.toml");
    assert!(declared_file(absent.path()).unwrap().is_none());
}

#[test]
fn a_git_failure_is_an_error_not_an_absent_declaration() {
    for unreadable in ["HEAD:.aethyme", "HEAD:.aethyme/environments.toml"] {
        let repo = repository(ENVIRONMENTS_FILE);
        let object = git_in(repo.path(), &["rev-parse", unreadable]);
        let (directory, name) = object.split_at(2);
        let stored = repo.path().join(".git/objects").join(directory).join(name);
        std::fs::remove_file(stored).unwrap();

        let read = declared_file(repo.path());
        assert!(read.is_err(), "{unreadable} read as {:?}", read.map(|_| ()));
    }
}
