//! The steps that write during a first enrollment, each given a repository
//! that changed between the review and the write.

use super::*;
use std::os::unix::fs::{PermissionsExt, symlink};

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn repository(path: &Path) {
    std::fs::create_dir_all(path).unwrap();
    git(path, &["init", "-q", "-b", "main"]);
    for (key, value) in [
        ("user.name", "Aethyme Test"),
        ("user.email", "test@example.invalid"),
        ("commit.gpgsign", "false"),
    ] {
        git(path, &["config", key, value]);
    }
    std::fs::write(path.join("README.md"), "fixture\n").unwrap();
    git(path, &["add", "README.md"]);
    git(path, &["commit", "-qm", "initial"]);
}

fn fixture() -> (tempfile::TempDir, PathBuf, aethyme_broker::GitRepo) {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().join("repo");
    repository(&path);
    let repo = aethyme_broker::GitRepo::discover(&path).unwrap();
    (temporary, path, repo)
}

fn set_mode(path: &Path, mode: u32) {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

fn journal(base: &str) -> EnrollmentJournal {
    let local = |name: &str| EnrollmentLocalRef {
        ref_name: name.into(),
        exact_sha: None,
    };
    EnrollmentJournal {
        schema_version: PLAN_SCHEMA_VERSION,
        plan_digest: "a".repeat(64),
        remote_base: EnrollmentRemoteBase {
            remote: "origin".into(),
            default_branch_ref: "refs/heads/main".into(),
            exact_sha: base.into(),
        },
        local_default: local("refs/heads/main"),
        integration: local("refs/heads/aethyme/integration"),
        generated_plan_digest: "b".repeat(64),
        generated_changes: Vec::new(),
        planned_paths: vec!["AGENTS.md".into()],
        preservation_refs: Vec::new(),
        local_exclude_before_sha256: sha256(b""),
        local_exclude_after_sha256: sha256(RUNTIME_EXCLUDE_BLOCK.as_bytes()),
        local_exclude_update_required: true,
        phase: EnrollmentPhase::Preserved,
        bootstrap_session_id: None,
        enrollment_session_id: None,
        enrollment_commit: None,
        queue_entry_id: None,
        publication_sha: None,
        verified_remote_sha: None,
        local_main_synchronized: false,
    }
}

#[test]
fn preservation_refs_are_created_once_and_never_moved() {
    let (_temporary, path, repo) = fixture();
    let head = git(&path, &["rev-parse", "HEAD"]);
    let preserved = |name: &str, target: &str| EnrollmentPreservationRef {
        ref_name: name.into(),
        target_sha: target.into(),
        existing_sha: None,
    };
    let name = "refs/heads/aethyme/preservation/one";
    create_preservation_refs(&repo, &[preserved(name, &head)]).unwrap();
    create_preservation_refs(&repo, &[preserved(name, &head)]).unwrap();
    assert_eq!(git(&path, &["rev-parse", name]), head);

    git(&path, &["commit", "-qm", "later", "--allow-empty"]);
    let later = git(&path, &["rev-parse", "HEAD"]);
    let error = create_preservation_refs(&repo, &[preserved(name, &later)]).unwrap_err();
    assert!(error.contains("moved from reviewed"), "{error}");
    assert!(error.contains("no shared ref was changed"), "{error}");
    assert_eq!(git(&path, &["rev-parse", name]), head);

    let error = create_preservation_refs(&repo, &[preserved("refs/tags/elsewhere", &head)])
        .unwrap_err();
    assert!(error.contains("unsafe preservation ref"), "{error}");
    let nested = format!("{name}/nested");
    let error = create_preservation_refs(&repo, &[preserved(&nested, &head)]).unwrap_err();
    assert!(error.contains("create preservation ref"), "{error}");
}

fn exclude_after(path: &Path, journal: &EnrollmentJournal) -> Result<String, String> {
    let repo = aethyme_broker::GitRepo::discover(path).unwrap();
    ensure_local_runtime_exclude(&repo, journal)?;
    Ok(std::fs::read_to_string(path.join(".git/info/exclude")).unwrap_or_default())
}

#[test]
fn the_local_exclude_is_updated_only_from_the_reviewed_content() {
    let (_temporary, path, repo) = fixture();
    let exclude = path.join(".git/info/exclude");
    let reviewed = |before: &[u8]| {
        std::fs::write(&exclude, before).unwrap();
        let (before_sha, after_sha, required) = local_exclude_state(&repo).unwrap();
        let mut journal = journal("base");
        journal.local_exclude_before_sha256 = before_sha;
        journal.local_exclude_after_sha256 = after_sha;
        journal.local_exclude_update_required = required;
        journal
    };

    // Existing lines are kept, with one blank line before the block.
    for (before, expected) in [
        ("", RUNTIME_EXCLUDE_BLOCK.to_string()),
        ("a", format!("a\n\n{RUNTIME_EXCLUDE_BLOCK}")),
        ("a\n", format!("a\n\n{RUNTIME_EXCLUDE_BLOCK}")),
        ("a\n\n", format!("a\n\n{RUNTIME_EXCLUDE_BLOCK}")),
    ] {
        let journal = reviewed(before.as_bytes());
        assert!(journal.local_exclude_update_required);
        assert_eq!(exclude_after(&path, &journal).unwrap(), expected);
        // Running the step again after a crash changes nothing.
        assert_eq!(exclude_after(&path, &journal).unwrap(), expected);
    }
    assert!(!reviewed(RUNTIME_EXCLUDE_BLOCK.as_bytes()).local_exclude_update_required);

    let journal = reviewed(b"a\n");
    std::fs::write(&exclude, "added since review\n").unwrap();
    let error = exclude_after(&path, &journal).unwrap_err();
    assert!(error.contains("changed after review"), "{error}");
    assert_eq!(
        std::fs::read_to_string(&exclude).unwrap(),
        "added since review\n"
    );

    let mut journal = reviewed(b"a\n");
    journal.local_exclude_after_sha256 = "0".repeat(64);
    let error = exclude_after(&path, &journal).unwrap_err();
    assert!(error.contains("no longer matches the reviewed digest"), "{error}");
    assert_eq!(std::fs::read_to_string(&exclude).unwrap(), "a\n");

    // A digest that says no update is needed writes nothing.
    journal.local_exclude_update_required = false;
    assert_eq!(exclude_after(&path, &journal).unwrap(), "a\n");

    let journal = reviewed(b"");
    let info = path.join(".git/info");
    set_mode(&info, 0o555);
    let refused = exclude_after(&path, &journal);
    set_mode(&info, 0o755);
    let error = refused.unwrap_err();
    assert!(error.contains("local Git exclude replacement"), "{error}");

    std::fs::remove_dir_all(&info).unwrap();
    assert_eq!(
        exclude_after(&path, &journal).unwrap(),
        RUNTIME_EXCLUDE_BLOCK
    );

    std::fs::remove_file(&exclude).unwrap();
    std::fs::create_dir(&exclude).unwrap();
    let error = exclude_after(&path, &journal).unwrap_err();
    assert!(error.contains("revalidate local Git exclude"), "{error}");
    let error = local_exclude_state(&repo).unwrap_err();
    assert!(error.contains("inspect local Git exclude"), "{error}");
}

fn change(path: &str, after: Option<&str>, mode: &str) -> RepositoryTreeChange {
    use crate::repository_upgrade::{RepositoryPathOwnership, RepositoryTreeAction};
    RepositoryTreeChange {
        path: path.into(),
        action: if after.is_some() {
            RepositoryTreeAction::Create
        } else {
            RepositoryTreeAction::Delete
        },
        before_sha256: None,
        after_sha256: after.map(|text| sha256(text.as_bytes())),
        file_mode: Some(mode.into()),
        ownership: RepositoryPathOwnership::AethymeOwned,
        requires_resolution: false,
    }
}

#[test]
fn outputs_match_only_the_exact_reviewed_files() {
    let (temporary, path, _repo) = fixture();
    let written = path.join("dir/out");
    std::fs::create_dir(path.join("dir")).unwrap();
    std::fs::write(&written, "reviewed\n").unwrap();
    let plain = change("dir/out", Some("reviewed\n"), "100644");
    let matches = |change: &RepositoryTreeChange| outputs_match(&path, std::slice::from_ref(change));
    assert_eq!(matches(&plain), Ok(true));
    assert_eq!(matches(&change("gone", None, "100644")), Ok(true));
    assert_eq!(matches(&change("dir/out", None, "100644")), Ok(false));
    assert_eq!(matches(&change("absent", Some("x"), "100644")), Ok(false));
    assert_eq!(matches(&change("dir", Some("x"), "100644")), Ok(false));
    let mut any_mode = plain.clone();
    any_mode.file_mode = None;
    assert_eq!(matches(&any_mode), Ok(true));
    let executable = change("dir/out", Some("reviewed\n"), "100755");
    assert_eq!(matches(&executable), Ok(false));
    set_mode(&written, 0o755);
    assert_eq!(matches(&executable), Ok(true));
    assert_eq!(matches(&plain), Ok(false));
    set_mode(&written, 0o644);

    std::fs::write(&written, "edited\n").unwrap();
    assert_eq!(matches(&plain), Ok(false));

    // A link to the reviewed bytes is not the reviewed file.
    let outside = temporary.path().join("outside");
    std::fs::write(&outside, "reviewed\n").unwrap();
    std::fs::remove_file(&written).unwrap();
    symlink(&outside, &written).unwrap();
    assert_eq!(matches(&plain), Ok(false));

    std::fs::remove_file(&written).unwrap();
    std::fs::write(&written, "reviewed\n").unwrap();
    set_mode(&written, 0o000);
    let unreadable = matches(&plain);
    set_mode(&written, 0o644);
    assert!(unreadable.unwrap_err().contains("read dir/out"));
    let below_a_file = change("dir/out/deeper", Some("x"), "100644");
    assert!(
        matches(&below_a_file)
            .unwrap_err()
            .contains("inspect dir/out/deeper")
    );
}

#[test]
fn only_the_reviewed_paths_are_ever_committed() {
    let (_temporary, path, _repo) = fixture();
    let base = git(&path, &["rev-parse", "HEAD"]);
    let journal = journal(&base);

    let error = commit_enrollment(&path, &journal).unwrap_err();
    assert!(error.contains("disappeared before commit"), "{error}");

    std::fs::write(path.join("AGENTS.md"), "enrolled\n").unwrap();
    std::fs::write(path.join("stray.txt"), "unreviewed\n").unwrap();
    let error = commit_enrollment(&path, &journal).unwrap_err();
    assert!(
        error.contains("unreviewed dirty paths: stray.txt"),
        "{error}"
    );
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), base);
    assert!(git(&path, &["diff", "--cached", "--name-only"]).is_empty());
    std::fs::remove_file(path.join("stray.txt")).unwrap();

    let index_lock = path.join(".git/index.lock");
    std::fs::write(&index_lock, "").unwrap();
    let error = commit_enrollment(&path, &journal).unwrap_err();
    assert!(error.contains("stage reviewed enrollment"), "{error}");
    std::fs::remove_file(&index_lock).unwrap();

    let hook = path.join(".git/hooks/pre-commit");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\necho refused-by-hook >&2\nexit 1\n").unwrap();
    set_mode(&hook, 0o755);
    git(&path, &["config", "core.hooksPath", ".git/hooks"]);
    let error = commit_enrollment(&path, &journal).unwrap_err();
    assert!(error.contains("managed pre-commit lane"), "{error}");
    assert!(error.contains("refused-by-hook"), "{error}");
    assert_eq!(git(&path, &["rev-parse", "HEAD"]), base);
    std::fs::remove_file(&hook).unwrap();

    let commit = commit_enrollment(&path, &journal).unwrap();
    assert_ne!(commit, base);
    assert_eq!(
        git(&path, &["show", "--name-only", "--format=", &commit]),
        "AGENTS.md"
    );
    // A resume after the commit but before the journal write reuses it.
    assert_eq!(commit_enrollment(&path, &journal), Ok(commit));
}

