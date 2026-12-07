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

use std::path::Path;

use crate::git::GitRepo;
use crate::main_drift::CatchUp;
use crate::session_push::{policy_text, tracked_default};
use crate::{Broker, SyncOutcome, SyncStrategy};

pub(crate) const DEFAULT_BEHIND_THRESHOLD_COMMITS: u64 = 10;
pub(crate) const DEFAULT_BEHIND_THRESHOLD_HOURS: u64 = 2;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FreshenStage {
    Push,
    Submit,
}

impl FreshenStage {
    fn as_str(self) -> &'static str {
        match self {
            Self::Push => "push",
            Self::Submit => "submit",
        }
    }
    fn check_span(self) -> &'static str {
        match self {
            Self::Push => "push_freshen_check",
            Self::Submit => "submit_freshen_check",
        }
    }
    fn rebase_span(self) -> &'static str {
        match self {
            Self::Push => "push_freshen_rebase",
            Self::Submit => "submit_freshen_rebase",
        }
    }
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

impl FreshenConfig {
    /// A key of the wrong type keeps its default and is reported.
    pub(crate) fn from_config_text(text: &str) -> (Self, Option<String>) {
        let mut config = Self::default();
        let root = match toml::from_str::<toml::Value>(text) {
            Ok(root) => root,
            Err(error) => return (config, Some(format!("cannot parse config: {error}"))),
        };
        let Some(table) = root.get("session_freshen") else {
            return (config, None);
        };
        let Some(table) = table.as_table() else {
            return (config, Some("[session_freshen] is not a table".into()));
        };
        let mut problems = Vec::new();
        match table.get("mode").map(|value| value.as_str()) {
            None | Some(Some("auto")) => {}
            Some(Some("off")) => config.enabled = false,
            _ => problems.push("mode must be \"auto\" or \"off\""),
        }
        for (key, slot, problem) in [
            (
                "behind_threshold_commits",
                &mut config.behind_threshold_commits,
                "behind_threshold_commits must be a positive integer",
            ),
            (
                "behind_threshold_hours",
                &mut config.behind_threshold_hours,
                "behind_threshold_hours must be a positive integer",
            ),
        ] {
            if let Some(value) = table.get(key) {
                match value.as_integer().and_then(|n| u64::try_from(n).ok()) {
                    Some(n) if n >= 1 => *slot = n,
                    _ => problems.push(problem),
                }
            }
        }
        let problem =
            (!problems.is_empty()).then(|| format!("[session_freshen]: {}", problems.join("; ")));
        (config, problem)
    }

    /// Whether a branch missing `behind` first-parent default-branch commits,
    /// the oldest committed at `oldest_secs`, is stale at `now_secs`.
    pub(crate) fn stale(
        &self,
        behind: u64,
        oldest_secs: Option<i64>,
        now_secs: i64,
    ) -> Option<&'static str> {
        if behind > self.behind_threshold_commits {
            return Some("commits");
        }
        let hours = i64::try_from(self.behind_threshold_hours).unwrap_or(i64::MAX);
        let window = hours.saturating_mul(3600);
        (behind > 0 && oldest_secs.is_some_and(|oldest| now_secs.saturating_sub(oldest) > window))
            .then_some("age")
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

impl FreshenReport {
    fn new(stage: FreshenStage) -> Self {
        Self {
            stage: stage.as_str(),
            status: "skipped",
            before_behind: None,
            after_behind: None,
            reason: None,
            skipped_reason: None,
            strategy: None,
            conflicts: Vec::new(),
            notice: None,
        }
    }

    fn skip(mut self, reason: &str, notice: Option<String>) -> Self {
        self.skipped_reason = Some(reason.to_string());
        self.notice = notice;
        self
    }

