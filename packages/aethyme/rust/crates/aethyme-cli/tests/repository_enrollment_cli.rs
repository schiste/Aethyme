use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use aethyme_testkit::{aethyme_bin, tmp_dir};

fn git(repo: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_AUTHOR_NAME", "Aethyme Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Aethyme Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_string()
}

fn run(repo: &Path, args: &[&str]) -> Output {
    run_with_env(repo, args, None)
}

fn command_with_env(repo: &Path, args: &[&str], extra: Option<(&str, &str)>) -> Command {
    let binary = aethyme_bin();
    let existing_path = std::env::var_os("PATH").unwrap_or_default();
    let mut paths = vec![binary.parent().unwrap().to_path_buf()];
    paths.extend(std::env::split_paths(&existing_path));
    let mut command = Command::new(&binary);
    command
        .args(args)
        .current_dir(repo)
        .env("XDG_CONFIG_HOME", repo.join(".git/config-home"))
        .env("AETHYME_HOST_STATE_DIR", repo.join(".git/host-state"))
        .env("PATH", std::env::join_paths(paths).unwrap())
        .env("GIT_AUTHOR_NAME", "Aethyme Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Aethyme Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid");
    if let Some((key, value)) = extra {
        command.env(key, value);
    }
    command
}

fn run_with_env(repo: &Path, args: &[&str], extra: Option<(&str, &str)>) -> Output {
    command_with_env(repo, args, extra).output().unwrap()
}

fn failure_context(repo: &Path, output: &Output) -> String {
    let stdout = String::from_utf8_lossy(&output.stdout);
    let stderr = String::from_utf8_lossy(&output.stderr);
    let mut context = format!("stdout={stdout} stderr={stderr}");
    let operation_id = stderr
        .split_once("ship push operation ")
        .and_then(|(_, remainder)| remainder.split_whitespace().next())
        .and_then(|value| value.parse::<i64>().ok())
        .filter(|id| *id > 0);
    let Some(operation_id) = operation_id else {
        return context;
    };

    let operation_id = operation_id.to_string();
    let mut command = command_with_env(
        repo,
        &[
            "broker",
            "advanced",
            "operations",
            "show",
            &operation_id,
            "--json",
        ],
        None,
    );
    match command.output() {
        Ok(shown) => context.push_str(&format!(
            "\noperation {operation_id} show (exit {:?}): stdout={} stderr={}",
            shown.status.code(),
            String::from_utf8_lossy(&shown.stdout),
            String::from_utf8_lossy(&shown.stderr)
        )),
        Err(error) => context.push_str(&format!(
            "\noperation {operation_id} show could not be launched: {error}"
        )),
    }
    context
}

struct Fixture {
    _root: tempfile::TempDir,
    seed: PathBuf,
    clone: PathBuf,
}

fn fixture() -> Fixture {
    let root = tmp_dir();
    let remote = root.path().join("remote.git");
    let seed = root.path().join("seed");
    let clone = root.path().join("clone");
    assert!(
        Command::new("git")
            .args(["init", "-q", "--bare"])
            .arg(&remote)
            .status()
            .unwrap()
            .success()
    );
    assert!(
        Command::new("git")
            .args(["init", "-q", "-b", "main"])
            .arg(&seed)
            .status()
            .unwrap()
            .success()
    );
    std::fs::write(seed.join("README.md"), "fixture\n").unwrap();
    git(&seed, &["add", "README.md"]);
    git(&seed, &["commit", "-qm", "initial"]);
    git(
        &seed,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&seed, &["push", "-qu", "origin", "main"]);
    git(&remote, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    assert!(
        Command::new("git")
            .args(["clone", "-q"])
            .arg(&remote)
            .arg(&clone)
            .status()
            .unwrap()
            .success()
    );
    Fixture {
        _root: root,
        seed,
        clone,
    }
}

fn plan(repo: &Path) -> serde_json::Value {
    let output = run(repo, &["deploy", "plan", "--json"]);
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    serde_json::from_slice(&output.stdout).unwrap()
}

#[test]
fn plan_is_read_only_digest_bound_and_based_on_current_upstream() {
    let fixture = fixture();
    let before_refs = git(&fixture.clone, &["show-ref"]);
    let before_status = git(&fixture.clone, &["status", "--short"]);

    std::fs::write(fixture.seed.join("upstream.txt"), "advanced\n").unwrap();
    git(&fixture.seed, &["add", "upstream.txt"]);
    git(&fixture.seed, &["commit", "-qm", "advance upstream"]);
    git(&fixture.seed, &["push", "-q", "origin", "main"]);
    let upstream = git(&fixture.seed, &["rev-parse", "HEAD"]);

    let report = plan(&fixture.clone);
    let repeated = plan(&fixture.clone);
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["remote_base"]["exact_sha"], upstream);
    assert_eq!(report["local_behind_upstream_commits"], 1);
    assert_eq!(report["generated_tree"]["from_schema"], 0);
    assert_eq!(report["safe"], true);
    assert_eq!(report["hook_manager"]["kind"], "absent");
    assert_eq!(report["plan_digest"].as_str().unwrap().len(), 64);
    assert_eq!(report["plan_digest"], repeated["plan_digest"]);
    assert!(
        report["planned_paths"]
            .as_array()
            .unwrap()
            .iter()
            .any(|path| path == "AGENTS.md")
    );
    assert_eq!(git(&fixture.clone, &["show-ref"]), before_refs);
    assert_eq!(git(&fixture.clone, &["status", "--short"]), before_status);
    assert!(!fixture.clone.join(".aethyme").exists());
}

/// Leave a local `aethyme/integration` holding a commit neither the local nor
/// the upstream default branch has, as local promotion used to.
fn leave_distinct_integration_work(repo: &Path) -> String {
    git(repo, &["checkout", "-qb", "leftover"]);
    std::fs::write(repo.join("leftover.txt"), "promoted once\n").unwrap();
    git(repo, &["add", "leftover.txt"]);
    git(repo, &["commit", "-qm", "leftover promotion"]);
    let leftover = git(repo, &["rev-parse", "HEAD"]);
    git(repo, &["checkout", "-q", "main"]);
    git(repo, &["branch", "-qD", "leftover"]);
    git(repo, &["branch", "aethyme/integration", &leftover]);
    leftover
}

