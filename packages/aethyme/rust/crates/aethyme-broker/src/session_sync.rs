//! Keep a session on the current default branch.
//!
//! Sessions deliver through their own pushed branches (#433), so the default
//! branch moves under them whenever another pull request merges. #450 stopped
//! `start` from cutting sessions from a stale integration branch, but its base
//! was still "the default branch as last fetched": in a repository nobody had
//! fetched for a day, a new worktree started a day old while reporting that it
//! started from `origin/main`.
//!
//! Two things close that:
//!
//! - `start` fetches exactly the default branch before choosing a base, so a
//!   new worktree starts from the remote's tip; if the fetch fails an implicit
//!   start is refused. An explicit `--base` permits intentional pinned work.
//!   `start --reuse` and
//!   `--adopt` refresh it too and report how far the worktree has drifted, the
//!   same comparison `push` makes (#462).
//! - `broker sync` brings a session up to the fetched default branch when that
//!   is safe -- a clean tree and a merge Git can make without conflicts --
//!   rebasing an unpublished branch and merging into a published one, so a
//!   pull request's history is never rewritten. On a conflict it changes
//!   nothing and names the paths. Sync is local only: it moves the session
//!   branch in its worktree and never pushes; `broker push` publishes it.

use crate::git::GitRepo;
use crate::main_drift::CatchUp;
use crate::session_push::{TrackedDefault, tracked_default};
use crate::{BrokerOpError, DefaultBranchDrift, Session, SessionStartBase};
use std::path::Path;

mod drift;
mod jj_conflicts;
mod jj_marker;
mod jj_merge;
mod jj_sync;
mod marked_ops;
mod start_refresh;
mod sync;

use jj_conflicts::retain_current_tree_conflicts;
use jj_conflicts::shell_quote;
use jj_conflicts::write_jj_action_required;
pub(crate) use jj_marker::clear_jj_catch_up_op;
pub(crate) use jj_marker::new_jj_marker;
pub(crate) use jj_marker::strategy_makes_jj_op;
pub(crate) use jj_marker::take_jj_catch_up_op;
use jj_merge::merge_jj_worktree;
pub(crate) use marked_ops::find_marked_jj_op;
pub(crate) use marked_ops::verify_marked_jj_op;
#[cfg(test)]
use start_refresh::start_refresh_budget;

/// A jj operation a catch-up made, with the marker it carries, so it can be
/// told from every other operation in the shared operation log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct MarkedJjOp {
    pub id: String,
    pub marker: String,
}

thread_local! {
    /// The jj operation that this thread's last jj rebase catch-up created,
    /// so a caller can undo exactly that operation without touching what
    /// other workspaces did meanwhile.
    static LAST_JJ_CATCH_UP_OP: std::cell::RefCell<Option<MarkedJjOp>> =
        const { std::cell::RefCell::new(None) };
}

/// How `broker sync` brought a session up to the default branch.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncStrategy {
    /// The branch was not published: its commits were replayed onto the
    /// default branch.
    Rebase,
    /// The branch is published: the default branch was merged into it, so
    /// commits a pull request already shows keep their identity.
    Merge,
    /// Nothing was changed: already current, or merging would conflict.
    None,
}

/// Why a sync ended where it did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SyncOutcome {
    /// The branch already contained the default branch.
    AlreadyCurrent,
    /// The branch was rebased or merged and now contains it.
    Synced,
    /// Merging would conflict; the worktree was left untouched.
    Conflict,
}

/// The result of `broker sync`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct SessionSyncReport {
    pub session_id: i64,
    pub branch: String,
    pub outcome: SyncOutcome,
    pub strategy: SyncStrategy,
    /// The session head before the sync.
    pub before: String,
    /// The session head after it (equal to `before` unless synced).
    pub after: String,
    /// The default branch compared against, e.g. `origin/main`, and its tip.
    pub default_ref: String,
    pub default_commit: String,
    /// Default-branch commits the branch was missing before the sync.
    pub behind_before: u64,
    /// Session commits the default branch does not contain.
    pub ahead: u64,
    /// Up to five conflicting paths, when the merge would conflict.
    pub conflicts: Vec<String>,
    /// Whether the default branch was refreshed from its remote first.
    pub fetched: bool,
    /// Why it was not, when `fetched` is false.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fetch_note: Option<String>,
    /// What to run by hand, when the sync stopped at a conflict.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub manual_commands: Vec<String>,
    /// The command that publishes a synced branch. A sync only moves the
    /// local session branch; it never pushes, so after `synced` the remote
    /// still holds the old head (or no branch at all) until this runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next_action: Option<String>,
    /// For a stacked session: what the stack refresh (or `--unstack`) did,
    /// or why the parent could not be re-read. The branch synced against is
    /// `default_ref`: the parent branch while the parent is unmerged.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stack_note: Option<String>,
}

fn sync_refused(reason: impl Into<String>) -> BrokerOpError {
    BrokerOpError::SessionSyncRefused {
        reason: reason.into(),
    }
}

/// Hard upper bound for the default-branch refresh before `start`. The general
/// Git timeout may shorten this budget, but cannot raise it.
const START_REFRESH_MAX_BUDGET: std::time::Duration = std::time::Duration::from_secs(30);

/// What `start` learned refreshing the default branch before choosing a base.
pub(crate) struct StartRefresh {
    fetched: Option<bool>,
    error: Option<String>,
    cached_ref_age_seconds: Option<u64>,
}

#[cfg(test)]
mod tests {
    #[test]
    fn only_a_rebase_makes_a_jj_operation_to_undo() {
        assert!(super::strategy_makes_jj_op(SyncStrategy::Rebase));
        assert!(!super::strategy_makes_jj_op(SyncStrategy::Merge));
        assert!(!super::strategy_makes_jj_op(SyncStrategy::None));
    }

    use super::*;

    #[test]
    fn fresh_start_refresh_respects_the_git_timeout_and_its_hard_cap() {
        assert_eq!(
            start_refresh_budget(std::time::Duration::from_secs(600)),
            std::time::Duration::from_secs(30)
        );
        assert_eq!(
            start_refresh_budget(std::time::Duration::from_secs(5)),
            std::time::Duration::from_secs(5)
        );
    }

    #[test]
    fn sync_conflict_attribution_ignores_resolved_ancestor_files() {
        let conflicts = retain_current_tree_conflicts(
            vec![
                ("resolved-change".into(), vec!["src/old.rs".into()]),
                (
                    "active-change".into(),
                    vec!["src/current.rs".into(), "src/old.rs".into()],
                ),
            ],
            &["src/current.rs".into()],
        );

        assert_eq!(
            conflicts,
            vec![("active-change".into(), vec!["src/current.rs".into()])]
        );
        assert!(
            retain_current_tree_conflicts(
                vec![("resolved-change".into(), vec!["src/old.rs".into()])],
                &[],
            )
            .is_empty()
        );
    }
}
