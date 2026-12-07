use std::path::Path;
use std::process::Command;
use std::time::{Duration, Instant};

use aethyme_broker::{
    Broker, BrokerOpError, CoordinatedCommand, GitRepo, NewCoordinatedOperation, OperationEffect,
    OperationIdentityProvenance, OperationProvider, OperationReconciliationState, OperationStatus,
    QueueWait,
};

mod common;

fn git(cwd: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn git_output(cwd: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(cwd)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn init_repo(root: &Path) {
    git(root, &["init", "-q", "-b", "main"]);
    std::fs::write(root.join("tracked.txt"), "base\n").unwrap();
    git(root, &["add", "tracked.txt"]);
    git(root, &["commit", "-qm", "init"]);
}

fn add_worktree(root: &Path, name: &str) -> std::path::PathBuf {
    let worktree = root.join(".aethyme/worktrees").join(name);
    std::fs::create_dir_all(worktree.parent().unwrap()).unwrap();
    git(
        root,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            &format!("agent/{name}"),
            worktree.to_str().unwrap(),
            "main",
        ],
    );
    worktree
}

fn request(session_id: i64, args: &[&str]) -> CoordinatedCommand {
    CoordinatedCommand {
        session_id,
        provider: OperationProvider::Git,
        repository: None,
        resolved_target: None,
        scope: None,
        declared_effect: None,
        destructive_confirmed: false,
        cross_session: None,
        ref_write_acknowledged: false,
        authorization_reason: Some("test workflow".into()),
        args: args.iter().map(|arg| (*arg).into()).collect(),
    }
}

struct PushFixture {
    remote: std::path::PathBuf,
    worktree: std::path::PathBuf,
    broker: Broker,
    session_id: i64,
}

fn push_fixture(root: &Path, name: &str) -> PushFixture {
    let repo = root.join("repo");
    let remote = root.join("remote.git");
    std::fs::create_dir(&repo).unwrap();
    init_repo(&repo);
    git(root, &["init", "--bare", "-q", remote.to_str().unwrap()]);
    git(
        &repo,
        &["remote", "add", "origin", remote.to_str().unwrap()],
    );
    git(&repo, &["push", "-q", "origin", "main"]);
    let worktree = add_worktree(&repo, name);
    let mut broker = common::open_fixture_broker(&repo, root)
        .unwrap()
        .into_broker();
    let session_id = broker.adopt(&worktree, None).unwrap().id;
    PushFixture {
        remote,
        worktree,
        broker,
        session_id,
    }
}

fn commit_push_fixture(fixture: &PushFixture, contents: &str) -> String {
    std::fs::write(fixture.worktree.join("tracked.txt"), contents).unwrap();
    git(&fixture.worktree, &["add", "tracked.txt"]);
    git(&fixture.worktree, &["commit", "-qm", contents.trim()]);
    git_output(&fixture.worktree, &["rev-parse", "HEAD"])
}

fn exact_push_request(session_id: i64, worktree: &Path, refspecs: &[&str]) -> CoordinatedCommand {
    let mut args = vec!["push", "origin"];
    args.extend(refspecs);
    let mut command = request(session_id, &args);
    command.resolved_target = Some(
        GitRepo::discover(worktree)
            .unwrap()
            .resolve_remote_target("origin", None)
            .unwrap(),
    );
    command
}

#[cfg(unix)]
fn shell_path(path: &Path) -> String {
    format!("'{}'", path.to_str().unwrap().replace('\'', "'\\''"))
}

#[cfg(unix)]
fn shell_fixture_tempdir() -> tempfile::TempDir {
    tempfile::Builder::new()
        .prefix("broker operations ' shell paths ")
        .tempdir()
        .unwrap()
}

#[cfg(unix)]
fn write_executable(path: &Path, contents: &str) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::write(path, contents).unwrap();
    let mut permissions = std::fs::metadata(path).unwrap().permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(path, permissions).unwrap();
}

#[cfg(unix)]
fn install_pre_push_hook(repo: &Path, contents: &str) {
    let hooks = repo.join(".aethyme/test-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hooks = hooks.canonicalize().unwrap();
    let output = Command::new("git")
        .args(["config", "--local", "core.hooksPath"])
        .arg(&hooks)
        .current_dir(repo)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git config core.hooksPath: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    write_executable(&hooks.join("pre-push"), contents);
}

fn github_request(session_id: i64, repository: &str, args: &[&str]) -> CoordinatedCommand {
    CoordinatedCommand {
        session_id,
        provider: OperationProvider::Github,
        repository: Some(repository.into()),
        resolved_target: None,
        scope: Some("github:test".into()),
        declared_effect: Some(OperationEffect::Read),
        destructive_confirmed: false,
        cross_session: None,
        ref_write_acknowledged: false,
        authorization_reason: None,
        args: args.iter().map(|arg| (*arg).into()).collect(),
    }
}

#[test]
fn successful_operation_is_durably_journaled_with_events() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "journal");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let report = broker
        .run_coordinated_operation(request(session.id, &["branch", "coordinated"]))
        .unwrap();
    assert!(report.ok());
    assert_eq!(report.operation.effect, OperationEffect::Write);
    assert_eq!(report.operation.status, OperationStatus::Succeeded);
    let provenance = report
        .operation
        .agent_provenance
        .as_ref()
        .expect("new operation rows retain caller/holder provenance");
    assert_eq!(provenance["schema_version"], 1);
    assert!(provenance.get("caller").is_some());
    assert!(provenance.get("caller_process_chain").is_some());
    assert!(provenance.get("holder").is_some());
    assert!(provenance.get("holder_binding_event_id").is_some());
    assert_eq!(
        provenance["session_agent_identity"],
        serde_json::Value::Null
    );
    assert!(serde_json::to_value(&report.operation).unwrap()["agent_provenance"].is_object());
    assert_eq!(
        report.operation.authorization_reason.as_deref(),
        Some("test workflow")
    );
    assert!(report.operation.command_json.contains("coordinated"));
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    let timing = &details["coordination_timing"];
    assert_eq!(timing["schema_version"], 1);
    assert!(
        timing["lock_key"]
            .as_str()
            .is_some_and(|key| !key.is_empty())
    );
    assert!(timing["lock_acquired_at"].as_i64().is_some());
    assert!(timing["lock_released_at"].as_i64().is_some());
    assert!(
        timing["lock_hold_ms"]
            .as_i64()
            .is_some_and(|value| value >= 0)
    );
    let liveness = &details["operation_liveness"];
    assert_eq!(liveness["schema_version"], 1);
    assert_eq!(liveness["phase"], "executing coordinated operation");
    assert!(liveness["heartbeat_at"].as_i64().is_some());
    assert!(liveness["progress_at"].as_i64().is_some());

    let events = broker.store().events_after(0, i64::MAX).unwrap();
    let kinds: Vec<&str> = events.iter().map(|event| event.kind.as_str()).collect();
    assert!(kinds.contains(&"operation.prepared"));
    assert!(kinds.contains(&"operation.running"));
    assert!(kinds.contains(&"operation.succeeded"));

    let stats = broker.coordinated_operation_stats(None, 50).unwrap();
    assert_eq!(stats.measured_operations, 1);
    assert_eq!(stats.by_kind[0].kind, "git.branch");
}

#[test]
fn closed_and_missing_sessions_cannot_authorize_coordinated_operations() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let low_level_worktree = add_worktree(tmp.path(), "low-level-closed");
    let finished_worktree = add_worktree(tmp.path(), "finished");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let low_level = broker.adopt(&low_level_worktree, None).unwrap();
    let finished = broker.adopt(&finished_worktree, None).unwrap();

    broker.close(low_level.id).unwrap();
    broker.finish(finished.id).unwrap();

    for session_id in [low_level.id, finished.id] {
        let read = broker
            .run_coordinated_operation(github_request(session_id, "owner/repo", &["issue", "list"]))
            .unwrap_err();
        assert!(read.to_string().contains("is closed"));
        assert!(read.to_string().contains("aethyme broker start"));

        let write = broker
            .run_coordinated_operation(request(session_id, &["branch", "after-close"]))
            .unwrap_err();
        assert!(write.to_string().contains("is closed"));
    }

    let missing = broker
        .run_coordinated_operation(request(i64::MAX, &["branch", "missing-session"]))
        .unwrap_err();
    assert!(matches!(
        missing,
        BrokerOpError::Store(aethyme_broker::BrokerError::SessionNotFound(_))
    ));
    assert!(broker.store().coordinated_operations().unwrap().is_empty());
}

#[test]
fn destructive_and_ambiguous_operations_fail_closed() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "closed");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let destructive = broker
        .run_coordinated_operation(request(session.id, &["branch", "-D", "main"]))
        .unwrap_err();
    assert!(destructive.to_string().contains("requires --destructive"));

    let ambiguous = broker
        .run_coordinated_operation(request(session.id, &["unknown-extension"]))
        .unwrap_err();
    assert!(ambiguous.to_string().contains("ambiguous"));

    let mut missing_reason = request(session.id, &["branch", "authorized-why"]);
    missing_reason.authorization_reason = None;
    let missing_reason = broker
        .run_coordinated_operation(missing_reason)
        .unwrap_err();
    assert!(missing_reason.to_string().contains("require --reason"));

    let mut invalid_assertion = request(session.id, &["fetch", "origin"]);
    invalid_assertion.repository = Some("not-a-slug".into());
    let invalid_assertion = broker
        .run_coordinated_operation(invalid_assertion)
        .unwrap_err();
    assert!(
        invalid_assertion
            .to_string()
            .contains("exact owner/name slug")
    );
    assert!(broker.store().coordinated_operations().unwrap().is_empty());
}

/// Two live sessions sharing one origin, the second one's branch published.
fn cross_session_fixture(root: &Path) -> (PushFixture, std::path::PathBuf, i64) {
    let mut fixture = push_fixture(root, "own");
    let repo = root.join("repo");
    let other_worktree = add_worktree(&repo, "other");
    let other = fixture
        .broker
        .adopt(&other_worktree, Some("other agent's task"))
        .unwrap();
    git(&repo, &["push", "-q", "origin", "agent/other", "agent/own"]);
    (fixture, other_worktree, other.id)
}

fn remote_has_branch(remote: &Path, branch: &str) -> bool {
    !git_output(remote, &["branch", "--list", branch]).is_empty()
}

fn destructive_push(fixture: &PushFixture, refspecs: &[&str]) -> CoordinatedCommand {
    let mut command = exact_push_request(fixture.session_id, &fixture.worktree, refspecs);
    command.destructive_confirmed = true;
    command
}

#[test]
fn destructive_write_to_another_live_sessions_branch_is_refused_and_names_the_owner() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut fixture, _other_worktree, other) = cross_session_fixture(tmp.path());

    for refspecs in [
        &[":agent/other"][..],
        &["--delete", "agent/other"],
        &["+HEAD:refs/heads/agent/other"],
    ] {
        let request = destructive_push(&fixture, refspecs);
        let error = fixture
            .broker
            .run_coordinated_operation(request)
            .unwrap_err();
        let message = error.to_string();
        assert!(
            message.contains(&format!("belongs to live session {other}")),
            "{refspecs:?}: {message}"
        );
        assert!(message.contains("other agent's task"), "{message}");
        assert!(
            message.contains(&format!("--cross-session {other}")),
            "{message}"
        );
    }
    let mut local = request(fixture.session_id, &["branch", "-D", "agent/other"]);
    local.destructive_confirmed = true;
    let error = fixture.broker.run_coordinated_operation(local).unwrap_err();
    assert!(
        error.to_string().contains("belongs to live session"),
        "{error}"
    );

    // Refused before anything was journaled or sent.
    assert!(
        fixture
            .broker
            .store()
            .coordinated_operations()
            .unwrap()
            .is_empty()
    );
    assert!(remote_has_branch(&fixture.remote, "agent/other"));
}

#[test]
fn cross_session_names_the_owner_it_may_touch_and_is_journaled() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut fixture, _other_worktree, other) = cross_session_fixture(tmp.path());

    let mut wrong = destructive_push(&fixture, &[":agent/other"]);
    wrong.cross_session = Some(other + 100);
    let error = fixture.broker.run_coordinated_operation(wrong).unwrap_err();
    assert!(
        error.to_string().contains("belongs to live session"),
        "{error}"
    );

    let mut not_destructive = request(fixture.session_id, &["branch", "harmless"]);
    not_destructive.cross_session = Some(other);
    let error = fixture
        .broker
        .run_coordinated_operation(not_destructive)
        .unwrap_err();
    assert!(
        error.to_string().contains("only to a destructive"),
        "{error}"
    );

    let mut allowed = destructive_push(&fixture, &[":agent/other"]);
    allowed.cross_session = Some(other);
    let report = fixture.broker.run_coordinated_operation(allowed).unwrap();
    assert!(report.ok(), "{}", report.stderr);
    assert!(!remote_has_branch(&fixture.remote, "agent/other"));
    let reason = report.operation.authorization_reason.unwrap_or_default();
    assert!(
        reason.ends_with(&format!("[cross-session {other}]")),
        "{reason}"
    );
}

#[test]
fn closed_owner_and_own_branch_need_no_cross_session() {
    let tmp = tempfile::tempdir().unwrap();
    let (mut fixture, _other_worktree, other) = cross_session_fixture(tmp.path());

    // The caller's own branch is its own to rewrite.
    let report = fixture
        .broker
        .run_coordinated_operation(destructive_push(&fixture, &[":agent/own"]))
        .unwrap();
    assert!(report.ok(), "{}", report.stderr);

    fixture.broker.close(other).unwrap();
    let mut stray = destructive_push(&fixture, &[":agent/other"]);
    stray.cross_session = Some(other);
    let error = fixture.broker.run_coordinated_operation(stray).unwrap_err();
    assert!(
        error.to_string().contains("names no live session"),
        "{error}"
    );

    let report = fixture
        .broker
        .run_coordinated_operation(destructive_push(&fixture, &[":agent/other"]))
        .unwrap();
    assert!(report.ok(), "{}", report.stderr);
    assert!(!remote_has_branch(&fixture.remote, "agent/other"));
}

#[test]
fn unknown_mutating_git_commands_are_recorded_as_outcome_unknown() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "unknown-command");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let mut command = request(session.id, &["-c", "core.test=true", "unknown-extension"]);
    command.declared_effect = Some(OperationEffect::Write);
    command.scope = Some("repository".into());

    let report = broker.run_coordinated_operation(command).unwrap();

    assert_eq!(report.operation.status, OperationStatus::OutcomeUnknown);
    assert!(!report.command_success);
    assert!(
        broker
            .inspect_coordinated_push_operation(report.operation.id, "inspect unknown write")
            .unwrap_err()
            .to_string()
            .contains("no recorded exact-ref push plan")
    );
}

#[test]
fn leading_git_directory_selects_a_linked_worktree_but_refuses_other_repositories() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "selected");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let selected_path = worktree.to_str().unwrap();
    let report = broker
        .run_coordinated_operation(request(
            session.id,
            &["-C", selected_path, "merge", "--ff-only", "HEAD"],
        ))
        .unwrap();
    assert_eq!(report.operation.effect, OperationEffect::Write);
    assert_eq!(report.operation.status, OperationStatus::Succeeded);

    let unrelated = tmp.path().join("unrelated");
    std::fs::create_dir(&unrelated).unwrap();
    init_repo(&unrelated);
    let error = broker
        .run_coordinated_operation(request(
            session.id,
            &["-C", unrelated.to_str().unwrap(), "status"],
        ))
        .unwrap_err();
    assert!(error.to_string().contains("outside this broker repository"));
}

#[test]
fn remote_git_journals_resolved_identity_and_assertion_evidence() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "remote-identity");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let mut command = request(session.id, &["ls-remote", "--get-url", "origin"]);
    command.repository = Some("Owner/Repo".into());

    let report = broker.run_coordinated_operation(command).unwrap();
    assert!(report.ok());
    assert_eq!(report.operation.repository, "github.com/owner/repo");
    let target = report.resolved_target.as_ref().unwrap();
    assert_eq!(target.coordination_key, report.operation.repository);
    assert_eq!(target.caller_assertion.as_deref(), Some("Owner/Repo"));
    assert_eq!(target.remote_name, "origin");

    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["resolved_target"]["caller_assertion"], "Owner/Repo");
    assert_eq!(
        details["resolved_target"]["coordination_key"],
        "github.com/owner/repo"
    );
}

#[test]
fn remote_git_refuses_mismatched_assertions_and_multiple_push_urls() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "remote-refusal");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let mut mismatch = request(session.id, &["ls-remote", "--get-url", "origin"]);
    mismatch.repository = Some("Other/Repo".into());
    assert!(
        broker
            .run_coordinated_operation(mismatch)
            .unwrap_err()
            .to_string()
            .contains("does not match session")
    );
    assert!(broker.store().coordinated_operations().unwrap().is_empty());

    git(
        tmp.path(),
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            "git@github.com:Owner/Repo.git",
        ],
    );
    git(
        tmp.path(),
        &[
            "config",
            "--add",
            "remote.origin.pushurl",
            "ssh://git@github.com/Owner/Repo.git",
        ],
    );
    let mut ambiguous = request(session.id, &["ls-remote", "--get-url", "origin"]);
    ambiguous.repository = Some("Owner/Repo".into());
    assert!(
        broker
            .run_coordinated_operation(ambiguous)
            .unwrap_err()
            .to_string()
            .contains("has 2 push URLs")
    );
    assert!(broker.store().coordinated_operations().unwrap().is_empty());
}

#[test]
fn github_operations_journal_normalized_identity_and_display_spelling() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "github-identity");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let report = broker
        .run_coordinated_operation(github_request(
            session.id,
            "Schiste/Aethyme",
            &["--version"],
        ))
        .unwrap();
    assert!(report.ok());
    assert_eq!(report.operation.repository, "github.com/schiste/aethyme");
    let target = report.github_target.as_ref().unwrap();
    assert_eq!(target.coordination_key, report.operation.repository);
    assert_eq!(target.display_slug, "Schiste/Aethyme");

    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["github_target"]["coordination_key"],
        "github.com/schiste/aethyme"
    );
    assert_eq!(details["github_target"]["display_slug"], "Schiste/Aethyme");
}

#[test]
fn repository_unrelated_to_the_session_is_refused_before_journaling() {
    // Session ids are numbered per repository and resolved against the broker
    // of the caller's directory: `--session N --repo owner/other` run from the
    // wrong checkout picks up *this* repository's session N.
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/schiste/Aethyme.git",
        ],
    );
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "upstream",
            "git@github.com:upstream/Fork.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "wrong-repository");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let github = broker
        .run_coordinated_operation(github_request(session.id, "schiste/SP42", &["--version"]))
        .unwrap_err();
    assert!(
        matches!(github, BrokerOpError::SessionRepositoryMismatch { .. }),
        "{github}"
    );
    let message = github.to_string();
    assert!(message.contains("--repo schiste/SP42"), "{message}");
    assert!(message.contains("origin: schiste/Aethyme"), "{message}");
    assert!(message.contains("upstream: upstream/Fork"), "{message}");
    assert!(message.contains("run the command from a checkout of schiste/SP42"));

    let mut local_git = request(session.id, &["branch", "wrong-repository-branch"]);
    local_git.repository = Some("schiste/SP42".into());
    let git_error = broker.run_coordinated_operation(local_git).unwrap_err();
    assert!(
        matches!(git_error, BrokerOpError::SessionRepositoryMismatch { .. }),
        "{git_error}"
    );
    assert!(broker.store().coordinated_operations().unwrap().is_empty());

    // Any configured remote counts, and the comparison ignores case, so a
    // fork addressing its upstream is not refused.
    for repository in ["Schiste/aethyme", "upstream/Fork"] {
        let report = broker
            .run_coordinated_operation(github_request(session.id, repository, &["--version"]))
            .unwrap();
        assert!(report.ok(), "{repository}");
    }
}

