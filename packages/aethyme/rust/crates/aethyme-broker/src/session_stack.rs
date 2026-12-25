//! Explicit session stacking: a session started on top of another session's
//! unmerged branch (`broker start --stack-on <session>`).
//!
//! The relationship is recorded once, at start (`session_stacks`, schema
//! v66): the parent session, the parent branch and the parent tip the child
//! started from. From then on the broker, not the agent, manages the child's
//! pull-request base:
//!
//! - `push --pr` opens the child's pull request against the parent branch and
//!   says in its body that it is stacked on the parent pull request;
//! - a parent `push` leaves the child a note, and the child's `sync` merges
//!   the parent branch instead of the default branch;
//! - when the parent pull request merges (identified by GitHub's own `MERGED`
//!   state and merged head, never by ancestry, so squash merges count), the
//!   child's pull request is retargeted to its nearest unmerged ancestor
//!   through the coordinated GitHub write path, confirmed by reading it back,
//!   and the child's next `sync` integrates that branch;
//! - when the parent pull request closes unmerged, or the parent session is
//!   abandoned, nothing is retargeted: the child is told and `status` shows
//!   the choice (`sync --unstack`, or finish).

use crate::session_push::{TrackedDefault, tracked_default};
use crate::{
    Broker, BrokerOpError, CoordinatedCommand, OperationEffect, OperationProvider, QueueWait,
};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

mod child_transition;
mod gh_provider;
mod gh_reader;
mod observation;
mod parent_state;
mod pull_request_facts;
mod push_notes;
mod reconcile;
mod retarget;
mod start_plan;
mod unstack;
mod views;
mod wording;

pub(crate) use observation::merged_into_via;
pub(crate) use observation::nearest_unmerged_base;
pub(crate) use observation::observe_parent;
pub(crate) use observation::own_open_pull_request;
pub(crate) use pull_request_facts::parse_pull_request_facts;
pub(crate) use retarget::retarget_confirmed;
pub(crate) use wording::stack_next_action;
pub(crate) use wording::stacked_pull_request_body;

/// Sender of every note this module leaves for a child session.
pub(crate) const NOTE_SENDER: &str = "automation:session-stack";

/// Ancestors walked when looking for the nearest unmerged one.
const MAX_CHAIN_DEPTH: usize = 16;

/// The pull-request fields every provider read requests.
const PR_FIELDS: &str =
    "number,state,headRefName,headRefOid,baseRefName,mergeCommit,isCrossRepository";

/// The most open pull requests one base-branch listing may return before it
/// is treated as incomplete.
const BASE_LISTING_LIMIT: usize = 100;

/// The most pull requests one head-branch listing may return before it is
/// treated as incomplete.
const HEAD_LISTING_LIMIT: usize = 30;

/// What became of the parent session's pull request, as last observed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParentState {
    /// Unmerged (or not yet opened): the child stays on the parent branch.
    Open,
    /// The parent pull request merged.
    Merged,
    /// The parent pull request closed without merging.
    Closed,
    /// The parent session closed with no pull request merged or open.
    Abandoned,
}

/// One recorded stack edge: `session_id` was started on top of
/// `parent_session_id`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct SessionStack {
    pub session_id: i64,
    pub parent_session_id: i64,
    pub parent_branch: String,
    /// The parent tip the child was started from.
    pub parent_tip: String,
    /// The branch the child's pull request targets and `sync` follows: the
    /// parent branch, until the parent merges or the child is unstacked.
    pub base_branch: String,
    pub parent_state: ParentState,
    /// The parent tip the child was last told about.
    pub last_parent_tip: Option<String>,
    pub parent_pr_number: Option<i64>,
    pub parent_merged_head: Option<String>,
    pub parent_merge_commit: Option<String>,
    pub retargeted_at: Option<i64>,
    pub created_at: i64,
    pub updated_at: i64,
}

/// What `start --stack-on` resolved before creating the worktree.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StackStartPlan {
    pub parent_session_id: i64,
    pub parent_branch: String,
    pub parent_tip: String,
    /// Whether the remote-tracking ref holds exactly `parent_tip`. A child's
    /// pull request can only be opened once the parent branch is pushed.
    pub parent_pushed: bool,
}

/// A provider's pull-request state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum PullRequestState {
    Open,
    Merged,
    Closed,
}

/// The provider facts the stacking and branch-cleanup lanes decide from.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub(crate) struct PullRequestFact {
    pub number: i64,
    pub state: PullRequestState,
    pub head_branch: String,
    /// For a merged pull request, the head commit GitHub merged.
    pub head_oid: String,
    pub base_branch: String,
    pub merge_commit: Option<String>,
    /// The head lives in another repository (a fork with the same branch
    /// name). Such a pull request is never edited and never stands for a
    /// session's own pull request. Unknown counts as cross-repository.
    pub cross_repository: bool,
}

