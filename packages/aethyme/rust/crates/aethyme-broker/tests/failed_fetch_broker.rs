//! A coordinated fetch that fails must not write-block the repository.

use std::path::Path;

use aethyme_broker::{
    BrokerOpError, CoordinatedCommand, GitRepo, OperationProvider, OperationStatus,
};

mod common;
#[path = "failed_fetch/fixture.rs"]
mod fixture;

fn command(session_id: i64, worktree: &Path, args: &[&str]) -> CoordinatedCommand {
    let remote_command = args[0] == "fetch";
    CoordinatedCommand {
        session_id,
        provider: OperationProvider::Git,
        repository: None,
        resolved_target: remote_command.then(|| {
            GitRepo::discover(worktree)
                .unwrap()
                .resolve_remote_target("origin", None)
                .unwrap()
        }),
        scope: None,
        declared_effect: None,
        destructive_confirmed: false,
        cross_session: None,
        ref_write_acknowledged: false,
        authorization_reason: Some("test a failing fetch".into()),
        args: args.iter().map(|arg| (*arg).into()).collect(),
    }
}

#[test]
fn a_leftover_commit_graph_lock_neither_fails_a_fetch_nor_blocks_writes() {
    let root = common::canonical_tempdir();
    let repo = fixture::behind_repository(root.path());
    let (mut broker, id, worktree) = fixture::session(root.path(), &repo);
    fixture::leave_commit_graph_lock(&repo);

    let report = broker
        .run_coordinated_operation(command(id, &worktree, &["fetch", "origin"]))
        .unwrap();
    assert_eq!(report.operation.status, OperationStatus::Succeeded);

    // Asked to write the graph, the fetch hits the lock after its ref moved.
    fixture::git(&repo, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    let report = broker
        .run_coordinated_operation(command(
            id,
            &worktree,
            &["fetch", "--write-commit-graph", "origin"],
        ))
        .unwrap();
    assert!(!report.command_success, "the lock must fail this fetch");
    assert_eq!(report.operation.status, OperationStatus::Failed);
    let details: serde_json::Value =
        serde_json::from_str(report.operation.details_json.as_deref().unwrap()).unwrap();
    assert_eq!(details["failure_class"], "fetch_exited_with_error");
    assert!(
        details["message"]
            .as_str()
            .unwrap()
            .contains("local refs may already have moved")
    );
    assert!(report.unknown_outcome_recovery().is_none());
    let after = broker
        .run_coordinated_operation(command(id, &worktree, &["branch", "after-graph-lock"]))
        .unwrap();
    assert!(after.ok());
}

#[test]
fn a_fetch_that_cannot_lock_its_ref_settles_as_failed() {
    let root = common::canonical_tempdir();
    let repo = fixture::behind_repository(root.path());
    let (mut broker, id, worktree) = fixture::session(root.path(), &repo);
    std::fs::write(repo.join(".git/refs/remotes/origin/main.lock"), "").unwrap();

    let report = broker
        .run_coordinated_operation(command(id, &worktree, &["fetch", "origin"]))
        .unwrap();
    assert!(!report.command_success, "the ref lock must fail this fetch");
    assert_eq!(report.operation.status, OperationStatus::Failed);
    let after = broker
        .run_coordinated_operation(command(id, &worktree, &["branch", "after-ref-lock"]))
        .unwrap();
    assert!(after.ok());
}

#[test]
fn a_fetch_that_names_its_own_upload_pack_stays_unknown() {
    let root = common::canonical_tempdir();
    let repo = fixture::behind_repository(root.path());
    let (mut broker, id, worktree) = fixture::session(root.path(), &repo);

    let report = broker
        .run_coordinated_operation(command(
            id,
            &worktree,
            &["fetch", "--upload-pack=false", "origin"],
        ))
        .unwrap();
    assert_eq!(report.operation.status, OperationStatus::OutcomeUnknown);
    let blocked = broker
        .run_coordinated_operation(command(id, &worktree, &["branch", "after-upload-pack"]))
        .unwrap_err();
    assert!(
        matches!(blocked, BrokerOpError::CoordinatedOperationBlocked { .. }),
        "{blocked}"
    );
}