#[test]
fn closed_session_error_names_the_broker_it_resolved_against() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "closed-names-broker");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    broker.close(session.id).unwrap();

    let error = broker
        .run_coordinated_operation(github_request(session.id, "owner/repo", &["--version"]))
        .unwrap_err();
    let message = error.to_string();
    let root = broker.main_root().display().to_string();
    assert!(
        message.contains(&format!("of the broker at {root}")),
        "{message}"
    );
    assert!(message.contains("numbered per repository"), "{message}");
}

#[test]
fn github_api_mismatch_is_refused_before_execution_or_journaling() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "github-mismatch");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let error = broker
        .run_coordinated_operation(github_request(
            session.id,
            "Schiste/Aethyme",
            &["api", "repos/Other/Repo/issues"],
        ))
        .unwrap_err();
    assert!(error.to_string().contains("does not match broker --repo"));
    assert!(broker.store().coordinated_operations().unwrap().is_empty());
}

#[cfg(unix)]
#[test]
fn exact_rejected_push_is_failed_when_every_destination_remains_at_its_base() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "push-failed");
    let base = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    let proposed = commit_push_fixture(&fixture, "rejected\n");
    write_executable(
        &fixture.remote.join("hooks/pre-receive"),
        "#!/bin/sh\nprintf 'push failed according to stderr\\nTOKEN=ghp_push_secret_not_real\\n' >&2\nexit 1\n",
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(!report.command_success);
    assert!(!report.ok());
    assert_eq!(report.operation.status, OperationStatus::Failed);
    assert!(report.stderr.contains("push failed according to stderr"));
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    let persisted_stderr = &details["failure_output"]["stderr_tail"];
    assert!(
        persisted_stderr.as_array().is_some_and(|tail| tail
            .iter()
            .any(|line| { line.as_str() == Some("remote: push failed according to stderr") })),
        "failed coordinated pushes must preserve an actionable stderr tail: {details}"
    );
    assert!(
        !details.to_string().contains("ghp_push_secret_not_real"),
        "failure details must redact provider stderr: {details}"
    );
    let reconciliation = &details["push_reconciliation"];
    assert_eq!(reconciliation["planning"], "planned");
    assert_eq!(
        reconciliation["plan"]["destinations"][0]["pre_push_sha"],
        base
    );
    assert_eq!(
        reconciliation["plan"]["destinations"][0]["proposed_sha"],
        proposed
    );
    assert_eq!(reconciliation["evidence"]["classification"], "failed");
    assert_eq!(
        reconciliation["evidence"]["destinations"][0]["observed_sha"],
        base
    );
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::NotRequired
    );
    assert!(!shown.reconciliation.write_blocked);
    assert!(!shown.reconciliation.automatic_retry_allowed);
    assert_eq!(
        shown.reconciliation.evidence.as_ref().unwrap()["evidence"]["classification"],
        "failed"
    );

    let second = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert_eq!(second.operation.status, OperationStatus::Failed);
}

#[cfg(unix)]
#[test]
fn local_pre_push_rejection_records_that_the_remote_was_not_contacted() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "push-local-hook");
    let base = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    let proposed = commit_push_fixture(&fixture, "local hook rejected\n");
    install_pre_push_hook(
        &fixture.worktree,
        "#!/bin/sh\nprintf 'local pre-push hook rejected\\n' >&2\nexit 1\n",
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(!report.command_success);
    assert_eq!(report.operation.status, OperationStatus::Failed);
    assert_eq!(
        git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]),
        base
    );
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    let evidence = &details["push_reconciliation"]["evidence"];
    assert_eq!(evidence["classification"], "failed");
    assert_eq!(evidence["remote_contact"], "contacted");
    assert_eq!(evidence["remote_write_contact"], "not_contacted");
    assert_eq!(evidence["remote_not_contacted"], false);
    assert_eq!(
        details["push_reconciliation"]["plan"]["destinations"][0]["proposed_sha"],
        proposed
    );
}

#[cfg(unix)]
#[test]
fn exact_push_is_succeeded_when_transport_exits_nonzero_after_every_update() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "push-succeeded");
    let proposed = commit_push_fixture(&fixture, "landed\n");
    let git_exec_path = git_output(&fixture.worktree, &["--exec-path"]);
    let receive_pack = tmp.path().join("receive-pack-then-fail");
    write_executable(
        &receive_pack,
        &format!(
            "#!/bin/sh\n\"{git_exec_path}/git-receive-pack\" \"$@\"\nstatus=$?\nif [ \"$status\" -ne 0 ]; then exit \"$status\"; fi\nexit 1\n"
        ),
    );
    git(
        &fixture.worktree,
        &[
            "config",
            "remote.origin.receivepack",
            &shell_path(&receive_pack),
        ],
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(
        !report.command_success,
        "fixture must exercise non-zero push"
    );
    assert!(report.ok());
    assert_eq!(report.operation.status, OperationStatus::Succeeded);
    assert_eq!(
        git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]),
        proposed
    );
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["push_reconciliation"]["evidence"]["classification"],
        "succeeded"
    );
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::NotRequired
    );
    assert!(!shown.reconciliation.automatic_retry_allowed);
    assert_eq!(
        shown.reconciliation.evidence.as_ref().unwrap()["evidence"]["classification"],
        "succeeded"
    );
}

#[cfg(unix)]
#[test]
fn mixed_exact_destinations_remain_partial_and_write_blocking() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "push-partial");
    commit_push_fixture(&fixture, "partial\n");
    write_executable(
        &fixture.remote.join("hooks/update"),
        "#!/bin/sh\nif [ \"$1\" = 'refs/heads/rejected' ]; then exit 1; fi\nexit 0\n",
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/accepted", "HEAD:refs/heads/rejected"],
        ))
        .unwrap();
    assert!(!report.command_success);
    assert_eq!(report.operation.status, OperationStatus::OutcomeUnknown);
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["push_reconciliation"]["evidence"]["classification"],
        "partial"
    );
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::Required
    );
    assert!(shown.reconciliation.write_blocked);
    assert!(!shown.reconciliation.automatic_retry_allowed);
    let recovery = shown.reconciliation.recovery.as_ref().unwrap();
    assert!(recovery.succeeded_command.contains("--outcome succeeded"));
    assert!(recovery.failed_command.contains("--outcome failed"));
    assert!(
        fixture
            .broker
            .run_coordinated_operation(exact_push_request(
                fixture.session_id,
                &fixture.worktree,
                &["HEAD:refs/heads/after-partial"],
            ))
            .unwrap_err()
            .to_string()
            .contains("Blind retry is forbidden")
    );
    let partial_inspection = fixture
        .broker
        .inspect_coordinated_push_operation(report.operation.id, "inspect the two destination refs")
        .unwrap();
    assert_eq!(partial_inspection.source, "remote_inspection");
    assert_eq!(partial_inspection.outcome, None);
    assert!(!partial_inspection.reconciled);
    assert_eq!(
        partial_inspection.operation.status,
        OperationStatus::OutcomeUnknown
    );
    assert_eq!(
        partial_inspection.evidence.as_ref().unwrap()["classification"],
        "partial"
    );
    git(
        &fixture.remote,
        &["update-ref", "-d", "refs/heads/accepted"],
    );
    let failed_proposal = fixture
        .broker
        .inspect_coordinated_push_operation(
            report.operation.id,
            "inspect refs after remote rollback",
        )
        .unwrap();
    assert_eq!(failed_proposal.outcome.as_deref(), Some("failed"));
    assert_eq!(
        failed_proposal.operation.status,
        OperationStatus::OutcomeUnknown
    );
    fixture
        .broker
        .reconcile_coordinated_operation(
            report.operation.id,
            false,
            "reviewed both destination refs",
        )
        .unwrap();
    let reconciled = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        reconciled.reconciliation.state,
        OperationReconciliationState::ReconciledFailed
    );
    assert_eq!(
        reconciled.reconciliation.evidence.as_ref().unwrap()["evidence"]["classification"],
        "partial"
    );
    assert_eq!(
        reconciled.reconciliation.operator_reason.as_deref(),
        Some("reviewed both destination refs")
    );
    assert_eq!(
        reconciled.reconciliation.source.as_deref(),
        Some("operator_assertion")
    );
    let reconciled_details: serde_json::Value = serde_json::from_str(
        reconciled
            .operation
            .details_json
            .as_deref()
            .expect("reconciliation details are journaled"),
    )
    .unwrap();
    assert_eq!(
        reconciled_details["reconciliation"]["source"],
        "operator_assertion"
    );
    assert_eq!(
        reconciled_details["remote_inspection"]["evidence"]["proposed_outcome"],
        "failed"
    );
}

#[cfg(unix)]
#[test]
fn exact_push_inspection_proposes_success_without_clearing_the_write_barrier() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "push-inspect-success");
    commit_push_fixture(&fixture, "inspection proposal\n");
    write_executable(
        &fixture.remote.join("hooks/update"),
        "#!/bin/sh\nif [ \"$1\" = 'refs/heads/rejected' ]; then exit 1; fi\nexit 0\n",
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/accepted", "HEAD:refs/heads/rejected"],
        ))
        .unwrap();
    assert_eq!(report.operation.status, OperationStatus::OutcomeUnknown);
    std::fs::remove_file(fixture.remote.join("hooks/update")).unwrap();
    git(
        &fixture.worktree,
        &["push", "origin", "HEAD:refs/heads/rejected"],
    );

    let inspected = fixture
        .broker
        .inspect_coordinated_push_operation(report.operation.id, "verify the exact remote refs")
        .unwrap();
    assert_eq!(inspected.source, "remote_inspection");
    assert_eq!(inspected.outcome.as_deref(), Some("succeeded"));
    assert!(!inspected.reconciled);
    assert_eq!(inspected.operation.status, OperationStatus::OutcomeUnknown);
    assert_eq!(
        inspected.evidence.as_ref().unwrap()["classification"],
        "succeeded"
    );
    let recorded: serde_json::Value = serde_json::from_str(
        inspected
            .operation
            .details_json
            .as_deref()
            .expect("remote inspection is recorded"),
    )
    .unwrap();
    assert_eq!(
        recorded["remote_inspection"]["evidence"]["destinations"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.remote_inspection.as_ref().unwrap()["evidence"]["proposed_outcome"],
        "succeeded"
    );

    let reconciled = fixture
        .broker
        .reconcile_coordinated_operation(
            report.operation.id,
            true,
            "accept the broker's exact-ref inspection",
        )
        .unwrap();
    assert_eq!(reconciled.source, "operator_assertion");
    assert_eq!(reconciled.outcome.as_deref(), Some("succeeded"));
    assert!(reconciled.reconciled);
    let details: serde_json::Value =
        serde_json::from_str(reconciled.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["reconciliation"]["source"], "operator_assertion");
    assert_eq!(
        details["remote_inspection"]["evidence"]["proposed_outcome"],
        "succeeded"
    );
}

#[cfg(unix)]
#[test]
fn missing_post_push_evidence_keeps_an_exact_push_unknown() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "push-missing");
    commit_push_fixture(&fixture, "missing evidence\n");
    // The remote answers with its refs and takes the update first, so the
    // push did reach it; only the evidence afterwards is missing. A transport
    // that fails before advertising refs is classified from Git's trace
    // instead (see the next test).
    let git_exec_path = git_output(&fixture.worktree, &["--exec-path"]);
    let receive_pack = tmp.path().join("remove-remote-then-fail");
    write_executable(
        &receive_pack,
        &format!(
            "#!/bin/sh\n\"{git_exec_path}/git-receive-pack\" \"$@\"\nmv \"$1\" \"$1.unavailable\"\nprintf 'remote disappeared\\n' >&2\nexit 1\n"
        ),
    );
    git(
        &fixture.worktree,
        &[
            "config",
            "remote.origin.receivepack",
            &shell_path(&receive_pack),
        ],
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert_eq!(report.operation.status, OperationStatus::OutcomeUnknown);
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["push_reconciliation"]["evidence"]["reason"],
        "post_push_remote_evidence_unavailable"
    );
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::Required
    );
    assert!(!shown.reconciliation.automatic_retry_allowed);
    assert_eq!(
        shown.reconciliation.evidence.as_ref().unwrap()["evidence"]["reason"],
        "post_push_remote_evidence_unavailable"
    );
}

/// 2026-11-13: a push that died on "Could not resolve host" was journaled
/// `outcome_unknown` and write-blocked every session until an operator read
/// the remote and reconciled it by hand. A transport that fails before the
/// remote advertises a single ref has sent no ref update, and Git's trace
/// shows exactly that.
#[cfg(unix)]
#[test]
fn push_that_fails_before_the_remote_lists_its_refs_is_failed_without_blocking() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "push-before-refs");
    let base = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    commit_push_fixture(&fixture, "never sent\n");
    // Fails the way an unresolvable host or a refused connection does: no
    // ref advertisement at all. It also hides the remote, so the
    // post-failure remote read fails too -- as it does while the network is
    // down -- and only the trace can classify this push.
    let mut unreachable = fixture.remote.clone().into_os_string();
    unreachable.push(".unreachable");
    let unreachable = std::path::PathBuf::from(unreachable);
    let receive_pack = tmp.path().join("hide-remote-before-advertising");
    write_executable(
        &receive_pack,
        &format!(
            "#!/bin/sh\nmv {} {}\nprintf 'ssh: Could not resolve hostname example.invalid\\n' >&2\nexit 255\n",
            shell_path(&fixture.remote),
            shell_path(&unreachable),
        ),
    );
    git(
        &fixture.worktree,
        &[
            "config",
            "remote.origin.receivepack",
            &shell_path(&receive_pack),
        ],
    );

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(!report.command_success);
    assert_eq!(report.operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["failure_class"],
        "push_failed_before_remote_refs_listed"
    );
    assert_eq!(details["remote_write_contact"], "not_contacted");
    assert_eq!(details["recovery"], "retry");
    let evidence = &details["push_reconciliation"]["evidence"];
    assert_eq!(evidence["classification"], "failed");
    assert_eq!(evidence["source"], "git_trace2");
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::NotRequired
    );
    assert!(!shown.reconciliation.write_blocked);

    std::fs::rename(&unreachable, &fixture.remote).unwrap();
    assert_eq!(
        git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]),
        base
    );
    // Nothing blocks the repository: the next push runs.
    git(
        &fixture.worktree,
        &["config", "--unset", "remote.origin.receivepack"],
    );
    let retried = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(retried.ok(), "{}", retried.stderr);
}

#[cfg(unix)]
#[test]
fn bounded_remote_write_timeout_is_journaled_unknown_and_blocks_retry() {
    const CHILD_ENV: &str = "AETHYME_TEST_BOUNDED_REMOTE_TIMEOUT_CHILD";
    const ARM_ENV: &str = "AETHYME_TEST_BOUNDED_REMOTE_TIMEOUT_ARM";
    const HIT_ENV: &str = "AETHYME_TEST_BOUNDED_REMOTE_TIMEOUT_HIT";

    if std::env::var_os(CHILD_ENV).is_none() {
        let control = shell_fixture_tempdir();
        let bin = control.path().join("bin");
        std::fs::create_dir(&bin).unwrap();
        let arm = control.path().join("armed");
        let hit = control.path().join("provider-pid");
        // The shell under a recognizable name, not `sleep`: a multicall
        // coreutils `sleep` refuses to run under a name it does not know,
        // which is what CI runners now ship.
        let sleeper = control.path().join("broker-timeout-sleeper");
        std::os::unix::fs::symlink("/bin/sh", &sleeper).unwrap();

        let real_git = real_git_executable();
        let proxy = bin.join("git");
        write_executable(
            &proxy,
            &format!(
                r#"#!/bin/sh
if [ "${{1-}}" = "push" ] && [ -f {} ]; then
    for arg do
        if [ "$arg" = "--dry-run" ]; then
            exec {} "$@"
        fi
    done
    if ! (set -C; printf '%s\n' "$$" > {}); then
        exit 125
    fi
    exec {} -c 'i=0; while [ "$i" -lt 60 ]; do sleep 1; i=$((i+1)); done'
fi
exec {} "$@"
"#,
                shell_path(&arm),
                shell_path(&real_git),
                shell_path(&hit),
                shell_path(&sleeper),
                shell_path(&real_git),
            ),
        );

        let mut search_path = vec![bin];
        search_path.extend(std::env::split_paths(
            &std::env::var_os("PATH").expect("test runner provides PATH"),
        ));
        let child_path = std::env::join_paths(search_path).unwrap();
        let stdout_path = control.path().join("child.stdout");
        let stderr_path = control.path().join("child.stderr");
        let stdout = std::fs::File::create(&stdout_path).unwrap();
        let stderr = std::fs::File::create(&stderr_path).unwrap();
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "bounded_remote_write_timeout_is_journaled_unknown_and_blocks_retry",
                "--nocapture",
            ])
            .env(CHILD_ENV, "1")
            .env(ARM_ENV, &arm)
            .env(HIT_ENV, &hit)
            .env("PATH", child_path)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::from(stdout))
            .stderr(std::process::Stdio::from(stderr));
        let mut child = NestedTimeoutTestChild::new(command.spawn().unwrap());
        let (status, provider_seen_at) = wait_for_nested_timeout_test(&mut child, &hit);
        let child_stdout = std::fs::read(&stdout_path).unwrap_or_default();
        let child_stderr = std::fs::read(&stderr_path).unwrap_or_default();
        let provider_check = proxy_sleep_stopped(&hit, &sleeper, provider_seen_at);
        let status_ok = status.as_ref().is_some_and(|status| status.success());
        let status =
            status.map_or_else(|| "did not exit within its bound".into(), |s| s.to_string());
        assert!(
            status_ok && provider_check.is_ok(),
            "nested timeout test status: {status}; provider cleanup: {}\nstdout:\n{}\nstderr:\n{}",
            provider_check.err().unwrap_or_else(|| "clean".into()),
            String::from_utf8_lossy(&child_stdout),
            String::from_utf8_lossy(&child_stderr),
        );
        return;
    }

    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "push-timeout");
    commit_push_fixture(&fixture, "timeout\n");
    let arm = std::path::PathBuf::from(std::env::var_os(ARM_ENV).unwrap());
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(arm)
        .unwrap();

    let started = Instant::now();
    let error = fixture
        .broker
        .run_coordinated_operation_with_wait(
            exact_push_request(
                fixture.session_id,
                &fixture.worktree,
                &["HEAD:refs/heads/main"],
            ),
            // A 5 s budget, not 1 s: on a loaded machine preparing the operation
            // alone could exceed 1 s and time out at admission, before the
            // remote write this test is about had even started.
            QueueWait::Seconds(5),
        )
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(60),
        "bounded remote operation returned too late: {:?}",
        started.elapsed()
    );
    let operation_id = match &error {
        BrokerOpError::CoordinatedOperationBlocked { operation_id, .. } => *operation_id,
        other => panic!("expected durable timeout recovery, got {other:?}"),
    };
    let operation = fixture
        .broker
        .store()
        .coordinated_operation(operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.status, OperationStatus::OutcomeUnknown);
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["failure_class"], "coordinated_operation_timeout");
    assert_eq!(details["remote_outcome"], "unknown");

    let shown = fixture
        .broker
        .show_coordinated_operation(operation_id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::Required
    );
    assert!(!shown.reconciliation.automatic_retry_allowed);
    let retry = fixture
        .broker
        .run_coordinated_operation_with_wait(
            exact_push_request(
                fixture.session_id,
                &fixture.worktree,
                &["HEAD:refs/heads/main"],
            ),
            QueueWait::Seconds(5),
        )
        .unwrap_err();
    assert!(matches!(
        retry,
        BrokerOpError::CoordinatedOperationBlocked {
            operation_id: blocked_id,
            ..
        } if blocked_id == operation_id
    ));
}

