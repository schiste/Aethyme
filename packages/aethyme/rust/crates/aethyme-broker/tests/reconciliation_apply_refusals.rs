//! What `integration reconcile` refuses, and what it leaves behind when the
//! ref or the database cannot be updated. The integration leftovers are built
//! the way local promotion left them; upstream is a local tracking ref.

use std::path::{Path, PathBuf};
use std::process::Command;

mod common;
use common::open_fixture_repository_path_broker as fixture_broker;

use aethyme_broker::{
    BrokerOpError, IntegrationReconcileClassification as Class, IntegrationReconcileOptions,
    IntegrationReconcileReport, MergeStatus,
};

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(args)
        .current_dir(root)
        .env("GIT_AUTHOR_NAME", "test")
        .env("GIT_AUTHOR_EMAIL", "test@example.test")
        .env("GIT_COMMITTER_NAME", "test")
        .env("GIT_COMMITTER_EMAIL", "test@example.test")
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout)
        .trim_end()
        .to_string()
}

fn commit(root: &Path, path: &str, content: &str) -> String {
    std::fs::write(root.join(path), content).unwrap();
    git(root, &["add", path]);
    git(root, &["commit", "-qm", &format!("write {path}")]);
    git(root, &["rev-parse", "HEAD"])
}

struct Repo {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    broker: common::FixtureBroker,
}

impl Repo {
    fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("repo");
        std::fs::create_dir(&root).unwrap();
        git(&root, &["init", "-q", "-b", "main"]);
        std::fs::write(root.join(".gitignore"), ".aethyme/\n*.json\n").unwrap();
        std::fs::write(root.join("a.txt"), "base\n").unwrap();
        git(&root, &["add", "."]);
        git(&root, &["commit", "-qm", "initial"]);
        let broker = fixture_broker(&root).unwrap();
        Self {
            _tmp: tmp,
            root,
            broker,
        }
    }

    /// Submit one session that writes `path`, without promoting it. With
    /// `on_integration` the session starts from the integration tip.
    fn submit(
        &mut self,
        path: &str,
        content: &str,
        on_integration: bool,
    ) -> aethyme_broker::MergeQueueEntry {
        let session = self.broker.start_worktree(path, None).unwrap();
        let worktree = PathBuf::from(&session.worktree_path);
        if on_integration {
            git(&worktree, &["merge", "-q", "aethyme/integration"]);
        }
        commit(&worktree, path, content);
        let outcome = self.broker.submit(session.id).unwrap();
        assert_eq!(outcome.entry.status, MergeStatus::Verified);
        outcome.entry
    }

    fn promote(&mut self, path: &str, content: &str) -> (i64, String) {
        let entry = self.submit(path, content, false);
        let commit = common::promote_like_before_removal(&self.root, &entry);
        (entry.id, commit)
    }

    /// Publish one commit writing `files` on top of local main as
    /// `origin/main`, leaving local main where it was.
    fn upstream(&self, files: &[(&str, &str)]) -> String {
        git(&self.root, &["switch", "-qc", "external", "main"]);
        for (path, content) in files {
            std::fs::write(self.root.join(path), content).unwrap();
            git(&self.root, &["add", path]);
        }
        git(&self.root, &["commit", "-qm", "external work"]);
        let head = git(&self.root, &["rev-parse", "HEAD"]);
        git(
            &self.root,
            &["update-ref", "refs/remotes/origin/main", &head],
        );
        git(&self.root, &["switch", "-q", "main"]);
        git(&self.root, &["branch", "-qD", "external"]);
        head
    }

    fn integration(&self) -> String {
        git(&self.root, &["rev-parse", "refs/heads/aethyme/integration"])
    }

    fn reconcile(
        &mut self,
        confirm: Option<&str>,
        resolution_file: Option<&Path>,
        apply: bool,
    ) -> Result<IntegrationReconcileReport, BrokerOpError> {
        self.broker
            .reconcile_integration(IntegrationReconcileOptions {
                upstream: "origin/main".into(),
                apply,
                resolution_file: resolution_file.map(Path::to_path_buf),
                confirm: confirm.map(str::to_string),
            })
    }

    fn dry_run(&mut self) -> IntegrationReconcileReport {
        self.reconcile(None, None, false).unwrap()
    }

    fn status(&mut self, entry: i64) -> MergeStatus {
        self.broker
            .store()
            .merge_queue()
            .unwrap()
            .into_iter()
            .find(|row| row.id == entry)
            .unwrap()
            .status
    }

    fn database(&self) -> rusqlite::Connection {
        rusqlite::Connection::open(aethyme_broker::broker_db_path(&self.root).unwrap()).unwrap()
    }

    fn pending_intents(&self) -> i64 {
        self.database()
            .query_row(
                "SELECT COUNT(*) FROM integration_reconciliation_intent",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }

    fn fail_statement(&self, event: &str, table: &str) {
        self.database()
            .execute_batch(&format!(
                "CREATE TRIGGER injected BEFORE {event} ON {table}
                 BEGIN SELECT RAISE(ABORT, 'injected failure'); END"
            ))
            .unwrap();
    }

    fn repair_database(&self) {
        self.database()
            .execute_batch("DROP TRIGGER injected")
            .unwrap();
    }

    #[cfg(unix)]
    fn ref_hook(&self, script: &str) {
        use std::os::unix::fs::PermissionsExt as _;
        let path = self.root.join(".git/hooks/reference-transaction");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        git(&self.root, &["config", "core.hooksPath", ".git/hooks"]);
    }

    /// One pending promotion and unrelated upstream work: a plan that applies.
    fn applicable() -> (Self, i64, String, String) {
        let mut repo = Self::new();
        let (entry, _) = repo.promote("b.txt", "pending\n");
        repo.upstream(&[("c.txt", "external\n")]);
        let old = repo.integration();
        let plan = repo.dry_run();
        assert!(plan.safe, "{plan:#?}");
        assert_eq!(plan.entries[0].classification, Class::StillPending);
        let digest = plan.plan_digest.unwrap();
        (repo, entry, old, digest)
    }
}

