//! `broker advanced merge-chain`: land pull requests one at a time, each
//! verified on the exact commit that merges.
//!
//! A queue of green pull requests is not a queue of green merges. Each merge
//! moves the default branch, so the next pull request's checks ran against a
//! base that no longer exists. The chain therefore updates each pull request
//! onto the current base, waits for the checks of *that* head, merges with
//! `--match-head-commit` so a push in between cannot slip in untested, and
//! then waits for the default branch's own runs on the merge commit before it
//! touches the next one.
//!
//! Everything is keyed on a pull-request number and a commit SHA. The script
//! this replaces once matched a stale `ALL MERGED` line in its own log and
//! merged a pull request nobody had tested against its predecessor; a check
//! run superseded by a later run of the same name once read as a failure.
//! Neither can happen here: progress is read from the provider, and only the
//! latest run of each check or workflow counts.
//!
//! Reads go straight to `gh` (read-only provider inspection). Every write --
//! `pr ready`, `pr update-branch`, `pr merge`, `workflow run` -- goes through
//! [`ChainWriter`], which the CLI backs with the coordinated-operation
//! journal, so each one is authorized, queued and recorded like any
//! `broker advanced gh` call. Waiting happens between operations, never while
//! one holds the repository lock.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Command;
use std::time::{Duration, Instant};

mod gh_calls;
mod landing;
mod messages;
mod method;
mod pull_request_state;
mod reads;
mod run_state;
mod run_verdicts;
mod runner;
mod waits;
mod writes;

use messages::rerun_hint;
pub use run_verdicts::follow_superseded;
pub use run_verdicts::latest_runs;
pub use run_verdicts::run_verdict;
pub use runner::run_merge_chain;
use writes::short;

/// How a pull request is merged. The chain does not guess: the default is a
/// merge commit, and anything else is the caller's explicit choice.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MergeMethod {
    Merge,
    Squash,
    Rebase,
}

#[derive(Debug, Clone)]
pub struct MergeChainOptions {
    pub repository: String,
    pub pull_requests: Vec<u64>,
    pub merge_method: MergeMethod,
    pub poll_interval: Duration,
    /// How long to wait for a pull request's checks on one head.
    pub checks_timeout: Duration,
    /// How long to wait for the default branch's runs on a merge commit.
    pub main_timeout: Duration,
    /// With no default-branch run on the merge commit after this long,
    /// dispatch `gates_workflow` (when one is configured).
    pub dispatch_after: Duration,
    pub gates_workflow: Option<String>,
    pub dry_run: bool,
}

/// A pull request as the chain needs it.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct PullRequestState {
    pub number: u64,
    pub state: String,
    #[serde(rename = "isDraft", default)]
    pub is_draft: bool,
    #[serde(rename = "headRefOid")]
    pub head: String,
    #[serde(rename = "baseRefName")]
    pub base: String,
    #[serde(rename = "mergeCommit", default)]
    pub merge_commit: Option<CommitRef>,
}

#[derive(Debug, Clone, serde::Deserialize)]
pub struct CommitRef {
    pub oid: String,
}

/// One check run or workflow run, reduced to what decides a verdict.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct RunState {
    pub name: String,
    pub status: String,
    pub conclusion: Option<String>,
    /// Orders runs of the same name: the provider's start or creation time,
    /// then its numeric id. ISO-8601 strings sort chronologically.
    pub started_at: String,
    pub id: u64,
}

/// What a set of runs says about a commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RunVerdict {
    /// No run has appeared yet.
    Absent,
    Pending {
        pending: Vec<String>,
    },
    Failed {
        failed: Vec<String>,
    },
    Passed {
        names: Vec<String>,
    },
}

/// Read-only provider access.
pub trait ChainReader {
    fn pull_request(&self, number: u64) -> Result<PullRequestState, String>;
    /// Commits `base` has that `head` lacks.
    fn behind_by(&self, base: &str, head: &str) -> Result<u64, String>;
    fn check_runs(&self, sha: &str) -> Result<Vec<RunState>, String>;
    /// Workflow runs for `sha` on branch `base`.
    fn branch_runs(&self, sha: &str, base: &str) -> Result<Vec<RunState>, String>;
    /// Workflow runs from pushes to branch `base` created at or after `since`.
    fn pushes_since(&self, base: &str, since: &str) -> Result<Vec<RunState>, String>;
}

/// How a coordinated write ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WriteOutcome {
    Succeeded {
        operation: i64,
    },
    Failed {
        operation: i64,
        detail: String,
    },
    /// The write may or may not have happened; `recovery` says how to find out.
    /// `detail` is the provider's last stderr line, which can still prove a
    /// refusal the journal could not classify.
    Unknown {
        operation: i64,
        recovery: String,
        detail: String,
    },
}

/// Every provider write the chain makes.
pub trait ChainWriter {
    fn write(&mut self, args: Vec<String>) -> Result<WriteOutcome, String>;
}

