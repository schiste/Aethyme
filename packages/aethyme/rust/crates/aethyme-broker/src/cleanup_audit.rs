//! One repository's retained worktrees, judged by content against a named
//! snapshot of the authoritative target (#354).
//!
//! The cleanup plan answers "what may be removed" with one label per session,
//! and anything it cannot prove by ancestry or a recorded representation
//! collapses into `unproven_provenance`. That label covers work that landed
//! through a squash merge, work that only reached the integration branch, and
//! work that exists nowhere else -- three situations with three different next
//! actions. An operator separating them had to combine the plan, integration
//! reconciliation, `git worktree list` and the default branch's history by
//! hand, and a stale local `main` quietly made every answer wrong.
//!
//! The audit separates them. It names the exact commits it judged against,
//! prefers the fetched upstream over a local branch that trails it, and
//! recognises delivery by ancestry, by net content (squash), and by patch
//! identity (rebase or cherry-pick).
//!
//! Strictly read-only. It removes nothing and grants nothing: the only way to
//! act on it is the existing cleanup apply, whose digest the audit reports and
//! which binds the same target snapshot, so a target that moves after review
//! invalidates the confirmation instead of widening what it removes.

use crate::git::{GitRepo, GitWorktreeInfo};
pub use crate::representation::LandingEvidence;
use crate::representation::{self, LandingSearchProfile, LandingVerdict, LandingVerdictCache};
use crate::{Broker, BrokerOpError, CleanupPlan, CleanupWorktreePlan, Session, SessionOrigin};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

mod blocker_verdict;
mod committed_work;
mod entry;
mod landing;
mod registration_audit;
mod report_types;
mod session_audit;
mod summary;
mod target_types;
mod targets;

use blocker_verdict::apply_command;
use blocker_verdict::classify_work_state;
use blocker_verdict::describe_committed;
use blocker_verdict::session_blocker;
pub use report_types::AuditDisposition;
pub use report_types::AuditItem;
pub use report_types::AuditPullRequest;
pub use report_types::AuditSummary;
pub use report_types::CleanupAudit;
pub use report_types::CommittedWork;
use summary::summarise;
use target_types::AuditLandingContext;
pub use target_types::AuditOwner;
pub use target_types::AuditTarget;
pub use target_types::CLEANUP_AUDIT_SCHEMA_VERSION;
pub use target_types::CheckoutState;
pub(crate) use target_types::CleanupTargetSnapshot;
use targets::path_key;
use targets::short;

#[cfg(test)]
mod tests {
    use super::*;

    fn git(repository: &Path, args: &[&str]) {
        let _ = git_text(repository, args);
    }