#[cfg(unix)]
fn real_git_executable() -> std::path::PathBuf {
    std::env::split_paths(&std::env::var_os("PATH").expect("test runner provides PATH"))
        .map(|directory| directory.join("git"))
        .find(|candidate| {
            candidate.is_file()
                && Command::new(candidate)
                    .arg("--version")
                    .output()
                    .is_ok_and(|output| output.status.success())
        })
        .expect("test runner PATH contains a working Git")
        .canonicalize()
        .unwrap()
}

#[cfg(unix)]
struct NestedTimeoutTestChild(Option<std::process::Child>);

#[cfg(unix)]
impl NestedTimeoutTestChild {
    fn new(child: std::process::Child) -> Self {
        Self(Some(child))
    }

    fn try_wait(&mut self) -> std::io::Result<Option<std::process::ExitStatus>> {
        let status = self
            .0
            .as_mut()
            .expect("nested test child remains owned until observed")
            .try_wait()?;
        if status.is_some() {
            self.0.take();
        }
        Ok(status)
    }

    fn stop_and_wait(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

#[cfg(unix)]
impl Drop for NestedTimeoutTestChild {
    fn drop(&mut self) {
        self.stop_and_wait();
    }
}

#[cfg(unix)]
fn wait_for_nested_timeout_test(
    child: &mut NestedTimeoutTestChild,
    provider_pid_file: &Path,
) -> (Option<std::process::ExitStatus>, Option<Instant>) {
    let started = Instant::now();
    let mut provider_seen_at = None;
    let mut provider_deadline = None;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return (Some(status), provider_seen_at),
            Ok(None) => {}
            Err(error) => panic!("polling nested timeout test: {error}"),
        }
        let now = Instant::now();
        let deadline = if provider_pid_file.exists() {
            let seen_at = *provider_seen_at.get_or_insert(now);
            *provider_deadline.get_or_insert(seen_at + Duration::from_secs(65))
        } else {
            started + Duration::from_secs(60)
        };
        if now >= deadline {
            child.stop_and_wait();
            return (None, provider_seen_at);
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[cfg(unix)]
fn proxy_sleep_stopped(
    provider_pid_file: &Path,
    sleeper: &Path,
    provider_seen_at: Option<Instant>,
) -> Result<(), String> {
    let pid_text = std::fs::read_to_string(provider_pid_file)
        .map_err(|error| format!("armed proxy did not record its provider PID: {error}"))?;
    let pid: i32 = pid_text
        .trim()
        .parse()
        .map_err(|error| format!("proxy recorded an invalid provider PID: {error}"))?;
    if pid <= 0 {
        return Err(format!("proxy recorded an invalid provider PID: {pid}"));
    }
    let pid_arg = pid.to_string();
    let sleeper_name = sleeper.file_name().unwrap().to_string_lossy();
    let probe = || -> Result<Option<(String, String)>, String> {
        let output = Command::new("/bin/ps")
            .args(["-p", &pid_arg, "-o", "stat=,command="])
            .output()
            .map_err(|error| format!("inspect fixture-owned provider PID {pid}: {error}"))?;
        let row = String::from_utf8_lossy(&output.stdout).trim().to_string();
        if !output.status.success() {
            if output.status.code() == Some(1) && row.is_empty() && output.stderr.is_empty() {
                return Ok(None);
            }
            return Err(format!(
                "ps failed while checking fixture-owned provider PID {pid}: {}",
                String::from_utf8_lossy(&output.stderr)
            ));
        }
        if row.is_empty() {
            return Ok(None);
        }
        let mut fields = row.split_whitespace();
        let state = fields.next().unwrap_or_default().to_string();
        let command = fields.collect::<Vec<_>>().join(" ");
        Ok(Some((state, command)))
    };
    let Some((state, command)) = probe()? else {
        return Ok(());
    };
    if state.starts_with('Z') {
        return Ok(());
    }
    if !command.contains(sleeper_name.as_ref()) {
        return Err(format!(
            "fixture provider PID {pid} is alive but cannot be identified safely; expected sleeper name {sleeper_name:?}, observed state {state:?} and command {command:?}"
        ));
    }
    let natural_exit_deadline =
        provider_seen_at.unwrap_or_else(Instant::now) + Duration::from_secs(62);
    while Instant::now() < natural_exit_deadline {
        std::thread::sleep(Duration::from_millis(100));
        match probe()? {
            None => {
                return Err(format!(
                    "broker returned while fixture sleeper PID {pid} was live; it exited only after its natural 60-second lifetime"
                ));
            }
            Some((state, _)) if state.starts_with('Z') => {
                return Err(format!(
                    "broker returned while fixture sleeper PID {pid} was live; it became a zombie only after its natural 60-second lifetime"
                ));
            }
            Some((_state, command)) if command.contains(sleeper_name.as_ref()) => {}
            Some((state, command)) => {
                return Err(format!(
                    "fixture provider PID {pid} became ambiguous while waiting; observed state {state:?} and command {command:?}"
                ));
            }
        }
    }
    Err(format!(
        "fixture provider PID {pid} outlived its natural 60-second lifetime"
    ))
}

#[test]
fn bounded_local_write_timeout_is_failed_without_remote_recovery() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "local-timeout");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    // Inline `-c alias.*` is refused for coordinated git, so the slow command
    // is a repository alias instead.
    git(tmp.path(), &["config", "alias.pause", "!sleep 5"]);
    let mut command = request(session.id, &["pause"]);
    command.declared_effect = Some(OperationEffect::Write);
    command.scope = Some("test:local-timeout".into());

    let error = broker
        .run_coordinated_operation_with_wait(command, QueueWait::Seconds(1))
        .unwrap_err();
    let operation_id = match &error {
        BrokerOpError::CoordinatedOperationTimedOut { operation_id, .. } => *operation_id,
        other => panic!("expected local timeout, got {other:?}"),
    };
    let operation = broker
        .store()
        .coordinated_operation(operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["failure_class"], "coordinated_operation_timeout");
    assert_eq!(details["remote_outcome"], "not_applicable");
}

/// #555: a read that outlives its budget names the phase that spent it and
/// leaves nothing to reconcile, instead of hanging past the caller.
#[cfg(unix)]
#[test]
fn a_read_that_times_out_reports_the_phase_and_needs_no_reconciliation() {
    let tmp = common::FixtureRepository::from_tempdir(shell_fixture_tempdir());
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "read-timeout");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    // A recognized read that stalls: `git status` waits on the repository's
    // fsmonitor hook, the way `gh api` waits on a provider that never answers.
    let hook = tmp.path().join("slow-fsmonitor");
    std::fs::write(&hook, "#!/bin/sh\nsleep 5\n").unwrap();
    std::fs::set_permissions(&hook, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    git(
        tmp.path(),
        &["config", "core.fsmonitor", &shell_path(&hook)],
    );
    let command = request(session.id, &["status"]);

    let started = Instant::now();
    let error = broker
        .run_coordinated_operation_with_wait(command, QueueWait::Seconds(1))
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(4),
        "the read was not bounded"
    );
    let operation_id = match &error {
        BrokerOpError::ReadOperationTimedOut {
            operation_id,
            provider,
            ..
        } => {
            assert_eq!(*provider, "git");
            *operation_id
        }
        other => panic!("expected a read timeout, got {other:?}"),
    };
    let message = error.to_string();
    assert!(
        message.contains("waiting for `git` to respond"),
        "{message}"
    );
    assert!(message.contains("it changed nothing"), "{message}");
    assert!(message.contains("--queue-timeout"), "{message}");
    assert_eq!(
        aethyme_broker::exit_status::for_broker_error(&error),
        aethyme_broker::exit_status::ENVIRONMENT
    );

    let operation = broker
        .store()
        .coordinated_operation(operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["remote_outcome"], "not_applicable");
    assert!(
        details["provider_wait_ms"].as_u64().unwrap() >= 500,
        "{details}"
    );
    assert!(details["preparation_ms"].is_u64(), "{details}");
}

/// #555: a read takes no lock and no write block applies to it, so it must
/// answer while a write holds the repository lane and while an unreconciled
/// write blocks every other write.
#[test]
fn a_read_does_not_wait_behind_a_held_lock_or_a_blocked_repository() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let writer = add_worktree(tmp.path(), "lane-writer");
    let reader = add_worktree(tmp.path(), "lane-reader");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let writer_session = broker.adopt(&writer, None).unwrap();
    let reader_session = broker.adopt(&reader, None).unwrap();
    git(tmp.path(), &["config", "alias.pause", "!sleep 4"]);

    let root = tmp.path().to_path_buf();
    let holder = std::thread::spawn(move || {
        let mut broker = common::open_fixture_repository_path_broker(&root)
            .unwrap()
            .into_broker();
        let mut command = request(writer_session.id, &["pause"]);
        command.declared_effect = Some(OperationEffect::Write);
        command.scope = Some("test:lane".into());
        broker.run_coordinated_operation(command).unwrap()
    });
    std::thread::sleep(Duration::from_millis(500));
    let started = Instant::now();
    let read = broker
        .run_coordinated_operation(request(reader_session.id, &["rev-parse", "HEAD"]))
        .unwrap();
    assert!(read.ok());
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "the read waited for the writer's lock: {:?}",
        started.elapsed()
    );
    assert!(holder.join().unwrap().ok());

    // An unreconciled write blocks writes, never reads.
    let repository = format!("local:{}", broker.main_root().display());
    let stale = broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id: writer_session.id,
            provider: OperationProvider::Git,
            repository,
            scope: "repository".into(),
            effect: OperationEffect::Write,
            authorization_reason: Some("simulated authorized crash".into()),
            command_json: r#"["git","branch","possibly-created"]"#.into(),
            pid: 999_999,
            host_operation_id: None,
            identity_provenance: OperationIdentityProvenance::LocalRepository,
        })
        .unwrap();
    broker
        .store()
        .transition_coordinated_operation(stale.id, OperationStatus::OutcomeUnknown, None, None)
        .unwrap();
    assert!(matches!(
        broker
            .run_coordinated_operation(request(reader_session.id, &["branch", "blocked"]))
            .unwrap_err(),
        BrokerOpError::CoordinatedOperationBlocked { .. }
    ));
    let read = broker
        .run_coordinated_operation(request(reader_session.id, &["rev-parse", "HEAD"]))
        .unwrap();
    assert!(read.ok());
}

#[test]
fn configured_implicit_push_to_main_is_refused_before_journaling() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "implicit-main");
    commit_push_fixture(&fixture, "implicit target\n");
    let main_before = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);
    git(
        &fixture.worktree,
        &["config", "remote.origin.push", "+HEAD:refs/heads/main"],
    );

    // Git's own dry-run confirms that bare push origin updates main through
    // remote.origin.push even though the argv has no refspec.
    let selected = git_output(
        &fixture.worktree,
        &["push", "--dry-run", "--porcelain", "origin"],
    );
    assert!(
        selected.contains("HEAD:refs/heads/main"),
        "Git did not select the configured main ref: {selected}"
    );

    let command = exact_push_request(fixture.session_id, &fixture.worktree, &[]);
    let error = fixture
        .broker
        .run_coordinated_operation(command)
        .unwrap_err();
    assert!(
        error.to_string().contains("cannot safely classify"),
        "{error}"
    );
    assert!(
        fixture
            .broker
            .store()
            .coordinated_operations()
            .unwrap()
            .is_empty(),
        "an implicit shared-branch target is refused before journaling"
    );
    assert_eq!(
        git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]),
        main_before
    );
}

#[test]
fn set_expanding_push_modes_are_refused_before_journaling() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "expanding-push");
    for args in [
        &["push", "--all", "origin"][..],
        &["push", "--mirror", "origin"][..],
        &["push", "--prune", "origin"][..],
    ] {
        let mut command = request(fixture.session_id, args);
        command.resolved_target = Some(
            GitRepo::discover(&fixture.worktree)
                .unwrap()
                .resolve_remote_target("origin", None)
                .unwrap(),
        );
        command.destructive_confirmed = true;
        let error = fixture
            .broker
            .run_coordinated_operation(command)
            .unwrap_err();
        assert!(
            error.to_string().contains("cannot safely classify"),
            "{args:?}: {error}"
        );
        assert!(
            fixture
                .broker
                .store()
                .coordinated_operations()
                .unwrap()
                .is_empty(),
            "{args:?} must be refused before journaling"
        );
    }
}

#[cfg(unix)]
#[test]
fn complex_unplannable_push_is_refused_before_remote_contact() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "push-unplanned");
    commit_push_fixture(&fixture, "all branches\n");
    write_executable(
        &fixture.remote.join("hooks/pre-receive"),
        "#!/bin/sh\nexit 1\n",
    );
    let mut command = request(fixture.session_id, &["push", "--all", "origin"]);
    command.resolved_target = Some(
        GitRepo::discover(&fixture.worktree)
            .unwrap()
            .resolve_remote_target("origin", None)
            .unwrap(),
    );

    let error = fixture
        .broker
        .run_coordinated_operation(command)
        .unwrap_err();
    assert!(
        error.to_string().contains("cannot safely classify"),
        "{error}"
    );
    assert!(
        fixture
            .broker
            .store()
            .coordinated_operations()
            .unwrap()
            .is_empty(),
        "an unclassifiable push is refused before journaling"
    );
    assert!(
        !remote_has_branch(&fixture.remote, "agent/push-unplanned"),
        "the configured pre-receive hook and remote were never reached"
    );
}

#[test]
fn crashed_write_blocks_until_operator_reconciliation() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "crash");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let repository = format!("local:{}", broker.main_root().display());

    let stale = broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id: session.id,
            provider: OperationProvider::Git,
            repository,
            scope: "repository".into(),
            effect: OperationEffect::Write,
            authorization_reason: Some("simulated authorized crash".into()),
            command_json: r#"["git","branch","possibly-created"]"#.into(),
            pid: 999_999,
            host_operation_id: None,
            identity_provenance: aethyme_broker::OperationIdentityProvenance::LocalRepository,
        })
        .unwrap();
    broker
        .store()
        .transition_coordinated_operation(stale.id, OperationStatus::Running, None, None)
        .unwrap();

    let blocked = broker
        .run_coordinated_operation(request(session.id, &["branch", "after-crash"]))
        .unwrap_err();
    assert!(matches!(
        blocked,
        BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }
            if operation_id == stale.id
    ));
    assert_eq!(
        broker
            .store()
            .coordinated_operation(stale.id)
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::OutcomeUnknown
    );
    let shown = broker.show_coordinated_operation(stale.id).unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::Required
    );
    assert!(!shown.reconciliation.automatic_retry_allowed);

    broker
        .reconcile_coordinated_operation(stale.id, false, "remote inspection found no change")
        .unwrap();
    let reconciled = broker.show_coordinated_operation(stale.id).unwrap();
    assert_eq!(
        reconciled.reconciliation.state,
        OperationReconciliationState::ReconciledFailed
    );
    assert_eq!(
        reconciled.reconciliation.operator_reason.as_deref(),
        Some("remote inspection found no change")
    );
    assert!(!reconciled.reconciliation.automatic_retry_allowed);
    let retry = broker
        .run_coordinated_operation(request(session.id, &["branch", "after-crash"]))
        .unwrap();
    assert!(retry.ok());
}

/// A pid that certainly belonged to a process which has exited.
fn exited_child_pid() -> i64 {
    let mut child = Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let pid = i64::from(child.id());
    assert!(child.wait().unwrap().success());
    pid
}

/// Bind the worktree root, without which broker open skips its recovery.
fn bind_worktree_root(broker: &mut Broker) {
    let root_setup = broker
        .start_worktree("bind root before operation recovery", None)
        .unwrap();
    broker.close(root_setup.id).unwrap();
    broker.cleanup(root_setup.id, false).unwrap();
}

/// Journal a write that was `running` when its broker process died.
fn record_interrupted_write(broker: &mut Broker, session_id: i64, command: &[&str]) -> i64 {
    let repository = format!("local:{}", broker.main_root().display());
    let command_json = serde_json::to_string(command).unwrap();
    let operation = broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id,
            provider: OperationProvider::Git,
            repository,
            scope: "repository".into(),
            effect: OperationEffect::Write,
            authorization_reason: Some("simulated interrupted operation".into()),
            command_json,
            pid: exited_child_pid(),
            host_operation_id: None,
            identity_provenance: OperationIdentityProvenance::LocalRepository,
        })
        .unwrap();
    broker
        .store()
        .transition_coordinated_operation(operation.id, OperationStatus::Running, None, None)
        .unwrap();
    operation.id
}

fn assert_auto_resolved_fetch(broker: &mut Broker, operation_id: i64) {
    let shown = broker.show_coordinated_operation(operation_id).unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::ReconciledFailed,
        "the journal row is kept and closed, not deleted"
    );
    assert!(!shown.reconciliation.write_blocked);
    assert_eq!(
        shown.reconciliation.source.as_deref(),
        Some("repeatable_fetch_auto_resolved")
    );
    let events = broker.store().events_after(0, i64::MAX).unwrap();
    let event = events
        .iter()
        .rev()
        .find(|event| event.kind == "operation.fetch_reconciled")
        .expect("auto-resolution is visible in the event log");
    let payload: serde_json::Value =
        serde_json::from_str(event.payload_json.as_deref().unwrap()).unwrap();
    assert_eq!(payload["operation_id"], operation_id);
    assert_eq!(payload["status"], "reconciled_failed");
    assert_eq!(
        payload["reconciliation_source"],
        "repeatable_fetch_auto_resolved"
    );
}

#[test]
fn interrupted_default_branch_fetch_does_not_block_another_sessions_write() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let fetching = add_worktree(tmp.path(), "fetching");
    let writing = add_worktree(tmp.path(), "writing");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let fetch_session = broker.adopt(&fetching, None).unwrap();
    let write_session = broker.adopt(&writing, None).unwrap();
    let fetch = record_interrupted_write(
        &mut broker,
        fetch_session.id,
        &[
            "git",
            "fetch",
            "origin",
            "refs/heads/main:refs/remotes/origin/main",
        ],
    );

    let report = broker
        .run_coordinated_operation(request(write_session.id, &["branch", "after-fetch"]))
        .expect("an interrupted fetch must not write-block another session");
    assert!(report.ok());
    assert_auto_resolved_fetch(&mut broker, fetch);
}

#[test]
fn interrupted_push_still_blocks_while_an_interrupted_fetch_does_not() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "pin-push");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    bind_worktree_root(&mut broker);
    let session = broker.adopt(&worktree, None).unwrap();
    // Each of these may have changed the remote, so each must stay a barrier.
    for command in [
        &["git", "push", "origin", "refs/heads/main:refs/heads/main"][..],
        &["git", "push", "--force", "origin", "main"],
        &["git", "push", "origin", "refs/tags/v1:refs/tags/v1"],
        &["git", "push", "origin", ":refs/heads/gone"],
        // A fetch outside the repeatable profile keeps today's handling.
        &["git", "fetch", "--prune", "origin"],
    ] {
        let stale = record_interrupted_write(&mut broker, session.id, command);
        let blocked = broker
            .run_coordinated_operation(request(session.id, &["branch", "after-push"]))
            .unwrap_err();
        assert!(
            matches!(
                blocked,
                BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }
                    if operation_id == stale
            ),
            "{command:?}: {blocked}"
        );
        let shown = broker.show_coordinated_operation(stale).unwrap();
        assert_eq!(
            shown.reconciliation.state,
            OperationReconciliationState::Required,
            "{command:?}"
        );
        assert!(shown.reconciliation.write_blocked);
        broker
            .reconcile_coordinated_operation(stale, false, "test inspected the remote")
            .unwrap();
    }
    // Reopening never auto-resolves a real write either.
    let stale = record_interrupted_write(
        &mut broker,
        session.id,
        &["git", "push", "origin", "refs/heads/main:refs/heads/main"],
    );
    drop(broker);
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let operation = broker
        .store()
        .coordinated_operation(stale)
        .unwrap()
        .unwrap();
    assert!(
        matches!(
            operation.status,
            OperationStatus::Running | OperationStatus::OutcomeUnknown
        ),
        "{:?}",
        operation.status
    );
    assert!(matches!(
        broker
            .run_coordinated_operation(request(session.id, &["branch", "after-reopen"]))
            .unwrap_err(),
        BrokerOpError::CoordinatedOperationBlocked { operation_id, .. } if operation_id == stale
    ));
}