/// Write an operator attestation that `entries` are superseded upstream.
fn attestation(repo: &Repo, upstream: &str, entries: &[(i64, &str)]) -> PathBuf {
    let path = repo.root.join("resolution.json");
    let resolutions: Vec<_> = entries
        .iter()
        .map(|(entry, commit)| {
            serde_json::json!({
                "queue_entry_id": entry,
                "old_merge_commit": commit,
                "classification": "superseded_upstream",
                "reason": "upstream rewrote this on purpose",
            })
        })
        .collect();
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 2,
            "upstream_ref": "origin/main",
            "upstream_commit": upstream,
            "old_integration": repo.integration(),
            "operator": "operator@example.test",
            "resolutions": resolutions,
        }))
        .unwrap(),
    )
    .unwrap();
    path
}

#[test]
fn an_unknown_upstream_ref_is_refused() {
    let mut repo = Repo::new();
    let error = repo.reconcile(None, None, false).unwrap_err();
    assert!(
        matches!(&error, BrokerOpError::UpstreamRefNotFound { upstream } if upstream == "origin/main"),
        "{error}"
    );
}

#[test]
fn a_confirmation_that_is_not_a_digest_applies_nothing() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    for confirm in ["abc".to_string(), "g".repeat(64), digest[..63].to_string()] {
        let error = repo.reconcile(Some(&confirm), None, true).unwrap_err();
        assert!(
            matches!(error, BrokerOpError::ReconciliationConfirmationNotSha256),
            "{error}"
        );
        assert_eq!(repo.pending_intents(), 0);
        assert_eq!(repo.integration(), old);
        assert_eq!(repo.status(entry), MergeStatus::Promoted);
    }
}

#[test]
fn a_journal_that_cannot_be_written_moves_no_ref() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    repo.fail_statement("INSERT", "integration_reconciliation_intent");
    let error = repo.reconcile(Some(&digest), None, true).unwrap_err();
    assert!(error.to_string().contains("injected failure"), "{error}");
    assert_eq!(repo.pending_intents(), 0);
    assert_eq!(repo.integration(), old);
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
}

#[test]
fn a_locked_integration_ref_aborts_the_journal() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    let lock = repo.root.join(".git/refs/heads/aethyme/integration.lock");
    std::fs::write(&lock, "").unwrap();
    let error = repo.reconcile(Some(&digest), None, true).unwrap_err();
    assert!(error.to_string().contains("update-ref"), "{error}");
    assert_eq!(repo.integration(), old);
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
    assert_eq!(repo.pending_intents(), 0);

    std::fs::remove_file(lock).unwrap();
    assert!(
        repo.reconcile(Some(&digest), None, true).unwrap().applied,
        "the same reviewed plan applies once the lock is gone"
    );
}

