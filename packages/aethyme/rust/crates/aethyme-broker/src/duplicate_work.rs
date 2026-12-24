//! Live sessions working on the same pull request or branch.
//!
//! Several agents repairing one pull request at once conflict with each other
//! by construction: they edit the same lines toward the same goal. Measured in
//! one repository on 2026-10-01, pull request #1122 had three live sessions
//! ("Resolve merge conflicts and refresh PR #1122 against current…" twice, and
//! "Repair and merge PR1122 first…") and #1149 had two. Their lease overlaps
//! were real Git conflicts, so the broker reported them correctly. It just
//! never said why they kept happening.
//!
//! This names the duplication itself, from local facts only: the session
//! branches, the cached open-PR listing `broker push` records (#441), and PR
//! numbers written in the task text. It warns and never blocks. Two agents on
//! one PR can be intentional, and only they can decide which one stops.

use crate::{AgentView, Broker, Session, SessionStatus, StatusAdvice, StatusAdviceSeverity};
use std::collections::{BTreeMap, BTreeSet};

mod broker;
mod candidates;
mod plan;
mod reasons;
mod targets;
mod tasks;

use broker::duplicate_target;
use candidates::holder_relation;
use reasons::is_live;
use targets::compare;
use targets::duplicates_among;
use targets::duplicates_with_targets;
use targets::observed_targets;
pub(crate) use tasks::matching_task_descriptions;
use tasks::matching_task_words;
pub use tasks::pr_numbers_in_task;
use tasks::task_evidence;

/// Why two sessions look like the same work, strongest first.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DuplicateWorkReason {
    /// Both sessions work on one branch.
    SameBranch,
    /// One session's branch is the head of an open PR the other one targets.
    SamePr,
    /// Both tasks name the same PR number. A weaker signal: a task can
    /// mention a PR it does not change.
    TaskMentionsPr,
    /// Both task descriptions explicitly name a common relative file path.
    TaskMentionsPath,
    /// Both descriptions have the same bounded, normalized multiword text.
    SameTask,
}

/// Another session that appears to do the same work.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct DuplicateWork {
    pub session_id: i64,
    /// The other session's derived status: `stale` and `exited` sessions are
    /// reported too, but only live ones make the advice a warning.
    pub status: SessionStatus,
    pub task: Option<String>,
    pub reason: DuplicateWorkReason,
    pub pull_request: Option<i64>,
}

/// What one session works on, as far as local facts show.
struct Target {
    branch: String,
    /// The open PR whose head is this session's branch, from the cached
    /// listing `broker push` records. `status` never asks GitHub.
    own_pr: Option<i64>,
    task_prs: BTreeSet<i64>,
    task_paths: BTreeSet<String>,
    task_words: Vec<String>,
}

/// A `start` request, as far as reuse planning needs it.
pub struct StartReuseRequest<'a> {
    pub task: &'a str,
    /// A pull request named with `--pr`, when the caller gave one.
    pub pull_request: Option<i64>,
    pub agent_identity: Option<&'a str>,
    pub tab_name: Option<&'a str>,
    pub caller: &'a crate::session_holder::Caller,
    /// The process table the holder checks use. `None` when it could not be
    /// taken: a session with a recorded holder is then never reused.
    pub table: Option<&'a crate::session_holder::ProcessTable>,
}

/// An existing idle or parked session that a new start could reuse.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct StartReuseCandidate {
    pub session_id: i64,
    pub worktree_path: String,
    pub status: SessionStatus,
    /// The session's checkout is parked: reuse restores it.
    pub parked: bool,
    pub reason: DuplicateWorkReason,
    pub pull_request: Option<i64>,
    /// How the caller relates to it: `holder` (the caller is its recorded
    /// holder), `tab` (same tab name) or `agent_identity` (the shared
    /// identity string only: never ownership). `None` when unrelated.
    pub owner: Option<&'static str>,
    /// The match is strong enough to reuse on: the same normalized task, or
    /// the pull request the caller named explicitly. A PR number merely
    /// written in a task, or a shared file path, is not.
    pub strong: bool,
    /// The recorded holder is proven gone (process and start time).
    pub holder_gone: bool,
}

/// What `broker start` should do about existing sessions.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct StartReusePlan {
    /// Exactly one session this caller owns matches strongly: continue it.
    pub reuse: Option<StartReuseCandidate>,
    /// Sessions this caller owns that match, when that is not enough to
    /// reuse (several, or a weak match): printed as a suggestion only.
    pub suggestions: Vec<StartReuseCandidate>,
    pub suggestion_reason: Option<&'static str>,
    /// Idle or parked sessions of anyone that match the new task, PR or
    /// branch: what `session_start_duplicate_candidate` counts.
    pub duplicate_candidates: usize,
}