#[test]
fn opening_the_broker_resolves_an_interrupted_fetch_without_another_write() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "fetch-open");
    let operation_id;
    {
        let mut broker = common::open_fixture_repository_broker(&tmp)
            .unwrap()
            .into_broker();
        bind_worktree_root(&mut broker);
        let session = broker.adopt(&worktree, None).unwrap();
        operation_id = record_interrupted_write(
            &mut broker,
            session.id,
            &[
                "git",
                "fetch",
                "origin",
                "refs/heads/main:refs/remotes/origin/main",
            ],
        );
    }
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    assert!(
        broker
            .store()
            .pending_coordinated_operations()
            .unwrap()
            .is_empty(),
        "no unresolved row is left to be reported as blocking"
    );
    assert_auto_resolved_fetch(&mut broker, operation_id);
}

#[test]
fn failed_fetch_is_failed_and_does_not_block_the_next_write() {
    let tmp = tempfile::tempdir().unwrap();
    let fixture = push_fixture(tmp.path(), "failed-fetch");
    let mut broker = fixture.broker;
    let mut fetch = exact_push_request(fixture.session_id, &fixture.worktree, &[]);
    fetch.args = [
        "fetch",
        "origin",
        "refs/heads/absent:refs/remotes/origin/absent",
    ]
    .iter()
    .map(|arg| (*arg).into())
    .collect();
    let report = broker.run_coordinated_operation(fetch).unwrap();
    assert!(!report.command_success, "the remote has no such branch");
    assert_eq!(report.operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["failure_class"], "repeatable_fetch_failed");
    assert!(report.unknown_outcome_recovery().is_none());
    let retry = broker
        .run_coordinated_operation(request(
            fixture.session_id,
            &["branch", "after-failed-fetch"],
        ))
        .unwrap();
    assert!(retry.ok());
}

#[test]
fn github_write_with_an_unreadable_file_argument_is_refused_before_journaling() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "gh-files");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    std::fs::write(worktree.join("empty.md"), "").unwrap();
    std::fs::create_dir(worktree.join("notes")).unwrap();
    for (args, flag) in [
        (
            &["issue", "comment", "1", "--body-file", "missing.md"][..],
            "--body-file",
        ),
        (&["pr", "create", "-F", "empty.md"], "-F"),
        (
            &["release", "create", "v1", "--notes-file=notes"],
            "--notes-file",
        ),
        (
            &["api", "repos/owner/repo/issues", "-F", "body=@missing.md"],
            "-F",
        ),
        (
            &["api", "--method", "POST", "graphql", "--input", "empty.md"],
            "--input",
        ),
    ] {
        let mut write = github_request(session.id, "owner/repo", args);
        write.declared_effect = None;
        write.scope = None;
        write.authorization_reason = Some("test file pre-validation".into());
        let error = broker.run_coordinated_operation(write).unwrap_err();
        assert!(
            matches!(error, BrokerOpError::InvalidCoordinatedOperation { .. }),
            "{args:?}: {error}"
        );
        let message = error.to_string();
        assert!(message.contains(flag), "{args:?}: {message}");
        assert!(message.contains("nothing was journaled"), "{message}");
    }
    assert!(broker.store().coordinated_operations().unwrap().is_empty());
}

#[test]
fn opening_the_broker_reaps_a_dead_prepared_operation_without_another_write() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "prepared-reap");
    let operation_id;
    {
        let mut broker = common::open_fixture_repository_broker(&tmp)
            .unwrap()
            .into_broker();
        let root_setup = broker
            .start_worktree("bind root before operation recovery", None)
            .unwrap();
        broker.close(root_setup.id).unwrap();
        broker.cleanup(root_setup.id, false).unwrap();
        let session = broker.adopt(&worktree, None).unwrap();
        let repository = format!("local:{}", broker.main_root().display());
        // A magic PID can belong to an unrelated process on a busy runner.
        // Record a child we actually waited for instead of assuming it is absent.
        let mut abandoned_child = Command::new("git")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let abandoned_pid = i64::from(abandoned_child.id());
        assert!(abandoned_child.wait().unwrap().success());
        operation_id = broker
            .store()
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id: session.id,
                provider: OperationProvider::Git,
                repository,
                scope: "repository".into(),
                effect: OperationEffect::Write,
                authorization_reason: Some("simulated abandoned admission".into()),
                command_json: r#"["git","branch","never-started"]"#.into(),
                pid: abandoned_pid,
                host_operation_id: None,
                identity_provenance: OperationIdentityProvenance::LocalRepository,
            })
            .unwrap()
            .id;
    }

    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let operation = broker
        .store()
        .coordinated_operation(operation_id)
        .unwrap()
        .unwrap();
    assert_eq!(operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["reason"], "abandoned_before_start");
    assert_eq!(details["reaped_by"], "broker_open");
}

#[test]
fn local_git_conflict_is_failed_without_remote_recovery_or_write_block() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "partial");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let report = broker
        .run_coordinated_operation(request(session.id, &["branch", "main"]))
        .unwrap();
    assert!(!report.command_success);
    assert_eq!(report.operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["failure_class"], "local_git_command_failed");
    assert_eq!(details["remote_contact"], "not_applicable");
    assert_eq!(details["recovery"], "inspect_or_abort_local_worktree_state");
    let stderr_tail = details["failure_output"]["stderr_tail"]
        .as_array()
        .expect("a failed local Git write keeps its stderr tail");
    assert!(
        stderr_tail.iter().any(|line| line
            .as_str()
            .is_some_and(|line| line.contains("already exists"))),
        "git's own refusal must survive: {stderr_tail:?}"
    );

    let shown = broker
        .show_coordinated_operation(report.operation.id)
        .unwrap();
    assert_eq!(
        shown.reconciliation.state,
        OperationReconciliationState::NotRequired
    );
    assert!(!shown.reconciliation.write_blocked);
    assert!(report.unknown_outcome_recovery().is_none());
    let retry = broker
        .run_coordinated_operation(request(session.id, &["branch", "after-nonzero"]))
        .unwrap();
    assert!(retry.ok());
}

#[test]
fn repository_write_lock_serializes_independent_process_clients() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree_a = add_worktree(tmp.path(), "lock-a");
    let worktree_b = add_worktree(tmp.path(), "lock-b");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session_a = broker.adopt(&worktree_a, None).unwrap();
    let session_b = broker.adopt(&worktree_b, None).unwrap();
    git(tmp.path(), &["config", "alias.pause", "!sleep 1"]);

    let root_a = tmp.path().to_path_buf();
    let root_b = root_a.clone();
    let run = |root: std::path::PathBuf, session_id| {
        std::thread::spawn(move || {
            let mut broker = common::open_fixture_repository_path_broker(&root)
                .unwrap()
                .into_broker();
            broker
                .run_coordinated_operation(CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Git,
                    repository: None,
                    resolved_target: None,
                    scope: Some("test:sleep".into()),
                    declared_effect: Some(OperationEffect::Write),
                    destructive_confirmed: false,
                    cross_session: None,
                    ref_write_acknowledged: false,
                    authorization_reason: Some("concurrency regression".into()),
                    args: vec!["pause".into()],
                })
                .unwrap()
        })
    };

    let started = Instant::now();
    let first = run(root_a, session_a.id);
    std::thread::sleep(Duration::from_millis(100));
    let second = run(root_b, session_b.id);
    assert!(first.join().unwrap().ok());
    assert!(second.join().unwrap().ok());
    assert!(
        started.elapsed() >= Duration::from_millis(1_800),
        "repository-wide writes should serialize: {:?}",
        started.elapsed()
    );
}

/// Issues #138 and #146: the repository lock exists to order remote mutations,
/// but `git push` runs `pre-push` inside its own process, so holding the lock
/// across the command holds it across a gate that can legitimately take tens of
/// minutes. Opting in runs that hook before the lock is taken.
#[cfg(unix)]
fn enable_hooks_outside_lock(repo: &Path) {
    let config = repo.join(".aethyme/config.toml");
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    std::fs::create_dir_all(repo.join(".aethyme")).unwrap();
    std::fs::write(
        &config,
        format!("{existing}\n[coordination]\nhooks_outside_lock = true\n"),
    )
    .unwrap();
}

/// Command-scope Git config in the caller's environment must not point the
/// pre-lock hook check at a different hooks directory than the real push.
#[cfg(unix)]
#[test]
fn inline_git_config_cannot_bypass_opted_in_pre_push_refusal() {
    let tmp = tempfile::tempdir().unwrap();
    let hostile_hooks_path = tmp.path().join("hostile-hooks");
    let output = Command::new(std::env::current_exe().unwrap())
        .args([
            "an_opted_in_pre_push_refusal_stops_before_the_lock",
            "--exact",
            "--nocapture",
        ])
        .env("GIT_CONFIG_COUNT", "1")
        .env("GIT_CONFIG_KEY_0", "core.hooksPath")
        .env("GIT_CONFIG_VALUE_0", hostile_hooks_path)
        .env_remove("GIT_CONFIG_PARAMETERS")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "the pre-push hook must still refuse when command-scope Git config overrides core.hooksPath; stdout: {}; stderr: {}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A hook that refuses must stop the push before the lock is taken, so no other
/// session waits on a gate that was going to refuse anyway.
#[cfg(unix)]
#[test]
fn an_opted_in_pre_push_refusal_stops_before_the_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "hooks-outside");
    let repo = fixture.broker.main_root().to_path_buf();
    enable_hooks_outside_lock(&repo);
    install_pre_push_hook(
        &repo,
        "#!/bin/sh\nprintf 'gate refused\\nTO\\230x\\234KEN=prelock-c1-secret\\nTO\u{e0100}KEN=prelock-variation-secret\\nTO\\nKEN=ansi-newline-secret\\nBearer\u{200b}prelock-bearer-secret\\n' >&2\nexit 1\n",
    );
    commit_push_fixture(&fixture, "work\n");

    let error = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .expect_err("a refusing pre-push hook must refuse the operation");
    let rendered = error.to_string();
    assert!(
        rendered.contains("pre-push hook refused this push before the lock"),
        "{rendered}"
    );
    assert!(
        rendered.contains("gate refused"),
        "the hook's own output must survive: {rendered}"
    );
    assert!(!rendered.contains("ansi-newline-secret"));
    assert!(!rendered.contains("prelock-c1-secret"));
    assert!(!rendered.contains("prelock-variation-secret"));
    assert!(!rendered.contains("prelock-bearer-secret"));
    let operation = fixture
        .broker
        .store()
        .coordinated_operations()
        .unwrap()
        .pop()
        .expect("the pre-push refusal remains in operation history");
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert!(
        details["failure_output"]["stderr_tail"]
            .as_array()
            .is_some_and(|tail| tail
                .iter()
                .any(|line| line.as_str() == Some("gate refused"))),
        "the pre-lock history must retain the hook's stderr: {details}"
    );
    let details_text = details.to_string();
    assert!(!details_text.contains("ansi-newline-secret"));
    assert!(!details_text.contains("prelock-c1-secret"));
    assert!(!details_text.contains("prelock-variation-secret"));
    assert!(!details_text.contains("prelock-bearer-secret"));
}

/// The durable operation row must retain the local hook's actionable stderr,
/// not just the provider exit code and remote-contact classification.
#[cfg(unix)]
#[test]
fn a_local_pre_push_failure_is_preserved_in_operation_details() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "hook-stderr-details");
    let repo = fixture.broker.main_root().to_path_buf();
    install_pre_push_hook(
        &repo,
        "#!/bin/sh\nprintf 'local gate refused: missing generated fixture\\nTO\\230x\\234KEN=ansi-c1-sos-secret\\nTOKEN=ghp_example_secret_not_real\\n' >&2\nexit 1\n",
    );
    commit_push_fixture(&fixture, "work\n");

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .expect("a provider refusal is a recorded operation outcome");
    assert!(!report.ok(), "the failing local hook must refuse the push");
    let shown = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .expect("operation history can be read back");
    let details_text = shown.operation.details_json.as_deref().unwrap();
    assert!(!details_text.contains("ansi-c1-sos-secret"));
    assert!(!details_text.contains("ghp_example_secret_not_real"));
    let details: serde_json::Value = serde_json::from_str(details_text).unwrap();
    let stderr_tail = details["failure_output"]["stderr_tail"]
        .as_array()
        .expect("the operation history includes a bounded stderr tail");
    assert!(
        stderr_tail
            .iter()
            .any(|line| line.as_str() == Some("local gate refused: missing generated fixture")),
        "the actionable hook diagnostic must survive: {stderr_tail:?}"
    );
    assert!(stderr_tail.len() <= 12);
    assert!(stderr_tail.iter().all(|line| {
        line.as_str()
            .is_some_and(|line| line.chars().count() <= 257)
    }));
}

/// The complete queue timeout includes preparation before the repository lock.
/// A slow opted-in pre-push hook must settle its prepared journal row instead
/// of waiting forever before the lock is even attempted (#219).
#[cfg(unix)]
#[test]
fn a_slow_pre_lock_hook_exhausts_the_queue_timeout_and_settles_the_row() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "hooks-timeout");
    let repo = fixture.broker.main_root().to_path_buf();
    enable_hooks_outside_lock(&repo);
    install_pre_push_hook(&repo, "#!/bin/sh\nsleep 5\nexit 0\n");
    // The hook has a budget of its own, separate from the queue budget.
    let config = repo.join(".aethyme/config.toml");
    let existing = std::fs::read_to_string(&config).unwrap();
    std::fs::write(
        &config,
        existing.replace(
            "hooks_outside_lock = true\n",
            "hooks_outside_lock = true\npre_push_hook_budget_seconds = 1\n",
        ),
    )
    .unwrap();
    commit_push_fixture(&fixture, "pre-lock timeout\n");

    let started = Instant::now();
    let error = fixture
        .broker
        .run_coordinated_operation_with_wait(
            exact_push_request(
                fixture.session_id,
                &fixture.worktree,
                &["HEAD:refs/heads/main"],
            ),
            QueueWait::Seconds(1),
        )
        .unwrap_err();
    assert!(
        started.elapsed() < Duration::from_secs(5),
        "pre-lock timeout returned too late: {:?}",
        started.elapsed()
    );
    match error {
        BrokerOpError::AdmissionTimedOut { stage, .. } => {
            assert_eq!(stage, "running the pre-push dry run");
        }
        other => panic!("expected pre-lock admission timeout, got {other:?}"),
    }
    let operation = fixture
        .broker
        .store()
        .coordinated_operations()
        .unwrap()
        .into_iter()
        .last()
        .expect("the timed-out admission must leave a journal row");
    assert_eq!(operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["reason"], "admission_timed_out");
}

/// The opted-in path must still push successfully, and must not run the hook a
/// second time under the lock -- doubling the cost is what the opt-in avoids.
#[cfg(unix)]
#[test]
fn an_opted_in_push_runs_its_hook_once_and_succeeds() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "hooks-once");
    let repo = fixture.broker.main_root().to_path_buf();
    enable_hooks_outside_lock(&repo);
    let counter = tmp.path().join("hook-runs");
    install_pre_push_hook(
        &repo,
        &format!(
            "#!/bin/sh\nprintf 'x' >> {}\nexit 0\n",
            shell_path(&counter)
        ),
    );
    let head = commit_push_fixture(&fixture, "work\n");

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(report.ok(), "opted-in push must succeed: {report:?}");
    assert_eq!(
        git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]),
        head,
        "the remote must have advanced"
    );
    let runs = std::fs::read_to_string(&counter).unwrap_or_default();
    assert_eq!(
        runs.len(),
        1,
        "the hook must run exactly once, in the dry run: {runs:?}"
    );
}

/// Default off: without opting in, the hook runs inside the push as before.
#[cfg(unix)]
#[test]
fn without_opting_in_the_hook_still_runs_inside_the_push() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "hooks-default");
    let repo = fixture.broker.main_root().to_path_buf();
    let counter = tmp.path().join("hook-runs");
    install_pre_push_hook(
        &repo,
        &format!(
            "#!/bin/sh\nprintf 'x' >> {}\nexit 0\n",
            shell_path(&counter)
        ),
    );
    commit_push_fixture(&fixture, "work\n");

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(report.ok());
    assert_eq!(
        std::fs::read_to_string(&counter).unwrap_or_default().len(),
        1,
        "the default path runs the hook once, inside the push"
    );
}

/// A hook that appends `<AETHYME_PUSH_KIND>|<AETHYME_PUSH_REFS with newlines as ,>`
/// for every run, so a test sees both how often it ran and what it was told.
#[cfg(unix)]
fn install_push_kind_recording_hook(repo: &Path, log: &Path) {
    install_pre_push_hook(
        repo,
        &format!(
            "#!/bin/sh\nprintf '%s|%s\\n' \"${{AETHYME_PUSH_KIND-unset}}\" \"$(printf '%s' \"${{AETHYME_PUSH_REFS-}}\" | tr '\\n' ',')\" >> {}\nexit 0\n",
            shell_path(log)
        ),
    );
}

/// Issue #264: deleting a branch must not cost a pre-push verification run. With
/// hooks run outside the lock, the broker skips its own dry run for a
/// delete-only push; the repository's hook still runs once, inside the push --
/// the broker never bypasses it -- and is told the push is `delete-only` so it
/// can short-circuit instead of falling back to its full suite.
#[cfg(unix)]
#[test]
fn a_delete_only_push_skips_the_dry_run_and_tells_the_hook() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "delete-only");
    let repo = fixture.broker.main_root().to_path_buf();
    git(&repo, &["push", "-q", "origin", "main:refs/heads/feature"]);
    enable_hooks_outside_lock(&repo);
    let log = tmp.path().join("hook-env");
    install_push_kind_recording_hook(&repo, &log);

    let mut request = exact_push_request(
        fixture.session_id,
        &fixture.worktree,
        &["--delete", "feature"],
    );
    request.destructive_confirmed = true;
    let report = fixture.broker.run_coordinated_operation(request).unwrap();
    assert!(report.ok(), "delete-only push must succeed: {report:?}");
    assert!(
        Command::new("git")
            .args(["rev-parse", "--verify", "-q", "refs/heads/feature"])
            .current_dir(&fixture.remote)
            .output()
            .unwrap()
            .stdout
            .is_empty(),
        "the remote branch must be gone"
    );
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "delete-only|feature\n",
        "the hook runs exactly once, inside the push, told it is delete-only"
    );
}