    fn git_text(repository: &Path, args: &[&str]) -> String {
        let output = std::process::Command::new("git")
            .args(args)
            .current_dir(repository)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    #[test]
    fn open_session_reports_work_state_independently_of_lifecycle() {
        let repository = tempfile::tempdir().unwrap();
        git(repository.path(), &["init", "-q", "-b", "main"]);
        git(repository.path(), &["config", "user.name", "Fixture"]);
        git(
            repository.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        git(
            repository.path(),
            &["commit", "--allow-empty", "-qm", "initial"],
        );
        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker.start_worktree("open work", None).unwrap();
        let audit = broker.cleanup_audit().unwrap();
        let item = audit.items.iter().find(|item| matches!(item.owner, AuditOwner::Session { session_id, .. } if session_id == session.id)).unwrap();
        assert_eq!(item.disposition, AuditDisposition::Live);
        assert_eq!(item.work_state, "delivered");
        assert!(!item.removable);
        assert!(item.pull_requests.is_empty());

        std::fs::write(
            Path::new(&session.worktree_path).join("unfinished.txt"),
            "unfinished",
        )
        .unwrap();
        let audit = broker.cleanup_audit().unwrap();
        let item = audit.items.iter().find(|item| matches!(item.owner, AuditOwner::Session { session_id, .. } if session_id == session.id)).unwrap();
        assert_eq!(item.disposition, AuditDisposition::Live);
        assert_eq!(item.work_state, "uncommitted");
        assert!(!item.removable);
        assert!(audit.summary.by_work_state["uncommitted"] >= 1);
    }

    #[test]
    fn cleanup_audit_warns_when_root_reconciliation_is_incomplete() {
        let repository = tempfile::tempdir().unwrap();
        git(repository.path(), &["init", "-q", "-b", "main"]);
        git(repository.path(), &["config", "user.name", "Fixture"]);
        git(
            repository.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        git(
            repository.path(),
            &["commit", "--allow-empty", "-qm", "initial"],
        );

        let storage = crate::test_storage::TestStorage::new();
        let broker = storage.open(repository.path()).unwrap();
        let mut incomplete = crate::worktree_reconcile::summarise(&[], 2);
        incomplete.complete = false;
        incomplete.sized = false;

        let audit = broker
            .cleanup_audit_with_reconciliation(|| Ok(incomplete))
            .unwrap();

        let warning = audit
            .warnings
            .iter()
            .find(|warning| warning.contains("worktree-root reconciliation incomplete"))
            .expect("the audit must expose incomplete root reconciliation");
        assert!(warning.contains("scanned 2 root(s)"), "{warning}");
        assert!(warning.contains("may be incomplete"), "{warning}");
        let json = serde_json::to_value(audit).unwrap();
        assert!(json["warnings"].as_array().unwrap().iter().any(|warning| {
            warning
                .as_str()
                .is_some_and(|warning| warning.contains("worktree-root reconciliation incomplete"))
        }));
    }

    #[test]
    fn cleanup_audit_reuses_the_cleanup_plans_complete_landing_proof() {
        let repository = tempfile::tempdir().unwrap();
        git(repository.path(), &["init", "-q", "-b", "main"]);
        git(repository.path(), &["config", "user.name", "Fixture"]);
        git(
            repository.path(),
            &["config", "user.email", "fixture@example.invalid"],
        );
        git(
            repository.path(),
            &["commit", "--allow-empty", "-qm", "initial"],
        );

        let storage = crate::test_storage::TestStorage::new();
        let mut broker = storage.open(repository.path()).unwrap();
        let session = broker.start_worktree("squashed work", None).unwrap();
        let worktree = Path::new(&session.worktree_path);
        std::fs::write(worktree.join("feature.txt"), "session content\n").unwrap();
        git(worktree, &["add", "feature.txt"]);
        git(worktree, &["commit", "-qm", "session feature"]);
        let head = git_text(worktree, &["rev-parse", "HEAD"]);

        git(
            repository.path(),
            &["merge", "--squash", session.branch.as_str()],
        );
        git(
            repository.path(),
            &["commit", "-qm", "squash session feature"],
        );
        let target = git_text(repository.path(), &["rev-parse", "HEAD"]);
        broker.close(session.id).unwrap();

        let mut cache = LandingVerdictCache::default();
        let audit = broker
            .cleanup_audit_with_cache_and_reconciliation(&mut cache, || {
                broker.reconcile_worktree_directories(true)
            })
            .unwrap();

        let item = audit
            .items
            .iter()
            .find(|item| {
                matches!(
                    &item.owner,
                    AuditOwner::Session { session_id, .. } if *session_id == session.id
                )
            })
            .expect("the closed session remains in the audit");
        assert_eq!(audit.target.proof_commit, target);
        assert_eq!(item.head.as_deref(), Some(head.as_str()));
        assert_eq!(item.disposition, AuditDisposition::InTarget);
        assert!(
            item.removable,
            "the audit still agrees with plan eligibility"
        );
        assert!(matches!(
            &item.committed,
            Some(CommittedWork::InTarget {
                evidence: crate::LandingEvidence::Content,
                landed_by: Some(landed_by),
            }) if landed_by == &target
        ));
        assert_eq!(
            audit.cleanup_plan_digest,
            broker.cleanup_plan().unwrap().digest,
            "sharing a complete proof leaves the standalone cleanup plan unchanged"
        );
        assert!(cache.hits() > 0, "audit reuses the plan's exact proof");
    }
}
