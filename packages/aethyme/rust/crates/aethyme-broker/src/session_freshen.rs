//! Freshen a stale session branch before `broker push` and `broker submit`.
//!
//! Sessions drift while their agents work (2026-12: 15% of merged pull
//! requests were more than 5 commits behind at merge, and `broker sync` is
//! advisory). When the session branch is more than `behind_threshold_commits`
//! first-parent commits, or has missed a default-branch commit for more than
//! `behind_threshold_hours`, push and submit first bring it up to the freshly
//! fetched default branch, then publish or verify.
//!
//! This reuses `broker sync` (git and colocated jj): an unpublished branch is
//! rebased, a published one gets the default branch merged into it, so a
//! published branch is only ever fast-forwarded and never force-pushed.
//!
//! Freshness is best-effort except on conflict: a conflict refuses, names the
//! paths and the command that resolves it, and nothing is published. A dirty
//! worktree, a stacked session, a failed fetch or any other failure skips the
//! step with a notice and the command continues as it did before.
//!
//! Configuration is `[session_freshen]` in the default branch's
//! `.aethyme/config.toml` (committed, like the push policy, so a session
//! cannot switch it off for itself).

use crate::git::GitRepo;
use crate::main_drift::CatchUp;
use crate::session_push::{policy_text, tracked_default};
use crate::{Broker, SyncOutcome, SyncStrategy};
use std::path::Path;

mod command_memory;
mod config;
mod freshen;
mod freshen_inner;
mod jj_conflicts;
mod jj_undo;
mod lock;
mod outcome;
mod report;
mod stage;

pub(crate) use command_memory::fetched_by_freshening;
pub(crate) use command_memory::forget_freshening_fetch;
pub(crate) use command_memory::take_refusal_report;
use jj_conflicts::check_jj_conflicts;
use jj_conflicts::jj_conflicted_changes;
use jj_conflicts::jj_new_conflicts;
#[cfg(test)]
pub(crate) use jj_undo::undo_jj_operation;
use outcome::counter;
use outcome::require_catch_up_op;
use outcome::status_by_head;

pub(crate) const DEFAULT_BEHIND_THRESHOLD_COMMITS: u64 = 10;

pub(crate) const DEFAULT_BEHIND_THRESHOLD_HOURS: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshenStage {
    Push,
    Submit,
}

/// `[session_freshen]`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FreshenConfig {
    pub(crate) enabled: bool,
    pub(crate) behind_threshold_commits: u64,
    pub(crate) behind_threshold_hours: u64,
}

impl Default for FreshenConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            behind_threshold_commits: DEFAULT_BEHIND_THRESHOLD_COMMITS,
            behind_threshold_hours: DEFAULT_BEHIND_THRESHOLD_HOURS,
        }
    }
}

/// What freshening did, for `--json` and the text notice.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct FreshenReport {
    /// `push` or `submit`.
    pub stage: &'static str,
    /// `current`, `applied`, `skipped`, `refused_conflict` or `failed`.
    pub status: &'static str,
    /// First-parent default-branch commits the branch was missing.
    pub before_behind: Option<u64>,
    /// ...and after freshening (equal to `before_behind` unless applied).
    pub after_behind: Option<u64>,
    /// Why it was stale: `commits` or `age`.
    pub reason: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub skipped_reason: Option<String>,
    /// `rebase` (unpublished branch) or `merge` (published branch).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub strategy: Option<SyncStrategy>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// A line for the human, set whenever the step did not simply run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub notice: Option<String>,
}

/// The report, and the refusal text when a conflict stopped the command.
pub struct FreshenOutcome {
    pub report: FreshenReport,
    pub refusal: Option<String>,
}

thread_local! {
    /// The report of the last freshening that refused on a conflict, so the
    /// CLI can print it as JSON next to the refusal.
    static LAST_REFUSAL: std::cell::RefCell<Option<FreshenReport>> =
        const { std::cell::RefCell::new(None) };
}

thread_local! {
    /// The tracking ref this command's freshening fetched, so the push that
    /// follows does not fetch it again (see [`fetched_by_freshening`]).
    static FETCHED_BY_FRESHENING: std::cell::RefCell<Option<String>> =
        const { std::cell::RefCell::new(None) };
}