#[test]
fn a_failed_database_update_puts_the_integration_ref_back() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    repo.fail_statement("UPDATE", "merge_queue");
    let error = repo.reconcile(Some(&digest), None, true).unwrap_err();
    assert!(error.to_string().contains("injected failure"), "{error}");
    assert_eq!(repo.integration(), old);
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
    assert_eq!(repo.pending_intents(), 0);
}

/// The hook rejects the transaction that would restore the old tip.
#[cfg(unix)]
#[test]
fn a_rollback_that_also_fails_keeps_the_journal_for_recovery() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    repo.fail_statement("UPDATE", "merge_queue");
    repo.ref_hook(&format!(
        "while read old new ref; do [ \"$new\" = {old} ] && exit 1; done; exit 0"
    ));
    let error = repo.reconcile(Some(&digest), None, true).unwrap_err();
    assert!(
        matches!(&error, BrokerOpError::ReconciliationRollbackFailed { reason }
            if reason.contains("injected failure") && reason.contains("ref rollback error")),
        "{error}"
    );
    let advanced = repo.integration();
    assert_ne!(advanced, old);
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
    assert_eq!(repo.pending_intents(), 1);

    repo.repair_database();
    repo.dry_run();
    assert_eq!(repo.pending_intents(), 0);
    assert_eq!(repo.integration(), advanced);
}

/// The hook installs the planned tip itself and then fails the broker's own
/// update, as another writer winning the race would.
#[cfg(unix)]
fn another_writer_installs_the_tip(repo: &Repo) {
    repo.ref_hook(
        "[ \"$1\" = prepared ] || exit 0
         while read old new ref; do
           [ \"$ref\" = refs/heads/aethyme/integration ] || continue
           echo \"$new\" > .git/refs/heads/aethyme/integration
           exit 1
         done",
    );
}

#[cfg(unix)]
#[test]
fn a_tip_another_writer_installed_is_accepted_and_the_queue_finalized() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    another_writer_installs_the_tip(&repo);
    let report = repo.reconcile(Some(&digest), None, true).unwrap();
    assert!(report.applied, "{report:#?}");
    assert_eq!(repo.integration(), report.new_integration);
    assert_ne!(report.new_integration, old);
    let rows = repo.broker.store().merge_queue().unwrap();
    let row = rows.iter().find(|row| row.id == entry).unwrap();
    assert!(
        row.details_json
            .as_deref()
            .unwrap()
            .contains("reconciled_from"),
        "{row:?}"
    );
    assert_eq!(repo.pending_intents(), 0);
}

#[cfg(unix)]
#[test]
fn another_writers_tip_is_not_rolled_back_when_the_database_fails() {
    let (mut repo, entry, old, digest) = Repo::applicable();
    another_writer_installs_the_tip(&repo);
    repo.fail_statement("UPDATE", "merge_queue");
    let error = repo.reconcile(Some(&digest), None, true).unwrap_err();
    assert!(error.to_string().contains("injected failure"), "{error}");
    assert_ne!(
        repo.integration(),
        old,
        "not this process's advance to undo"
    );
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
    assert_eq!(repo.pending_intents(), 1);
}

#[test]
fn divergent_main_is_refused_without_a_switch_hint() {
    let mut repo = Repo::new();
    repo.promote("b.txt", "pending\n");
    repo.upstream(&[("c.txt", "external\n")]);
    let main = commit(&repo.root, "local.txt", "local\n");
    let old = repo.integration();

    let report = repo.dry_run();
    assert!(!report.safe && !report.applied);
    assert!(
        report.warnings[0].contains(&format!("local main {main} is not an ancestor")),
        "{:?}",
        report.warnings
    );
    assert!(
        report.next_action.starts_with("inspect the main/upstream"),
        "{}",
        report.next_action
    );
    assert!(report.entries.is_empty() && report.plan_digest.is_none());
    assert_eq!(repo.integration(), old);
}

#[test]
fn an_absorbed_upstream_seen_from_another_branch_names_the_switch() {
    let mut repo = Repo::new();
    repo.promote("b.txt", "pending\n");
    let upstream = repo.upstream(&[("c.txt", "external\n")]);
    git(&repo.root, &["switch", "-qc", "topic", &upstream]);
    commit(&repo.root, "local.txt", "local\n");
    let old = repo.integration();

    let report = repo.dry_run();
    assert!(!report.safe);
    assert!(
        report.warnings[0].contains("refusing to rebuild integration behind"),
        "{:?}",
        report.warnings
    );
    assert!(
        report.next_action.contains("git switch main"),
        "{}",
        report.next_action
    );
    assert_eq!(repo.integration(), old);
}