/// An ordinary push is still verified, and its hook is told it is an `update`.
#[cfg(unix)]
#[test]
fn an_update_push_tells_the_hook_it_is_an_update() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "update-kind");
    let repo = fixture.broker.main_root().to_path_buf();
    let log = tmp.path().join("hook-env");
    install_push_kind_recording_hook(&repo, &log);
    commit_push_fixture(&fixture, "work\n");

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/main"],
        ))
        .unwrap();
    assert!(report.ok(), "{report:?}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "update|HEAD:refs/heads/main\n"
    );
}

/// Deleting one ref while updating another is `mixed`: the push still sends
/// content, so its hook verifies exactly as before.
#[cfg(unix)]
#[test]
fn a_mixed_push_is_verified_and_tells_the_hook_it_is_mixed() {
    let tmp = shell_fixture_tempdir();
    let mut fixture = push_fixture(tmp.path(), "mixed-kind");
    let repo = fixture.broker.main_root().to_path_buf();
    git(&repo, &["push", "-q", "origin", "main:refs/heads/old"]);
    let log = tmp.path().join("hook-env");
    install_push_kind_recording_hook(&repo, &log);
    commit_push_fixture(&fixture, "work\n");

    let mut request = exact_push_request(
        fixture.session_id,
        &fixture.worktree,
        &["HEAD:refs/heads/main", ":refs/heads/old"],
    );
    request.destructive_confirmed = true;
    let report = fixture.broker.run_coordinated_operation(request).unwrap();
    assert!(report.ok(), "{report:?}");
    assert_eq!(
        std::fs::read_to_string(&log).unwrap(),
        "mixed|HEAD:refs/heads/main,:refs/heads/old\n",
        "a mixed push runs its hook once, told it is mixed"
    );
}

/// A caller parked behind a wedged operation is inside a command that never
/// returns, so it cannot report its own wait. The one notice it printed went to
/// stderr before it hung. Status is the only surface another agent can reach,
/// and until #147 it carried no coordinated operations at all -- while offering
/// a `queue` field meaning the merge queue, which a reporter read as
/// authoritative and concluded nothing was pending.
#[test]
fn status_names_the_holder_and_who_is_parked_behind_it() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "wedged");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let repository = format!("local:{}", broker.main_root().display());

    let new_operation = |scope: &str, command: &str| NewCoordinatedOperation {
        session_id: session.id,
        provider: OperationProvider::Git,
        repository: repository.clone(),
        scope: scope.into(),
        effect: OperationEffect::Write,
        authorization_reason: Some("test".into()),
        command_json: command.into(),
        pid: 999_999,
        host_operation_id: None,
        identity_provenance: aethyme_broker::OperationIdentityProvenance::LocalRepository,
    };

    let holder = broker
        .store()
        .create_coordinated_operation(&new_operation("repository", r#"["git","push"]"#))
        .unwrap();
    let liveness = serde_json::json!({
        "operation_liveness": {
            "schema_version": 1,
            "phase": "quality",
            "progress": "gate 3 of 7",
            "heartbeat_at": holder.created_at,
            "progress_at": holder.created_at - 61_000,
        }
    });
    broker
        .store()
        .transition_coordinated_operation(
            holder.id,
            OperationStatus::Running,
            None,
            Some(&liveness.to_string()),
        )
        .unwrap();
    let parked = broker
        .store()
        .create_coordinated_operation(&new_operation("issues/1/comments", r#"["gh","api"]"#))
        .unwrap();

    // Elapsed is measured against the stored record, so the clock must be
    // anchored to it rather than to an arbitrary constant.
    let now_ms = holder.created_at + 47 * 60 * 1_000;
    let status = broker.status(now_ms).unwrap();

    // The merge queue is a different question; answering it is what misled the
    // reporter, so the two must not be conflated.
    assert!(
        status.queue.is_empty(),
        "merge queue must stay empty; this is a coordinated-operation wait"
    );

    let reported: Vec<_> = status
        .coordinated_operations
        .iter()
        .map(|operation| (operation.id, operation.holding_lock, operation.blocked_by))
        .collect();
    assert_eq!(
        reported,
        vec![(holder.id, true, None), (parked.id, false, Some(holder.id))],
        "status must name the holder and attribute the parked operation to it"
    );

    let held = status
        .coordinated_operations
        .iter()
        .find(|operation| operation.id == holder.id)
        .unwrap();
    assert_eq!(
        held.elapsed_seconds,
        47 * 60,
        "the hold duration is the number that makes a wedge judgeable"
    );
    assert_eq!(held.liveness.state, "progress_stale");
    assert!(
        status
            .advice
            .iter()
            .any(|advice| advice.id == "coordination.operation-stalled")
    );
}

/// A local Git command and a remote one describe the same repository, so they
/// must be journaled under the same key. Before issue #166 a local `tag` under
/// `--repo Owner/Repo` was journaled verbatim while the `push` that published
/// that tag resolved `github.com/owner/repo`, and no comparison keyed on
/// `repository` could relate the two.
#[test]
fn local_and_remote_git_operations_share_one_repository_key() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "one-key");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let mut remote = request(session.id, &["ls-remote", "--get-url", "origin"]);
    remote.repository = Some("Owner/Repo".into());
    let remote_key = broker
        .run_coordinated_operation(remote)
        .unwrap()
        .operation
        .repository;

    let mut asserted = request(session.id, &["tag", "--list"]);
    asserted.repository = Some("Owner/Repo".into());
    asserted.declared_effect = Some(OperationEffect::Read);
    asserted.scope = Some("refs".into());
    let asserted_key = broker
        .run_coordinated_operation(asserted)
        .unwrap()
        .operation
        .repository;

    let mut bare = request(session.id, &["tag", "--list"]);
    bare.declared_effect = Some(OperationEffect::Read);
    bare.scope = Some("refs".into());
    let bare_key = broker
        .run_coordinated_operation(bare)
        .unwrap()
        .operation
        .repository;

    assert_eq!(remote_key, "github.com/owner/repo");
    assert_eq!(asserted_key, remote_key);
    assert_eq!(bare_key, remote_key);
}

/// The head-of-line check matches `repository` exactly, so sharing a key is
/// what makes it fail closed: a local write left unreconciled must block a
/// later remote write on the same repository (issue #166).
#[test]
fn an_unreconciled_local_write_blocks_a_later_remote_write() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "blocks");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    // A local write, journaled under whatever key the broker computes for it.
    let mut local = request(session.id, &["tag", "wedged"]);
    local.repository = Some("Owner/Repo".into());
    local.declared_effect = Some(OperationEffect::Write);
    local.scope = Some("refs".into());
    let wedged = broker.run_coordinated_operation(local).unwrap().operation;

    // Strand it the way a crash between start and outcome would.
    broker
        .store()
        .transition_coordinated_operation(wedged.id, OperationStatus::OutcomeUnknown, None, None)
        .unwrap();

    let mut later = request(session.id, &["ls-remote", "--get-url", "origin"]);
    later.repository = Some("Owner/Repo".into());
    later.declared_effect = Some(OperationEffect::Write);
    later.scope = Some("refs".into());

    match broker.run_coordinated_operation(later) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, wedged.id);
        }
        other => panic!("remote write was not blocked by {}: {other:?}", wedged.id),
    }
}

/// `--repo` on a local command is an assertion, not a free-form label. Accepting
/// one that contradicts the checkout would journal the operation under a key
/// nothing else uses (issue #166).
#[test]
fn a_local_command_refuses_a_repository_assertion_that_contradicts_origin() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "mismatch");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let mut command = request(session.id, &["tag", "--list"]);
    command.repository = Some("Other/Elsewhere".into());
    command.declared_effect = Some(OperationEffect::Read);
    command.scope = Some("refs".into());

    let error = broker.run_coordinated_operation(command).unwrap_err();
    assert!(
        matches!(error, BrokerOpError::SessionRepositoryMismatch { .. }),
        "unexpected error: {error:?}"
    );
}

/// A checkout with no resolvable remote keeps working. Nothing can collide with
/// its key, because no remote operation can resolve there either (issue #166).
#[test]
fn a_checkout_without_a_remote_falls_back_to_a_local_key() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    let worktree = add_worktree(tmp.path(), "no-remote");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();

    let mut command = request(session.id, &["tag", "--list"]);
    command.declared_effect = Some(OperationEffect::Read);
    command.scope = Some("refs".into());

    let report = broker.run_coordinated_operation(command).unwrap();
    assert!(report.operation.repository.starts_with("local:"));
}

/// Issue #181. A comment or review write takes about a second of real work but
/// was classified `scope: repository`, so it queued behind every unrelated
/// push and rebase on the same repository — measured waits of 4.5 and 17
/// minutes for a POST whose service time was 1046 ms.
///
/// These tests assert the coordination consequence rather than the timing: two
/// operations block each other exactly when they share a lock key. They wedge
/// records directly instead of running the commands, because a real
/// `gh pr comment` from a test would post to a live repository.
fn canonical_github_key(broker: &mut Broker, session_id: i64) -> String {
    broker
        .run_coordinated_operation(github_request(session_id, "Owner/Repo", &["--version"]))
        .unwrap()
        .operation
        .repository
}

/// Strand an operation the way a crash between start and outcome would.
fn wedge(broker: &mut Broker, session_id: i64, repository: &str, args: &[&str]) -> i64 {
    let command: Vec<String> = std::iter::once("gh".to_string())
        .chain(args.iter().map(|arg| (*arg).to_string()))
        .collect();
    let operation = broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id,
            provider: OperationProvider::Github,
            repository: repository.into(),
            scope: "wedged".into(),
            effect: OperationEffect::Write,
            authorization_reason: Some("regression fixture".into()),
            command_json: serde_json::to_string(&command).unwrap(),
            pid: i64::from(std::process::id()),
            host_operation_id: None,
            identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
        })
        .unwrap();
    broker
        .store()
        .transition_coordinated_operation(operation.id, OperationStatus::OutcomeUnknown, None, None)
        .unwrap();
    operation.id
}

/// An unknown-outcome comment write leaves no ref ambiguous, so it must
/// write-block its own thread and nothing else. Before this, it blocked every
/// write in the repository.
#[test]
fn a_wedged_comment_write_does_not_block_a_ref_scoped_operation() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "comment-scope");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let repository = canonical_github_key(&mut broker, session.id);

    wedge(
        &mut broker,
        session.id,
        &repository,
        &["pr", "comment", "7", "--body", "[REDACTED]"],
    );

    // A local ref write shares the same canonical repository key but a
    // different lock key, so it proceeds.
    let mut tag = request(session.id, &["tag", "unblocked"]);
    tag.repository = Some("Owner/Repo".into());
    tag.declared_effect = Some(OperationEffect::Write);
    match broker.run_coordinated_operation(tag) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            panic!("a wedged comment write blocked a ref operation ({operation_id})")
        }
        Err(other) => panic!("unexpected refusal: {other:?}"),
        Ok(report) => assert!(report.ok()),
    }
}

/// The other direction, and the one the issue measured: a long ref-scoped
/// operation must not park a comment write behind it. Both a wedged push and a
/// wedged comment are present, and the comment write must be stopped by the
/// comment — naming the push would mean it had serialised on ref work.
#[test]
fn a_ref_scoped_block_is_invisible_to_a_comment_write_on_its_own_thread() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "both-wedged");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let repository = canonical_github_key(&mut broker, session.id);

    let ref_scoped = wedge(&mut broker, session.id, &repository, &["pr", "merge", "7"]);
    let same_thread = wedge(
        &mut broker,
        session.id,
        &repository,
        &["pr", "comment", "7", "--body", "[REDACTED]"],
    );

    let mut comment = github_request(
        session.id,
        "Owner/Repo",
        &["pr", "comment", "7", "--body", "second"],
    );
    comment.scope = None;
    comment.declared_effect = Some(OperationEffect::Write);
    comment.authorization_reason = Some("regression".into());

    match broker.run_coordinated_operation(comment) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(
                operation_id, same_thread,
                "a comment write must serialise on its own thread, not on the \
                 ref-scoped operation {ref_scoped}"
            );
        }
        other => panic!("two writes to one comment thread must still serialise: {other:?}"),
    }
}

/// A successful push states what it sent. The planner already resolved this to
/// answer "did the push send what the dry run inspected"; reporting it is what
/// makes a refspec that resolved to an unintended commit visible at the push
/// rather than later from CI metadata (#269).
#[test]
fn a_successful_push_reports_the_commit_it_sent() {
    let tmp = tempfile::tempdir().unwrap();
    let fixture = push_fixture(tmp.path(), "reports-what-it-sent");
    let head = commit_push_fixture(&fixture, "reported\n");
    let mut fixture = fixture;

    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/reported"],
        ))
        .unwrap();

    assert!(report.ok(), "{report:#?}");
    assert_eq!(
        report.pushed_refs.len(),
        1,
        "one refspec should yield one reported destination: {report:#?}"
    );
    assert_eq!(report.pushed_refs[0].proposed_sha, head);
    assert_eq!(report.pushed_refs[0].destination_ref, "refs/heads/reported");
}

#[cfg(unix)]
#[test]
fn exact_push_inspection_refuses_a_changed_remote_repository() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "push-inspect-identity");
    commit_push_fixture(&fixture, "identity inspection\n");
    write_executable(
        &fixture.remote.join("hooks/update"),
        "#!/bin/sh\nif [ \"$1\" = 'refs/heads/rejected' ]; then exit 1; fi\nexit 0\n",
    );
    let report = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &["HEAD:refs/heads/accepted", "HEAD:refs/heads/rejected"],
        ))
        .unwrap();
    assert_eq!(report.operation.status, OperationStatus::OutcomeUnknown);
    let original = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap()
        .operation;
    let other = tmp.path().join("different-remote.git");
    git(
        tmp.path(),
        &["init", "--bare", "-q", other.to_str().unwrap()],
    );
    git(
        &fixture.worktree,
        &["remote", "set-url", "origin", other.to_str().unwrap()],
    );
    assert!(
        fixture
            .broker
            .inspect_coordinated_push_operation(report.operation.id, "inspect original push")
            .is_err()
    );
    let current = fixture
        .broker
        .show_coordinated_operation(report.operation.id)
        .unwrap()
        .operation;
    assert_eq!(
        serde_json::to_value(current).unwrap(),
        serde_json::to_value(original).unwrap()
    );
}
/// The opt-in hook decision and the provider write must stay bound to the same
/// source object. A hook moves the source ref after the dry run selected it;
/// the broker must refuse the now-stale named ref instead of pushing its new
/// value with the hook skipped.
#[cfg(unix)]
#[test]
fn opted_in_pre_push_refuses_source_ref_moved_during_dry_run() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "hooks-pin");
    let repo = fixture.broker.main_root().to_path_buf();
    enable_hooks_outside_lock(&repo);

    let source_ref = "refs/heads/agent/hooks-pin";
    let inspected = commit_push_fixture(&fixture, "hook inspected commit\n");
    let tree = git_output(
        &fixture.worktree,
        &["rev-parse", &format!("{inspected}^{{tree}}")],
    );
    let later = git_output(
        &fixture.worktree,
        &["commit-tree", &tree, "-p", &inspected, "-m", "later commit"],
    );
    git(
        &fixture.worktree,
        &["update-ref", "refs/heads/other", &later],
    );
    let remote_before = git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]);

    // From this worktree, ../../../ is the repository root. The hook records
    // Git's actual local SHA and then moves the branch using an expected-old
    // value, so the race point is deterministic and cannot overwrite another
    // writer's unrelated branch update.
    let hook = format!(
        "#!/bin/sh\nset -eu\nwhile read local_ref local_sha remote_ref remote_sha; do\n  printf '%s\\n' \"$local_sha\" > ../../../hook-seen\ndone\ngit update-ref refs/heads/agent/hooks-pin {later} {inspected}\n"
    );
    install_pre_push_hook(&repo, &hook);

    let refspec = format!("{source_ref}:refs/heads/main");
    let error = fixture
        .broker
        .run_coordinated_operation(exact_push_request(
            fixture.session_id,
            &fixture.worktree,
            &[&refspec],
        ))
        .expect_err("the stale source ref must refuse before the provider push");
    assert!(
        error
            .to_string()
            .contains("a local ref moved between the pre-push hook and acquiring the lock"),
        "expected the final original-ref revalidation to refuse: {error}"
    );
    assert_eq!(
        std::fs::read_to_string(repo.join("hook-seen"))
            .unwrap()
            .trim(),
        inspected,
        "the hook must have received the same source object captured before it ran"
    );
    assert_eq!(
        git_output(&fixture.worktree, &["rev-parse", source_ref]),
        later,
        "the hook's expected-old update moved the source ref"
    );
    assert_eq!(
        git_output(&fixture.remote, &["rev-parse", "refs/heads/main"]),
        remote_before,
        "the provider must not publish the post-hook ref value"
    );
}

#[cfg(unix)]
#[test]
fn ambiguous_remote_identity_refuses_wide_and_scoped_writes_before_journaling() {
    let tmp = tempfile::tempdir().unwrap();
    let mut fixture = push_fixture(tmp.path(), "reserved-identity");
    let renamed_remote = tmp.path().join("remote::git-ref/refs/heads/main.git");
    std::fs::create_dir_all(renamed_remote.parent().unwrap()).unwrap();
    std::fs::rename(&fixture.remote, &renamed_remote).unwrap();
    git(
        &fixture.worktree,
        &[
            "remote",
            "set-url",
            "origin",
            renamed_remote.to_str().unwrap(),
        ],
    );
    let target = GitRepo::discover(&fixture.worktree)
        .unwrap()
        .resolve_remote_target("origin", None)
        .unwrap();
    assert!(target.coordination_key.contains("::git-ref/"));
    let operations_before = fixture
        .broker
        .store()
        .coordinated_operations()
        .unwrap()
        .len();
    let host_database = common::fixture_host_state_dir(tmp.path()).join("host-operations.db");
    let host_rows = || {
        if !host_database.exists() {
            return 0_i64;
        }
        rusqlite::Connection::open(&host_database)
            .unwrap()
            .query_row("SELECT count(*) FROM host_operations", [], |row| {
                row.get::<_, i64>(0)
            })
            .unwrap()
    };
    let host_rows_before = host_rows();
    let wide = exact_push_request(
        fixture.session_id,
        &fixture.worktree,
        &["HEAD:refs/heads/main"],
    );
    let mut scoped = request(
        fixture.session_id,
        &[
            "fetch",
            "--atomic",
            "--no-tags",
            "--no-write-fetch-head",
            "--no-recurse-submodules",
            "--no-auto-maintenance",
            "--no-write-commit-graph",
            "--no-prune",
            "--no-prune-tags",
            "--refmap=",
            "--",
            "origin",
            "refs/heads/main:refs/remotes/origin/main",
        ],
    );
    scoped.resolved_target = Some(target);
    for command in [wide, scoped] {
        let error = fixture
            .broker
            .run_coordinated_operation(command)
            .unwrap_err();
        assert!(
            error.to_string().contains("reserved coordination marker"),
            "{error}"
        );
        assert_eq!(
            fixture
                .broker
                .store()
                .coordinated_operations()
                .unwrap()
                .len(),
            operations_before
        );
        assert_eq!(host_rows(), host_rows_before);
    }
}

/// Session-branch lanes. A commit confined to its session's own worktree and
/// branch, and a strict push of a session branch, hold only that branch's lane
/// (plus the shared compatibility lanes), so a slow hook in one session does
/// not stall another session's push. Every test here is ordered by files the
/// test controls and by `QueueWait::Refuse`, never by elapsed time: an
/// operation that would have to wait fails immediately with
/// `CoordinatedLockBusy`.
#[cfg(unix)]
struct LaneFixture {
    storage: common::FixtureRepository,
    remote: std::path::PathBuf,
    broker: Broker,
    worktrees: Vec<std::path::PathBuf>,
    sessions: Vec<i64>,
    branches: Vec<String>,
}