/// Read-only provider access. Reads need no coordination; every write goes
/// through [`PullRequestBaseEffects`].
pub(crate) trait PullRequestReader {
    /// Every pull request (any state) whose head is exactly `branch`.
    fn pull_requests_with_head(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<Vec<PullRequestFact>, String>;
    /// Every open pull request whose base is exactly `branch`; an incomplete
    /// listing is an error, never a short answer.
    fn open_pull_requests_with_base(
        &self,
        repository: &str,
        branch: &str,
    ) -> Result<Vec<PullRequestFact>, String>;
    /// One pull request, read fresh.
    fn pull_request(&self, repository: &str, number: i64) -> Result<PullRequestFact, String>;
}

/// The production reader: bounded `gh` reads.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct GhCliPullRequestReader;

/// What the parent's pull requests say about the parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ParentObservation {
    pub state: ParentState,
    pub pull_request: Option<PullRequestFact>,
}

/// The pull-request base write and its confirmation read.
pub(crate) trait PullRequestBaseEffects {
    /// The base branch the provider reports now.
    fn current_base(&self, repository: &str, number: i64) -> Result<String, String>;
    /// Set the base through the coordinated write path.
    fn set_base(
        &mut self,
        session_id: i64,
        repository: &str,
        number: i64,
        base: &str,
        cross_session: Option<i64>,
    ) -> Result<(), String>;
}

/// How a confirmed retarget ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum RetargetOutcome {
    /// The pull request already targeted the base; nothing was written.
    AlreadyTargeted,
    /// The base was written and a fresh read confirmed it.
    Retargeted,
    /// The pull request targeted neither the expected old base nor the new
    /// one: someone moved it. Nothing was written.
    MovedByOther { current: String },
}

/// The production effects: a coordinated `gh pr edit --base` (journaled as an
/// operation record) and a fresh provider read.
pub(crate) struct BrokerPullRequestBases<'a> {
    pub broker: &'a mut Broker,
    pub reader: &'a dyn PullRequestReader,
}