/// With a fetched default branch, sessions are cut from and verified against
/// it and enrollment never touches integration, so leftover integration work
/// is not read: it neither blocks the plan nor gets a preservation ref.
#[test]
fn plan_ignores_integration_when_a_default_branch_is_fetched() {
    let fixture = fixture();
    leave_distinct_integration_work(&fixture.clone);

    let report = plan(&fixture.clone);
    assert_eq!(report["safe"], true, "{report:#}");
    assert_eq!(report["integration_can_rebase_to_upstream"], true);
    assert!(report["integration"]["exact_sha"].is_null(), "{report:#}");
    let encoded = serde_json::to_string(&report["preservation_refs"]).unwrap();
    assert!(!encoded.contains("/integration"), "{encoded}");
    assert!(
        report["blockers"]
            .as_array()
            .unwrap()
            .iter()
            .all(|blocker| !blocker.as_str().unwrap().contains("integration")),
        "{report:#}"
    );
}

/// Without a fetched default branch `submit` still falls back to
/// integration, so the plan keeps reading, preserving and checking it.
#[test]
fn plan_still_checks_integration_without_a_fetched_default_branch() {
    let fixture = fixture();
    let leftover = leave_distinct_integration_work(&fixture.clone);
    git(
        &fixture.clone,
        &["remote", "set-head", "origin", "--delete"],
    );
    git(&fixture.clone, &["branch", "--unset-upstream", "main"]);
    git(
        &fixture.clone,
        &["update-ref", "-d", "refs/remotes/origin/main"],
    );

    let report = plan(&fixture.clone);
    assert_eq!(report["safe"], false, "{report:#}");
    assert_eq!(report["integration_can_rebase_to_upstream"], false);
    assert_eq!(report["integration"]["exact_sha"], leftover);
    assert!(
        report["preservation_refs"]
            .as_array()
            .unwrap()
            .iter()
            .any(|preserved| preserved["target_sha"] == leftover.as_str()),
        "{report:#}"
    );
}

#[test]
fn plan_distinguishes_disjoint_overlap_and_foreign_hook_ownership() {
    let fixture = fixture();
    std::fs::write(fixture.clone.join("notes.local"), "keep me\n").unwrap();
    let disjoint = plan(&fixture.clone);
    assert_eq!(disjoint["safe"], true);
    assert_eq!(disjoint["disjoint_dirty_paths"][0], "notes.local");

    std::fs::write(fixture.clone.join("AGENTS.md"), "custom\n").unwrap();
    let overlap = plan(&fixture.clone);
    assert_eq!(overlap["safe"], false);
    assert_eq!(overlap["overlapping_dirty_paths"][0], "AGENTS.md");

    std::fs::remove_file(fixture.clone.join("AGENTS.md")).unwrap();
    git(&fixture.clone, &["config", "core.hooksPath", ".husky"]);
    let hooks = plan(&fixture.clone);
    assert_eq!(hooks["safe"], false);
    assert_eq!(hooks["hook_manager"]["kind"], "foreign");
    let encoded = serde_json::to_string(&hooks).unwrap();
    assert!(!encoded.contains(".husky"));
    assert!(encoded.contains("will not overwrite"));
}

#[test]
fn confirmed_execute_preserves_publishes_verifies_syncs_and_resumes() {
    let fixture = fixture();
    let original = git(&fixture.clone, &["rev-parse", "HEAD"]);
    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap();

    let executed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(
        executed.status.success(),
        "{}",
        failure_context(&fixture.clone, &executed)
    );
    let report: serde_json::Value = serde_json::from_slice(&executed.stdout).unwrap();
    assert_eq!(report["schema_version"], 1);
    assert_eq!(report["completed"], true);
    assert_eq!(
        report["local_main_synchronized"],
        true,
        "report: {report}; status: {}",
        git(&fixture.clone, &["status", "--short"])
    );
    assert_eq!(
        report["publication_sha"], report["verified_remote_sha"],
        "publication is verified from remote evidence"
    );

    let remote_main = git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"])
        .split_whitespace()
        .next()
        .unwrap()
        .to_string();
    assert_eq!(git(&fixture.clone, &["rev-parse", "main"]), remote_main);
    assert!(
        git(
            &fixture.clone,
            &["show", &format!("{remote_main}:.aethyme/repository.json")]
        )
        .contains("schema_version")
    );
    let preserved = report["preservation_refs"][0]["ref_name"].as_str().unwrap();
    assert_eq!(git(&fixture.clone, &["rev-parse", preserved]), original);

    let resumed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(resumed.status.success());
    let resumed: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(resumed["publication_sha"], report["publication_sha"]);
    assert_eq!(resumed["queue_entry_id"], report["queue_entry_id"]);
}

#[test]
fn execute_publishes_but_does_not_sync_a_dirty_primary_checkout() {
    let fixture = fixture();
    let original = git(&fixture.clone, &["rev-parse", "HEAD"]);
    std::fs::write(fixture.clone.join("notes.local"), "uncommitted\n").unwrap();
    let planned = plan(&fixture.clone);
    assert_eq!(planned["safe"], true);
    let digest = planned["plan_digest"].as_str().unwrap();

    let executed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(
        executed.status.success(),
        "{}",
        failure_context(&fixture.clone, &executed)
    );
    let report: serde_json::Value = serde_json::from_slice(&executed.stdout).unwrap();
    assert_eq!(report["local_main_synchronized"], false);
    assert_eq!(git(&fixture.clone, &["rev-parse", "main"]), original);
    assert_eq!(
        std::fs::read_to_string(fixture.clone.join("notes.local")).unwrap(),
        "uncommitted\n"
    );
    assert_ne!(report["verified_remote_sha"], original);
}

