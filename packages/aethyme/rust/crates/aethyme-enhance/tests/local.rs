//! Local-only deployment: what it writes, what it refuses to touch and what it
//! reports as broken.

mod support;

use std::os::unix::fs::PermissionsExt;
use std::process::Command;

use aethyme_enhance::local::{
    bridge_installed, deploy, deploy_supporting_artifacts, install_bridge, prepare, verify,
    BRIDGE_BLOCK, LOCAL_MARKER_PATH, LOCAL_POLICY_PATH,
};
use support::Scratch;

const EXPLORE: &str = ".claude/skills/aethyme/aethyme-explore";

fn git(repo: &Scratch, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args([
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=/dev/null",
        ])
        .args(args)
        .current_dir(repo.path())
        .output()
        .unwrap();
    assert!(output.status.success(), "git {args:?}");
    String::from_utf8(output.stdout).unwrap()
}

fn repository(label: &str) -> Scratch {
    let repo = Scratch::new(label);
    git(&repo, &["init", "-q"]);
    repo
}

/// A broker-configured repository whose committed bridge is in place.
fn bridged(label: &str) -> Scratch {
    let repo = repository(label);
    install_bridge(repo.path()).unwrap();
    repo.write(".aethyme/config.toml", "");
    git(&repo, &["add", "AGENTS.md", "CLAUDE.md"]);
    git(&repo, &["commit", "-q", "-m", "bridge"]);
    repo
}

fn actions(repo: &Scratch) -> Vec<(String, &'static str)> {
    install_bridge(repo.path())
        .unwrap()
        .into_iter()
        .map(|action| (action.path, action.action))
        .collect()
}

#[test]
fn the_bridge_is_created_then_left_alone() {
    let repo = repository("bridge");
    repo.write("CLAUDE.md", "Mine.\n");
    assert!(!bridge_installed(repo.path()));
    assert_eq!(
        actions(&repo),
        [
            ("AGENTS.md".into(), "created"),
            ("CLAUDE.md".into(), "updated")
        ]
    );
    assert!(repo.read("CLAUDE.md").starts_with("Mine.\n"));
    assert!(repo.read("AGENTS.md").contains(BRIDGE_BLOCK));
    assert!(bridge_installed(repo.path()));
    assert_eq!(
        actions(&repo),
        [
            ("AGENTS.md".into(), "unchanged"),
            ("CLAUDE.md".into(), "unchanged")
        ]
    );
}

#[test]
fn the_bridge_is_not_written_through_a_symlink() {
    let repo = repository("bridge-link");
    let outside = Scratch::new("outside");
    outside.write("target", "keep\n");
    std::os::unix::fs::symlink(outside.path().join("target"), repo.path().join("AGENTS.md"))
        .unwrap();
    assert!(install_bridge(repo.path()).is_err());
    assert_eq!(outside.read("target"), "keep\n");
}

#[test]
fn activation_needs_the_bridge() {
    let repo = repository("no-bridge");
    assert!(prepare(repo.path()).unwrap_err().contains("deploy bridge"));
    assert!(deploy(repo.path(), false).is_err());
    assert!(!repo.path().join(".aethyme").exists());
}

#[test]
fn activation_refuses_tracked_targets() {
    let repo = bridged("tracked");
    repo.write(".claude/settings.local.json", "{}\n");
    git(&repo, &["add", "-f", ".claude/settings.local.json"]);
    let error = prepare(repo.path()).unwrap_err();
    assert!(
        error.contains("tracked policy: .claude/settings.local.json"),
        "{error}"
    );
}