/// The recorded holder of a session, as it bears on reusing it.
enum HolderRelation {
    /// The caller itself.
    Caller,
    /// No holder was ever recorded.
    Unbound,
    /// The recorded holder is no longer running.
    Gone,
    /// A different agent is running that session.
    Live,
    /// Its holder cannot be judged (no process table, unreadable record).
    Unknown,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(task: &str) -> Vec<i64> {
        pr_numbers_in_task(task).into_iter().collect()
    }

    #[test]
    fn pr_numbers_are_read_from_the_usual_spellings() {
        assert_eq!(
            numbers("Resolve merge conflicts and refresh PR #1122"),
            vec![1122]
        );
        assert_eq!(numbers("Repair and merge PR1122 first"), vec![1122]);
        assert_eq!(numbers("repair-pr-1121-and-1122-contract"), vec![1121]);
        assert_eq!(numbers("follow up on pull request 1149"), vec![1149]);
        assert_eq!(numbers("fix #430 and #431"), vec![430, 431]);
    }

    #[test]
    fn words_that_start_with_pr_are_not_pull_requests() {
        assert!(numbers("prepare the v0.8.12 release").is_empty());
        assert!(numbers("improve 12 probes").is_empty());
        assert!(numbers("#12abc is not a number").is_empty());
    }

    fn target(branch: &str, own_pr: Option<i64>, task: &str) -> Target {
        let (task_paths, task_words) = task_evidence(task);
        Target {
            task_paths,
            task_words,
            branch: branch.into(),
            own_pr,
            task_prs: pr_numbers_in_task(task),
        }
    }

    #[test]
    fn the_strongest_shared_target_wins() {
        let a = target("agent/a", None, "repair PR #1122");
        let b = target("agent/a", None, "something else");
        assert_eq!(
            compare(&a, &b),
            Some((DuplicateWorkReason::SameBranch, None))
        );

        let owner = target("agent/owner", Some(1122), "implement the feature");
        let repairer = target("agent/repair", None, "refresh PR #1122 against main");
        assert_eq!(
            compare(&repairer, &owner),
            Some((DuplicateWorkReason::SamePr, Some(1122)))
        );
        assert_eq!(
            compare(&owner, &repairer),
            Some((DuplicateWorkReason::SamePr, Some(1122)))
        );

        let x = target("agent/x", None, "Resolve conflicts in PR #1122");
        let y = target("agent/y", None, "Repair and merge PR1122 first");
        assert_eq!(
            compare(&x, &y),
            Some((DuplicateWorkReason::TaskMentionsPr, Some(1122)))
        );
    }

    #[test]
    fn task_paths_and_exact_normalized_text_work_without_a_graph_or_pr() {
        let a = target("agent/a", None, "repair `config/decoupling/inventory.json`");
        let b = target(
            "agent/b",
            None,
            "Regenerate ./config/decoupling/inventory.json",
        );
        assert_eq!(
            compare(&a, &b),
            Some((DuplicateWorkReason::TaskMentionsPath, None))
        );
        let c = target("agent/c", None, "Repair broken default branch gates!");
        let d = target("agent/d", None, "repair BROKEN default branch gates");
        assert_eq!(compare(&c, &d), Some((DuplicateWorkReason::SameTask, None)));
        assert_eq!(
            compare(
                &target("a", None, "fix tests"),
                &target("b", None, "Fix tests")
            ),
            None
        );
        assert_eq!(
            compare(&a, &target("b", None, "repair config/other/inventory.json")),
            None
        );
        assert_eq!(
            compare(
                &a,
                &target(
                    "b",
                    None,
                    "see https://host/config/decoupling/inventory.json"
                )
            ),
            None
        );
        assert!(
            task_evidence("../secret.txt /absolute/file.rs")
                .0
                .is_empty()
        );
        let long = format!("{} hidden/source.rs", "x ".repeat(8192));
        assert!(task_evidence(&long).0.is_empty());
    }

    #[test]
    fn unrelated_sessions_are_not_duplicates() {
        let a = target("agent/a", Some(10), "PR #11");
        let b = target("agent/b", Some(12), "PR #13");
        assert_eq!(compare(&a, &b), None);
    }
}