#[test]
fn stale_main_enrolls_from_upstream_and_preexisting_sibling_detects_activation() {
    let fixture = fixture();
    let original = git(&fixture.clone, &["rev-parse", "HEAD"]);
    let sibling = fixture._root.path().join("pre-enrollment-sibling");
    git(
        &fixture.clone,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            sibling.to_str().unwrap(),
            &original,
        ],
    );
    std::fs::write(fixture.seed.join("upstream.txt"), "preserve upstream\n").unwrap();
    git(&fixture.seed, &["add", "upstream.txt"]);
    git(&fixture.seed, &["commit", "-qm", "advance upstream"]);
    git(&fixture.seed, &["push", "-q", "origin", "main"]);

    let planned = plan(&fixture.clone);
    assert_eq!(planned["local_behind_upstream_commits"], 1);
    let digest = planned["plan_digest"].as_str().unwrap();
    let executed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(
        executed.status.success(),
        "{}",
        failure_context(&fixture.clone, &executed)
    );
    let report: serde_json::Value = serde_json::from_slice(&executed.stdout).unwrap();
    assert_eq!(report["local_main_synchronized"], true);
    let local_main = git(&fixture.clone, &["rev-parse", "main"]);
    assert_eq!(
        git(
            &fixture.clone,
            &["show", &format!("{local_main}:upstream.txt")]
        ),
        "preserve upstream"
    );
    let pre_push = fixture.clone.join(".git/hooks/pre-push");
    assert!(
        pre_push.is_file(),
        "{} was not installed",
        pre_push.display()
    );
    let hook = std::fs::read_to_string(&pre_push).unwrap();
    assert!(hook.contains("broker hooks pre-push"), "{hook}");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_ne!(
            std::fs::metadata(&pre_push).unwrap().permissions().mode() & 0o111,
            0,
            "{} is not executable",
            pre_push.display()
        );
    }
    assert_eq!(
        PathBuf::from(git(
            &sibling,
            &["rev-parse", "--git-path", "hooks/pre-push"]
        ))
        .canonicalize()
        .unwrap(),
        pre_push.canonicalize().unwrap()
    );
    assert_eq!(
        Command::new("git")
            .args(["config", "--get", "core.hooksPath"])
            .current_dir(&sibling)
            .output()
            .unwrap()
            .status
            .code(),
        Some(1)
    );
    git(&sibling, &["fetch", "-q", "origin", "main"]);
    git(&sibling, &["checkout", "-q", "--detach", "origin/main"]);

    let commit = Command::new("git")
        .args(["commit", "--allow-empty", "-m", "unmanaged sibling commit"])
        .current_dir(&sibling)
        .env("GIT_AUTHOR_NAME", "Aethyme Test")
        .env("GIT_AUTHOR_EMAIL", "test@example.invalid")
        .env("GIT_COMMITTER_NAME", "Aethyme Test")
        .env("GIT_COMMITTER_EMAIL", "test@example.invalid")
        .output()
        .unwrap();
    assert!(
        commit.status.success(),
        "{}",
        String::from_utf8_lossy(&commit.stderr)
    );
    let push = Command::new("git")
        .args(["push", "origin", "HEAD:main"])
        .current_dir(&sibling)
        .output()
        .unwrap();
    assert!(!push.status.success());
    let refusal = String::from_utf8_lossy(&push.stderr);
    assert!(
        refusal.contains("Aethyme") && refusal.contains("protected"),
        "{refusal}"
    );
}

#[test]
fn remote_movement_after_review_refuses_before_preservation() {
    let fixture = fixture();
    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap();
    std::fs::write(fixture.seed.join("moved.txt"), "moved\n").unwrap();
    git(&fixture.seed, &["add", "moved.txt"]);
    git(&fixture.seed, &["commit", "-qm", "move remote"]);
    git(&fixture.seed, &["push", "-q", "origin", "main"]);

    let refused = run(&fixture.clone, &["deploy", "execute", "--confirm", digest]);
    assert!(!refused.status.success());
    assert!(String::from_utf8_lossy(&refused.stderr).contains("changed after review"));
    assert!(
        git(
            &fixture.clone,
            &["for-each-ref", "refs/heads/aethyme/preservation"]
        )
        .is_empty()
    );
}

// One test per phase boundary: each builds its own fixture, so they run in
// parallel instead of one test holding four sequential deploys.
#[test]
fn persisted_phase_boundary_after_preserved_resumes_without_duplicate_publication() {
    resume_after_persisted_phase_without_duplicate_publication("preserved");
}

#[test]
fn persisted_phase_boundary_after_outputs_applied_resumes_without_duplicate_publication() {
    resume_after_persisted_phase_without_duplicate_publication("outputs_applied");
}

// Enrollment no longer promotes: the boundary between gating the enrollment
// commit and publishing it is now persisted as `verified` (formerly
// `promoted`). An old `promoted` journal is covered separately below.
#[test]
fn persisted_phase_boundary_after_verified_resumes_without_duplicate_publication() {
    resume_after_persisted_phase_without_duplicate_publication("verified");
}

#[test]
fn persisted_phase_boundary_after_published_resumes_without_duplicate_publication() {
    resume_after_persisted_phase_without_duplicate_publication("published");
}

fn resume_after_persisted_phase_without_duplicate_publication(phase: &str) {
    let fixture = fixture();
    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap();
    let interrupted = run_with_env(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest],
        Some(("AETHYME_TEST_ENROLLMENT_STOP_AFTER_PHASE", phase)),
    );
    assert!(!interrupted.status.success(), "phase {phase}");
    assert!(
        String::from_utf8_lossy(&interrupted.stderr).contains("test interruption"),
        "phase {phase}: {}",
        String::from_utf8_lossy(&interrupted.stderr)
    );

    let resumed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(
        resumed.status.success(),
        "phase {phase}: {}",
        failure_context(&fixture.clone, &resumed)
    );
    let report: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(report["completed"], true, "phase {phase}");
    assert_eq!(
        report["publication_sha"], report["verified_remote_sha"],
        "phase {phase}"
    );
}

fn integration_branch(repo: &Path) -> String {
    git(repo, &["for-each-ref", "refs/heads/aethyme/integration"])
}