#[test]
fn a_recorded_promotion_counts_only_as_the_reviewed_base_plus_the_verified_tree() {
    let (temporary, path, repo) = fixture();
    let remote = temporary.path().join("remote.git");
    git(temporary.path(), &["init", "-q", "--bare", "remote.git"]);
    git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    git(&path, &["remote", "add", "origin", remote.to_str().unwrap()]);
    git(&path, &["push", "-q", "origin", "main"]);
    let base = git(&path, &["rev-parse", "HEAD"]);
    std::fs::write(path.join("AGENTS.md"), "enrolled\n").unwrap();
    git(&path, &["add", "AGENTS.md"]);
    git(&path, &["commit", "-qm", "enroll"]);
    let commit = git(&path, &["rev-parse", "HEAD"]);
    let commit_tree = |tree_of: &str, parent: &str| {
        let tree = git(&path, &["rev-parse", &format!("{tree_of}^{{tree}}")]);
        git(&path, &["commit-tree", &tree, "-p", parent, "-m", "promote"])
    };
    let publish = |sha: &str| {
        let refspec = format!("+{sha}:refs/heads/main");
        git(&path, &["push", "-q", "origin", &refspec]);
    };
    let lookup = |recorded: Option<&str>, phase: EnrollmentPhase| {
        let mut journal = journal(&base);
        journal.publication_sha = recorded.map(str::to_string);
        journal.phase = phase;
        legacy_promotion_on_remote(&repo, &path, &journal, &commit)
    };
    use EnrollmentPhase::{Promoted, Verified};

    let promotion = commit_tree(&commit, &base);
    publish(&promotion);
    assert_eq!(
        lookup(Some(&promotion), Promoted),
        Ok(Some(promotion.clone()))
    );
    // Only an old journal's promotion is reconsidered.
    assert_eq!(lookup(None, Promoted), Ok(None));
    assert_eq!(lookup(Some(&promotion), Verified), Ok(None));
    assert_eq!(lookup(Some(&commit), Promoted), Ok(None));
    assert_eq!(lookup(Some(&"f".repeat(40)), Promoted), Ok(None));

    let other_tree = commit_tree(&base, &base);
    let other_parent = commit_tree(&commit, &commit);
    for unreviewed in [other_tree, other_parent] {
        publish(&unreviewed);
        let error = lookup(Some(&unreviewed), Promoted).unwrap_err();
        assert!(error.contains("nothing was pushed"), "{error}");
        assert!(error.contains(&unreviewed), "{error}");
    }
}