#[test]
fn a_conflict_blocks_every_later_entry_until_an_operator_attests_it() {
    let mut repo = Repo::new();
    let (first, first_commit) = repo.promote("a.txt", "ours\n");
    let (second, _) = repo.promote("b.txt", "pending\n");
    let upstream = repo.upstream(&[("a.txt", "theirs\n")]);
    let old = repo.integration();

    let blocked = repo.reconcile(None, None, true).unwrap();
    assert!(!blocked.safe && !blocked.applied, "{blocked:#?}");
    assert_eq!(
        blocked.entries[0].classification,
        Class::GenuinelyConflicting
    );
    assert_eq!(blocked.entries[0].conflicts, vec!["a.txt"]);
    assert_eq!(blocked.entries[1].classification, Class::Ambiguous);
    assert_eq!(
        blocked.entries[1].evidence,
        "cannot classify safely after an earlier unresolved replay"
    );
    assert!(
        blocked
            .next_action
            .starts_with("automatic evidence is insufficient"),
        "{}",
        blocked.next_action
    );
    assert_eq!(repo.integration(), old);

    // An attestation that names no entry is not an attestation.
    let path = attestation(&repo, &upstream, &[]);
    let error = repo.reconcile(None, Some(&path), false).unwrap_err();
    assert!(error.to_string().contains("at least one entry"), "{error}");

    let path = attestation(&repo, &upstream, &[(first, &first_commit)]);
    let plan = repo.reconcile(None, Some(&path), false).unwrap();
    assert!(plan.safe, "{plan:#?}");
    assert_eq!(plan.entries[0].classification, Class::SupersededUpstream);
    let audit = plan.entries[0].operator_resolution.as_ref().unwrap();
    assert_eq!(audit.operator, "operator@example.test");
    assert_eq!(audit.old_integration, old);
    assert_eq!(plan.entries[1].classification, Class::StillPending);
    assert_eq!(repo.integration(), old, "a dry-run moves nothing");

    let digest = plan.plan_digest.unwrap();
    let applied = repo.reconcile(Some(&digest), Some(&path), true).unwrap();
    assert!(applied.applied, "{applied:#?}");
    assert_eq!(repo.status(first), MergeStatus::ExternallyLanded);
    assert_eq!(repo.status(second), MergeStatus::Promoted);
    assert_eq!(
        git(&repo.root, &["show", "aethyme/integration:a.txt"]),
        "theirs"
    );
    assert_eq!(
        git(&repo.root, &["show", "aethyme/integration:b.txt"]),
        "pending"
    );
}

#[test]
fn an_attestation_short_of_every_conflict_is_not_applied() {
    let mut repo = Repo::new();
    let (first, first_commit) = repo.promote("a.txt", "ours\n");
    repo.promote("b.txt", "ours\n");
    let upstream = repo.upstream(&[("a.txt", "theirs\n"), ("b.txt", "theirs\n")]);
    let old = repo.integration();
    let path = attestation(&repo, &upstream, &[(first, &first_commit)]);

    let report = repo.reconcile(None, Some(&path), true).unwrap();
    assert!(!report.safe && !report.applied, "{report:#?}");
    assert!(
        report
            .next_action
            .starts_with("the resolution file does not cover"),
        "{}",
        report.next_action
    );
    assert_eq!(repo.integration(), old);
}

#[test]
fn an_attestation_for_work_already_proven_upstream_is_refused() {
    let mut repo = Repo::new();
    let (entry, commit) = repo.promote("a.txt", "ours\n");
    let upstream = repo.upstream(&[("a.txt", "ours\n")]);
    let old = repo.integration();
    let path = attestation(&repo, &upstream, &[(entry, &commit)]);

    let error = repo.reconcile(None, Some(&path), false).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("already classified automatically as already_landed"),
        "{error}"
    );
    assert_eq!(repo.integration(), old);
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
}