#[test]
fn first_enrollment_publishes_without_creating_the_integration_branch() {
    let fixture = fixture();
    assert!(integration_branch(&fixture.clone).is_empty());
    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap();

    let executed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(
        executed.status.success(),
        "{}",
        failure_context(&fixture.clone, &executed)
    );
    let report: serde_json::Value = serde_json::from_slice(&executed.stdout).unwrap();
    assert_eq!(report["completed"], true);
    // The enrollment commit itself is what reaches the remote.
    assert_eq!(report["publication_sha"], report["enrollment_commit"]);
    assert_eq!(report["verified_remote_sha"], report["enrollment_commit"]);
    let remote_main = git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"]);
    assert!(remote_main.starts_with(report["enrollment_commit"].as_str().unwrap()));
    assert!(
        integration_branch(&fixture.clone).is_empty(),
        "enrollment must neither create nor move the integration branch"
    );
}

/// An older binary interrupted after its `promoted` phase left a journal
/// naming a promotion SHA and a queue entry. Resuming must not trust either:
/// here both are unusable, so the commit is verified again and the enrollment
/// commit, not the recorded SHA, is published exactly once.
#[test]
fn old_promoted_phase_journal_reverifies_and_publishes_the_enrollment_commit() {
    let fixture = fixture();
    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap();
    let interrupted = run_with_env(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest],
        Some(("AETHYME_TEST_ENROLLMENT_STOP_AFTER_PHASE", "verified")),
    );
    assert!(!interrupted.status.success());
    let journal_path = fixture
        .clone
        .join(".git/aethyme-broker/enrollment-publication.json");
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
    let enrollment_commit = journal["enrollment_commit"].as_str().unwrap().to_string();
    let remote_before = git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"]);
    assert!(!remote_before.starts_with(&enrollment_commit));
    journal["phase"] = "promoted".into();
    journal["queue_entry_id"] = 999_999.into();
    journal["publication_sha"] = "f".repeat(40).into();
    std::fs::write(&journal_path, serde_json::to_vec_pretty(&journal).unwrap()).unwrap();

    let resumed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(
        resumed.status.success(),
        "{}",
        failure_context(&fixture.clone, &resumed)
    );
    let report: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(report["completed"], true);
    assert_eq!(report["publication_sha"], enrollment_commit.as_str());
    assert_eq!(report["verified_remote_sha"], enrollment_commit.as_str());
    assert_ne!(report["queue_entry_id"], 999_999);
    let remote_after = git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"]);
    assert!(remote_after.starts_with(&enrollment_commit));
    assert!(integration_branch(&fixture.clone).is_empty());

    // Rerunning a completed enrollment reports it again without publishing.
    let repeated = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", digest, "--json"],
    );
    assert!(repeated.status.success());
    let repeated: serde_json::Value = serde_json::from_slice(&repeated.stdout).unwrap();
    assert_eq!(repeated["publication_sha"], enrollment_commit.as_str());
}

/// Interrupt a confirmed enrollment after `phase`, rewrite its journal with
/// `edit` as an older binary would have left it, and resume it.
fn resume_rewritten_journal(
    stop_after: &str,
    edit: impl FnOnce(&Fixture, &mut serde_json::Value),
) -> (Fixture, serde_json::Value, String) {
    let fixture = fixture();
    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap().to_string();
    let interrupted = run_with_env(
        &fixture.clone,
        &["deploy", "execute", "--confirm", &digest],
        Some(("AETHYME_TEST_ENROLLMENT_STOP_AFTER_PHASE", stop_after)),
    );
    assert!(!interrupted.status.success());
    let journal_path = fixture
        .clone
        .join(".git/aethyme-broker/enrollment-publication.json");
    let mut journal: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal_path).unwrap()).unwrap();
    edit(&fixture, &mut journal);
    std::fs::write(&journal_path, serde_json::to_vec_pretty(&journal).unwrap()).unwrap();
    let resumed = run(
        &fixture.clone,
        &["deploy", "execute", "--confirm", &digest, "--json"],
    );
    assert!(
        resumed.status.success(),
        "{}",
        failure_context(&fixture.clone, &resumed)
    );
    let report: serde_json::Value = serde_json::from_slice(&resumed.stdout).unwrap();
    assert_eq!(report["completed"], true);
    let remote = git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"]);
    (fixture, report, remote)
}

#[test]
fn old_promoted_phase_journal_with_a_vouching_entry_publishes_the_enrollment_commit() {
    let (fixture, report, remote) = resume_rewritten_journal("verified", |_, journal| {
        journal["phase"] = "promoted".into();
    });
    assert_eq!(report["publication_sha"], report["enrollment_commit"]);
    assert!(remote.starts_with(report["enrollment_commit"].as_str().unwrap()));
    assert!(integration_branch(&fixture.clone).is_empty());
}

#[test]
fn old_base_prepared_phase_journal_continues_without_integration() {
    let (fixture, report, remote) =
        resume_rewritten_journal("remote_materialized", |_, journal| {
            journal["phase"] = "base_prepared".into();
        });
    assert_eq!(report["publication_sha"], report["enrollment_commit"]);
    assert!(remote.starts_with(report["enrollment_commit"].as_str().unwrap()));
    assert!(integration_branch(&fixture.clone).is_empty());
}

/// An older binary pushed its merge promotion of the enrollment commit and
/// crashed before recording it. The remote then names that promotion, which
/// is the reviewed base plus exactly the verified tree, so the resume accepts
/// it instead of refusing forever, and pushes nothing.
#[test]
fn old_promoted_journal_whose_promotion_reached_the_remote_completes() {
    let mut promotion = String::new();
    let (_fixture, report, remote) = resume_rewritten_journal("verified", |fixture, journal| {
        let commit = journal["enrollment_commit"].as_str().unwrap().to_string();
        let base = journal["remote_base"]["exact_sha"]
            .as_str()
            .unwrap()
            .to_string();
        let tree = git(
            &fixture.clone,
            &["rev-parse", &format!("{commit}^{{tree}}")],
        );
        promotion = git(
            &fixture.clone,
            &[
                "commit-tree",
                &tree,
                "-p",
                &base,
                "-p",
                &commit,
                "-m",
                "promote enrollment",
            ],
        );
        git(
            &fixture.clone,
            &[
                "push",
                "-q",
                "--no-verify",
                "origin",
                &format!("{promotion}:refs/heads/main"),
            ],
        );
        journal["phase"] = "promoted".into();
        journal["publication_sha"] = promotion.clone().into();
    });
    assert_eq!(report["publication_sha"], promotion.as_str());
    assert_eq!(report["verified_remote_sha"], promotion.as_str());
    assert!(remote.starts_with(&promotion));
}

