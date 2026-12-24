//! Opt-in, session-owned pull-request review coordination.
//!
//! The state machine is provider-neutral. GitHub is currently the only
//! execution adapter, and it is invoked only by explicit broker commands.

use crate::broker::{Broker, BrokerOpError};
use crate::operations::CoordinatedCommand;
use crate::types::{MergeQueueEntry, OperationEffect, OperationProvider, OperationStatus};
use sha2::{Digest, Sha256};
use std::path::Path;
use std::process::Command;

mod check_runs;
mod evidence;
mod head_prefix;
mod policy;
mod registration;
mod reporting;
mod required;
mod snapshot;
mod states;
mod submission;
mod unlock;

use check_runs::load_check_run_evidence;
#[cfg(test)]
use check_runs::parse_check_run_evidence;
use evidence::require_satisfied_evidence;
use evidence::validate_full_sha;
use evidence::validate_snapshot;
use evidence::validate_snapshot_identity;
use head_prefix::now_ms;
pub use head_prefix::resolve_review_head_prefix;
use reporting::display_slug;
use reporting::report;
use reporting::review_error;
use reporting::snapshot_digest;
use required::require_enabled;
use required::required_lifecycle;
use required::required_live_lifecycle;
use required::review_recovery_reason_digest;
pub use snapshot::load_review_provider_snapshot;
pub(crate) use snapshot::load_review_provider_snapshot_bounded;
use states::validate_policy_token;

pub const REVIEW_POLICY_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ReviewProvider {
    #[default]
    Github,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ReviewEvidenceAdapter {
    #[default]
    GithubApproval,
    GithubCheckRun,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "snake_case")]