#[cfg(unix)]
impl LaneFixture {
    fn new(names: &[&str]) -> Self {
        let storage = common::FixtureRepository::new();
        let repo = storage.path().to_path_buf();
        init_repo(&repo);
        git(&repo, &["config", "user.name", "t"]);
        git(&repo, &["config", "user.email", "t@t"]);
        let remote = storage.owner_path().join("remote.git");
        git(
            storage.owner_path(),
            &["init", "--bare", "-q", remote.to_str().unwrap()],
        );
        git(
            &repo,
            &["remote", "add", "origin", remote.to_str().unwrap()],
        );
        git(&repo, &["push", "-q", "origin", "main"]);
        let worktrees: Vec<_> = names.iter().map(|name| add_worktree(&repo, name)).collect();
        let mut broker = common::open_fixture_repository_broker(&storage)
            .unwrap()
            .into_broker();
        let adopted: Vec<_> = worktrees
            .iter()
            .map(|worktree| broker.adopt(worktree, None).unwrap())
            .collect();
        Self {
            storage,
            remote,
            broker,
            worktrees,
            sessions: adopted.iter().map(|session| session.id).collect(),
            branches: adopted.into_iter().map(|session| session.branch).collect(),
        }
    }

    fn repo(&self) -> &Path {
        self.storage.path()
    }

    fn hooks(&self) -> std::path::PathBuf {
        let hooks = self.repo().join(".aethyme/test-hooks");
        std::fs::create_dir_all(&hooks).unwrap();
        let hooks = hooks.canonicalize().unwrap();
        git(
            self.repo(),
            &["config", "core.hooksPath", hooks.to_str().unwrap()],
        );
        hooks
    }

    fn opt_out(&self) {
        let config = self.repo().join(".aethyme/config.toml");
        let existing = std::fs::read_to_string(&config).unwrap_or_default();
        std::fs::write(
            &config,
            format!("{existing}\n[coordination]\nsession_hooks_hold_repository_lock = true\n"),
        )
        .unwrap();
    }

    fn stage(&self, index: usize, contents: &str) {
        let worktree = &self.worktrees[index];
        std::fs::write(worktree.join("tracked.txt"), contents).unwrap();
        git(worktree, &["add", "tracked.txt"]);
    }

    /// Commit with plain Git, outside the broker, and return the new head.
    fn commit_plain(&self, index: usize, contents: &str) -> String {
        self.stage(index, contents);
        let worktree = &self.worktrees[index];
        git(worktree, &["commit", "-qm", contents.trim()]);
        git_output(worktree, &["rev-parse", "HEAD"])
    }

    fn branch(&self, index: usize) -> String {
        self.branches[index].clone()
    }

    fn strict_push(&self, index: usize, sha: &str, branch: &str) -> CoordinatedCommand {
        let refspec = format!("{sha}:refs/heads/{branch}");
        let mut command = request(
            self.sessions[index],
            &[
                "push",
                "--no-follow-tags",
                "--porcelain",
                "--",
                "origin",
                &refspec,
            ],
        );
        command.resolved_target = Some(
            GitRepo::discover(&self.worktrees[index])
                .unwrap()
                .resolve_remote_target("origin", None)
                .unwrap(),
        );
        command
    }

    /// Run `command` through a second broker handle on its own thread, the way
    /// a concurrent session's process would.
    fn spawn(
        &self,
        command: CoordinatedCommand,
    ) -> std::thread::JoinHandle<Result<aethyme_broker::CoordinatedOperationReport, BrokerOpError>>
    {
        let repo = self.repo().to_path_buf();
        std::thread::spawn(move || {
            let mut broker = common::open_fixture_repository_path_broker(&repo)
                .unwrap()
                .into_broker();
            broker.run_coordinated_operation(command)
        })
    }

    fn try_now(
        &mut self,
        command: CoordinatedCommand,
    ) -> Result<aethyme_broker::CoordinatedOperationReport, BrokerOpError> {
        self.broker
            .run_coordinated_operation_with_wait(command, QueueWait::Refuse)
    }

    fn operation_with_scope(&mut self, scope: &str) -> aethyme_broker::CoordinatedOperation {
        self.broker
            .store()
            .coordinated_operations()
            .unwrap()
            .into_iter()
            .rev()
            .find(|operation| operation.scope == scope)
            .unwrap_or_else(|| panic!("no operation journaled with scope {scope}"))
    }
}

/// A hook that blocks only in the worktree whose path contains `marker`, until
/// the test creates the release file. Dropping the gate releases it, so a
/// failed assertion cannot leave a hook (and its thread) waiting.
#[cfg(unix)]
struct HookGate {
    started: std::path::PathBuf,
    release: std::path::PathBuf,
}

#[cfg(unix)]
impl HookGate {
    fn install(hooks: &Path, hook: &str, marker: &str) -> Self {
        let started = hooks.join(format!("{hook}.started"));
        let release = hooks.join(format!("{hook}.release"));
        write_executable(
            &hooks.join(hook),
            &format!(
                "#!/bin/sh\ncase \"$PWD\" in\n  *{marker}*)\n    : > {started}\n    i=0\n    \
                 while [ ! -f {release} ] && [ \"$i\" -lt 12000 ]; do sleep 0.05; i=$((i+1)); done\n    \
                 ;;\nesac\nexit 0\n",
                started = shell_path(&started),
                release = shell_path(&release),
            ),
        );
        Self { started, release }
    }

    /// Wait for the hook to be running. The bound only turns a hang into a
    /// failure; a passing run never approaches it.
    fn wait_started(&self) {
        let deadline = Instant::now() + Duration::from_secs(300);
        while !self.started.exists() {
            assert!(Instant::now() < deadline, "the gated hook never started");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn release(&self) {
        std::fs::write(&self.release, "").unwrap();
    }
}

#[cfg(unix)]
impl Drop for HookGate {
    fn drop(&mut self) {
        std::fs::write(&self.release, "").ok();
    }
}

#[cfg(unix)]
fn assert_lock_busy(
    result: Result<aethyme_broker::CoordinatedOperationReport, BrokerOpError>,
    what: &str,
) {
    match result {
        Err(BrokerOpError::CoordinatedLockBusy { .. }) => {}
        other => panic!("{what} must wait for the held lane: {other:?}"),
    }
}

/// The measured stall: a commit's pre-commit hook held the repository lane for
/// up to 161 s, and every other session's push queued behind it.
#[cfg(unix)]
#[test]
fn a_session_commit_hook_does_not_hold_another_sessions_push() {
    let mut fx = LaneFixture::new(&["commit-held", "push-free"]);
    let gate = HookGate::install(&fx.hooks(), "pre-commit", "commit-held");
    let held_branch = fx.branch(0);
    let free_branch = fx.branch(1);
    let held_base = git_output(&fx.worktrees[0], &["rev-parse", "HEAD"]);
    fx.stage(0, "held\n");
    let committing = fx.spawn(request(fx.sessions[0], &["commit", "-qm", "held"]));
    gate.wait_started();

    let sha = fx.commit_plain(1, "free\n");
    let push = fx.strict_push(1, &sha, &free_branch);
    let pushed = fx.try_now(push);
    // A wide write still waits for the commit's shared compatibility lane...
    let wide = fx.try_now(request(fx.sessions[1], &["branch", "wide-probe"]));
    // ...and so does a push of the committing branch itself.
    let same_branch = fx.strict_push(0, &held_base, &held_branch);
    let same_branch = fx.try_now(same_branch);
    let running = fx.operation_with_scope(&format!("session-commit:refs/heads/{held_branch}"));
    gate.release();
    let committed = committing.join().unwrap();

    let pushed = pushed.expect("another session's push must not wait for the commit hook");
    assert!(pushed.ok());
    assert!(remote_has_branch(&fx.remote, &free_branch));
    assert_lock_busy(wide, "a repository-wide write");
    assert_lock_busy(same_branch, "a push of the committing branch");
    assert_eq!(
        running.status,
        OperationStatus::Running,
        "nothing that arrived while the commit ran may mark it unknown"
    );
    let committed = committed.expect("the held commit completes once released");
    assert!(committed.ok());
    let finished = fx
        .broker
        .store()
        .coordinated_operation(running.id)
        .unwrap()
        .unwrap();
    assert_eq!(finished.status, OperationStatus::Succeeded);
}

/// The repository-wide opt-out restores the historical lane for commits: the
/// same push now has to wait for the commit hook.
#[cfg(unix)]
#[test]
fn the_opt_out_restores_the_repository_lane_for_commits() {
    let mut fx = LaneFixture::new(&["commit-wide", "push-waits"]);
    fx.opt_out();
    let gate = HookGate::install(&fx.hooks(), "pre-commit", "commit-wide");
    let free_branch = fx.branch(1);
    fx.stage(0, "wide\n");
    let committing = fx.spawn(request(fx.sessions[0], &["commit", "-qm", "wide"]));
    gate.wait_started();

    let sha = fx.commit_plain(1, "waits\n");
    let push = fx.strict_push(1, &sha, &free_branch);
    let pushed = fx.try_now(push);
    gate.release();
    let committed = committing.join().unwrap().expect("commit completes");

    assert_lock_busy(pushed, "a push behind an opted-out commit");
    assert!(committed.ok());
    assert_eq!(committed.operation.scope, "repository");
}

/// Two sessions pushing different branches do not wait on each other, even
/// while one push's pre-push hook runs; two pushes of one branch still do.
#[cfg(unix)]
#[test]
fn pushes_of_different_session_branches_do_not_serialise_but_one_branch_does() {
    let mut fx = LaneFixture::new(&["push-held", "push-other"]);
    let gate = HookGate::install(&fx.hooks(), "pre-push", "push-held");
    let held_branch = fx.branch(0);
    let other_branch = fx.branch(1);
    let base = git_output(&fx.worktrees[0], &["rev-parse", "HEAD"]);
    let held_sha = fx.commit_plain(0, "held\n");
    let held = fx.strict_push(0, &held_sha, &held_branch);
    let pushing = fx.spawn(held);
    gate.wait_started();

    let other_sha = fx.commit_plain(1, "other\n");
    let other = fx.strict_push(1, &other_sha, &other_branch);
    let other = fx.try_now(other);
    let same = fx.strict_push(0, &base, &held_branch);
    let same = fx.try_now(same);
    gate.release();
    let held = pushing.join().unwrap().expect("held push completes");

    let other = other.expect("a different branch's push must not wait");
    assert!(other.ok());
    assert_lock_busy(same, "a second push of the same branch");
    assert!(held.ok());
    assert!(remote_has_branch(&fx.remote, &held_branch));
    assert!(remote_has_branch(&fx.remote, &other_branch));
}

/// The measured convoy: a session push held the shared repository lane for
/// its whole pre-push hook, so a repository-wide write waited for that hook
/// while holding its wide-intent lock, and every later session push queued
/// behind both. A session push now runs its hook before taking any shared
/// lane: while the hook runs, a repository-wide write and another session's
/// push both proceed, and a second push of the same branch still waits.
#[cfg(unix)]
#[test]
fn a_session_push_hook_holds_no_shared_lane() {
    let mut fx = LaneFixture::new(&["hook-held", "hook-free"]);
    let gate = HookGate::install(&fx.hooks(), "pre-push", "hook-held");
    let held_branch = fx.branch(0);
    let other_branch = fx.branch(1);
    let base = git_output(&fx.worktrees[0], &["rev-parse", "HEAD"]);
    let held_sha = fx.commit_plain(0, "held\n");
    let pushing = fx.spawn(fx.strict_push(0, &held_sha, &held_branch));
    gate.wait_started();

    let wide = fx.try_now(request(fx.sessions[1], &["branch", "wide-during-hook"]));
    let other_sha = fx.commit_plain(1, "other\n");
    let other = fx.try_now(fx.strict_push(1, &other_sha, &other_branch));
    let same = fx.try_now(fx.strict_push(0, &base, &held_branch));
    let hooked_remote_untouched = !remote_has_branch(&fx.remote, &held_branch);
    gate.release();
    let held = pushing.join().unwrap().expect("held push completes");

    assert!(
        wide.expect("a repository-wide write must not wait for a session push hook")
            .ok()
    );
    assert!(other.expect("another session's push must not wait").ok());
    assert_lock_busy(same, "a second push of the same branch");
    assert!(
        hooked_remote_untouched,
        "nothing is sent before the hook passes"
    );
    assert!(held.ok());
    assert_eq!(
        git_output(
            &fx.remote,
            &["rev-parse", &format!("refs/heads/{held_branch}")]
        ),
        held_sha
    );
    let timing: serde_json::Value =
        serde_json::from_str(held.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(timing["coordination_timing"]["hooks_outside_lock"], true);
}

/// The hook judged the remote's old value it was given on stdin. If the
/// remote branch moves between the dry run and taking the lanes, the push
/// must not go out with `--no-verify` against a value the hook never saw.
#[cfg(unix)]
#[test]
fn a_remote_that_moves_after_the_hook_refuses_the_unverified_push() {
    let mut fx = LaneFixture::new(&["moved-under-hook"]);
    let branch = fx.branch(0);
    let base = git_output(&fx.worktrees[0], &["rev-parse", "HEAD"]);
    let marker = fx.repo().join(".aethyme/moved-once");
    write_executable(
        &fx.hooks().join("pre-push"),
        &format!(
            "#!/bin/sh\ncat >/dev/null\nif [ ! -f {marker} ]; then\n  : > {marker}\n  \
             git push -q --no-verify origin {base}:refs/heads/{branch} || exit 1\nfi\nexit 0\n",
            marker = shell_path(&marker),
        ),
    );
    let held = fx.commit_plain(0, "held\n");
    let result = fx.try_now(fx.strict_push(0, &held, &branch));
    assert!(
        matches!(
            result,
            Err(BrokerOpError::InvalidCoordinatedOperation { .. })
        ),
        "a moved remote must refuse the push: {result:?}"
    );
    assert_eq!(
        git_output(&fx.remote, &["rev-parse", &format!("refs/heads/{branch}")]),
        base,
        "nothing the hook did not judge was sent"
    );
}

/// A custom SSH command is one of the configurations whose push footprint the
/// broker cannot prove, so the push runs on the repository-wide lane.
#[cfg(unix)]
fn force_wide_lane(fx: &LaneFixture) {
    git(fx.repo(), &["config", "core.sshCommand", "ssh"]);
}

/// The measured Mockup cascade: a repository whose configuration cannot prove a
/// narrow lane ran the pre-push hook inside the push, under the repository
/// lane, so a repository-wide write and every other push waited for it. The
/// default now runs the hook before any lane on the wide lane as well.
#[cfg(unix)]
#[test]
fn a_wide_lane_session_push_hook_holds_no_lane() {
    let mut fx = LaneFixture::new(&["wide-hook-held", "wide-hook-free"]);
    force_wide_lane(&fx);
    let gate = HookGate::install(&fx.hooks(), "pre-push", "wide-hook-held");
    let held_branch = fx.branch(0);
    let other_branch = fx.branch(1);
    let held_sha = fx.commit_plain(0, "held\n");
    let pushing = fx.spawn(fx.strict_push(0, &held_sha, &held_branch));
    gate.wait_started();

    let wide = fx.try_now(request(fx.sessions[1], &["branch", "wide-during-hook"]));
    let other_sha = fx.commit_plain(1, "other\n");
    let other = fx.try_now(fx.strict_push(1, &other_sha, &other_branch));
    let untouched = !remote_has_branch(&fx.remote, &held_branch);
    gate.release();
    let held = pushing.join().unwrap().expect("held push completes");

    assert!(
        wide.expect("a repository-wide write must not wait for the hook")
            .ok()
    );
    assert!(other.expect("another session's push must not wait").ok());
    assert!(untouched, "nothing is sent before the hook passes");
    assert!(held.ok());
    let timing: serde_json::Value =
        serde_json::from_str(held.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(timing["coordination_timing"]["hooks_outside_lock"], true);
    assert_eq!(timing["coordination_timing"]["narrow_lane"], "unavailable");
}

/// The wide lane has no per-branch hook lane, so the only guard between the
/// hook and the transfer is the re-read under the lanes: a remote that moved
/// after the hook refuses the `--no-verify` push and sends nothing.
#[cfg(unix)]
#[test]
fn a_wide_lane_remote_that_moves_after_the_hook_refuses_the_unverified_push() {
    let mut fx = LaneFixture::new(&["wide-moved"]);
    force_wide_lane(&fx);
    let branch = fx.branch(0);
    let base = git_output(&fx.worktrees[0], &["rev-parse", "HEAD"]);
    let marker = fx.repo().join(".aethyme/wide-moved-once");
    write_executable(
        &fx.hooks().join("pre-push"),
        &format!(
            "#!/bin/sh\ncat >/dev/null\nif [ ! -f {marker} ]; then\n  : > {marker}\n  \
             git push -q --no-verify origin {base}:refs/heads/{branch} || exit 1\nfi\nexit 0\n",
            marker = shell_path(&marker),
        ),
    );
    let held = fx.commit_plain(0, "held\n");
    let result = fx.try_now(fx.strict_push(0, &held, &branch));
    assert!(
        matches!(
            result,
            Err(BrokerOpError::InvalidCoordinatedOperation { .. })
        ),
        "a moved remote must refuse the push: {result:?}"
    );
    assert_eq!(
        git_output(&fx.remote, &["rev-parse", &format!("refs/heads/{branch}")]),
        base,
        "nothing the hook did not judge was sent"
    );
}

/// The same guard for a local ref: the hook judged the commit the branch named
/// when the dry run began, so a hook that moves the branch must not get the
/// moved value pushed with the hook skipped. Wide lane, hook opted in.
#[cfg(unix)]
#[test]
fn a_wide_lane_local_ref_that_moves_after_the_hook_pushes_nothing() {
    let mut fx = LaneFixture::new(&["wide-local-moved"]);
    force_wide_lane(&fx);
    let config = fx.repo().join(".aethyme/config.toml");
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    std::fs::write(
        &config,
        format!("{existing}\n[coordination]\nhooks_outside_lock = true\n"),
    )
    .unwrap();
    let branch = fx.branch(0);
    let inspected = fx.commit_plain(0, "inspected\n");
    let worktree = fx.worktrees[0].clone();
    let tree = git_output(&worktree, &["rev-parse", &format!("{inspected}^{{tree}}")]);
    let later = git_output(
        &worktree,
        &["commit-tree", &tree, "-p", &inspected, "-m", "later"],
    );
    write_executable(
        &fx.hooks().join("pre-push"),
        &format!(
            "#!/bin/sh\ncat >/dev/null\ngit update-ref refs/heads/{branch} {later} {inspected}\n"
        ),
    );
    let refspec = format!("refs/heads/{branch}:refs/heads/{branch}");
    let mut command = request(
        fx.sessions[0],
        &[
            "push",
            "--no-follow-tags",
            "--porcelain",
            "--",
            "origin",
            &refspec,
        ],
    );
    command.resolved_target = Some(
        GitRepo::discover(&worktree)
            .unwrap()
            .resolve_remote_target("origin", None)
            .unwrap(),
    );
    let error = fx
        .try_now(command)
        .expect_err("the moved source ref must refuse before the transfer");
    assert!(
        error
            .to_string()
            .contains("a local ref moved between the pre-push hook and acquiring the lock"),
        "{error}"
    );
    assert!(!remote_has_branch(&fx.remote, &branch));
}

/// The hook run before the lock is handed what Git would hand the push's own
/// hook: the remote name and URL as arguments, one stdin line per ref update
/// with the remote's current value, and the broker's session environment.
#[cfg(unix)]
#[test]
fn the_hook_before_the_lock_gets_git_s_arguments_stdin_and_the_session_environment() {
    let mut fx = LaneFixture::new(&["hook-protocol"]);
    let record = fx.repo().join(".aethyme/hook-record");
    write_executable(
        &fx.hooks().join("pre-push"),
        &format!(
            "#!/bin/sh\n{{ printf 'args=%s %s\\n' \"$1\" \"$2\"; \
             printf 'session=%s\\n' \"$AETHYME_BROKER_SESSION_ID\"; \
             while read a b c d; do printf 'stdin=%s %s %s %s\\n' \"$a\" \"$b\" \"$c\" \"$d\"; done; \
             }} >> {record}\nexit 0\n",
            record = shell_path(&record),
        ),
    );
    let branch = fx.branch(0);
    let sha = fx.commit_plain(0, "protocol\n");
    let report = fx.try_now(fx.strict_push(0, &sha, &branch)).unwrap();
    assert!(report.ok());
    let recorded = std::fs::read_to_string(&record).unwrap();
    let lines: Vec<&str> = recorded.lines().collect();
    assert_eq!(
        lines
            .iter()
            .filter(|line| line.starts_with("args="))
            .count(),
        1,
        "the hook runs once, not again inside the push: {recorded}"
    );
    assert!(
        lines.contains(&format!("args=origin {}", fx.remote.display()).as_str()),
        "{recorded}"
    );
    assert!(
        lines.contains(&format!("session={}", fx.sessions[0]).as_str()),
        "{recorded}"
    );
    let zero = "0".repeat(40);
    assert!(
        lines.contains(
            &format!("stdin=refs/heads/{branch} {sha} refs/heads/{branch} {zero}").as_str()
        ),
        "{recorded}"
    );
}

/// The queue wait and the git process have budgets of their own. A push that
/// waited behind another for most of its queue budget used to be killed
/// mid-hook (`environment_failure`) because the process ran on what the wait
/// had left; it now gets its whole budget once it holds the lock.
#[cfg(unix)]
#[test]
fn a_lock_wait_does_not_shrink_the_push_process_budget() {
    let mut fx = LaneFixture::new(&["proc-held", "proc-waiter"]);
    force_wide_lane(&fx);
    let config = fx.repo().join(".aethyme/config.toml");
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    std::fs::write(
        &config,
        format!("{existing}\n[coordination]\nhooks_outside_lock = false\n"),
    )
    .unwrap();
    let hooks = fx.hooks();
    let started = hooks.join("held.started");
    let release = hooks.join("held.release");
    write_executable(
        &hooks.join("pre-push"),
        &format!(
            "#!/bin/sh\ncase \"$PWD\" in\n  *proc-held*) : > {started}; i=0; \
             while [ ! -f {release} ] && [ \"$i\" -lt 1200 ]; do sleep 0.05; i=$((i+1)); done ;;\n  \
             *proc-waiter*) sleep 6 ;;\nesac\nexit 0\n",
            started = shell_path(&started),
            release = shell_path(&release),
        ),
    );
    let held_sha = fx.commit_plain(0, "held\n");
    let held_branch = fx.branch(0);
    let waiter_sha = fx.commit_plain(1, "waiter\n");
    let waiter_branch = fx.branch(1);
    let pushing = fx.spawn(fx.strict_push(0, &held_sha, &held_branch));
    let wait_for = Instant::now() + Duration::from_secs(120);
    while !started.exists() {
        assert!(Instant::now() < wait_for, "the held hook never started");
        std::thread::sleep(Duration::from_millis(20));
    }
    let waiter = fx.strict_push(1, &waiter_sha, &waiter_branch);
    let waiting = std::thread::spawn({
        let repo = fx.repo().to_path_buf();
        move || {
            let mut broker = common::open_fixture_repository_path_broker(&repo)
                .unwrap()
                .into_broker();
            broker.run_coordinated_operation_with_wait(waiter, QueueWait::Seconds(8))
        }
    });
    // Four seconds of the waiter's eight go on the queue; its six-second hook
    // then needs more than the four that remain.
    std::thread::sleep(Duration::from_secs(4));
    std::fs::write(&release, "").unwrap();
    let held = pushing.join().unwrap().expect("held push completes");
    let waited = waiting
        .join()
        .unwrap()
        .expect("the waiter keeps its whole process budget after the wait");
    assert!(held.ok());
    assert!(waited.ok());
    assert_eq!(
        git_output(
            &fx.remote,
            &["rev-parse", &format!("refs/heads/{waiter_branch}")]
        ),
        waiter_sha
    );
}

/// A hook slower than the push's whole queue budget used to time the push
/// out as `outcome_unknown`. It now has a budget of its own, so the push
/// succeeds and leaves nothing for an operator to reconcile.
#[cfg(unix)]
#[test]
fn a_session_push_hook_slower_than_the_push_deadline_does_not_time_it_out() {
    let mut fx = LaneFixture::new(&["slow-hook"]);
    write_executable(&fx.hooks().join("pre-push"), "#!/bin/sh\nsleep 6\nexit 0\n");
    let branch = fx.branch(0);
    let sha = fx.commit_plain(0, "slow\n");
    let push = fx.strict_push(0, &sha, &branch);
    let report = fx
        .broker
        .run_coordinated_operation_with_wait(push, QueueWait::Seconds(3))
        .expect("the hook's run is not charged to the push deadline");
    assert!(report.ok());
    assert_eq!(report.operation.status, OperationStatus::Succeeded);
    assert_eq!(
        git_output(&fx.remote, &["rev-parse", &format!("refs/heads/{branch}")]),
        sha
    );
}

/// A refusing hook refuses the push with its own output, before anything is
/// sent, and the row is a plain failure that blocks nobody.
#[cfg(unix)]
#[test]
fn a_failing_session_push_hook_refuses_the_push_with_its_output() {
    let mut fx = LaneFixture::new(&["refused-hook", "bystander"]);
    write_executable(
        &fx.hooks().join("pre-push"),
        "#!/bin/sh\ncat >/dev/null\nprintf 'catalog drift detected\\n' >&2\nexit 1\n",
    );
    let branch = fx.branch(0);
    let sha = fx.commit_plain(0, "refused\n");
    let error = fx
        .try_now(fx.strict_push(0, &sha, &branch))
        .expect_err("a refusing hook refuses the push");
    let rendered = error.to_string();
    assert!(rendered.contains("pre-push hook refused"), "{rendered}");
    assert!(rendered.contains("catalog drift detected"), "{rendered}");
    assert!(!remote_has_branch(&fx.remote, &branch));
    let row = fx
        .broker
        .store()
        .coordinated_operations()
        .unwrap()
        .pop()
        .unwrap();
    assert_eq!(row.status, OperationStatus::Failed);
    assert!(
        fx.try_now(request(fx.sessions[1], &["branch", "after-refusal"]))
            .expect("a refused hook blocks nobody")
            .ok()
    );
}

/// Without a `pre-push` hook there is nothing to run early, so no dry run.
/// A repository that sets `hooks_outside_lock = false` keeps its hook inside
/// the push, under the shared lanes.
#[cfg(unix)]
#[test]
fn session_push_hooks_run_early_only_when_a_hook_exists_and_not_opted_out() {
    let mut fx = LaneFixture::new(&["no-hook", "opted-out"]);
    let branch = fx.branch(0);
    let sha = fx.commit_plain(0, "no hook\n");
    let report = fx.try_now(fx.strict_push(0, &sha, &branch)).unwrap();
    assert!(report.ok());
    let timing: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(timing["coordination_timing"]["hooks_outside_lock"], false);

    let config = fx.repo().join(".aethyme/config.toml");
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    std::fs::write(
        &config,
        format!("{existing}\n[coordination]\nhooks_outside_lock = false\n"),
    )
    .unwrap();
    let gate = HookGate::install(&fx.hooks(), "pre-push", "opted-out");
    let opted_branch = fx.branch(1);
    let opted_sha = fx.commit_plain(1, "opted out\n");
    let pushing = fx.spawn(fx.strict_push(1, &opted_sha, &opted_branch));
    gate.wait_started();
    let wide = fx.try_now(request(fx.sessions[0], &["branch", "wide-behind-hook"]));
    gate.release();
    let pushed = pushing.join().unwrap().expect("opted-out push completes");
    assert_lock_busy(wide, "a repository-wide write behind an opted-out hook");
    assert!(pushed.ok());
}

/// Journal an unknown-outcome push of session `index`'s own branch, with the
/// exact plan a real push journals, as a transfer cut off by its deadline
/// leaves it.
#[cfg(unix)]
fn record_unknown_session_push(
    fx: &mut LaneFixture,
    index: usize,
    proposed: &str,
    pre_push: Option<&str>,
) -> i64 {
    let branch = fx.branch(index);
    let repository = GitRepo::discover(&fx.worktrees[index])
        .unwrap()
        .resolve_remote_target("origin", None)
        .unwrap()
        .coordination_key;
    let refspec = format!("{proposed}:refs/heads/{branch}");
    let command = [
        "git",
        "push",
        "--no-follow-tags",
        "--porcelain",
        "--",
        "origin",
        refspec.as_str(),
    ];
    let id = fx
        .broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id: fx.sessions[index],
            provider: OperationProvider::Git,
            repository,
            scope: format!("session-push:refs/heads/{branch}"),
            effect: OperationEffect::Write,
            authorization_reason: Some("simulated timed-out push".into()),
            command_json: serde_json::to_string(&command).unwrap(),
            pid: exited_child_pid(),
            host_operation_id: None,
            identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
        })
        .unwrap()
        .id;
    let details = serde_json::json!({
        "failure_class": "coordinated_operation_timeout",
        "remote_outcome": "unknown",
        "push_reconciliation": {
            "planning": "planned",
            "plan": {
                "remote": "origin",
                "destinations": [{
                    "destination_ref": format!("refs/heads/{branch}"),
                    "pre_push_sha": pre_push,
                    "proposed_sha": proposed,
                }],
            },
        },
    });
    fx.broker
        .store()
        .transition_coordinated_operation(id, OperationStatus::Running, None, None)
        .unwrap();
    fx.broker
        .store()
        .transition_coordinated_operation(
            id,
            OperationStatus::OutcomeUnknown,
            None,
            Some(&details.to_string()),
        )
        .unwrap();
    id
}

/// Journal an unknown-outcome rescue push of session `index`'s head `sha`, as
/// the broker journals one: the exact command line and the reserved scope.
/// `ended_ms_ago` ages the row, `provider` names the process it recorded.
#[cfg(unix)]
fn record_unknown_rescue_push(
    fx: &mut LaneFixture,
    index: usize,
    sha: &str,
    ended_ms_ago: i64,
    provider: Option<serde_json::Value>,
) -> (i64, String) {
    let rescue_ref = format!("refs/aethyme/rescue/{}", fx.sessions[index]);
    let repository = GitRepo::discover(&fx.worktrees[index])
        .unwrap()
        .resolve_remote_target("origin", None)
        .unwrap()
        .coordination_key;
    let refspec = format!("{sha}:{rescue_ref}");
    let command = ["git", "push", "origin", refspec.as_str()];
    let id = fx
        .broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id: fx.sessions[index],
            provider: OperationProvider::Git,
            repository,
            scope: format!("session-rescue:{rescue_ref}"),
            effect: OperationEffect::Write,
            authorization_reason: Some("simulated rescue push".into()),
            command_json: serde_json::to_string(&command).unwrap(),
            pid: exited_child_pid(),
            host_operation_id: None,
            identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
        })
        .unwrap()
        .id;
    let mut details = serde_json::json!({
        "failure_class": "coordinated_operation_timeout",
        "remote_outcome": "unknown",
        "push_reconciliation": {
            "planning": "planned",
            "plan": {
                "remote": "origin",
                "destinations": [{
                    "destination_ref": rescue_ref,
                    "pre_push_sha": null,
                    "proposed_sha": sha,
                }],
            },
        },
    });
    if let Some(provider) = provider {
        details["provider_process"] = provider;
    }
    fx.broker
        .store()
        .transition_coordinated_operation(id, OperationStatus::Running, None, None)
        .unwrap();
    fx.broker
        .store()
        .transition_coordinated_operation(
            id,
            OperationStatus::OutcomeUnknown,
            None,
            Some(&details.to_string()),
        )
        .unwrap();
    let ended = unix_ms().saturating_sub(ended_ms_ago);
    age_operation(fx, id, ended);
    (id, rescue_ref)
}