/// Run a command that must refuse, and return what it printed on stderr.
fn refusal(repo: &Path, args: &[&str]) -> String {
    let output = run(repo, args);
    assert!(
        !output.status.success(),
        "{args:?} succeeded: {}",
        String::from_utf8_lossy(&output.stdout)
    );
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn malformed_enrollment_invocations_are_refused_without_writing() {
    let fixture = fixture();
    let zeros = "0".repeat(64);
    let cases: [(&[&str], &str); 5] = [
        (
            &["deploy", "plan", "--nope"],
            "unknown first-enrollment option --nope",
        ),
        (
            &["deploy", "plan", "--confirm", "abc"],
            "deploy plan does not accept --confirm",
        ),
        (
            &["deploy", "execute", "--diff", "--confirm", "abc"],
            "--diff is available only for deploy plan",
        ),
        (
            &["deploy", "execute"],
            "deploy execute requires --confirm <plan-sha256>",
        ),
        (
            &["deploy", "execute", "--confirm", "abc"],
            "requires the full 64-character plan digest",
        ),
    ];
    for (args, message) in cases {
        let error = refusal(&fixture.clone, args);
        assert!(error.contains(message), "{args:?}: {error}");
    }
    let error = refusal(&fixture.clone, &["deploy", "execute", "--confirm", &zeros]);
    assert!(error.contains("changed after review"), "{error}");
    assert!(
        git(
            &fixture.clone,
            &["for-each-ref", "refs/heads/aethyme/preservation"]
        )
        .is_empty()
    );
    assert!(!fixture.clone.join(".aethyme").exists());
}

#[test]
fn the_text_plan_and_execution_report_what_will_be_and_was_published() {
    let fixture = fixture();
    std::fs::write(fixture.clone.join("local.txt"), "unpushed\n").unwrap();
    git(&fixture.clone, &["add", "local.txt"]);
    git(&fixture.clone, &["commit", "-qm", "unpushed"]);

    let text = run(&fixture.clone, &["deploy", "plan"]);
    assert!(text.status.success());
    let text = String::from_utf8_lossy(&text.stdout);
    for line in [
        "First enrollment: refs/heads/main @ ",
        "Plan digest: ",
        "Planned paths: ",
        "Local default: 1 ahead, 0 behind upstream",
        "Hook manager: Absent",
        "Warning: local default has 1 unpushed commit(s)",
        "Safe: true",
        "Next: ",
    ] {
        assert!(text.contains(line), "missing {line}: {text}");
    }
    let diff = run(&fixture.clone, &["deploy", "plan", "--diff"]);
    assert!(diff.status.success());
    assert!(String::from_utf8_lossy(&diff.stdout).contains("AGENTS.md"));

    let planned = plan(&fixture.clone);
    let digest = planned["plan_digest"].as_str().unwrap();
    let executed = run(&fixture.clone, &["deploy", "execute", "--confirm", digest]);
    assert!(
        executed.status.success(),
        "{}",
        failure_context(&fixture.clone, &executed)
    );
    let text = String::from_utf8_lossy(&executed.stdout);
    let remote_main = git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"]);
    let published = remote_main.split_whitespace().next().unwrap();
    for line in [
        format!("First enrollment published: {published}"),
        "Queue entry: ".into(),
        "Session: ".into(),
        "Local main synchronized: false".into(),
        "Preservation evidence:".into(),
        "  refs/heads/aethyme/preservation/enrollment/".into(),
        "Journal: ".into(),
    ] {
        assert!(text.contains(&line), "missing {line}: {text}");
    }

    let error = refusal(
        &fixture.clone,
        &["deploy", "execute", "--confirm", &"0".repeat(64)],
    );
    assert!(error.contains("is already in progress"), "{error}");
    assert!(error.contains(digest), "{error}");

    // The published default branch is enrolled, so it cannot be again.
    let replanned = plan(&fixture.clone);
    assert_eq!(replanned["safe"], false, "{replanned:#}");
    let blockers = replanned["blockers"].to_string();
    assert!(blockers.contains("is already enrolled"), "{blockers}");

    let journal = fixture
        .clone
        .join(".git/aethyme-broker/enrollment-publication.json");
    let mut recorded: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&journal).unwrap()).unwrap();
    recorded["schema_version"] = 99.into();
    std::fs::write(&journal, serde_json::to_vec(&recorded).unwrap()).unwrap();
    let error = refusal(&fixture.clone, &["deploy", "execute", "--confirm", digest]);
    assert!(
        error.contains("unsupported enrollment journal schema 99"),
        "{error}"
    );
}

#[test]
fn a_blocked_plan_cannot_be_confirmed() {
    let fixture = fixture();
    git(&fixture.clone, &["config", "core.hooksPath", ".husky"]);
    let blocked = plan(&fixture.clone);
    let digest = blocked["plan_digest"].as_str().unwrap();
    let error = refusal(&fixture.clone, &["deploy", "execute", "--confirm", digest]);
    assert!(error.contains("first enrollment is blocked:"), "{error}");
    let text = run(&fixture.clone, &["deploy", "plan"]);
    let text = String::from_utf8_lossy(&text.stdout);
    assert!(text.contains("Hook manager: Foreign"), "{text}");
    assert!(text.contains("Blocked: "), "{text}");
    assert!(text.contains("Safe: false"), "{text}");
    assert!(
        git(
            &fixture.clone,
            &["for-each-ref", "refs/heads/aethyme/preservation"]
        )
        .is_empty()
    );
}

