//! Broker-owned deletion of merged remote session branches.
//!
//! GitHub's "delete branch on merge" is deliberately off: deleting a branch
//! the moment its pull request merges can pull it out from under an agent
//! still working on it, or out from under a pull request stacked on it. The
//! broker deletes a session's remote branch itself, only when every rule
//! holds:
//!
//! 1. its pull request merged and the remote tip is exactly that pull
//!    request's merged head (nothing was pushed after the merge);
//! 2. every session that worked on the branch is cleaned, not merely merged;
//! 3. no open pull request (from any repository) uses the branch as its
//!    head, and every open pull request using it as its base is first
//!    retargeted, from this branch only, to the nearest unmerged ancestor of
//!    the base the merged pull request landed in, confirmed by a fresh read;
//!    a fork's pull request based on it keeps it, since the broker never
//!    edits a pull request whose head is in another repository;
//! 4. no session that is not cleaned is stacked on, or was started from, the
//!    branch.
//!
//! The facts are read once per run to choose candidates, and rules 1, 2, 3
//! and 4 are read again immediately before each branch's writes; after the
//! retargets a fresh listing of based pull requests must be empty. Any
//! unanswered lookup keeps the branch and backs the lane off. One applying
//! pass runs at a time.
//!
//! The delete is a `git push --force-with-lease=<ref>:<merged head>` of an
//! empty source through the coordinated write path, so it fails if the remote
//! tip moved. GitHub documents that deleting a merged head branch retargets
//! open pull requests based on it, and that deleting a branch associated
//! with an open pull request closes it; it documents neither for deletion by
//! push or the refs API. Rule 3 retargets first, so no open pull request is
//! based on the branch when it is deleted and the answer cannot matter.
//!
//! A local branch may already be gone: nothing here reads or deletes one.
//! The background worker (`gc sweep`) runs a paced, bounded pass; `gc
//! remote-branches plan` previews the same decisions without writing.

use crate::session_stack::{
    GhCliPullRequestReader, PullRequestBaseEffects, PullRequestFact, PullRequestReader,
    PullRequestState, RetargetOutcome, merged_into_via, nearest_unmerged_base, retarget_confirmed,
};
use crate::{Broker, CoordinatedCommand, OperationEffect, OperationProvider, QueueWait};
use serde::Serialize;
use std::collections::BTreeMap;

mod advice;
mod decisions;
mod delete_execute;
mod delete_pass;
mod github_effects;
mod labels;
mod lease;
mod policy;
mod recheck_checks;
mod totals;
mod verdict_checks;

use advice::cleanup_next_action;
pub(crate) use advice::resolve_retarget_targets;
pub(crate) use delete_execute::execute;
use github_effects::BrokerCleanupEffects;
pub(crate) use labels::backoff_ms;
use recheck_checks::{item, recheck_base_after_retargets, recheck_before_writes};
pub(crate) use verdict_checks::{decide, session_rules};
use verdict_checks::{head_rules, keep};

/// Branches the lane considers per run, by default.
pub(crate) const DEFAULT_SCAN_PER_RUN: usize = 25;

/// Remote deletions per run, by default.
pub(crate) const DEFAULT_MAX_DELETIONS_PER_RUN: usize = 25;

/// The ceiling either per-run bound may be configured to.
pub(crate) const MAX_PER_RUN: usize = 200;

/// The first backoff after a failed run; it doubles per consecutive failure.
const BACKOFF_BASE_MS: i64 = 15 * 60 * 1000;

/// The longest backoff.
const BACKOFF_MAX_MS: i64 = 6 * 60 * 60 * 1000;

const META_RETARGETS: &str = "remote_branch_cleanup.retargets";

const META_FAILURES: &str = "remote_branch_cleanup.failures";

const META_RETARGETS_SKIPPED: &str = "remote_branch_cleanup.retargets_skipped";

/// Held while an applying pass runs: the epoch-ms instant it expires.
const META_RUNNING_UNTIL: &str = "remote_branch_cleanup.running_until_ms";

/// How long one pass may hold [`META_RUNNING_UNTIL`] before another may start.
const RUNNING_LEASE_MS: i64 = 20 * 60 * 1000;

const META_CONSECUTIVE_FAILURES: &str = "remote_branch_cleanup.consecutive_failures";

const META_BACKOFF_UNTIL: &str = "remote_branch_cleanup.backoff_until_ms";

