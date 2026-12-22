//! Trial only. No cross-call cache and no shortcut around broker or policy checks.
use std::path::Path;

pub(super) fn matches(root: &Path, expected: &str) -> bool {
    let Ok(repo) = crate::GitRepo::discover(root) else {
        return false;
    };
    if std::env::var("AETHYME_KNOWLEDGE_WARM_SCOPE").as_deref() == Ok("1") {
        let _span = crate::phase_telemetry::span("knowledge_branch_identity");
        if let Some(valid) = verified(&repo, expected) {
            return valid;
        }
    }
    repo.current_branch().as_deref().ok() == Some(expected)
}

fn verified(repo: &crate::GitRepo, expected: &str) -> Option<bool> {
    let name = repo.symbolic_ref("HEAD")?;
    let branch = name.strip_prefix("refs/heads/")?;
    if branch != expected {
        return Some(false);
    }
    // Unborn or ambiguous refs, or a switch during the read, require Git's
    // normal resolution. The symbolic name alone does not establish a commit.
    if branch == "HEAD" || repo.head_commit().is_err() || repo.symbolic_ref("HEAD")? != name {
        return None;
    }
    Some(true)
}

#[test]
fn switch_and_unborn_do_not_reuse_prior_branch() {
    let dir = tempfile::tempdir().unwrap();
    let git = |args: &[&str]| {
        assert!(
            std::process::Command::new("git")
                .current_dir(dir.path())
                .args(args)
                .output()
                .unwrap()
                .status
                .success()
        );
    };
    git(&["init", "-q", "-b", "trial"]);
    let repo = crate::GitRepo::discover(dir.path()).unwrap();
    assert_eq!(verified(&repo, "trial"), None);
    git(&[
        "-c",
        "user.name=Trial",
        "-c",
        "user.email=trial@example.invalid",
        "-c",
        "commit.gpgsign=false",
        "commit",
        "--allow-empty",
        "-qm",
        "fixture",
    ]);
    assert_eq!(verified(&repo, "trial"), Some(true));
    git(&["checkout", "-qb", "other"]);
    assert_eq!(verified(&repo, "trial"), Some(false));
    git(&["checkout", "--detach", "-q"]);
    assert_eq!(verified(&repo, "other"), None);
}