#[test]
fn a_preservation_ref_that_names_other_work_and_a_live_session_block_the_plan() {
    let fixture = fixture();
    let base = git(&fixture.clone, &["rev-parse", "HEAD"]);
    let other = git(
        &fixture.clone,
        &[
            "commit-tree",
            &format!("{base}^{{tree}}"),
            "-p",
            &base,
            "-m",
            "other work",
        ],
    );
    let preserved = format!(
        "refs/heads/aethyme/preservation/enrollment/{}/local-default",
        &base[..12]
    );
    git(&fixture.clone, &["update-ref", &preserved, &other]);
    let sibling = fixture._root.path().join("sibling");
    git(
        &fixture.clone,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "sibling",
            sibling.to_str().unwrap(),
        ],
    );
    let session = aethyme_broker::Broker::open(&fixture.clone)
        .unwrap()
        .adopt(&sibling, Some("still working"))
        .unwrap();

    let blocked = plan(&fixture.clone);
    assert_eq!(blocked["safe"], false);
    let blockers = blocked["blockers"].to_string();
    assert!(
        blockers.contains(&format!(
            "live broker sessions must finish before shared enrollment: {}",
            session.id
        )),
        "{blockers}"
    );
    assert!(
        blockers.contains("already names different work"),
        "{blockers}"
    );
    assert_eq!(git(&fixture.clone, &["rev-parse", &preserved]), other);
}

#[cfg(unix)]
#[test]
fn a_second_execution_is_refused_while_one_holds_the_repository_lock() {
    let fixture = fixture();
    let directory = fixture.clone.join(".git/aethyme-broker");
    std::fs::create_dir_all(&directory).unwrap();
    let lock = std::fs::File::create(directory.join("enrollment-publication.lock")).unwrap();
    lock.lock().unwrap();
    let error = refusal(
        &fixture.clone,
        &["deploy", "execute", "--confirm", &"0".repeat(64)],
    );
    assert!(error.contains("holds the repository lock"), "{error}");
    lock.unlock().unwrap();
}

/// A confirmed enrollment stopped right after one phase was recorded.
struct Stopped {
    fixture: Fixture,
    digest: String,
}

impl Stopped {
    fn after(phase: &str) -> Self {
        Self::prepared(phase, |_| {})
    }

    fn prepared(phase: &str, prepare: impl FnOnce(&Fixture)) -> Self {
        let fixture = fixture();
        prepare(&fixture);
        let digest = plan(&fixture.clone)["plan_digest"]
            .as_str()
            .unwrap()
            .to_string();
        let interrupted = run_with_env(
            &fixture.clone,
            &["deploy", "execute", "--confirm", &digest],
            Some(("AETHYME_TEST_ENROLLMENT_STOP_AFTER_PHASE", phase)),
        );
        assert!(
            String::from_utf8_lossy(&interrupted.stderr).contains("test interruption"),
            "{}",
            failure_context(&fixture.clone, &interrupted)
        );
        Self { fixture, digest }
    }

    fn journal_path(&self) -> PathBuf {
        self.fixture
            .clone
            .join(".git/aethyme-broker/enrollment-publication.json")
    }

    fn journal(&self) -> serde_json::Value {
        serde_json::from_slice(&std::fs::read(self.journal_path()).unwrap()).unwrap()
    }

    fn rewrite(&self, edit: impl FnOnce(&mut serde_json::Value)) {
        let mut journal = self.journal();
        edit(&mut journal);
        std::fs::write(
            self.journal_path(),
            serde_json::to_vec_pretty(&journal).unwrap(),
        )
        .unwrap();
    }

    fn worktree(&self, key: &str) -> PathBuf {
        let id = self.journal()[key].as_i64().unwrap();
        // The store alone: opening a broker would read this host's state.
        let store = aethyme_broker::BrokerStore::open_in_repo(&self.fixture.clone).unwrap();
        PathBuf::from(store.session(id).unwrap().worktree_path)
    }

    fn resume_refused(&self) -> String {
        refusal(
            &self.fixture.clone,
            &["deploy", "execute", "--confirm", &self.digest],
        )
    }

    fn resume(&self) -> serde_json::Value {
        let output = run(
            &self.fixture.clone,
            &["deploy", "execute", "--confirm", &self.digest, "--json"],
        );
        assert!(
            output.status.success(),
            "{}",
            failure_context(&self.fixture.clone, &output)
        );
        serde_json::from_slice(&output.stdout).unwrap()
    }

    fn remote_main(&self) -> String {
        remote_main(&self.fixture)
    }
}

fn remote_main(fixture: &Fixture) -> String {
    git(&fixture.seed, &["ls-remote", "origin", "refs/heads/main"])
}

#[test]
fn a_remote_that_moved_between_phases_is_never_pushed_over() {
    let stopped = Stopped::after("preserved");
    let seed = &stopped.fixture.seed;
    std::fs::write(seed.join("moved.txt"), "moved\n").unwrap();
    git(seed, &["add", "moved.txt"]);
    git(seed, &["commit", "-qm", "move remote"]);
    git(seed, &["push", "-q", "origin", "main"]);
    let moved = stopped.remote_main();

    let error = stopped.resume_refused();
    assert!(
        error.contains("upstream moved after enrollment review"),
        "{error}"
    );
    assert_eq!(stopped.remote_main(), moved);
    assert_eq!(stopped.journal()["phase"], "preserved");
}

#[test]
fn an_unfetchable_base_or_unfinishable_bootstrap_session_stops_and_resumes() {
    let stopped = Stopped::after("runtime_prepared");
    let repo = stopped.fixture.clone.clone();
    let before = stopped.remote_main();
    // The session an interrupted run had already started and recorded.
    let started = run(
        &repo,
        &[
            "broker",
            "start",
            "--task",
            "bootstrap",
            "--short-name",
            "bootstrap",
        ],
    );
    assert!(
        started.status.success(),
        "{}",
        failure_context(&repo, &started)
    );
    let session = aethyme_broker::BrokerStore::open_in_repo(&repo)
        .unwrap()
        .live_sessions()
        .unwrap()[0]
        .id;
    stopped.rewrite(|journal| journal["bootstrap_session_id"] = session.into());
    git(&repo, &["update-ref", "-d", "refs/remotes/origin/main"]);
    let lock = repo.join(".git/refs/remotes/origin/main.lock");
    std::fs::create_dir_all(lock.parent().unwrap()).unwrap();
    std::fs::write(&lock, "").unwrap();

    let error = stopped.resume_refused();
    assert!(error.contains("enrollment fetch operation"), "{error}");
    std::fs::remove_file(&lock).unwrap();

    // Uncommitted work in the recovered session keeps it open.
    let stray = stopped.worktree("bootstrap_session_id").join("stray.txt");
    std::fs::write(&stray, "keep me\n").unwrap();
    let error = stopped.resume_refused();
    assert!(error.contains("could not finish cleanly"), "{error}");
    assert_eq!(std::fs::read_to_string(&stray).unwrap(), "keep me\n");
    assert_eq!(stopped.remote_main(), before);

    std::fs::remove_file(&stray).unwrap();
    assert_eq!(stopped.resume()["completed"], true);
}