#[derive(Default)]
pub enum ValidationUnlockAdapter {
    #[default]
    GithubLabel,
    GithubWorkflow,
    CloudBuildManualTrigger,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReviewPolicy {
    pub schema_version: u32,
    pub enabled: bool,
    pub provider: ReviewProvider,
    pub evidence_adapter: ReviewEvidenceAdapter,
    pub required_approvals: u32,
    pub evidence_check_name: Option<String>,
    pub evidence_app_slug: Option<String>,
    pub unlock_adapter: ValidationUnlockAdapter,
    pub unlock_label: String,
    pub workflow: Option<String>,
    /// Run one review for the session's open, non-draft pull request right
    /// after `broker push` publishes it (classification, projection and rule
    /// actions), instead of waiting for a `review tick`. Off by default.
    pub run_on_push: bool,
    /// Wall-clock budget the push waits for that review run. A run past it is
    /// reported and keeps going in the background, never killed mid-write;
    /// the push itself still succeeds.
    pub run_on_push_budget_secs: u64,
}

/// Default budget for the review run `run_on_push` starts.
pub const DEFAULT_RUN_ON_PUSH_BUDGET_SECS: u64 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReviewLifecycleState {
    DraftOpened,
    LocalSubmissionVerified,
    ReviewRequested,
    ChangesRequested,
    ReplacementCommitSubmitted,
    ReviewSatisfied,
    ValidationUnlocked,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewLifecycle {
    pub id: i64,
    pub session_id: i64,
    pub queue_entry_id: Option<i64>,
    pub repository: String,
    pub target_branch: String,
    pub pr_number: i64,
    pub commit_sha: String,
    pub state: ReviewLifecycleState,
    pub generation: i64,
    pub evidence_digest: Option<String>,
    pub unlock_operation_id: Option<i64>,
    pub active: bool,
    pub abandoned_at: Option<i64>,
    pub abandon_reason_digest: Option<String>,
    pub created_at: i64,
    pub updated_at: i64,
}

#[derive(Debug, Clone)]
pub(crate) struct NewReviewLifecycle {
    pub session_id: i64,
    pub repository: String,
    pub target_branch: String,
    pub pr_number: i64,
    pub commit_sha: String,
    pub evidence_digest: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewLifecycleReport {
    pub policy: ReviewPolicy,
    pub lifecycle: ReviewLifecycle,
    pub changed: bool,
    pub operation_id: Option<i64>,
    pub non_blocking_feedback: bool,
    pub next_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewLifecycleAbandonReport {
    pub lifecycle: ReviewLifecycle,
    pub abandoned: bool,
    pub next_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(tag = "adapter", rename_all = "snake_case")]
pub enum ReviewSatisfactionEvidence {
    GithubApproval {
        satisfied: bool,
        review_decision: Option<String>,
    },
    GithubCheckRun {
        satisfied: bool,
        check_name: String,
        app_slug: String,
        check_run_id: Option<u64>,
        status: Option<String>,
        conclusion: Option<String>,
        head_sha: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct ReviewProviderSnapshot {
    pub repository: String,
    pub pr_number: i64,
    pub target_branch: String,
    pub head_sha: String,
    pub state: String,
    pub is_draft: bool,
    pub review_decision: Option<String>,
    pub satisfaction_evidence: ReviewSatisfactionEvidence,
}

/// Why an abbreviated head could not be turned into exactly one recorded head.
///
/// Two outcomes rather than one, because they are two different mistakes and
/// the operator fixes them differently. Collapsing them would be this module's
/// own defect reintroduced one level up.
#[derive(Debug, PartialEq, Eq)]
pub enum HeadPrefixError {
    /// Not a commit abbreviation at all -- empty, over-long, or not hex.
    Malformed(String),
    /// A well-formed prefix that more than one recorded head begins with.
    Ambiguous(Vec<String>),
}

/// The shortest abbreviation this will resolve.
///
/// `git`'s own floor, and it is about the operator rather than the data: four
/// characters is short enough to be a plausible thing to type and long enough
/// that typing it was a decision. Below that an abbreviation stops being one --
/// `""` in particular matches every recorded head, so an unset shell variable
/// would resolve to whatever single review a dimension happens to have and
/// write a verdict against it.
const MIN_HEAD_PREFIX: usize = 4;

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn config(root: &std::path::Path, body: &str) {
        std::fs::create_dir_all(root.join(".aethyme")).expect("mkdir .aethyme");
        std::fs::write(root.join(".aethyme/config.toml"), body).expect("write config");
    }

    /// The bug that broke `broker submit` for this repository on 2026-09-12:
    /// four other policies live under `[review]`, and this one refused to load
    /// while any of them was configured. `projection` is the name the failure
    /// used, because `toml::Value` sorts its keys and that one sorts first --
    /// so the error pointed at whichever sibling happened to be alphabetically
    /// earliest, never at the real cause.
    #[test]
    fn the_lifecycle_policy_ignores_the_other_policies_under_review() {
        let dir = tempfile::tempdir().expect("tempdir");
        config(
            dir.path(),
            r#"
[review]
enabled = true
unlock_label = "aethyme-validated"

[review.trigger]
enabled = true

[review.routing]
enabled = true

[review.reporting]
max_findings = 3

[review.projection]
enabled = true
"#,
        );
        let policy = ReviewPolicy::load(dir.path())
            .unwrap_or_else(|e| panic!("sibling policies must not block this one: {e}"));
        assert!(policy.enabled);
        assert_eq!(policy.unlock_label, "aethyme-validated");
    }

    /// The half of `deny_unknown_fields` worth keeping. A misspelled scalar
    /// must fail rather than silently take its default -- `unlock_label`
    /// decides which label unlocks validation, and a typo there would leave
    /// the documented label doing nothing with no error anywhere.
    #[test]
    fn a_misspelled_scalar_still_fails_to_load() {
        let dir = tempfile::tempdir().expect("tempdir");
        config(
            dir.path(),
            r#"
[review]
enabled = true
unlock_labl = "ready"
"#,
        );
        match ReviewPolicy::load(dir.path()) {
            Err(BrokerOpError::ReviewLifecycle { reason }) => assert!(
                reason.contains("unlock_labl"),
                "the rejection should name the typo: {reason}"
            ),
            other => panic!("a misspelled key must not be ignored, got {other:?}"),
        }
    }

    fn git(repo: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .args(args)
            .current_dir(repo)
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
        String::from_utf8(output.stdout).unwrap().trim().into()
    }

    fn fixture(enabled: bool) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        git(tmp.path(), &["init", "-q", "-b", "main"]);
        std::fs::create_dir_all(tmp.path().join(".aethyme")).unwrap();
        std::fs::write(tmp.path().join(".gitignore"), "/.aethyme/broker.db*\n").unwrap();
        std::fs::write(tmp.path().join("README.md"), "initial\n").unwrap();
        if enabled {
            std::fs::write(
                tmp.path().join(".aethyme/config.toml"),
                "[review]\nenabled = true\nunlock_adapter = \"github_label\"\n",
            )
            .unwrap();
        }
        git(tmp.path(), &["add", "-A"]);
        git(tmp.path(), &["commit", "-qm", "initial"]);
        git(
            tmp.path(),
            &[
                "remote",
                "add",
                "origin",
                "https://github.com/acme/product.git",
            ],
        );
        tmp
    }

    fn snapshot(head: &str) -> ReviewProviderSnapshot {
        let review_decision = None;
        ReviewProviderSnapshot {
            repository: "github.com/acme/product".into(),
            pr_number: 42,
            target_branch: "main".into(),
            head_sha: head.into(),
            state: "OPEN".into(),
            is_draft: true,
            review_decision: review_decision.clone(),
            satisfaction_evidence: ReviewSatisfactionEvidence::GithubApproval {
                satisfied: false,
                review_decision,
            },
        }
    }

    #[test]
    fn default_policy_is_byte_path_inert_and_explicit_policy_validates() {
        let disabled = fixture(false);
        let mut broker = Broker::open(disabled.path()).unwrap();
        let session = broker.adopt(disabled.path(), None).unwrap();
        let head = git(disabled.path(), &["rev-parse", "HEAD"]);
        let error = broker
            .register_review_lifecycle(session.id, "acme/product", &snapshot(&head), 1)
            .unwrap_err();
        assert!(error.to_string().contains("disabled"));
        assert!(
            broker
                .store()
                .review_lifecycle_for_session(session.id)
                .unwrap()
                .is_none()
        );

        let enabled = fixture(true);
        let policy = ReviewPolicy::load(enabled.path()).unwrap();
        assert!(policy.enabled);
        assert_eq!(policy.required_approvals, 1);
        assert_eq!(policy.unlock_adapter, ValidationUnlockAdapter::GithubLabel);
    }

    #[test]
    fn review_evidence_policy_is_explicit_and_adapter_specific() {
        let default = ReviewPolicy::default();
        assert_eq!(
            default.evidence_adapter,
            ReviewEvidenceAdapter::GithubApproval
        );
        default.validate().unwrap();

        let check_run = ReviewPolicy {
            evidence_adapter: ReviewEvidenceAdapter::GithubCheckRun,
            required_approvals: 0,
            evidence_check_name: Some("review-gate/codex".into()),
            evidence_app_slug: Some("github-actions".into()),
            ..ReviewPolicy::default()
        };
        check_run.validate().unwrap();

        let missing_actor = ReviewPolicy {
            evidence_app_slug: None,
            ..check_run.clone()
        };
        assert!(
            missing_actor
                .validate()
                .unwrap_err()
                .to_string()
                .contains("evidence_app_slug is required")
        );
        let mixed = ReviewPolicy {
            evidence_adapter: ReviewEvidenceAdapter::GithubApproval,
            required_approvals: 1,
            ..check_run
        };
        assert!(
            mixed
                .validate()
                .unwrap_err()
                .to_string()
                .contains("valid only with github_check_run")
        );
    }

    #[test]
    fn check_run_evidence_is_exact_head_actor_bounded_and_deterministic() {
        let head = "a".repeat(40);
        let other = "b".repeat(40);
        let value = serde_json::json!({
            "total_count": 4,
            "check_runs": [
                {"id": 8, "name": "review-gate/codex", "head_sha": head, "status": "completed", "conclusion": "success", "app": {"slug": "untrusted"}},
                {"id": 9, "name": "review-gate/codex", "head_sha": other, "status": "completed", "conclusion": "success", "app": {"slug": "github-actions"}},
                {"id": 10, "name": "review-gate/codex", "head_sha": head, "status": "completed", "conclusion": "failure", "app": {"slug": "github-actions"}},
                {"id": 11, "name": "review-gate/codex", "head_sha": head, "status": "completed", "conclusion": "success", "app": {"slug": "github-actions"}}
            ]
        });
        let evidence =
            parse_check_run_evidence(&value, &head, "review-gate/codex", "github-actions").unwrap();
        assert!(evidence.is_satisfied());
        assert!(matches!(
            evidence,
            ReviewSatisfactionEvidence::GithubCheckRun {
                check_run_id: Some(11),
                ..
            }
        ));

        let truncated = serde_json::json!({
            "total_count": 101,
            "check_runs": []
        });
        assert!(
            parse_check_run_evidence(&truncated, &head, "review-gate/codex", "github-actions")
                .unwrap_err()
                .to_string()
                .contains("truncated")
        );
    }

    #[test]
    fn submissions_and_review_events_follow_exact_provenance() {
        let tmp = fixture(true);
        let mut broker = Broker::open(tmp.path()).unwrap();
        let session = broker.adopt(tmp.path(), None).unwrap();
        let first_head = git(tmp.path(), &["rev-parse", "HEAD"]);
        let registered = broker
            .register_review_lifecycle(session.id, "Acme/Product", &snapshot(&first_head), 10)
            .unwrap();
        assert_eq!(
            registered.lifecycle.state,
            ReviewLifecycleState::DraftOpened
        );
        assert!(registered.changed);
        let duplicate = broker
            .register_review_lifecycle(session.id, "acme/product", &snapshot(&first_head), 11)
            .unwrap();
        assert!(!duplicate.changed);

        let premature = broker
            .request_review(session.id, &snapshot(&first_head), 12)
            .unwrap_err();
        assert!(
            premature
                .to_string()
                .contains("successful broker submission")
        );
        assert!(broker.store().coordinated_operations().unwrap().is_empty());

        let entry = broker
            .store()
            .submit(session.id, &first_head, &first_head)
            .unwrap();
        broker.record_review_submission(&entry).unwrap();
        let verified = broker
            .store()
            .review_lifecycle_for_session(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            verified.state,
            ReviewLifecycleState::LocalSubmissionVerified
        );
        assert_eq!(verified.queue_entry_id, Some(entry.id));

        let requested = broker
            .store()
            .transition_review_lifecycle(
                verified.id,
                verified.state,
                ReviewLifecycleState::ReviewRequested,
                verified.queue_entry_id,
                &verified.commit_sha,
                Some("request"),
                None,
                13,
            )
            .unwrap();
        broker
            .apply_review_event(
                &requested.repository,
                requested.pr_number,
                &"a".repeat(40),
                "review_approved",
                "stale",
                14,
            )
            .unwrap();
        assert_eq!(
            broker
                .store()
                .review_lifecycle_for_session(session.id)
                .unwrap()
                .unwrap()
                .state,
            ReviewLifecycleState::ReviewRequested
        );
        broker
            .apply_review_event(
                &requested.repository,
                requested.pr_number,
                &requested.commit_sha,
                "review_approved",
                "approved",
                15,
            )
            .unwrap();
        let satisfied = broker
            .store()
            .review_lifecycle_for_session(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(satisfied.state, ReviewLifecycleState::ReviewSatisfied);
        let mut dismissed = snapshot(&satisfied.commit_sha);
        dismissed.is_draft = false;
        dismissed.review_decision = Some("CHANGES_REQUESTED".into());
        assert!(
            broker
                .unlock_review_validation(session.id, &dismissed, 16)
                .unwrap_err()
                .to_string()
                .contains("approved review decision")
        );
        let mut changed_base = dismissed.clone();
        changed_base.target_branch = "release".into();
        assert!(
            broker
                .unlock_review_validation(session.id, &changed_base, 16)
                .unwrap_err()
                .to_string()
                .contains("does not match")
        );
        let mut closed = dismissed.clone();
        closed.state = "CLOSED".into();
        assert!(
            broker
                .unlock_review_validation(session.id, &closed, 16)
                .unwrap_err()
                .to_string()
                .contains("no longer open")
        );
        broker
            .apply_review_event(
                &requested.repository,
                requested.pr_number,
                &requested.commit_sha,
                "review_changes_requested",
                "disagreement",
                16,
            )
            .unwrap();
        let changes = broker
            .store()
            .review_lifecycle_for_session(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(changes.state, ReviewLifecycleState::ChangesRequested);
        let unchanged_entry = broker
            .store()
            .submit(session.id, &first_head, &first_head)
            .unwrap();
        broker.record_review_submission(&unchanged_entry).unwrap();
        assert_eq!(
            broker
                .store()
                .review_lifecycle_for_session(session.id)
                .unwrap()
                .unwrap()
                .state,
            ReviewLifecycleState::ChangesRequested
        );

        std::fs::write(tmp.path().join("README.md"), "replacement\n").unwrap();
        git(tmp.path(), &["add", "README.md"]);
        git(tmp.path(), &["commit", "-qm", "replacement"]);
        let replacement = git(tmp.path(), &["rev-parse", "HEAD"]);
        let replacement_entry = broker
            .store()
            .submit(session.id, &replacement, &first_head)
            .unwrap();
        broker.record_review_submission(&replacement_entry).unwrap();
        let replacement_state = broker
            .store()
            .review_lifecycle_for_session(session.id)
            .unwrap()
            .unwrap();
        assert_eq!(
            replacement_state.state,
            ReviewLifecycleState::ReplacementCommitSubmitted
        );
        assert_eq!(replacement_state.commit_sha, replacement);
        let mut replacement_snapshot = snapshot(&replacement_state.commit_sha);
        replacement_snapshot.is_draft = false;
        let restarted = broker
            .request_review(session.id, &replacement_snapshot, 17)
            .unwrap();
        assert_eq!(
            restarted.lifecycle.state,
            ReviewLifecycleState::ReviewRequested
        );
        assert!(restarted.operation_id.is_none());
        assert!(broker.store().coordinated_operations().unwrap().is_empty());
    }
    /// The head an operator can actually see. `review ledger` prints twelve
    /// characters; before this resolved, twelve characters was the one spelling
    /// `review state` would not take, and its refusal named `review ledger` as
    /// where to look.
    #[test]
    fn a_prefix_resolves_to_the_head_it_abbreviates() {
        let recorded = ["e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123"];
        assert_eq!(
            resolve_review_head_prefix(recorded, "e53b60a36a12").unwrap(),
            Some("e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123".to_string())
        );
        // Short enough to be a nuisance and still unambiguous here. `git`
        // resolves these; so should this.
        assert_eq!(
            resolve_review_head_prefix(recorded, "e53b60a").unwrap(),
            Some("e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123".to_string())
        );
    }

    /// A full head is not a prefix of anything but itself, so the same call
    /// covers the spelling every real reviewer uses -- `review_report.rs`
    /// interpolates all forty characters into the `## Finishing` block.
    #[test]
    fn a_full_head_still_resolves_to_itself() {
        let head = "e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123";
        assert_eq!(
            resolve_review_head_prefix([head], head).unwrap(),
            Some(head.to_string())
        );
    }

    /// `None` rather than an error: nothing recorded starts with this, and the
    /// caller already has the right words for that -- it names the ledger the
    /// operator should read. Collapsing the two here would put a usage error
    /// and a genuine "no such review" behind one message again.
    #[test]
    fn a_prefix_matching_nothing_resolves_to_nothing() {
        assert_eq!(
            resolve_review_head_prefix(["e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123"], "deadbee")
                .unwrap(),
            None
        );
        assert_eq!(resolve_review_head_prefix([], "e53b60a").unwrap(), None);
    }

    /// The case worth refusing. Two heads under one prefix mean the reporter
    /// cannot say which review it performed; recording a verdict against the
    /// newer one would file a judgement on a commit nobody read, which is the
    /// failure this ledger exists to make impossible.
    ///
    /// Asserted on the payload, not merely on `is_err`: the candidates are what
    /// let the refusal tell the operator which two commits it is choosing
    /// between, and they are sorted so the message is stable to read.
    #[test]
    fn an_ambiguous_prefix_is_refused_and_names_both_candidates() {
        let a = "e53b60aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        let b = "e53b60bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        // Newest first, the order the ledger hands them over, so a resolver
        // that silently took `recorded[0]` would look correct on a happy path.
        let refusal =
            resolve_review_head_prefix([b, a], "e53b60").expect_err("two heads share this prefix");
        assert_eq!(
            refusal,
            HeadPrefixError::Ambiguous(vec![a.to_string(), b.to_string()])
        );
    }

    /// A review requested twice on the same commit has two ledger rows and one
    /// head. Without the dedup that is indistinguishable from the ambiguity
    /// above, and the commonest case -- re-requesting a review after a reviewer
    /// dropped it -- would become the one that refuses.
    #[test]
    fn repeated_requests_on_one_head_are_not_ambiguity() {
        let head = "e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123";
        assert_eq!(
            resolve_review_head_prefix([head, head, head], "e53b60a").unwrap(),
            Some(head.to_string())
        );
    }
    /// The defect this function's first version reintroduced, and the reason
    /// the floor exists at all. `--head "$HEAD"` with `HEAD` unset arrives as
    /// `""`; it is shorter than forty, and every recorded head starts with it,
    /// so an unguarded resolver hands back the dimension's only review and the
    /// caller writes a verdict against a commit the operator never named. The
    /// single-head case is the common one, so "it would be ambiguous anyway"
    /// is not a defence.
    #[test]
    fn an_empty_prefix_is_refused_rather_than_matching_everything() {
        let head = "e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123";
        let refusal = resolve_review_head_prefix([head], "")
            .expect_err("an empty head is not an abbreviation of anything");
        assert!(matches!(refusal, HeadPrefixError::Malformed(_)));
    }

    /// A prefix is either a commit abbreviation or a mistake. Refusing the
    /// mistake here keeps `Ok(None)` meaning one thing -- "nothing recorded
    /// begins with this" -- which is what lets the caller report it as an
    /// absent review without lying about a typo.
    #[test]
    fn a_prefix_that_is_not_a_commit_is_refused() {
        let head = "e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123";
        let too_long = "e".repeat(41);
        for spelling in [
            // Below git's four-character floor.
            "e53",
            // A ref, not a commit -- `review state` takes only the latter.
            "origin/main",
            // Hex except where it isn't.
            "e53b60g",
            "HEAD~1",
            too_long.as_str(),
        ] {
            let refusal = resolve_review_head_prefix([head], spelling)
                .expect_err("this is not a commit abbreviation");
            assert!(
                matches!(refusal, HeadPrefixError::Malformed(_)),
                "{spelling:?} should be refused as malformed"
            );
        }
    }

    /// `git rev-parse E53B60A` resolves, so a spelling git accepts must not
    /// land in the "no such review" negative this whole function exists to
    /// remove -- an operator pasting a head out of a tool that upper-cases it
    /// would get told their review does not exist.
    #[test]
    fn prefix_matching_ignores_case_the_way_git_does() {
        let head = "e53b60a36a12f4c9b0d1e2f3a4b5c6d7e8f90123";
        assert_eq!(
            resolve_review_head_prefix([head], "E53B60A36A12").unwrap(),
            Some(head.to_string())
        );
    }
}