const SESSION_BRANCH_PREFIX: &str = "agent/";

/// `[remote_branches]` in `.aethyme/config.toml`, read from the fetched
/// default branch so a session cannot change it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub(crate) struct RemoteBranchPolicy {
    /// Off unless the repository opts in.
    pub delete_merged: bool,
    pub scan_per_run: usize,
    pub max_deletions_per_run: usize,
}

/// Why a branch is kept.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum KeepReason {
    NotASessionBranch,
    SessionNotCleaned,
    StackedSessionOpen,
    OpenPullRequestUsesBranchAsHead,
    OpenPullRequestUsesBranchAsBase,
    ForkPullRequestUsesBranchAsBase,
    NoMergedPullRequest,
    RemoteTipNotMergedHead,
    LookupFailed,
}

/// A keep decision and its evidence.
pub(crate) type Kept = (KeepReason, Option<String>);

/// An open pull request based on the branch, and where it must point first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct PlannedRetarget {
    pub pull_request: i64,
    pub to: String,
}

/// What the rules say about one branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum BranchDecision {
    Delete {
        expected_oid: String,
        pr_number: i64,
        retargets: Vec<PlannedRetarget>,
    },
    /// The remote branch is already gone.
    Absent { pr_number: Option<i64> },
    Keep {
        reason: KeepReason,
        detail: Option<String>,
    },
}

/// Everything the rules read about one branch.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct BranchFacts {
    pub session_id: i64,
    pub branch: String,
    pub all_sessions_cleaned: bool,
    pub stacked_open_sessions: Vec<i64>,
    /// `None`: the remote has no such branch.
    pub remote_tip: Option<String>,
    pub head_pull_requests: Result<Vec<PullRequestFact>, String>,
    pub base_pull_requests: Result<Vec<PullRequestFact>, String>,
}

/// The reads and writes the executor makes, behind a seam tests replace.
pub(crate) trait CleanupEffects: PullRequestBaseEffects {
    /// Rules 2 and 4, re-read from the session rows now.
    fn recheck_sessions(&self, branch: &str) -> Result<Option<Kept>, String>;
    /// Every pull request whose head is `branch`, read now.
    fn head_pull_requests(&self, branch: &str) -> Result<Vec<PullRequestFact>, String>;
    /// Every open pull request based on `branch`, read now.
    fn open_base_pull_requests(&self, branch: &str) -> Result<Vec<PullRequestFact>, String>;
    /// Delete `refs/heads/<branch>` only if the remote holds `expected_oid`.
    fn delete_remote_branch(
        &mut self,
        session_id: i64,
        branch: &str,
        expected_oid: &str,
    ) -> Result<(), String>;
    /// The live session that owns `branch`, for attributing a retarget base.
    fn branch_owner(&self, branch: &str) -> Option<i64>;
}

/// One retarget made (or planned) before a deletion.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RetargetReport {
    pub pull_request: i64,
    pub to: String,
    /// `retargeted`, `already_targeted`, `skipped_moved` (someone based it
    /// elsewhere; not written), `failed` or `planned`.
    pub outcome: String,
}

/// What happened to one branch.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CleanupItemReport {
    pub session_id: i64,
    pub branch: String,
    /// `deleted`, `absent`, `kept`, `failed`, `would_delete`, or `deferred`
    /// (bounded out of this run, or after the run stopped).
    pub outcome: String,
    pub reason: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pr_number: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_oid: Option<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub retargets: Vec<RetargetReport>,
}

/// The executor's result: each item's outcome, and why the run stopped early.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Execution {
    pub items: Vec<CleanupItemReport>,
    pub stopped: Option<String>,
    pub retargets: u64,
    pub retargets_skipped: u64,
    pub lookup_failures: u64,
}

/// Totals over every recorded decision and the lane's counters.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct CleanupTotals {
    pub deleted: u64,
    pub absent: u64,
    pub kept_by_reason: BTreeMap<String, u64>,
    pub failed: u64,
    pub retargets: u64,
    /// Retargets not written because someone had already based the pull
    /// request elsewhere.
    pub retargets_skipped: u64,
    pub failures: u64,
}