#[test]
fn a_journal_naming_an_unknown_bootstrap_session_starts_nothing() {
    let stopped = Stopped::after("runtime_prepared");
    stopped.rewrite(|journal| journal["bootstrap_session_id"] = 999_999.into());
    let error = stopped.resume_refused();
    assert!(
        error.contains("recover bootstrap session 999999"),
        "{error}"
    );
}

#[test]
fn outputs_that_differ_from_the_review_are_not_applied() {
    let stopped = Stopped::after("session_created");
    stopped.rewrite(|journal| {
        journal["generated_changes"][0]["after_sha256"] = "0".repeat(64).into();
    });
    let error = stopped.resume_refused();
    assert!(error.contains("differs from the reviewed plan"), "{error}");
    let worktree = stopped.worktree("enrollment_session_id");
    assert_eq!(git(&worktree, &["status", "--porcelain"]), "");
    assert_eq!(stopped.journal()["phase"], "session_created");
}

#[test]
fn files_changed_under_a_stopped_enrollment_are_neither_overwritten_nor_published() {
    let stopped = Stopped::after("outputs_applied");
    let before = stopped.remote_main();
    let worktree = stopped.worktree("enrollment_session_id");
    let stray = worktree.join("stray.txt");
    std::fs::write(&stray, "unreviewed\n").unwrap();
    let error = stopped.resume_refused();
    assert!(
        error.contains("unreviewed dirty paths: stray.txt"),
        "{error}"
    );
    std::fs::remove_file(&stray).unwrap();

    let agents = worktree.join("AGENTS.md");
    let reviewed = std::fs::read(&agents).unwrap();
    std::fs::write(&agents, "hand edited\n").unwrap();
    stopped.rewrite(|journal| journal["phase"] = "session_created".into());
    let error = stopped.resume_refused();
    assert!(error.contains("blocked"), "{error}");
    assert_eq!(std::fs::read_to_string(&agents).unwrap(), "hand edited\n");
    assert_eq!(stopped.remote_main(), before);

    std::fs::write(&agents, reviewed).unwrap();
    assert_eq!(stopped.resume()["completed"], true);
}

#[test]
fn outputs_that_vanished_before_the_commit_publish_nothing() {
    let stopped = Stopped::after("session_created");
    let before = stopped.remote_main();
    stopped.rewrite(|journal| journal["phase"] = "outputs_applied".into());
    let error = stopped.resume_refused();
    assert!(error.contains("disappeared before commit"), "{error}");
    assert_eq!(stopped.remote_main(), before);
}

#[test]
fn a_commit_made_just_before_a_crash_is_reused_and_published_once() {
    let stopped = Stopped::after("committed");
    let commit = stopped.journal()["enrollment_commit"].clone();
    stopped.rewrite(|journal| {
        journal["phase"] = "outputs_applied".into();
        journal["enrollment_commit"] = serde_json::Value::Null;
    });
    let report = stopped.resume();
    assert_eq!(report["enrollment_commit"], commit);
    assert_eq!(report["verified_remote_sha"], commit);
}

#[test]
fn a_verified_journal_without_its_queue_entry_is_verified_again() {
    let stopped = Stopped::after("verified");
    stopped.rewrite(|journal| {
        journal["queue_entry_id"] = serde_json::Value::Null;
        journal["publication_sha"] = serde_json::Value::Null;
    });
    let report = stopped.resume();
    assert_eq!(report["publication_sha"], report["enrollment_commit"]);
    assert!(report["queue_entry_id"].as_i64().is_some());
}

#[cfg(unix)]
#[test]
fn a_rejected_push_is_reported_and_succeeds_once_the_remote_accepts() {
    use std::os::unix::fs::PermissionsExt;

    let stopped = Stopped::after("verified");
    let before = stopped.remote_main();
    let hook = stopped
        .fixture
        ._root
        .path()
        .join("remote.git/hooks/pre-receive");
    std::fs::create_dir_all(hook.parent().unwrap()).unwrap();
    std::fs::write(&hook, "#!/bin/sh\nexit 1\n").unwrap();
    std::fs::set_permissions(&hook, std::fs::Permissions::from_mode(0o755)).unwrap();

    let error = stopped.resume_refused();
    assert!(error.contains("publish reviewed enrollment"), "{error}");
    assert!(error.contains(&stopped.digest), "{error}");
    assert_eq!(stopped.remote_main(), before);
    assert_eq!(stopped.journal()["phase"], "verified");

    std::fs::remove_file(&hook).unwrap();
    let report = stopped.resume();
    let commit = report["enrollment_commit"].as_str().unwrap();
    assert!(stopped.remote_main().starts_with(commit));
}

#[test]
fn a_published_enrollment_whose_session_cannot_finish_says_so() {
    let stopped = Stopped::after("published");
    let stray = stopped.worktree("enrollment_session_id").join("stray.txt");
    std::fs::write(&stray, "keep me\n").unwrap();
    let error = stopped.resume_refused();
    assert!(
        error.contains("enrollment is published, but session"),
        "{error}"
    );
    assert_eq!(std::fs::read_to_string(&stray).unwrap(), "keep me\n");
    assert_eq!(stopped.journal()["phase"], "published");

    std::fs::remove_file(&stray).unwrap();
    assert_eq!(stopped.resume()["completed"], true);
}