    fn fail(mut self, reason: &str, notice: String) -> Self {
        self.status = "failed";
        self.skip(reason, Some(notice))
    }
}

/// The report, and the refusal text when a conflict stopped the command.
pub struct FreshenOutcome {
    pub report: FreshenReport,
    pub refusal: Option<String>,
}

fn counter(name: &'static str) {
    crate::phase_telemetry::add(name, std::time::Duration::ZERO);
}

impl Broker {
    /// Freshen `session_id`'s branch when it is stale; see the module docs.
    /// Never errors: a conflict is `refusal`, everything else is a report.
    pub(crate) fn freshen_session_branch(
        &mut self,
        session_id: i64,
        stage: FreshenStage,
    ) -> FreshenOutcome {
        let (report, refusal) = self.freshen_inner(session_id, stage, FreshenReport::new(stage));
        FreshenOutcome { report, refusal }
    }

    fn freshen_inner(
        &mut self,
        session_id: i64,
        stage: FreshenStage,
        mut report: FreshenReport,
    ) -> (FreshenReport, Option<String>) {
        let check = crate::phase_telemetry::span(stage.check_span());
        let Ok(session) = self.store().session(session_id) else {
            return (report.skip("session_unavailable", None), None);
        };
        if session.status.is_closed() {
            return (report.skip("session_closed", None), None);
        }
        let Some(default) = tracked_default(self.repo_handle()) else {
            return (report.skip("no_default_branch", None), None);
        };
        let (config, config_problem) = match policy_text(self.repo_handle(), &default) {
            Ok(Some(text)) => FreshenConfig::from_config_text(&text),
            _ => (FreshenConfig::default(), None),
        };
        if !config.enabled {
            return (report.skip("disabled", None), None);
        }
        let problem_note = config_problem.map(|p| format!("{p}; used defaults for the bad keys"));
        if self.stack_sync_branch(session_id).is_some() {
            return (
                report.skip(
                    "stacked_session",
                    Some(format!(
                        "session {session_id} is stacked; not freshened automatically. \
                         Run `aethyme broker sync --session {session_id}` to follow the parent branch"
                    )),
                ),
                None,
            );
        }
        let path = Path::new(&session.worktree_path);
        let Ok(worktree) = GitRepo::discover(path) else {
            return (report.skip("worktree_unreadable", None), None);
        };
        if let Some(operation) = crate::git::worktree_operation_in_progress(path) {
            counter("session_freshen_skipped_dirty");
            return (
                report.skip(
                    "operation_in_progress",
                    Some(format!(
                        "not freshened: a {operation} is in progress in the session worktree"
                    )),
                ),
                None,
            );
        }
        match worktree.uncommitted_summary() {
            Ok(summary) if summary.is_empty() => {}
            Ok(summary) => {
                counter("session_freshen_skipped_dirty");
                return (
                    report.skip(
                        "dirty_worktree",
                        Some(format!(
                            "not freshened: the worktree has uncommitted changes ({}); commit \
                             them or run `aethyme broker sync --session {session_id}`",
                            summary.describe(5)
                        )),
                    ),
                    None,
                );
            }
            Err(error) => {
                counter("session_freshen_failed");
                return (
                    report.fail(
                        "worktree_state_unreadable",
                        format!("warning: not freshened, cannot read worktree state ({error})"),
                    ),
                    None,
                );
            }
        }
        let main_root = self.main_root().to_path_buf();
        let jj = crate::vcs::VcsBackend::detect(&main_root)
            .is_ok_and(|backend| backend == crate::vcs::VcsBackend::JjColocated)
            && path.join(".jj").exists();
        // A recorded successful fetch inside the push reuse window stands for
        // a fresh one; anything older fetches before the staleness decision.
        if self
            .reusable_default_branch_fetch_age_ms(&default)
            .is_none()
        {
            let backend = if jj {
                crate::vcs::VcsBackend::JjColocated
            } else {
                crate::vcs::VcsBackend::GitOnly
            };
            if let Err(note) =
                self.fetch_default_branch_using(session_id, &default, None, &main_root, backend)
            {
                counter("session_freshen_failed");
                return (
                    report.fail("fetch_failed", format!("warning: not freshened, {note}")),
                    None,
                );
            }
        }
        let Some(default_commit) = self.repo_handle().resolve_ref(&default.tracking_ref) else {
            return (report.skip("default_branch_not_fetched", None), None);
        };
        let Ok(head) = worktree.head_commit() else {
            return (report.skip("head_unreadable", None), None);
        };
        let (behind, oldest) = match worktree.first_parent_missing(&head, &default_commit) {
            Ok(measured) => measured,
            Err(error) => {
                counter("session_freshen_failed");
                return (
                    report.fail(
                        "measure_failed",
                        format!("warning: not freshened, cannot measure drift ({error})"),
                    ),
                    None,
                );
            }
        };
        report.before_behind = Some(behind);
        report.after_behind = Some(behind);
        let now_secs = crate::clock::epoch_ms() / 1000;
        let Some(why) = config.stale(behind, oldest, now_secs) else {
            report.status = "current";
            report.skipped_reason = Some("within_threshold".into());
            report.notice = problem_note;
            return (report, None);
        };
        report.reason = Some(why);
        drop(check);

        let _rebase = crate::phase_telemetry::span(stage.rebase_span());
        let default_ref = format!("{}/{}", default.remote, default.branch);
        let catch_up = CatchUp::for_branch(self.repo_handle(), &default.remote, &session.branch);
        let conflict_text = |conflicts: &[String], manual: &[String]| {
            let mut text = format!(
                "session {session_id} is {behind} commit(s) behind {default_ref} (over the {why} \
                 threshold) and catching up conflicts in: {}; nothing was published. Resolve \
                 with `aethyme broker sync --session {session_id}`",
                conflicts.join(", ")
            );
            if !manual.is_empty() {
                text.push_str(&format!(", then:\n  {}", manual.join("\n  ")));
            }
            text
        };
        if let Ok(drift) =
            crate::main_drift::measure(&worktree, &default_ref, &default_commit, &head, catch_up)
            && drift.would_conflict
        {
            counter("session_freshen_refused_conflict");
            report.status = "refused_conflict";
            report.conflicts = drift.conflicting_paths.clone();
            let manual = vec![
                format!("cd {}", session.worktree_path),
                match catch_up {
                    CatchUp::Merge => format!("git merge {default_ref}"),
                    CatchUp::Rebase => format!("git rebase {default_ref}"),
                },
            ];
            let text = conflict_text(&report.conflicts, if jj { &[] } else { &manual });
            report.notice = Some(text.clone());
            return (report, Some(text));
        }
        match self.sync_session_fetching(session_id, false, false) {
            Ok(synced) if synced.outcome == SyncOutcome::Conflict => {
                counter("session_freshen_refused_conflict");
                report.status = "refused_conflict";
                report.conflicts = synced.conflicts.clone();
                let text = conflict_text(&synced.conflicts, &synced.manual_commands);
                report.notice = Some(text.clone());
                (report, Some(text))
            }
            Ok(synced) => {
                counter("session_freshen_applied");
                report.status = "applied";
                report.strategy = Some(synced.strategy);
                if let Ok(new_head) = worktree.head_commit()
                    && let Ok((after, _)) =
                        worktree.first_parent_missing(&new_head, &default_commit)
                {
                    report.after_behind = Some(after);
                }
                report.notice = Some(format!(
                    "freshened session {session_id}: {} {default_ref} ({behind} commit(s) \
                     behind, over the {why} threshold)",
                    match synced.strategy {
                        SyncStrategy::Merge => "merged into the branch:",
                        _ => "rebased onto",
                    }
                ));
                (report, None)
            }
            Err(error) => {
                counter("session_freshen_failed");
                (
                    report.fail("sync_failed", format!("warning: not freshened, {error}")),
                    None,
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