/// Where a pull request's turn currently is, for the report.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Inspect,
    Ready,
    UpdateBranch,
    Checks,
    Merge,
    MainChecks,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct MergedPullRequest {
    pub number: u64,
    pub head: String,
    pub merge_commit: String,
    /// True when an earlier run of the chain merged it and this run only
    /// re-verified the default branch.
    pub already_merged: bool,
    pub main_checks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dispatched: Option<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct ChainStop {
    pub pull_request: u64,
    pub stage: Stage,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub head: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merge_commit: Option<String>,
    pub reason: String,
    pub next_action: String,
    /// The exit-status class the CLI reports.
    #[serde(skip)]
    pub exit_code: u8,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct PlannedStep {
    pub pull_request: u64,
    pub steps: Vec<String>,
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct MergeChainReport {
    pub repository: String,
    pub merge_method: MergeMethod,
    pub dry_run: bool,
    pub merged: Vec<MergedPullRequest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub plan: Vec<PlannedStep>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stopped: Option<ChainStop>,
}

/// Elapsed time and the pause between polls; a seam so tests need not sleep.
pub trait ChainClock {
    fn now(&self) -> Instant;
    fn sleep(&self, duration: Duration);
}

pub struct SystemClock;

struct Chain<'a, R, W, C> {
    options: &'a MergeChainOptions,
    reader: &'a R,
    writer: &'a mut W,
    clock: &'a C,
    progress: &'a mut dyn FnMut(String),
}

type Step<T> = Result<T, Box<ChainStop>>;

/// [`ChainReader`] over the `gh` CLI.
pub struct GhChainReader {
    pub repository: String,
}

impl ChainReader for GhChainReader {
    fn pull_request(&self, number: u64) -> Result<PullRequestState, String> {
        let value = self.gh(&[
            "pr",
            "view",
            &number.to_string(),
            "--repo",
            &self.repository,
            "--json",
            "number,state,isDraft,headRefOid,baseRefName,mergeCommit",
        ])?;
        serde_json::from_value(value).map_err(|error| format!("unexpected pr view JSON: {error}"))
    }

    fn behind_by(&self, base: &str, head: &str) -> Result<u64, String> {
        let value = self.gh(&[
            "api",
            &format!("repos/{}/compare/{base}...{head}", self.repository),
        ])?;
        value["behind_by"]
            .as_u64()
            .ok_or_else(|| "compare response has no behind_by".to_string())
    }

    fn check_runs(&self, sha: &str) -> Result<Vec<RunState>, String> {
        let value = self.gh(&[
            "api",
            &format!(
                "repos/{}/commits/{sha}/check-runs?per_page=100",
                self.repository
            ),
        ])?;
        Ok(Self::runs(&value, "check_runs", "started_at"))
    }

    fn branch_runs(&self, sha: &str, base: &str) -> Result<Vec<RunState>, String> {
        let value = self.gh(&[
            "api",
            &format!(
                "repos/{}/actions/runs?head_sha={sha}&branch={base}&per_page=100",
                self.repository
            ),
        ])?;
        Ok(Self::runs(&value, "workflow_runs", "created_at"))
    }

    fn pushes_since(&self, base: &str, since: &str) -> Result<Vec<RunState>, String> {
        // Only pushes: a fork's pull request from its own `main` also lists
        // under this branch name, and must not decide this repository's commit.
        let value = self.gh(&[
            "api",
            &format!(
                "repos/{}/actions/runs?branch={base}&event=push&created=%3E%3D{since}&per_page=100",
                self.repository
            ),
        ])?;
        Ok(Self::runs(&value, "workflow_runs", "created_at"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(name: &str, conclusion: Option<&str>, at: &str, id: u64) -> RunState {
        RunState {
            name: name.into(),
            status: if conclusion.is_some() {
                "completed"
            } else {
                "in_progress"
            }
            .into(),
            conclusion: conclusion.map(str::to_string),
            started_at: at.into(),
            id,
        }
    }

    // Fixtures list runs newest first, as the provider does, so "the last
    // one listed wins" cannot pass for "the newest one wins".

    struct OneOpenPr;

    impl ChainReader for OneOpenPr {
        fn pull_request(&self, number: u64) -> Result<PullRequestState, String> {
            Ok(PullRequestState {
                number,
                state: "OPEN".into(),
                is_draft: false,
                head: "aaa".into(),
                base: "main".into(),
                merge_commit: None,
            })
        }
        fn behind_by(&self, _: &str, _: &str) -> Result<u64, String> {
            Ok(1)
        }
        fn check_runs(&self, _: &str) -> Result<Vec<RunState>, String> {
            Ok(Vec::new())
        }
        fn branch_runs(&self, _: &str, _: &str) -> Result<Vec<RunState>, String> {
            Ok(Vec::new())
        }
        fn pushes_since(&self, _: &str, _: &str) -> Result<Vec<RunState>, String> {
            Ok(Vec::new())
        }
    }

    /// The journal records the refused update as outcome_unknown.
    struct UnknownConflict;

    impl ChainWriter for UnknownConflict {
        fn write(&mut self, _: Vec<String>) -> Result<WriteOutcome, String> {
            Ok(WriteOutcome::Unknown {
                operation: 7,
                recovery: "reconcile operation 7".into(),
                detail: "GraphQL: Cannot update PR branch due to conflicts".into(),
            })
        }
    }

    struct NoWait;

    impl ChainClock for NoWait {
        fn now(&self) -> Instant {
            Instant::now()
        }
        fn sleep(&self, _: Duration) {}
    }

    #[test]
    fn an_update_conflict_recorded_as_unknown_is_still_a_definite_stop() {
        let options = MergeChainOptions {
            repository: "o/n".into(),
            pull_requests: vec![5],
            merge_method: MergeMethod::Merge,
            poll_interval: Duration::ZERO,
            checks_timeout: Duration::ZERO,
            main_timeout: Duration::ZERO,
            dispatch_after: Duration::ZERO,
            gates_workflow: None,
            dry_run: false,
        };
        let report = run_merge_chain(
            &options,
            &OneOpenPr,
            &mut UnknownConflict,
            &NoWait,
            &mut |_| {},
        );
        let stop = report.stopped.expect("stopped");
        assert_eq!(stop.stage, Stage::UpdateBranch);
        assert_eq!(stop.exit_code, crate::exit_status::FAILED);
        assert!(
            stop.next_action.contains("broker sync"),
            "{}",
            stop.next_action
        );
        assert!(
            stop.next_action
                .contains("operations reconcile --operation 7 --outcome failed"),
            "{}",
            stop.next_action
        );
    }

    #[test]
    fn a_superseded_cancelled_run_does_not_fail_the_commit() {
        let runs = [
            run("lint", Some("success"), "2026-10-03T15:10:20Z", 2),
            run("tests", Some("success"), "2026-10-03T15:10:19Z", 3),
            run("lint", Some("cancelled"), "2026-10-03T15:10:13Z", 1),
        ];
        assert_eq!(
            run_verdict(&runs),
            RunVerdict::Passed {
                names: vec!["lint".into(), "tests".into()]
            }
        );
    }

    #[test]
    fn the_newest_later_run_of_the_workflow_decides_a_cancelled_run() {
        let own = [
            run("CI", Some("cancelled"), "2026-10-03T15:00:00Z", 10),
            run("Gates", Some("success"), "2026-10-03T15:00:00Z", 11),
        ];
        let later = [
            run("CI", Some("failure"), "2026-10-03T15:20:00Z", 30),
            run("Gates", Some("failure"), "2026-10-03T15:20:00Z", 31),
            run("CI", Some("cancelled"), "2026-10-03T15:10:00Z", 20),
            // The cancelled run itself: `created` is inclusive.
            run("CI", Some("cancelled"), "2026-10-03T15:00:00Z", 10),
            run("CI", Some("success"), "2026-10-03T14:00:00Z", 5),
        ];
        // A later failure of a workflow this commit passed is not this commit's.
        let deciding = follow_superseded(&own, &later);
        assert_eq!(deciding.iter().map(|r| r.id).collect::<Vec<_>>(), [30, 11]);
        assert_eq!(
            run_verdict(&deciding),
            RunVerdict::Failed {
                failed: vec!["CI (failure)".into()]
            }
        );
    }

    #[test]
    fn a_cancelled_run_nothing_followed_still_fails_the_commit() {
        let own = [run("CI", Some("cancelled"), "2026-10-03T15:00:00Z", 10)];
        let later = [
            run("Other", Some("success"), "2026-10-03T15:20:00Z", 30),
            run("CI", Some("success"), "2026-10-03T14:00:00Z", 5),
        ];
        assert_eq!(
            run_verdict(&follow_superseded(&own, &later)),
            RunVerdict::Failed {
                failed: vec!["CI (cancelled)".into()]
            }
        );
    }

    #[test]
    fn a_failed_run_is_never_replaced_by_a_later_pass() {
        let own = [run("CI", Some("failure"), "2026-10-03T15:00:00Z", 10)];
        let later = [run("CI", Some("success"), "2026-10-03T15:20:00Z", 30)];
        assert_eq!(follow_superseded(&own, &later)[0].id, 10);
    }

    #[test]
    fn the_newest_run_decides_even_when_an_older_one_passed() {
        let runs = [
            run("lint", Some("failure"), "2026-10-03T15:10:00Z", 2),
            run("lint", Some("success"), "2026-10-03T15:00:00Z", 1),
        ];
        assert_eq!(
            run_verdict(&runs),
            RunVerdict::Failed {
                failed: vec!["lint (failure)".into()]
            }
        );
    }

    #[test]
    fn a_pending_newest_run_keeps_the_commit_pending() {
        let runs = [
            run("lint", None, "2026-10-03T15:10:00Z", 2),
            run("lint", Some("failure"), "2026-10-03T15:00:00Z", 1),
        ];
        assert_eq!(
            run_verdict(&runs),
            RunVerdict::Pending {
                pending: vec!["lint".into()]
            }
        );
        assert_eq!(run_verdict(&[]), RunVerdict::Absent);
    }
}