/// Set when journaled operation `id` ended.
#[cfg(unix)]
fn age_operation(fx: &mut LaneFixture, id: i64, ended_ms: i64) {
    rusqlite::Connection::open(fx.broker.store().db_path())
        .unwrap()
        .execute(
            "UPDATE coordinated_operations SET finished_at = ?1, updated_at = ?1 WHERE id = ?2",
            rusqlite::params![ended_ms, id],
        )
        .unwrap();
}

#[cfg(unix)]
fn unix_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

/// An ambiguous rescue push blocks its own session and any write naming its
/// ref, never another session: the remote ref it may have written is nobody
/// else's business.
#[cfg(unix)]
#[test]
fn an_unknown_rescue_push_does_not_block_other_sessions() {
    let mut fx = LaneFixture::new(&["rescued", "bystander"]);
    let proposed = fx.commit_plain(0, "maybe rescued\n");
    let (unknown, rescue_ref) = record_unknown_rescue_push(&mut fx, 0, &proposed, 0, None);

    let other_branch = fx.branch(1);
    let other_sha = fx.commit_plain(1, "bystander\n");
    assert!(
        fx.try_now(fx.strict_push(1, &other_sha, &other_branch))
            .expect("another session's push proceeds")
            .ok()
    );
    assert!(
        fx.try_now(request(fx.sessions[1], &["branch", "other-session-wide"]))
            .expect("another session's repository-wide write proceeds")
            .ok()
    );
    let blocked_by_unknown = |result: Result<_, BrokerOpError>, what: &str| match result {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, unknown, "{what}")
        }
        other => panic!("{what} must be blocked by {unknown}: {other:?}"),
    };
    blocked_by_unknown(
        fx.try_now(request(fx.sessions[0], &["branch", "same-session-wide"])),
        "the rescuing session's own write",
    );
    blocked_by_unknown(
        fx.try_now(request(fx.sessions[1], &["tag", "probe-tag", &rescue_ref])),
        "a write naming the rescue ref",
    );
    let still = fx
        .broker
        .store()
        .coordinated_operation(unknown)
        .unwrap()
        .unwrap();
    assert_eq!(still.status, OperationStatus::OutcomeUnknown);
}

/// A write that addresses refs wholesale (a glob refspec, the matching
/// refspec `:`) may write the rescue ref, so it stays blocked by an ambiguous
/// rescue like one that names the ref.
#[cfg(unix)]
#[test]
fn glob_and_matching_refspecs_stay_blocked_by_an_unknown_rescue_push() {
    let mut fx = LaneFixture::new(&["rescued", "wholesale"]);
    let proposed = fx.commit_plain(0, "maybe rescued\n");
    let (unknown, _) = record_unknown_rescue_push(&mut fx, 0, &proposed, 0, None);
    for wholesale in ["refs/aethyme/*:refs/aethyme/*", "refs/*", ":", "+:"] {
        match fx.try_now(request(fx.sessions[1], &["tag", "probe-tag", wholesale])) {
            Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
                assert_eq!(operation_id, unknown, "{wholesale}")
            }
            other => panic!("{wholesale} must stay blocked by {unknown}: {other:?}"),
        }
    }
}

/// A caller cannot declare the reserved rescue scope to make an ambiguous
/// write of its own non-blocking.
#[cfg(unix)]
#[test]
fn the_rescue_scope_prefix_cannot_be_declared() {
    let mut fx = LaneFixture::new(&["declarer"]);
    let mut declared = request(fx.sessions[0], &["branch", "declared"]);
    declared.scope = Some("session-rescue:refs/aethyme/rescue/1".into());
    let error = fx.try_now(declared).expect_err("the prefix is reserved");
    assert!(error.to_string().contains("reserved"), "{error}");
}

/// A rescue push whose ref now holds exactly the commit it proposed
/// succeeded: the same session's next write settles it from `ls-remote` of
/// that ref.
#[cfg(unix)]
#[test]
fn an_unknown_rescue_push_that_landed_reconciles_itself() {
    let mut fx = LaneFixture::new(&["landed-rescue"]);
    let landed = fx.commit_plain(0, "rescued\n");
    let rescue_ref = format!("refs/aethyme/rescue/{}", fx.sessions[0]);
    git(
        &fx.worktrees[0],
        &["push", "-q", "origin", &format!("{landed}:{rescue_ref}")],
    );
    let (unknown, _) = record_unknown_rescue_push(&mut fx, 0, &landed, 0, None);
    assert!(
        fx.try_now(request(fx.sessions[0], &["branch", "after-rescue"]))
            .expect("a rescue proven by the remote blocks nothing")
            .ok()
    );
    let settled = fx
        .broker
        .store()
        .coordinated_operation(unknown)
        .unwrap()
        .unwrap();
    assert_eq!(settled.status, OperationStatus::ReconciledSucceeded);
}

/// A rescue push whose ref is absent stays unknown while it is young or has
/// no provider proven gone.
#[cfg(unix)]
#[test]
fn an_unknown_rescue_push_stays_unknown_until_it_is_proven_not_to_have_happened() {
    let mut fx = LaneFixture::new(&["absent-rescue"]);
    let proposed = fx.commit_plain(0, "never landed\n");
    let (unknown, _) = record_unknown_rescue_push(&mut fx, 0, &proposed, 0, None);
    assert!(
        fx.try_now(request(fx.sessions[0], &["branch", "young"]))
            .is_err()
    );
    age_operation(&mut fx, unknown, unix_ms() - 11 * 60 * 1000);
    assert!(
        fx.try_now(request(fx.sessions[0], &["branch", "no-provider"]))
            .is_err()
    );
    assert_eq!(
        fx.broker
            .store()
            .coordinated_operation(unknown)
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::OutcomeUnknown
    );
}

/// Absent long after it ended, with its provider (own process group) proven
/// gone, a rescue push did not happen: failed, and it blocks nothing.
#[cfg(unix)]
#[test]
fn an_unknown_rescue_push_that_never_landed_reconciles_as_failed() {
    use std::os::unix::process::CommandExt;
    let mut fx = LaneFixture::new(&["gone-provider"]);
    let proposed = fx.commit_plain(0, "never landed\n");
    let mut child = Command::new("git")
        .arg("--version")
        .stdout(std::process::Stdio::null())
        .process_group(0)
        .spawn()
        .unwrap();
    let pid = i64::from(child.id());
    child.wait().unwrap();
    let clock = if cfg!(target_os = "macos") {
        "macos_epoch_microseconds"
    } else {
        "linux_clock_ticks"
    };
    let (gone, _) = record_unknown_rescue_push(
        &mut fx,
        0,
        &proposed,
        11 * 60 * 1000,
        Some(serde_json::json!({
            "pid": pid,
            "process_group": pid,
            "start_time": 1,
            "start_time_clock": clock,
        })),
    );
    assert!(
        fx.try_now(request(fx.sessions[0], &["branch", "after-gone"]))
            .expect("a rescue proven not to have happened blocks nothing")
            .ok()
    );
    assert_eq!(
        fx.broker
            .store()
            .coordinated_operation(gone)
            .unwrap()
            .unwrap()
            .status,
        OperationStatus::ReconciledFailed
    );
}