/// How long a second invocation waits for the session's catch-up lock.
const FRESHEN_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_catch_up_operation_is_a_restore_failure() {
        let op = crate::session_sync::MarkedJjOp {
            id: "abc".into(),
            marker: "m".into(),
        };
        assert!(require_catch_up_op(None).is_err());
        assert_eq!(require_catch_up_op(Some(&op)), Ok(&op));
    }

    #[test]
    fn conflicts_are_checked_after_a_failed_sync_that_moved_the_head() {
        assert!(check_jj_conflicts(true, false));
        assert!(check_jj_conflicts(false, true));
        assert!(!check_jj_conflicts(false, false));
    }

    /// Undoing one catch-up leaves what another workspace did meanwhile.
    /// Needs a real jj: set AETHYME_TEST_REAL_JJ to its path.
    #[test]
    fn undoing_the_catch_up_keeps_another_workspaces_commit() {
        let Some(jj) = std::env::var_os("AETHYME_TEST_REAL_JJ") else {
            return;
        };
        let tmp = tempfile::tempdir().unwrap();
        let repo = tmp.path().join("repo");
        let ws2 = tmp.path().join("ws2");
        std::fs::create_dir_all(&repo).unwrap();
        // The code under test runs `jj` from PATH, and CI deliberately keeps
        // the pinned jj off PATH, so expose AETHYME_TEST_REAL_JJ as `jj`.
        let bin = tmp.path().join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::os::unix::fs::symlink(std::fs::canonicalize(&jj).unwrap(), bin.join("jj")).unwrap();
        let mut path_dirs = vec![bin];
        path_dirs.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        // SAFETY: only adds a directory in front of the existing PATH entries.
        unsafe { std::env::set_var("PATH", std::env::join_paths(path_dirs).unwrap()) };
        let run = |cwd: &Path, args: &[&str]| -> String {
            let output = std::process::Command::new(&jj)
                .args(args)
                .current_dir(cwd)
                .env("XDG_CONFIG_HOME", tmp.path().join("cfg"))
                .env("JJ_USER", "t")
                .env("JJ_EMAIL", "t@example.invalid")
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "jj {args:?}: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            String::from_utf8_lossy(&output.stdout).trim().to_string()
        };
        run(&repo, &["git", "init", "--colocate"]);
        std::fs::write(repo.join("f.txt"), "base\n").unwrap();
        run(&repo, &["commit", "-m", "base"]);
        run(&repo, &["new", "-m", "other", "@-"]);
        run(&repo, &["new", "-m", "mine", "@-"]);
        let before = run(&repo, &["log", "-r", "@-", "--no-graph", "-T", "commit_id"]);
        run(&repo, &["workspace", "add", ws2.to_str().unwrap()]);
        let op = |cwd: &Path| {
            run(
                cwd,
                &[
                    "--ignore-working-copy",
                    "op",
                    "log",
                    "--limit",
                    "1",
                    "--no-graph",
                    "-T",
                    "id",
                ],
            )
        };
        let marker = "aethyme-freshen-test-1";
        run(
            &repo,
            &[
                "--config",
                &format!("operation.username={marker}"),
                "rebase",
                "-s",
                "@",
                "-d",
                "description(exact:'other\n')",
            ],
        );
        assert_ne!(
            run(&repo, &["log", "-r", "@-", "--no-graph", "-T", "commit_id"]),
            before,
            "the rebase moved the session"
        );
        // Another workspace commits after the rebase, before the undo; its
        // operation is the newest one in the shared log.
        std::fs::write(ws2.join("g.txt"), "ws2\n").unwrap();
        run(&ws2, &["describe", "-m", "ws2 work"]);
        // ...and it is itself a rebase, but not ours.
        run(
            &ws2,
            &["rebase", "-r", "@", "-d", "description(exact:'other\n')"],
        );
        let newest = op(&repo);
        let rebase_op = crate::session_sync::find_marked_jj_op(&repo, marker)
            .expect("the marked rebase operation is found");
        assert_ne!(
            rebase_op, newest,
            "another operation landed after the rebase"
        );
        let ours = crate::session_sync::MarkedJjOp {
            id: rebase_op,
            marker: marker.to_string(),
        };
        // The wrong operation is refused and nothing is reverted.
        let theirs = crate::session_sync::MarkedJjOp {
            id: newest,
            marker: marker.to_string(),
        };
        assert!(undo_jj_operation(&repo, &theirs).is_err());
        assert_ne!(
            run(&repo, &["log", "-r", "@-", "--no-graph", "-T", "commit_id"]),
            before,
            "a foreign operation is never reverted"
        );

        undo_jj_operation(&repo, &ours).unwrap();

        assert_eq!(
            run(&repo, &["log", "-r", "@-", "--no-graph", "-T", "commit_id"]),
            before,
            "the session is back where it was"
        );
        assert!(
            !run(
                &repo,
                &[
                    "log",
                    "-r",
                    "description(exact:'ws2 work\n')",
                    "--no-graph",
                    "-T",
                    "commit_id"
                ],
            )
            .is_empty(),
            "the other workspace's commit survives the undo"
        );
    }

    #[test]
    fn the_outcome_follows_the_head_not_the_sync_result() {
        assert_eq!(status_by_head(true, true), "applied");
        assert_eq!(status_by_head(false, true), "applied");
        assert_eq!(status_by_head(true, false), "current");
        assert_eq!(status_by_head(false, false), "failed");
    }

    #[test]
    fn defaults_are_ten_commits_and_two_hours() {
        let (config, problem) = FreshenConfig::from_config_text("");
        assert_eq!(config, FreshenConfig::default());
        assert!(problem.is_none());
        assert!(config.enabled);
        assert_eq!(config.behind_threshold_commits, 10);
        assert_eq!(config.behind_threshold_hours, 2);
    }

    #[test]
    fn config_reads_mode_and_thresholds_and_reports_bad_keys() {
        let (config, problem) = FreshenConfig::from_config_text(
            "[session_freshen]\nmode = \"off\"\nbehind_threshold_commits = 4\nbehind_threshold_hours = 6\n",
        );
        assert!(!config.enabled);
        assert_eq!(config.behind_threshold_commits, 4);
        assert_eq!(config.behind_threshold_hours, 6);
        assert!(problem.is_none());
        let (config, problem) = FreshenConfig::from_config_text(
            "[session_freshen]\nmode = \"sometimes\"\nbehind_threshold_commits = 0\n",
        );
        assert!(config.enabled);
        assert_eq!(config.behind_threshold_commits, 10);
        assert!(problem.unwrap().contains("mode"));
    }

    #[test]
    fn staleness_is_over_ten_commits_or_over_two_hours_while_behind() {
        let config = FreshenConfig::default();
        let now = 1_000_000;
        assert_eq!(config.stale(10, Some(now), now), None);
        assert_eq!(config.stale(11, Some(now), now), Some("commits"));
        assert_eq!(config.stale(1, Some(now - 7200), now), None);
        assert_eq!(config.stale(1, Some(now - 7201), now), Some("age"));
        assert_eq!(config.stale(0, Some(now - 99_999), now), None);
    }
}