/// The report of one pass or preview.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct RemoteBranchCleanupReport {
    pub schema: &'static str,
    pub enabled: bool,
    /// False for a preview: nothing was written.
    pub applied: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub repository: Option<String>,
    /// Cleaned session branches still awaiting a final decision.
    pub backlog: u64,
    pub scan_per_run: usize,
    pub max_deletions_per_run: usize,
    pub items: Vec<CleanupItemReport>,
    /// This run's items by outcome.
    pub outcomes: BTreeMap<String, u64>,
    /// This run's kept items by reason.
    pub kept_by_reason: BTreeMap<String, u64>,
    pub totals: CleanupTotals,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
}

impl CleanupEffects for BrokerCleanupEffects<'_> {
    fn recheck_sessions(&self, branch: &str) -> Result<Option<Kept>, String> {
        let store = self.broker.store_ref();
        let cleaned = store
            .every_session_on_branch_cleaned(branch)
            .map_err(|error| error.to_string())?;
        let stacked = store
            .open_sessions_stacked_on_branch(branch)
            .map_err(|error| error.to_string())?;
        Ok(session_rules(cleaned, &stacked))
    }

    fn head_pull_requests(&self, branch: &str) -> Result<Vec<PullRequestFact>, String> {
        self.reader
            .pull_requests_with_head(&self.repository, branch)
    }

    fn open_base_pull_requests(&self, branch: &str) -> Result<Vec<PullRequestFact>, String> {
        self.reader
            .open_pull_requests_with_base(&self.repository, branch)
    }

    fn delete_remote_branch(
        &mut self,
        session_id: i64,
        branch: &str,
        expected_oid: &str,
    ) -> Result<(), String> {
        let branch_ref = format!("refs/heads/{branch}");
        let main_root = self.broker.main_root().to_path_buf();
        let report = self
            .broker
            .run_coordinated_operation_at_with_wait(
                CoordinatedCommand {
                    session_id,
                    provider: OperationProvider::Git,
                    repository: None,
                    resolved_target: Some(self.target.clone()),
                    scope: Some(format!("remote-branch-cleanup:{branch_ref}")),
                    declared_effect: Some(OperationEffect::Destructive),
                    // The lease is the confirmation: the delete can only
                    // remove the exact merged head of a cleaned session.
                    destructive_confirmed: true,
                    cross_session: None,
                    ref_write_acknowledged: false,
                    authorization_reason: Some(
                        "repository policy remote_branches.delete_merged".into(),
                    ),
                    args: vec![
                        "push".into(),
                        format!("--force-with-lease={branch_ref}:{expected_oid}"),
                        self.remote.clone(),
                        format!(":{branch_ref}"),
                    ],
                },
                &main_root,
                QueueWait::Seconds(60),
            )
            .map_err(|error| error.to_string())?;
        if report.ok() {
            Ok(())
        } else {
            Err(format!(
                "deleting {branch} failed (operation {}, {})",
                report.operation.id,
                report.operation.status.as_str()
            ))
        }
    }

    fn branch_owner(&self, branch: &str) -> Option<i64> {
        self.broker.live_branch_owner(branch, 0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const MERGED_HEAD: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const LATER: &str = "cccccccccccccccccccccccccccccccccccccccc";

    fn pr(number: i64, state: PullRequestState, head: &str, base: &str) -> PullRequestFact {
        PullRequestFact {
            number,
            state,
            head_branch: head.into(),
            head_oid: MERGED_HEAD.into(),
            base_branch: base.into(),
            merge_commit: None,
            cross_repository: false,
        }
    }

    fn mergeable(branch: &str) -> BranchFacts {
        BranchFacts {
            session_id: 1,
            branch: branch.into(),
            all_sessions_cleaned: true,
            stacked_open_sessions: Vec::new(),
            remote_tip: Some(MERGED_HEAD.into()),
            head_pull_requests: Ok(vec![pr(10, PullRequestState::Merged, branch, "main")]),
            base_pull_requests: Ok(Vec::new()),
        }
    }

    fn kept(decision: BranchDecision) -> KeepReason {
        match decision {
            BranchDecision::Keep { reason, .. } => reason,
            other => panic!("expected keep, got {other:?}"),
        }
    }

    #[test]
    fn a_merged_cleaned_unstacked_branch_at_its_merged_head_is_deleted_under_that_lease() {
        assert_eq!(
            decide(&mergeable("agent/a")),
            BranchDecision::Delete {
                expected_oid: MERGED_HEAD.into(),
                pr_number: 10,
                retargets: Vec::new(),
            }
        );
    }

    #[test]
    fn each_rule_keeps_the_branch_on_its_own() {
        // Rule 1: a push after the merge.
        let mut moved = mergeable("agent/a");
        moved.remote_tip = Some(LATER.into());
        assert_eq!(kept(decide(&moved)), KeepReason::RemoteTipNotMergedHead);
        let mut unmerged = mergeable("agent/a");
        unmerged.head_pull_requests = Ok(vec![pr(10, PullRequestState::Closed, "agent/a", "main")]);
        assert_eq!(kept(decide(&unmerged)), KeepReason::NoMergedPullRequest);
        // Rule 2: merged is not enough; the session must be cleaned.
        let mut open = mergeable("agent/a");
        open.all_sessions_cleaned = false;
        assert_eq!(kept(decide(&open)), KeepReason::SessionNotCleaned);
        // Rule 3: an open pull request uses it as head.
        let mut head = mergeable("agent/a");
        head.head_pull_requests = Ok(vec![
            pr(10, PullRequestState::Merged, "agent/a", "main"),
            pr(11, PullRequestState::Open, "agent/a", "main"),
        ]);
        assert_eq!(
            kept(decide(&head)),
            KeepReason::OpenPullRequestUsesBranchAsHead
        );
        // Rule 4: an open session is stacked on it.
        let mut stacked = mergeable("agent/a");
        stacked.stacked_open_sessions = vec![7];
        assert_eq!(kept(decide(&stacked)), KeepReason::StackedSessionOpen);
        // Never a non-session branch.
        assert_eq!(
            kept(decide(&mergeable("main"))),
            KeepReason::NotASessionBranch
        );
        // An unanswered lookup keeps it.
        let mut unknown = mergeable("agent/a");
        unknown.base_pull_requests = Err("rate limited".into());
        assert_eq!(kept(decide(&unknown)), KeepReason::LookupFailed);
    }

    #[test]
    fn a_branch_already_gone_is_absent_whatever_a_local_branch_says() {
        let mut gone = mergeable("agent/a");
        gone.remote_tip = None;
        assert_eq!(
            decide(&gone),
            BranchDecision::Absent {
                pr_number: Some(10)
            }
        );
    }

    #[test]
    fn open_pull_requests_based_on_the_branch_are_retargeted_where_it_landed() {
        let mut based = mergeable("agent/a");
        based.head_pull_requests = Ok(vec![pr(
            10,
            PullRequestState::Merged,
            "agent/a",
            "agent/root",
        )]);
        based.base_pull_requests = Ok(vec![pr(12, PullRequestState::Open, "agent/b", "agent/a")]);
        match decide(&based) {
            BranchDecision::Delete { retargets, .. } => assert_eq!(
                retargets,
                vec![PlannedRetarget {
                    pull_request: 12,
                    to: "agent/root".into()
                }]
            ),
            other => panic!("expected delete, got {other:?}"),
        }
    }

    #[derive(Default)]
    struct Fake {
        bases: BTreeMap<i64, String>,
        log: RefCell<Vec<String>>,
        unconfirmed: bool,
        fail_delete: bool,
        /// What re-reading the session rows finds now.
        sessions_now: Option<Kept>,
        /// The head pull requests read now; `None`: merged at MERGED_HEAD.
        head_now: Option<Result<Vec<PullRequestFact>, String>>,
        /// Pull requests still based on the branch after the retargets.
        based_after: Vec<i64>,
    }

    impl PullRequestBaseEffects for Fake {
        fn current_base(&self, _repository: &str, number: i64) -> Result<String, String> {
            self.log.borrow_mut().push(format!("read #{number}"));
            self.bases
                .get(&number)
                .cloned()
                .ok_or_else(|| "missing".to_string())
        }

        fn set_base(
            &mut self,
            _session_id: i64,
            _repository: &str,
            number: i64,
            base: &str,
            cross_session: Option<i64>,
        ) -> Result<(), String> {
            self.log
                .borrow_mut()
                .push(format!("retarget #{number} {base} {cross_session:?}"));
            if !self.unconfirmed {
                self.bases.insert(number, base.to_string());
            }
            Ok(())
        }
    }

    impl CleanupEffects for Fake {
        fn recheck_sessions(&self, branch: &str) -> Result<Option<Kept>, String> {
            self.log.borrow_mut().push(format!("sessions {branch}"));
            Ok(self.sessions_now.clone())
        }

        fn head_pull_requests(&self, branch: &str) -> Result<Vec<PullRequestFact>, String> {
            self.log.borrow_mut().push(format!("head {branch}"));
            self.head_now
                .clone()
                .unwrap_or_else(|| Ok(vec![pr(10, PullRequestState::Merged, branch, "main")]))
        }

        fn open_base_pull_requests(&self, branch: &str) -> Result<Vec<PullRequestFact>, String> {
            self.log.borrow_mut().push(format!("base {branch}"));
            Ok(self
                .based_after
                .iter()
                .map(|number| pr(*number, PullRequestState::Open, "agent/x", branch))
                .collect())
        }

        fn delete_remote_branch(
            &mut self,
            _session_id: i64,
            branch: &str,
            expected_oid: &str,
        ) -> Result<(), String> {
            self.log
                .borrow_mut()
                .push(format!("delete {branch} {expected_oid}"));
            if self.fail_delete {
                Err("lease rejected".into())
            } else {
                Ok(())
            }
        }

        fn branch_owner(&self, branch: &str) -> Option<i64> {
            (branch == "agent/root").then_some(3)
        }
    }

    fn delete(branch: &str, retargets: Vec<PlannedRetarget>) -> (i64, String, BranchDecision) {
        (
            1,
            branch.into(),
            BranchDecision::Delete {
                expected_oid: MERGED_HEAD.into(),
                pr_number: 10,
                retargets,
            },
        )
    }

    #[test]
    fn retargets_are_confirmed_before_the_delete_and_the_delete_carries_the_lease() {
        let mut fake = Fake::default();
        fake.bases.insert(12, "agent/a".into());
        let execution = execute(
            &mut fake,
            "o/r",
            vec![delete(
                "agent/a",
                vec![PlannedRetarget {
                    pull_request: 12,
                    to: "agent/root".into(),
                }],
            )],
            5,
            true,
        );
        assert_eq!(
            fake.log.borrow().as_slice(),
            [
                "sessions agent/a".to_string(),
                "head agent/a".into(),
                "read #12".into(),
                "retarget #12 agent/root Some(3)".into(),
                "read #12".into(),
                "base agent/a".into(),
                format!("delete agent/a {MERGED_HEAD}"),
            ]
        );
        assert_eq!(execution.items[0].outcome, "deleted");
        assert_eq!(execution.items[0].retargets[0].outcome, "retargeted");
        assert_eq!(execution.retargets, 1);
        assert_eq!(execution.stopped, None);
    }

    #[test]
    fn an_unconfirmed_retarget_never_deletes_and_stops_the_run() {
        let mut fake = Fake {
            unconfirmed: true,
            ..Fake::default()
        };
        fake.bases.insert(12, "agent/a".into());
        let execution = execute(
            &mut fake,
            "o/r",
            vec![
                delete(
                    "agent/a",
                    vec![PlannedRetarget {
                        pull_request: 12,
                        to: "main".into(),
                    }],
                ),
                delete("agent/b", Vec::new()),
            ],
            5,
            true,
        );
        assert!(
            fake.log
                .borrow()
                .iter()
                .all(|line| !line.starts_with("delete"))
        );
        assert_eq!(execution.items[0].outcome, "failed");
        assert_eq!(execution.items[1].outcome, "deferred");
        assert!(execution.stopped.is_some());
    }

    #[test]
    fn a_failed_delete_stops_the_run_and_the_bound_defers_the_rest() {
        let mut failing = Fake {
            fail_delete: true,
            ..Fake::default()
        };
        let execution = execute(
            &mut failing,
            "o/r",
            vec![delete("agent/a", Vec::new()), delete("agent/b", Vec::new())],
            5,
            true,
        );
        assert_eq!(execution.items[0].outcome, "failed");
        assert_eq!(execution.items[1].outcome, "deferred");
        let deletes = |fake: &Fake| {
            fake.log
                .borrow()
                .iter()
                .filter(|line| line.starts_with("delete"))
                .count()
        };
        assert_eq!(deletes(&failing), 1);

        let mut bounded = Fake::default();
        let execution = execute(
            &mut bounded,
            "o/r",
            vec![
                delete("agent/a", Vec::new()),
                delete("agent/b", Vec::new()),
                (
                    2,
                    "agent/c".into(),
                    keep(KeepReason::SessionNotCleaned, None),
                ),
            ],
            1,
            true,
        );
        let outcomes: Vec<&str> = execution
            .items
            .iter()
            .map(|item| item.outcome.as_str())
            .collect();
        assert_eq!(outcomes, ["deleted", "deferred", "kept"]);
    }

    #[test]
    fn rules_are_read_again_immediately_before_any_write() {
        // A stacked child restored after the listing: nothing is retargeted
        // or deleted.
        let mut restored = Fake {
            sessions_now: Some((KeepReason::StackedSessionOpen, Some("session(s) 7".into()))),
            ..Fake::default()
        };
        restored.bases.insert(12, "agent/a".into());
        let execution = execute(
            &mut restored,
            "o/r",
            vec![delete(
                "agent/a",
                vec![PlannedRetarget {
                    pull_request: 12,
                    to: "main".into(),
                }],
            )],
            5,
            true,
        );
        assert_eq!(execution.items[0].outcome, "kept");
        assert_eq!(execution.items[0].reason, "stacked_session_open");
        assert_eq!(execution.items[0].retargets[0].outcome, "not_attempted");
        assert_eq!(
            restored.log.borrow().as_slice(),
            ["sessions agent/a".to_string()]
        );
        assert_eq!(execution.stopped, None);

        // A new open pull request on the head, or a push after the merge.
        for (head_now, reason) in [
            (
                vec![
                    pr(10, PullRequestState::Merged, "agent/a", "main"),
                    pr(11, PullRequestState::Open, "agent/a", "main"),
                ],
                "open_pull_request_uses_branch_as_head",
            ),
            (Vec::new(), "no_merged_pull_request"),
        ] {
            let mut fake = Fake {
                head_now: Some(Ok(head_now)),
                ..Fake::default()
            };
            let execution = execute(
                &mut fake,
                "o/r",
                vec![delete("agent/a", Vec::new())],
                5,
                true,
            );
            assert_eq!(execution.items[0].reason, reason);
            assert!(
                fake.log
                    .borrow()
                    .iter()
                    .all(|line| !line.starts_with("delete"))
            );
        }
        let mut later = pr(10, PullRequestState::Merged, "agent/a", "main");
        later.head_oid = LATER.into();
        let mut moved_tip = Fake {
            head_now: Some(Ok(vec![later])),
            ..Fake::default()
        };
        let execution = execute(
            &mut moved_tip,
            "o/r",
            vec![delete("agent/a", Vec::new())],
            5,
            true,
        );
        assert_eq!(execution.items[0].reason, "remote_tip_not_merged_head");

        // An unanswered re-read keeps the branch and counts toward backoff.
        let mut unanswered = Fake {
            head_now: Some(Err("rate limited".into())),
            ..Fake::default()
        };
        let execution = execute(
            &mut unanswered,
            "o/r",
            vec![delete("agent/a", Vec::new())],
            5,
            true,
        );
        assert_eq!(execution.items[0].reason, "lookup_failed");
        assert_eq!(execution.lookup_failures, 1);
    }

    #[test]
    fn a_pull_request_still_based_on_the_branch_after_the_retargets_keeps_it() {
        let mut fake = Fake {
            based_after: vec![13],
            ..Fake::default()
        };
        fake.bases.insert(12, "agent/a".into());
        let execution = execute(
            &mut fake,
            "o/r",
            vec![delete(
                "agent/a",
                vec![PlannedRetarget {
                    pull_request: 12,
                    to: "main".into(),
                }],
            )],
            5,
            true,
        );
        assert_eq!(execution.items[0].outcome, "kept");
        assert_eq!(
            execution.items[0].reason,
            "open_pull_request_uses_branch_as_base"
        );
        assert!(
            fake.log
                .borrow()
                .iter()
                .all(|line| !line.starts_with("delete"))
        );
    }

    #[test]
    fn a_pull_request_someone_moved_is_skipped_and_counted_not_rewritten() {
        let mut fake = Fake::default();
        fake.bases.insert(12, "release".into());
        let execution = execute(
            &mut fake,
            "o/r",
            vec![delete(
                "agent/a",
                vec![PlannedRetarget {
                    pull_request: 12,
                    to: "main".into(),
                }],
            )],
            5,
            true,
        );
        assert!(
            fake.log
                .borrow()
                .iter()
                .all(|line| !line.starts_with("retarget"))
        );
        assert!(
            execution.items[0].retargets[0]
                .outcome
                .starts_with("skipped_moved")
        );
        assert_eq!(execution.retargets_skipped, 1);
        assert_eq!(execution.items[0].outcome, "deleted");
    }

    #[test]
    fn a_fork_pull_request_on_the_branch_keeps_it_and_is_never_edited() {
        let mut based = mergeable("agent/a");
        let mut fork = pr(12, PullRequestState::Open, "agent/b", "agent/a");
        fork.cross_repository = true;
        based.base_pull_requests = Ok(vec![fork]);
        assert_eq!(
            kept(decide(&based)),
            KeepReason::ForkPullRequestUsesBranchAsBase
        );
        // A fork's merged pull request on the same name is not this branch's merge.
        let mut forked_merge = mergeable("agent/a");
        let mut merged = pr(10, PullRequestState::Merged, "agent/a", "main");
        merged.cross_repository = true;
        forked_merge.head_pull_requests = Ok(vec![merged]);
        assert_eq!(kept(decide(&forked_merge)), KeepReason::NoMergedPullRequest);
        // But a fork's open pull request on the name still keeps it.
        let mut fork_head = mergeable("agent/a");
        let mut open = pr(11, PullRequestState::Open, "agent/a", "main");
        open.cross_repository = true;
        fork_head.head_pull_requests = Ok(vec![
            pr(10, PullRequestState::Merged, "agent/a", "main"),
            open,
        ]);
        assert_eq!(
            kept(decide(&fork_head)),
            KeepReason::OpenPullRequestUsesBranchAsHead
        );
    }

    #[test]
    fn retarget_targets_walk_to_the_nearest_unmerged_ancestor_or_fail() {
        let planned = vec![PlannedRetarget {
            pull_request: 12,
            to: "agent/root".into(),
        }];
        // agent/root itself merged into main: retarget to main.
        let walked = resolve_retarget_targets(planned.clone(), "main", |branch| {
            Ok((branch == "agent/root").then(|| "main".to_string()))
        })
        .unwrap();
        assert_eq!(walked[0].to, "main");
        assert!(
            resolve_retarget_targets(planned, "main", |_| Err("rate limited".to_string())).is_err()
        );
    }

    #[test]
    fn a_preview_writes_nothing() {
        let mut fake = Fake::default();
        let execution = execute(
            &mut fake,
            "o/r",
            vec![delete(
                "agent/a",
                vec![PlannedRetarget {
                    pull_request: 12,
                    to: "main".into(),
                }],
            )],
            5,
            false,
        );
        assert!(fake.log.borrow().is_empty());
        assert_eq!(execution.items[0].outcome, "would_delete");
        assert_eq!(execution.items[0].retargets[0].outcome, "planned");
    }

    #[test]
    fn the_policy_is_off_by_default_and_validates_its_bounds() {
        assert_eq!(
            RemoteBranchPolicy::from_config_text("").unwrap(),
            RemoteBranchPolicy::default()
        );
        assert!(!RemoteBranchPolicy::default().delete_merged);
        let on = RemoteBranchPolicy::from_config_text(
            "[remote_branches]\ndelete_merged = true\nmax_deletions_per_run = 10\n",
        )
        .unwrap();
        assert!(on.delete_merged);
        assert_eq!(on.max_deletions_per_run, 10);
        assert_eq!(on.scan_per_run, DEFAULT_SCAN_PER_RUN);
        assert!(
            RemoteBranchPolicy::from_config_text("[remote_branches]\nscan_per_run = 0\n").is_err()
        );
        assert!(
            RemoteBranchPolicy::from_config_text("[remote_branches]\nscan_per_run = 999\n")
                .is_err()
        );
        assert!(RemoteBranchPolicy::from_config_text("[remote_branches]\nunknown = 1\n").is_err());
        assert!(
            RemoteBranchPolicy::from_config_text("[remote_branches]\ndelete_merged = 1\n").is_err()
        );
    }

    #[test]
    fn backoff_doubles_from_fifteen_minutes_to_a_six_hour_ceiling() {
        assert_eq!(backoff_ms(1), BACKOFF_BASE_MS);
        assert_eq!(backoff_ms(2), 2 * BACKOFF_BASE_MS);
        assert_eq!(backoff_ms(3), 4 * BACKOFF_BASE_MS);
        assert_eq!(backoff_ms(40), BACKOFF_MAX_MS);
        assert_eq!(backoff_ms(0), BACKOFF_BASE_MS);
    }
}