/// The second session starts from integration, so its head also carries the
/// first, unpublished change; only its own delta is upstream.
#[test]
fn a_delta_already_upstream_is_superseded_while_its_predecessor_stays_pending() {
    let mut repo = Repo::new();
    let (first, _) = repo.promote("a.txt", "first\n");
    let stacked = repo.submit("b.txt", "second\n", true);
    common::promote_like_before_removal(&repo.root, &stacked);
    repo.upstream(&[("b.txt", "second\n")]);

    let plan = repo.dry_run();
    assert!(plan.safe, "{plan:#?}");
    let of = |id: i64| {
        plan.entries
            .iter()
            .find(|entry| entry.queue_entry_id == id)
            .unwrap()
    };
    assert_eq!(of(first).classification, Class::StillPending);
    assert_eq!(of(stacked.id).classification, Class::SupersededUpstream);
    assert!(
        of(stacked.id).evidence.contains("content-empty"),
        "{:?}",
        of(stacked.id)
    );
}

/// A promotion whose integration commit changed nothing gives no paths to
/// prove it by.
#[test]
fn a_promotion_with_no_changed_paths_is_ambiguous() {
    let mut repo = Repo::new();
    let entry = repo.submit("b.txt", "never merged\n", false);
    let empty = common::commit_onto_integration(&repo.root, &[], "empty promotion");
    repo.database()
        .execute(
            "UPDATE merge_queue SET status = 'promoted',
                 details_json = json_set(COALESCE(details_json, '{}'), '$.commit', ?2)
             WHERE id = ?1",
            rusqlite::params![entry.id, empty],
        )
        .unwrap();
    repo.upstream(&[("c.txt", "external\n")]);

    let report = repo.reconcile(None, None, true).unwrap();
    assert!(!report.safe && !report.applied, "{report:#?}");
    assert_eq!(report.entries[0].classification, Class::Ambiguous);
    assert_eq!(
        report.entries[0].evidence,
        "promotion has no changed-path evidence"
    );
    assert_eq!(repo.integration(), empty);
}

#[test]
fn a_reviewed_empty_unrecorded_commit_is_dropped() {
    let mut repo = Repo::new();
    let (entry, _) = repo.promote("b.txt", "pending\n");
    let empty = common::commit_onto_integration(&repo.root, &[], "empty marker");
    let upstream = repo.upstream(&[("c.txt", "external\n")]);
    let path = repo.root.join("resolution.json");
    std::fs::write(
        &path,
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 2,
            "upstream_ref": "origin/main",
            "upstream_commit": upstream,
            "old_integration": empty,
            "operator": "operator@example.test",
            "unrecorded_resolutions": [{
                "integration_commit": empty,
                "disposition": "drop_because_content_empty",
                "reason": "nothing to keep",
            }],
        }))
        .unwrap(),
    )
    .unwrap();

    let plan = repo.reconcile(None, Some(&path), false).unwrap();
    assert!(plan.safe, "{plan:#?}");
    let dropped = plan
        .plan
        .commits
        .iter()
        .find(|commit| commit.commit == empty)
        .unwrap();
    assert_eq!(
        dropped.execution_evidence.as_deref(),
        Some("operator reviewed this commit as content-empty")
    );
    assert!(dropped.replayed_commit.is_none());
    let digest = plan.plan_digest.unwrap();
    assert!(
        repo.reconcile(Some(&digest), Some(&path), true)
            .unwrap()
            .applied
    );
    assert_eq!(repo.status(entry), MergeStatus::Promoted);
    assert_eq!(
        git(
            &repo.root,
            &["rev-list", "--count", "origin/main..aethyme/integration"]
        ),
        "1",
        "only the pending promotion is replayed"
    );
}

#[test]
fn unrecorded_work_without_a_reviewed_disposition_gives_no_plan_digest() {
    let mut repo = Repo::new();
    repo.promote("b.txt", "pending\n");
    let unrecorded =
        common::commit_onto_integration(&repo.root, &[("d.txt", "by hand\n")], "unrecorded work");
    repo.upstream(&[("c.txt", "external\n")]);

    let report = repo.reconcile(None, None, true).unwrap();

    assert_eq!(report.plan_digest, None, "{report:#?}");
    assert!(
        report
            .next_action
            .contains("--write-resolution-template <path> --dry-run"),
        "{}",
        report.next_action
    );
    assert!(
        report
            .warnings
            .iter()
            .any(|warning| warning.contains(&unrecorded)),
        "{:?}",
        report.warnings
    );
    assert!(report.resolution_template.is_some(), "{report:#?}");
    assert!(!report.safe && !report.applied, "{report:#?}");
    assert_eq!(repo.integration(), unrecorded);
    assert_eq!(repo.pending_intents(), 0);
}