/// A timed-out push whose branch now holds exactly the commit it proposed
/// succeeded. The next write on that branch settles it from the remote
/// without an operator, and is not blocked by it.
#[cfg(unix)]
#[test]
fn a_timed_out_session_push_that_landed_reconciles_itself() {
    let mut fx = LaneFixture::new(&["landed"]);
    let branch = fx.branch(0);
    let landed = fx.commit_plain(0, "landed\n");
    git(
        &fx.worktrees[0],
        &[
            "push",
            "-q",
            "origin",
            &format!("{landed}:refs/heads/{branch}"),
        ],
    );
    let unknown = record_unknown_session_push(&mut fx, 0, &landed, None);

    let next = fx.commit_plain(0, "next\n");
    let report = fx
        .try_now(fx.strict_push(0, &next, &branch))
        .expect("a push proven by the remote blocks nothing");
    assert!(report.ok());
    let settled = fx
        .broker
        .store()
        .coordinated_operation(unknown)
        .unwrap()
        .unwrap();
    assert_eq!(settled.status, OperationStatus::ReconciledSucceeded);
    let details: serde_json::Value =
        serde_json::from_str(settled.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(
        details["reconciliation"]["source"],
        "session_push_remote_read"
    );
}

/// The remote read that settles an unknown push goes to the verified push
/// endpoint of the repository the operation recorded. When `origin` has been
/// pointed at another repository -- one that even holds the same commit --
/// the read proves nothing: the push stays unknown and keeps blocking.
#[cfg(unix)]
#[test]
fn an_unknown_session_push_is_not_settled_from_a_different_endpoint() {
    let mut fx = LaneFixture::new(&["moved-remote"]);
    let branch = fx.branch(0);
    let landed = fx.commit_plain(0, "landed\n");
    let refspec = format!("{landed}:refs/heads/{branch}");
    git(&fx.worktrees[0], &["push", "-q", "origin", &refspec]);
    let unknown = record_unknown_session_push(&mut fx, 0, &landed, None);

    let elsewhere = fx.storage.owner_path().join("elsewhere.git");
    git(
        fx.storage.owner_path(),
        &["init", "--bare", "-q", elsewhere.to_str().unwrap()],
    );
    git(
        &fx.worktrees[0],
        &["push", "-q", elsewhere.to_str().unwrap(), &refspec],
    );
    git(
        fx.repo(),
        &["remote", "set-url", "origin", elsewhere.to_str().unwrap()],
    );

    match fx.try_now(request(fx.sessions[0], &["branch", "after-move"])) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, unknown)
        }
        other => panic!("an unverified endpoint must not settle the push: {other:?}"),
    }
    let still = fx
        .broker
        .store()
        .coordinated_operation(unknown)
        .unwrap()
        .unwrap();
    assert_eq!(still.status, OperationStatus::OutcomeUnknown);
}

/// Another session's write that names the ambiguous branch (here a tag made
/// from it) is not exempt: it still waits for the unknown push to be settled.
#[cfg(unix)]
#[test]
fn another_sessions_write_naming_the_ambiguous_branch_stays_blocked() {
    let mut fx = LaneFixture::new(&["named-branch", "namer"]);
    let branch = fx.branch(0);
    let proposed = fx.commit_plain(0, "maybe sent\n");
    let unknown = record_unknown_session_push(&mut fx, 0, &proposed, None);
    match fx.try_now(request(fx.sessions[1], &["tag", "probe-tag", &branch])) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, unknown)
        }
        other => panic!("a write naming the ambiguous branch must stay blocked: {other:?}"),
    }
}

/// A shared branch (here the configured integration branch) is never a
/// session's own, even if a session records it: its unknown write blocks
/// every session.
#[cfg(unix)]
#[test]
fn an_unknown_write_of_a_shared_branch_blocks_every_session() {
    let mut fx = LaneFixture::new(&["shared-lane", "bystander"]);
    let branch = fx.branch(0);
    let config = fx.repo().join(".aethyme/config.toml");
    let existing = std::fs::read_to_string(&config).unwrap_or_default();
    std::fs::write(
        &config,
        format!("{existing}\n[promote]\nbranch = \"{branch}\"\n"),
    )
    .unwrap();
    git(fx.repo(), &["add", "-f", ".aethyme/config.toml"]);
    git(fx.repo(), &["commit", "-qm", "integration branch"]);
    git(fx.repo(), &["push", "-q", "origin", "main"]);
    let proposed = fx.commit_plain(0, "shared\n");
    let unknown = record_unknown_session_push(&mut fx, 0, &proposed, None);
    match fx.try_now(request(fx.sessions[1], &["branch", "bystander-wide"])) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, unknown)
        }
        other => panic!("a shared branch's unknown write must block everyone: {other:?}"),
    }
}

/// A genuinely unknown push of a session's own branch (the remote does not
/// hold what it proposed, and a cut-off transfer may still land) blocks that
/// session and that branch only. Another session's pushes and
/// repository-wide writes proceed; an unknown write of a shared ref still
/// blocks everything (`unknown_outcomes_block_their_own_lane_and_wide_writes_block_everything`).
#[cfg(unix)]
#[test]
fn a_genuinely_unknown_session_push_blocks_only_its_session_and_branch() {
    let mut fx = LaneFixture::new(&["ambiguous", "unaffected"]);
    let branch = fx.branch(0);
    let other_branch = fx.branch(1);
    let proposed = fx.commit_plain(0, "maybe sent\n");
    let unknown = record_unknown_session_push(&mut fx, 0, &proposed, None);

    let blocked_by_unknown = |result: Result<_, BrokerOpError>, what: &str| match result {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, unknown, "{what}")
        }
        other => panic!("{what} must be blocked by {unknown}: {other:?}"),
    };
    blocked_by_unknown(
        fx.try_now(fx.strict_push(0, &proposed, &branch)),
        "a push of the ambiguous branch",
    );
    blocked_by_unknown(
        fx.try_now(request(fx.sessions[0], &["branch", "same-session-wide"])),
        "a repository-wide write of the same session",
    );
    let other_sha = fx.commit_plain(1, "unaffected\n");
    assert!(
        fx.try_now(fx.strict_push(1, &other_sha, &other_branch))
            .expect("another session's push proceeds")
            .ok()
    );
    assert!(
        fx.try_now(request(fx.sessions[1], &["branch", "other-session-wide"]))
            .expect("another session's repository-wide write proceeds")
            .ok()
    );
    let still = fx
        .broker
        .store()
        .coordinated_operation(unknown)
        .unwrap()
        .unwrap();
    assert_eq!(still.status, OperationStatus::OutcomeUnknown);
}

/// Unknown outcomes keep blocking exactly where the operations would have
/// serialised. A session-branch commit left unknown blocks its own branch and
/// every repository-wide write, but not another session's branch; an unknown
/// repository-wide write still blocks everything, narrow lanes included.
#[cfg(unix)]
#[test]
fn unknown_outcomes_block_their_own_lane_and_wide_writes_block_everything() {
    let mut fx = LaneFixture::new(&["wedged", "neighbour"]);
    let wedged_branch = fx.branch(0);
    let neighbour_branch = fx.branch(1);
    let base = git_output(&fx.worktrees[0], &["rev-parse", "HEAD"]);
    fx.stage(0, "wedged\n");
    let commit = fx
        .try_now(request(fx.sessions[0], &["commit", "-qm", "wedged"]))
        .unwrap();
    assert_eq!(
        commit.operation.scope,
        format!("session-commit:refs/heads/{wedged_branch}")
    );
    let wedged = commit.operation.id;
    fx.broker
        .store()
        .transition_coordinated_operation(wedged, OperationStatus::OutcomeUnknown, None, None)
        .unwrap();

    let blocked_by = |result: Result<_, BrokerOpError>, id: i64, what: &str| match result {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, id, "{what}")
        }
        other => panic!("{what} must be blocked by {id}: {other:?}"),
    };
    let same_branch = fx.strict_push(0, &base, &wedged_branch);
    blocked_by(
        fx.try_now(same_branch),
        wedged,
        "a push of the wedged branch",
    );
    blocked_by(
        fx.try_now(request(fx.sessions[0], &["branch", "wide-after-commit"])),
        wedged,
        "a repository-wide write of the wedged session",
    );
    // Only that session's lanes write its branch, so another session's
    // repository-wide write is not held by its ambiguity.
    assert!(
        fx.try_now(request(fx.sessions[1], &["branch", "wide-other-session"]))
            .expect("another session's repository-wide write is not blocked")
            .ok()
    );
    let sha = fx.commit_plain(1, "neighbour\n");
    let neighbour = fx.strict_push(1, &sha, &neighbour_branch);
    assert!(
        fx.try_now(neighbour)
            .expect("another session's branch is not blocked")
            .ok()
    );
    fx.stage(1, "neighbour commit\n");
    let neighbour_commit = fx
        .try_now(request(
            fx.sessions[1],
            &["commit", "-qm", "neighbour commit"],
        ))
        .expect("another session's commit is not blocked");
    assert!(neighbour_commit.ok());
    fx.broker
        .reconcile_coordinated_operation(wedged, false, "test inspected the branch")
        .unwrap();

    // An unknown repository-wide write blocks narrow lanes exactly as before.
    let wide = fx
        .try_now(request(fx.sessions[1], &["branch", "wide-wedge"]))
        .unwrap();
    assert_eq!(wide.operation.scope, "repository");
    fx.broker
        .store()
        .transition_coordinated_operation(
            wide.operation.id,
            OperationStatus::OutcomeUnknown,
            None,
            None,
        )
        .unwrap();
    let head = git_output(&fx.worktrees[1], &["rev-parse", "HEAD"]);
    let neighbour = fx.strict_push(1, &head, &neighbour_branch);
    blocked_by(
        fx.try_now(neighbour),
        wide.operation.id,
        "a session-branch push",
    );
    fx.stage(1, "after wide\n");
    blocked_by(
        fx.try_now(request(fx.sessions[1], &["commit", "-qm", "after wide"])),
        wide.operation.id,
        "a session-branch commit",
    );
}

/// Only a commit proven to run in the session's own linked worktree on the
/// session's own branch narrows. The main checkout, a detached HEAD, another
/// branch, or a declared scope keep the repository-wide lane, and a caller
/// cannot declare the reserved scope itself.
#[cfg(unix)]
#[test]
fn commits_not_confined_to_the_session_branch_keep_the_repository_lane() {
    let mut fx = LaneFixture::new(&["confined"]);
    let main = fx.repo().to_str().unwrap().to_string();
    let worktree = fx.worktrees[0].clone();
    let branch = fx.branch(0);

    let main_checkout = fx
        .try_now(request(
            fx.sessions[0],
            &[
                "-C",
                &main,
                "commit",
                "--allow-empty",
                "-qm",
                "main checkout",
            ],
        ))
        .unwrap();
    assert_eq!(main_checkout.operation.scope, "repository");

    git(&worktree, &["checkout", "-q", "-b", "agent/elsewhere"]);
    let elsewhere = fx
        .try_now(request(
            fx.sessions[0],
            &["commit", "--allow-empty", "-qm", "other branch"],
        ))
        .unwrap();
    assert_eq!(elsewhere.operation.scope, "repository");

    git(&worktree, &["checkout", "-q", "--detach"]);
    let detached = fx
        .try_now(request(
            fx.sessions[0],
            &["commit", "--allow-empty", "-qm", "detached"],
        ))
        .unwrap();
    assert_eq!(detached.operation.scope, "repository");

    git(&worktree, &["checkout", "-q", &branch]);
    let confined = fx
        .try_now(request(
            fx.sessions[0],
            &["commit", "--allow-empty", "-qm", "confined"],
        ))
        .unwrap();
    assert_eq!(
        confined.operation.scope,
        format!("session-commit:refs/heads/{branch}")
    );

    let mut declared = request(
        fx.sessions[0],
        &["commit", "--allow-empty", "-qm", "spoofed"],
    );
    declared.scope = Some(format!("session-commit:refs/heads/{branch}"));
    assert!(matches!(
        fx.try_now(declared),
        Err(BrokerOpError::InvalidCoordinatedOperation { .. })
    ));
}

/// Wait until a process records that it is waiting on a coordinated lock on
/// behalf of `session_id`. The bound only turns a hang into a failure.
#[cfg(unix)]
fn wait_for_lock_waiter(repo: &Path, session_id: i64) {
    let dir = repo.join(".aethyme/run/waits");
    let deadline = Instant::now() + Duration::from_secs(300);
    loop {
        let waiting = std::fs::read_dir(&dir)
            .into_iter()
            .flatten()
            .flatten()
            .any(|entry| {
                std::fs::read(entry.path())
                    .ok()
                    .and_then(|bytes| {
                        serde_json::from_slice::<aethyme_broker::WaitRecord>(&bytes).ok()
                    })
                    .is_some_and(|record| {
                        record.session_id == Some(session_id)
                            && record.kind == "coordinated_write_lock"
                    })
            });
        if waiting {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "session {session_id} never queued"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Writer preference: flock has no queue, so without it a stream of narrow
/// commits re-taking the shared lanes could starve a repository-wide writer.
/// While a wide write waits behind one held narrow commit, a second narrow
/// commit on another branch must not start; it runs after the wide write.
#[cfg(unix)]
#[test]
fn a_waiting_wide_write_is_not_starved_by_new_narrow_commits() {
    let mut fx = LaneFixture::new(&["gate-first", "wide-writer", "late-narrow"]);
    let gate = HookGate::install(&fx.hooks(), "pre-commit", "gate-first");
    fx.stage(0, "first\n");
    let first = fx.spawn(request(fx.sessions[0], &["commit", "-qm", "first"]));
    gate.wait_started();
    let wide = fx.spawn(request(fx.sessions[1], &["branch", "wide-after-first"]));
    wait_for_lock_waiter(fx.repo(), fx.sessions[1]);

    fx.stage(2, "late\n");
    let late = fx.try_now(request(fx.sessions[2], &["commit", "-qm", "late"]));
    let wide_ran_early =
        !git_output(fx.repo(), &["branch", "--list", "wide-after-first"]).is_empty();
    gate.release();
    let first = first.join().unwrap().expect("held commit completes");
    let wide = wide
        .join()
        .unwrap()
        .expect("the wide write runs once the commit ends");
    let late_after = fx
        .try_now(request(fx.sessions[2], &["commit", "-qm", "late"]))
        .expect("the narrow commit runs after the wide write");

    assert_lock_busy(late, "a narrow commit arriving behind a waiting wide write");
    assert!(
        !wide_ran_early,
        "the wide write cannot run while the commit holds its lane"
    );
    assert!(first.ok());
    assert!(wide.ok());
    assert_eq!(wide.operation.scope, "repository");
    assert!(late_after.ok());
    assert!(late_after.operation.id > wide.operation.id);
    let timing: serde_json::Value =
        serde_json::from_str(wide.operation.details_json.as_deref().unwrap()).unwrap();
    assert!(timing["coordination_timing"]["wide_intent_wait_ms"].is_i64());
}

/// A repository-lane GitHub write (here a pull request base change) waits for
/// a held session-branch commit on the same canonical repository. It is
/// refused before `gh` runs, so nothing reaches GitHub.
#[cfg(unix)]
#[test]
fn a_repository_lane_github_write_waits_for_a_held_session_commit() {
    let tmp = common::FixtureRepository::new();
    init_repo(tmp.path());
    git(tmp.path(), &["config", "user.name", "t"]);
    git(tmp.path(), &["config", "user.email", "t@t"]);
    git(
        tmp.path(),
        &[
            "remote",
            "add",
            "origin",
            "https://github.com/Owner/Repo.git",
        ],
    );
    let worktree = add_worktree(tmp.path(), "gh-gate-commit");
    let mut broker = common::open_fixture_repository_broker(&tmp)
        .unwrap()
        .into_broker();
    let session = broker.adopt(&worktree, None).unwrap();
    let hooks = tmp.path().join(".aethyme/test-hooks");
    std::fs::create_dir_all(&hooks).unwrap();
    let hooks = hooks.canonicalize().unwrap();
    git(
        tmp.path(),
        &["config", "core.hooksPath", hooks.to_str().unwrap()],
    );
    let gate = HookGate::install(&hooks, "pre-commit", "gh-gate-commit");
    std::fs::write(worktree.join("tracked.txt"), "held\n").unwrap();
    git(&worktree, &["add", "tracked.txt"]);
    let repo = tmp.path().to_path_buf();
    let commit = request(session.id, &["commit", "-qm", "held"]);
    let committing = std::thread::spawn(move || {
        common::open_fixture_repository_path_broker(&repo)
            .unwrap()
            .into_broker()
            .run_coordinated_operation(commit)
    });
    gate.wait_started();

    let mut edit = github_request(
        session.id,
        "Owner/Repo",
        &["pr", "edit", "7", "--base", "main"],
    );
    edit.scope = None;
    edit.declared_effect = None;
    edit.authorization_reason = Some("regression".into());
    let edited = broker.run_coordinated_operation_with_wait(edit, QueueWait::Refuse);
    gate.release();
    let committed = committing.join().unwrap().expect("held commit completes");

    assert_lock_busy(edited, "a repository-lane GitHub write");
    assert!(committed.ok());
    assert!(committed.operation.scope.starts_with("session-commit:"));
}

/// A narrow push whose process died while running is marked unknown by the
/// next operation on its branch and blocks it; another branch proceeds and
/// leaves the dead record alone.
#[cfg(unix)]
#[test]
fn a_crashed_narrow_push_blocks_its_own_branch_only() {
    let mut fx = LaneFixture::new(&["crashed-push", "live-push"]);
    let crashed_branch = fx.branch(0);
    let live_branch = fx.branch(1);
    let crashed_sha = fx.commit_plain(0, "crashed\n");
    let repository = GitRepo::discover(&fx.worktrees[0])
        .unwrap()
        .resolve_remote_target("origin", None)
        .unwrap()
        .coordination_key;
    let refspec = format!("{crashed_sha}:refs/heads/{crashed_branch}");
    let command = [
        "git",
        "push",
        "--no-follow-tags",
        "--porcelain",
        "--",
        "origin",
        refspec.as_str(),
    ];
    let crashed = fx
        .broker
        .store()
        .create_coordinated_operation(&NewCoordinatedOperation {
            session_id: fx.sessions[0],
            provider: OperationProvider::Git,
            repository,
            scope: format!("session-push:refs/heads/{crashed_branch}"),
            effect: OperationEffect::Write,
            authorization_reason: Some("simulated crashed push".into()),
            command_json: serde_json::to_string(&command).unwrap(),
            pid: exited_child_pid(),
            host_operation_id: None,
            identity_provenance: OperationIdentityProvenance::VerifiedCanonical,
        })
        .unwrap()
        .id;
    fx.broker
        .store()
        .transition_coordinated_operation(crashed, OperationStatus::Running, None, None)
        .unwrap();

    let live_sha = fx.commit_plain(1, "live\n");
    let live = fx.strict_push(1, &live_sha, &live_branch);
    assert!(fx.try_now(live).expect("another branch proceeds").ok());
    let untouched = fx
        .broker
        .store()
        .coordinated_operation(crashed)
        .unwrap()
        .unwrap();
    assert_eq!(untouched.status, OperationStatus::Running);

    let retry = fx.strict_push(0, &crashed_sha, &crashed_branch);
    match fx.try_now(retry) {
        Err(BrokerOpError::CoordinatedOperationBlocked { operation_id, .. }) => {
            assert_eq!(operation_id, crashed)
        }
        other => panic!("a second push of the crashed branch must be blocked: {other:?}"),
    }
    let marked = fx
        .broker
        .store()
        .coordinated_operation(crashed)
        .unwrap()
        .unwrap();
    assert_eq!(marked.status, OperationStatus::OutcomeUnknown);

    let live_sha = fx.commit_plain(1, "live again\n");
    let live = fx.strict_push(1, &live_sha, &live_branch);
    assert!(
        fx.try_now(live)
            .expect("the unknown push does not block another branch")
            .ok()
    );
}