/// The base `push --pr` opens a stacked session's pull request against.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StackedPullRequestBase {
    pub base_branch: String,
    /// The remote-tracking ref of `base_branch`: what the commits listed in
    /// the body are counted from.
    pub compare_ref: String,
    pub parent_session_id: i64,
    pub parent_pr: Option<i64>,
    /// The live session that owns `base_branch`, named so the coordinated
    /// write may attribute the base to it.
    pub cross_session: Option<i64>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    const OID_A: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const OID_B: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn fact(number: i64, state: PullRequestState, head: &str, base: &str) -> PullRequestFact {
        PullRequestFact {
            number,
            state,
            head_branch: head.into(),
            head_oid: OID_A.into(),
            base_branch: base.into(),
            merge_commit: (state == PullRequestState::Merged).then(|| OID_B.to_string()),
            cross_repository: false,
        }
    }

    fn stack(state: ParentState, base: &str) -> SessionStack {
        SessionStack {
            session_id: 2,
            parent_session_id: 1,
            parent_branch: "agent/parent".into(),
            parent_tip: "tip0".into(),
            base_branch: base.into(),
            parent_state: state,
            last_parent_tip: Some("tip0".into()),
            parent_pr_number: None,
            parent_merged_head: None,
            parent_merge_commit: None,
            retargeted_at: None,
            created_at: 0,
            updated_at: 0,
        }
    }

    #[test]
    fn provider_json_parses_merge_and_squash_alike_and_refuses_partial_heads() {
        let json = format!(
            r#"[{{"number":7,"state":"MERGED","headRefName":"agent/a","headRefOid":"{OID_A}",
                "baseRefName":"main","mergeCommit":{{"oid":"{OID_B}"}},"isCrossRepository":false}},
               {{"number":8,"state":"OPEN","headRefName":"agent/b","headRefOid":"{OID_B}",
                "baseRefName":"agent/a","mergeCommit":null,"isCrossRepository":true}}]"#
        );
        let facts = parse_pull_request_facts(&json).unwrap();
        assert_eq!(facts[0].state, PullRequestState::Merged);
        assert_eq!(facts[0].merge_commit.as_deref(), Some(OID_B));
        assert_eq!(facts[1].merge_commit, None);
        assert!(!facts[0].cross_repository);
        assert!(facts[1].cross_repository);
        let single = format!(
            r#"{{"number":9,"state":"CLOSED","headRefName":"x","headRefOid":"{OID_A}","baseRefName":"main"}}"#
        );
        // Without the field the head's repository is unknown: treated as a fork.
        assert!(parse_pull_request_facts(&single).unwrap()[0].cross_repository);
        let partial = r#"[{"number":9,"state":"OPEN","headRefName":"x","headRefOid":"abc","baseRefName":"main"}]"#;
        assert!(parse_pull_request_facts(partial).is_err());
        assert!(parse_pull_request_facts("not json").is_err());
    }

    #[test]
    fn the_parent_state_is_decided_by_pull_request_state_not_ancestry() {
        let parent = "agent/parent";
        let merged = fact(3, PullRequestState::Merged, parent, "main");
        let open = fact(4, PullRequestState::Open, parent, "main");
        let closed = fact(2, PullRequestState::Closed, parent, "main");
        let other = fact(9, PullRequestState::Merged, "agent/other", "main");

        let observed = observe_parent(&[merged.clone(), closed.clone()], parent, false);
        assert_eq!(observed.state, ParentState::Merged);
        assert_eq!(observed.pull_request.unwrap().number, 3);
        // A reopened or follow-up pull request keeps the child waiting.
        assert_eq!(
            observe_parent(&[merged, open], parent, false).state,
            ParentState::Open
        );
        assert_eq!(
            observe_parent(std::slice::from_ref(&closed), parent, false).state,
            ParentState::Closed
        );
        // Another branch's pull request says nothing about the parent.
        assert_eq!(
            observe_parent(std::slice::from_ref(&other), parent, false).state,
            ParentState::Open
        );
        assert_eq!(
            observe_parent(&[other], parent, true).state,
            ParentState::Abandoned
        );
        // A fork reusing the branch name neither merges nor keeps the parent.
        let mut fork = fact(5, PullRequestState::Merged, parent, "main");
        fork.cross_repository = true;
        assert_eq!(
            observe_parent(std::slice::from_ref(&fork), parent, false).state,
            ParentState::Open
        );
        let mut fork_open = fact(6, PullRequestState::Open, parent, "main");
        fork_open.cross_repository = true;
        let own = fact(4, PullRequestState::Open, parent, "main");
        assert_eq!(
            own_open_pull_request(vec![fork_open.clone(), own]).map(|pr| pr.number),
            Some(4)
        );
        assert_eq!(own_open_pull_request(vec![fork_open]), None);
    }

    #[test]
    fn the_nearest_unmerged_ancestor_walks_merged_links_and_stops_at_default() {
        let links: BTreeMap<&str, &str> = [("agent/b", "agent/a"), ("agent/a", "main")]
            .into_iter()
            .collect();
        let merged_into = |branch: &str| Ok(links.get(branch).map(|next| (*next).to_string()));
        // b and a both merged: all the way to main.
        assert_eq!(
            nearest_unmerged_base("agent/b", "main", merged_into),
            Ok("main".to_string())
        );
        // Only b merged (into a, which is open): a.
        let open_a = |branch: &str| Ok((branch == "agent/b").then(|| "agent/a".to_string()));
        assert_eq!(
            nearest_unmerged_base("agent/b", "main", open_a),
            Ok("agent/a".to_string())
        );
        assert_eq!(
            nearest_unmerged_base("main", "main", |_| Ok(None)),
            Ok("main".to_string())
        );
        // A cycle ends at the default branch rather than looping.
        let cycle = |branch: &str| {
            Ok(Some(
                if branch == "agent/x" {
                    "agent/y"
                } else {
                    "agent/x"
                }
                .to_string(),
            ))
        };
        assert_eq!(
            nearest_unmerged_base("agent/x", "main", cycle),
            Ok("main".to_string())
        );
        // An unanswered lookup aborts instead of reading as "unmerged".
        let failing = |branch: &str| {
            if branch == "agent/a" {
                Err("rate limited".to_string())
            } else {
                Ok(Some("agent/a".to_string()))
            }
        };
        assert!(nearest_unmerged_base("agent/b", "main", failing).is_err());
    }

    #[derive(Default)]
    struct FakeBases {
        bases: RefCell<BTreeMap<i64, String>>,
        writes: Vec<(i64, String, Option<i64>)>,
        ignore_writes: bool,
        fail_write: bool,
    }

    impl PullRequestBaseEffects for FakeBases {
        fn current_base(&self, _repository: &str, number: i64) -> Result<String, String> {
            self.bases
                .borrow()
                .get(&number)
                .cloned()
                .ok_or_else(|| format!("no pull request #{number}"))
        }

        fn set_base(
            &mut self,
            _session_id: i64,
            _repository: &str,
            number: i64,
            base: &str,
            cross_session: Option<i64>,
        ) -> Result<(), String> {
            if self.fail_write {
                return Err("denied".into());
            }
            self.writes.push((number, base.to_string(), cross_session));
            if !self.ignore_writes {
                self.bases.borrow_mut().insert(number, base.to_string());
            }
            Ok(())
        }
    }

    #[test]
    fn a_retarget_writes_once_and_succeeds_only_when_the_read_back_confirms_it() {
        let mut effects = FakeBases::default();
        effects.bases.borrow_mut().insert(5, "agent/parent".into());
        assert_eq!(
            retarget_confirmed(&mut effects, 2, "o/r", 5, "agent/parent", "main", None),
            Ok(RetargetOutcome::Retargeted)
        );
        assert_eq!(effects.writes, vec![(5, "main".to_string(), None)]);
        // Already there: nothing is written.
        assert_eq!(
            retarget_confirmed(&mut effects, 2, "o/r", 5, "agent/parent", "main", None),
            Ok(RetargetOutcome::AlreadyTargeted)
        );
        assert_eq!(effects.writes.len(), 1);

        let mut unconfirmed = FakeBases {
            ignore_writes: true,
            ..FakeBases::default()
        };
        unconfirmed
            .bases
            .borrow_mut()
            .insert(5, "agent/parent".into());
        assert!(
            retarget_confirmed(
                &mut unconfirmed,
                2,
                "o/r",
                5,
                "agent/parent",
                "main",
                Some(1)
            )
            .is_err()
        );

        let mut denied = FakeBases {
            fail_write: true,
            ..FakeBases::default()
        };
        denied.bases.borrow_mut().insert(5, "agent/parent".into());
        assert_eq!(
            retarget_confirmed(&mut denied, 2, "o/r", 5, "agent/parent", "main", None),
            Err("denied".into())
        );

        // Someone moved it elsewhere: skipped and reported, nothing written.
        let mut moved = FakeBases::default();
        moved.bases.borrow_mut().insert(5, "release".into());
        assert_eq!(
            retarget_confirmed(&mut moved, 2, "o/r", 5, "agent/parent", "main", None),
            Ok(RetargetOutcome::MovedByOther {
                current: "release".into()
            })
        );
        assert!(moved.writes.is_empty());
    }

    #[test]
    fn the_stacked_body_names_the_parent_pull_request_and_the_landing_branch() {
        let base = StackedPullRequestBase {
            base_branch: "agent/parent".into(),
            compare_ref: "refs/remotes/origin/agent/parent".into(),
            parent_session_id: 1,
            parent_pr: Some(41),
            cross_session: Some(1),
        };
        let body = stacked_pull_request_body("## Summary\n", &base, "main");
        assert!(
            body.starts_with("> Stacked on #41 (`agent/parent`)"),
            "{body}"
        );
        assert!(body.contains("onto `main`"));
        assert!(body.ends_with("## Summary\n"));
        let unopened = StackedPullRequestBase {
            parent_pr: None,
            ..base
        };
        assert!(stacked_pull_request_body("b", &unopened, "main").contains("(session 1)"));
    }

    #[test]
    fn each_stack_state_has_at_most_one_next_action() {
        // Fresh child on the parent tip: nothing to do.
        assert_eq!(
            stack_next_action(
                &stack(ParentState::Open, "agent/parent"),
                Some("tip0"),
                "main"
            ),
            None
        );
        // The parent pushed: sync.
        let mut advanced = stack(ParentState::Open, "agent/parent");
        advanced.last_parent_tip = Some("tip1".into());
        assert!(
            stack_next_action(&advanced, Some("tip0"), "main")
                .unwrap()
                .contains("pushed new commits")
        );
        // Merged and retargeted, not yet synced: sync then push.
        let merged = stack(ParentState::Merged, "main");
        assert!(
            stack_next_action(&merged, Some("tip0"), "main")
                .unwrap()
                .contains("--session 2`, then")
        );
        // Synced onto main: nothing.
        assert_eq!(stack_next_action(&merged, Some("main-tip"), "main"), None);
        // Closed unmerged: the choice, never an automatic retarget.
        let closed = stack(ParentState::Closed, "agent/parent");
        let action = stack_next_action(&closed, Some("tip0"), "main").unwrap();
        assert!(
            action.contains("--unstack") && action.contains("finish"),
            "{action}"
        );
        // Unstacked after the close: nothing.
        assert_eq!(
            stack_next_action(&stack(ParentState::Abandoned, "main"), Some("x"), "main"),
            None
        );
    }

    #[test]
    fn parent_states_round_trip_their_stored_strings() {
        for state in [
            ParentState::Open,
            ParentState::Merged,
            ParentState::Closed,
            ParentState::Abandoned,
        ] {
            assert_eq!(ParentState::parse(state.as_str()), Some(state));
        }
        assert_eq!(ParentState::parse("gone"), None);
    }
}