#[test]
fn a_local_deployment_leaves_the_clone_clean_and_verifies() {
    let repo = bridged("clean");
    let first = deploy(repo.path(), false).unwrap();
    assert!(first
        .iter()
        .any(|a| a.path == LOCAL_POLICY_PATH && a.action == "created"));
    assert_eq!(git(&repo, &["status", "--porcelain"]), "");
    let mode = std::fs::metadata(repo.path().join(EXPLORE))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111);
    assert_eq!(verify(repo.path()).unwrap(), Vec::<String>::new());

    let exclude = repo.read(".git/info/exclude");
    assert!(
        exclude.contains("# aethyme-local:begin\n.aethyme/\n"),
        "{exclude}"
    );
    assert!(exclude.contains(".claude/skills/aethyme/\n"), "{exclude}");

    let again = deploy(repo.path(), false).unwrap();
    assert!(again.iter().all(|a| a.action == "unchanged"), "{again:?}");
    assert_eq!(repo.read(".git/info/exclude"), exclude);

    // An owned deployment is brought up to date without --force.
    repo.write(EXPLORE, "stale\n");
    let refreshed = deploy(repo.path(), false).unwrap();
    assert!(refreshed
        .iter()
        .any(|a| a.path == EXPLORE && a.action == "updated"));
    assert_ne!(repo.read(EXPLORE), "stale\n");
}

#[test]
fn an_artifact_nobody_deployed_is_only_replaced_with_force() {
    let repo = bridged("unowned");
    repo.write(EXPLORE, "mine\n");
    let error = deploy(repo.path(), false).unwrap_err();
    assert!(
        error.contains("refusing to overwrite local artifact"),
        "{error}"
    );
    assert_eq!(repo.read(EXPLORE), "mine\n");
    deploy(repo.path(), true).unwrap();
    assert_ne!(repo.read(EXPLORE), "mine\n");
}

#[test]
fn supporting_artifacts_leave_the_local_policy_alone() {
    let repo = bridged("supporting");
    repo.write(LOCAL_POLICY_PATH, "customized\n");
    deploy_supporting_artifacts(repo.path(), false).unwrap();
    assert_eq!(repo.read(LOCAL_POLICY_PATH), "customized\n");
    assert!(repo.path().join(LOCAL_MARKER_PATH).is_file());
}

#[test]
fn verification_names_everything_that_is_missing() {
    let repo = repository("verify-empty");
    let problems = verify(repo.path()).unwrap().join("\n");
    for expected in [
        "do not contain the canonical local bridge",
        "missing .aethyme/local/enabled",
        "missing .aethyme/local/AGENTS.md",
        "missing .claude/skills/repo-onboarding/SKILL.md",
        "missing .claude/skills/aethyme/SKILL.md",
        "missing .claude/settings.local.json",
    ] {
        assert!(problems.contains(expected), "{expected}: {problems}");
    }
}

#[test]
fn verification_reports_incomplete_and_exposed_artifacts() {
    let repo = bridged("verify-bad");
    deploy(repo.path(), false).unwrap();
    repo.write(LOCAL_POLICY_PATH, "nothing here\n");
    repo.write(".claude/settings.local.json", "{}\n");
    repo.write(".git/info/exclude", "");
    let problems = verify(repo.path()).unwrap().join("\n");
    for expected in [
        ".aethyme/local/AGENTS.md is incomplete",
        "does not wire the SessionStart hook",
        "local artifact is not Git-ignored: .aethyme/local/enabled",
    ] {
        assert!(problems.contains(expected), "{expected}: {problems}");
    }
}

#[test]
fn a_worktree_uses_the_common_exclude_file() {
    let repo = bridged("main-checkout");
    let elsewhere = Scratch::new("linked");
    let linked = elsewhere.path().join("linked");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            linked.to_str().unwrap(),
            "-b",
            "linked",
        ],
    );
    prepare(&linked).unwrap();
    assert!(repo
        .read(".git/info/exclude")
        .contains("# aethyme-local:begin"));
}

#[test]
fn outside_git_there_is_nothing_to_exclude_into() {
    let repo = Scratch::new("no-git");
    install_bridge(repo.path()).unwrap();
    assert!(prepare(repo.path())
        .unwrap_err()
        .contains("inspect tracked targets"));
}