#[test]
fn a_missing_remote_head_pointer_is_restored_before_the_session_is_cut() {
    let stopped = Stopped::prepared("session_created", |fixture| {
        git(
            &fixture.clone,
            &["remote", "set-head", "origin", "--delete"],
        );
    });
    assert_eq!(
        git(
            &stopped.fixture.clone,
            &["symbolic-ref", "refs/remotes/origin/HEAD"]
        ),
        "refs/remotes/origin/main"
    );
    assert_eq!(stopped.resume()["completed"], true);
}

/// `origin/HEAD` naming another branch would gate a tree that is not the one
/// being published.
#[test]
fn a_remote_head_pointing_at_unreviewed_work_publishes_nothing() {
    let fixture = fixture();
    let repo = fixture.clone.clone();
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["checkout", "-qb", "other"]);
    std::fs::write(repo.join("unreviewed.txt"), "not reviewed\n").unwrap();
    git(&repo, &["add", "unreviewed.txt"]);
    git(&repo, &["commit", "-qm", "unreviewed"]);
    let other = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["checkout", "-q", "main"]);
    git(&repo, &["branch", "-qD", "other"]);
    git(&repo, &["update-ref", "refs/remotes/origin/other", &other]);
    git(
        &repo,
        &[
            "symbolic-ref",
            "refs/remotes/origin/HEAD",
            "refs/remotes/origin/other",
        ],
    );
    let before = remote_main(&fixture);
    assert!(before.starts_with(&base));

    let digest = plan(&repo)["plan_digest"].as_str().unwrap().to_string();
    refusal(&repo, &["deploy", "execute", "--confirm", &digest]);
    assert_eq!(remote_main(&fixture), before);
}

#[test]
fn a_base_that_now_conflicts_with_the_commit_publishes_nothing() {
    let stopped = Stopped::after("committed");
    let repo = stopped.fixture.clone.clone();
    let before = stopped.remote_main();
    let base = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["checkout", "-qb", "conflict"]);
    std::fs::write(repo.join("AGENTS.md"), "a different policy\n").unwrap();
    git(&repo, &["add", "-f", "AGENTS.md"]);
    git(
        &repo,
        &["commit", "-qm", "conflicting policy", "--no-verify"],
    );
    let conflicting = git(&repo, &["rev-parse", "HEAD"]);
    git(&repo, &["checkout", "-qf", "main"]);
    assert_eq!(git(&repo, &["rev-parse", "HEAD"]), base);
    git(
        &repo,
        &["update-ref", "refs/remotes/origin/main", &conflicting],
    );

    let error = stopped.resume_refused();
    assert!(
        error.contains("reviewed enrollment conflicted on AGENTS.md"),
        "{error}"
    );
    assert_eq!(stopped.remote_main(), before);
    assert_eq!(stopped.journal()["phase"], "committed");
}

/// The journal and the lock are what make a resume safe, so neither is ever
/// guessed at.
#[test]
fn an_unusable_lock_or_journal_stops_before_any_write() {
    use std::os::unix::fs::PermissionsExt;

    let fixture = fixture();
    let digest = plan(&fixture.clone)["plan_digest"]
        .as_str()
        .unwrap()
        .to_string();
    let execute = ["deploy", "execute", "--confirm", digest.as_str()];
    let state = fixture.clone.join(".git/aethyme-broker");

    std::fs::write(&state, "not a directory\n").unwrap();
    let error = refusal(&fixture.clone, &execute);
    assert!(
        error.contains("create enrollment runtime directory"),
        "{error}"
    );
    std::fs::remove_file(&state).unwrap();

    std::fs::create_dir_all(&state).unwrap();
    std::fs::create_dir(state.join("enrollment-publication.lock")).unwrap();
    let error = refusal(&fixture.clone, &execute);
    assert!(error.contains("open enrollment lock"), "{error}");
    std::fs::remove_dir(state.join("enrollment-publication.lock")).unwrap();

    std::fs::write(state.join("enrollment-publication.lock"), "").unwrap();
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o555)).unwrap();
    let error = refusal(&fixture.clone, &execute);
    std::fs::set_permissions(&state, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(
        error.contains("create enrollment journal replacement"),
        "{error}"
    );

    std::fs::write(state.join("enrollment-publication.json"), "not json\n").unwrap();
    let error = refusal(&fixture.clone, &execute);
    assert!(error.contains("parse enrollment journal"), "{error}");
    assert!(
        git(
            &fixture.clone,
            &["for-each-ref", "refs/heads/aethyme/preservation"]
        )
        .is_empty()
    );
}

/// The repository's own gates, already at the current schema, are kept by the
/// enrollment. A commit made around the commit hook is still gated before it
/// is published.
#[test]
fn a_commit_that_fails_its_gate_is_never_published() {
    let stopped = Stopped::prepared("outputs_applied", |fixture| {
        let gate = "schema = 1\n\n[[gate]]\nname = \"refuses\"\ncommand = \"false\"\n";
        std::fs::create_dir_all(fixture.seed.join(".aethyme")).unwrap();
        std::fs::write(fixture.seed.join(".aethyme/gates.toml"), gate).unwrap();
        git(&fixture.seed, &["add", ".aethyme/gates.toml"]);
        git(&fixture.seed, &["commit", "-qm", "a gate that refuses"]);
        git(&fixture.seed, &["push", "-q", "origin", "main"]);
        git(&fixture.clone, &["pull", "-q", "origin", "main"]);
    });
    let before = stopped.remote_main();
    let error = stopped.resume_refused();
    assert!(error.contains("managed pre-commit lane"), "{error}");

    let worktree = stopped.worktree("enrollment_session_id");
    for path in stopped.journal()["planned_paths"].as_array().unwrap() {
        git(
            &worktree,
            &["add", "-f", "-A", "--", path.as_str().unwrap()],
        );
    }
    git(
        &worktree,
        &["commit", "-qm", "around the hook", "--no-verify"],
    );

    let error = stopped.resume_refused();
    assert!(
        error.contains("publication requires a verified entry"),
        "{error}"
    );
    assert_eq!(stopped.remote_main(), before);
    assert_eq!(stopped.journal()["phase"], "committed");
}
