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

    pub(crate) fn not_run(stage: FreshenStage, reason: &str) -> Self {
        Self::new(stage).skip(reason, None)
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

/// The change ids of conflicted commits between the default branch and `@`.
fn jj_conflicted_changes(
    path: &Path,
    default: &crate::session_push::TrackedDefault,
) -> std::collections::BTreeSet<String> {
    let base = format!("{}@{}", default.branch, default.remote);
    let revset = format!("conflicts() & ({base}..@)");
    crate::vcs::run_jj(
        path,
        &[
            "log",
            "-r",
            &revset,
            "--no-graph",
            "-T",
            "change_id ++ \"\\n\"",
        ],
    )
    .map(|ids| {
        ids.lines()
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_owned)
            .collect()
    })
    .unwrap_or_default()
}

/// Paths conflicted in commits that this catch-up newly conflicted: those in
/// `base..@` that were not already conflicted before it (`pre`). `None` when
/// it conflicted nothing new.
fn jj_new_conflicts(
    path: &Path,
    default: &crate::session_push::TrackedDefault,
    pre: &std::collections::BTreeSet<String>,
) -> Option<Vec<String>> {
    let now = jj_conflicted_changes(path, default);
    let fresh: Vec<&String> = now.iter().filter(|id| !pre.contains(*id)).collect();
    if fresh.is_empty() {
        return None;
    }
    let mut paths = Vec::new();
    for id in fresh {
        if let Ok(listed) = crate::vcs::run_jj(
            path,
            &[
                "log",
                "-r",
                id,
                "--no-graph",
                "-T",
                "json(self.conflicted_files().map(|file| file.path()))",
            ],
        ) && let Ok(files) = crate::vcs::parse_conflicted_file_paths_json(&listed)
        {
            paths.extend(files);
        }
    }
    paths.sort();
    paths.dedup();
    Some(paths)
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

/// Whether freshening, earlier in this same command, fetched `tracking_ref`.
/// That fetch is the push's own: it counts as the fetch the push would make,
/// so the push neither repeats it nor reports a reused one.
pub(crate) fn fetched_by_freshening(tracking_ref: &str) -> bool {
    FETCHED_BY_FRESHENING.with(|slot| slot.borrow().as_deref() == Some(tracking_ref))
}

/// Forget a fetch an earlier command on this thread freshened with.
pub(crate) fn forget_freshening_fetch() {
    FETCHED_BY_FRESHENING.with(|slot| *slot.borrow_mut() = None);
}

/// Take the report of this thread's last conflict refusal, if any.
pub(crate) fn take_refusal_report() -> Option<FreshenReport> {
    LAST_REFUSAL.with(|slot| slot.borrow_mut().take())
}

/// How long a second invocation waits for the session's catch-up lock.
const FRESHEN_LOCK_WAIT: std::time::Duration = std::time::Duration::from_secs(30);

/// What a catch-up did, judged by the branch head rather than the sync
/// result: a head that moved is applied even when a later step failed, and a
/// failure that left the head alone is a clean failure.
fn status_by_head(sync_ok: bool, head_moved: bool) -> &'static str {
    match (sync_ok, head_moved) {
        (_, true) => "applied",
        (true, false) => "current",
        (false, false) => "failed",
    }
}

/// The operation to undo, or why there is none to undo.
fn require_catch_up_op(
    op: Option<&crate::session_sync::MarkedJjOp>,
) -> Result<&crate::session_sync::MarkedJjOp, String> {
    op.ok_or_else(|| "the jj operation of the catch-up was not recorded".to_string())
}

/// Whether to look for conflicts in rewritten jj commits: after a clean sync,
/// and also after a failed one whose head had already moved.
fn check_jj_conflicts(sync_ok: bool, head_moved: bool) -> bool {
    sync_ok || head_moved
}

fn counter(name: &'static str) {
    crate::phase_telemetry::add(name, std::time::Duration::ZERO);
}

impl Broker {
    /// Hold the per-session catch-up lock, waiting a bounded time for another
    /// invocation to finish. `None` when it stayed busy or could not be taken:
    /// push and submit then skip freshening (`locked`) and sync refuses.
    pub(crate) fn session_freshen_lock(
        &self,
        session_id: i64,
    ) -> Option<crate::file_lock::ExclusiveFileLock> {
        // The override lets tests and impatient scripts shorten the wait.
        let wait = std::env::var("AETHYME_FRESHEN_LOCK_WAIT_MS")
            .ok()
            .and_then(|value| value.parse::<u64>().ok())
            .map_or(FRESHEN_LOCK_WAIT, std::time::Duration::from_millis);
        self.session_freshen_lock_within(session_id, wait)
    }

    /// Like [`Self::session_freshen_lock`], waiting at most `wait`.
    pub(crate) fn session_freshen_lock_within(
        &self,
        session_id: i64,
        wait: std::time::Duration,
    ) -> Option<crate::file_lock::ExclusiveFileLock> {
        let _span = crate::phase_telemetry::span("session_freshen_lock_wait");
        let started = std::time::Instant::now();
        loop {
            match crate::file_lock::try_acquire_session_freshen_lock(self.main_root(), session_id) {
                Ok(Some(lock)) => return Some(lock),
                Ok(None) if started.elapsed() < wait => {
                    std::thread::sleep(std::time::Duration::from_millis(100));
                }
                Ok(None) | Err(_) => {
                    counter("session_freshen_lock_timeout");
                    return None;
                }
            }
        }
    }

    /// Whether a read of the remote default branch shows it at the commit the
    /// tracking ref holds, so fetching would change nothing. Records the proof
    /// like `push` does, and only where `push` would trust such a read (the
    /// fetch and push endpoints are one). `Ok(false)` whenever it cannot be
    /// told; `Err` when the remote cannot be read at all, as a fetch would fail.
    fn default_branch_proven_unmoved(
        &mut self,
        default: &crate::session_push::TrackedDefault,
    ) -> Result<bool, String> {
        if !crate::session_push::push_fetch_skip_unmoved_enabled()
            || !crate::session_push::fetch_and_push_share_endpoint(
                self.repo_handle(),
                &default.remote,
            )
        {
            return Ok(false);
        }
        let _span = crate::phase_telemetry::span("freshen_default_branch_unmoved_check");
        let Some(tracking) = self.repo_handle().resolve_ref(&default.tracking_ref) else {
            return Ok(false);
        };
        let remote_ref = format!("refs/heads/{}", default.branch);
        let started_at_ms = crate::clock::epoch_ms();
        let seen = self
            .repo_handle()
            .remote_fetch_ref_oids(&default.remote, std::slice::from_ref(&remote_ref))
            .map_err(|error| format!("cannot read the remote default branch ({error})"))?;
        let unmoved = seen
            .get(&remote_ref)
            .and_then(|oid| oid.as_deref())
            .is_some_and(|remote| remote.eq_ignore_ascii_case(&tracking));
        if unmoved {
            self.record_default_branch_unmoved(default, started_at_ms);
        }
        Ok(unmoved)
    }

    /// Freshen `session_id`'s branch when it is stale; see the module docs.
    /// Never errors: a conflict is `refusal`, everything else is a report.
    pub(crate) fn freshen_session_branch(
        &mut self,
        session_id: i64,
        stage: FreshenStage,
    ) -> FreshenOutcome {
        // A stale refusal from an earlier call on this thread must not leak
        // into this one.
        LAST_REFUSAL.with(|slot| *slot.borrow_mut() = None);
        forget_freshening_fetch();
        let (report, refusal) = self.freshen_inner(session_id, stage, FreshenReport::new(stage));
        if refusal.is_some() {
            LAST_REFUSAL.with(|slot| *slot.borrow_mut() = Some(report.clone()));
        }
        FreshenOutcome { report, refusal }
    }

    fn freshen_inner(
        &mut self,
        session_id: i64,
        stage: FreshenStage,
        mut report: FreshenReport,
    ) -> (FreshenReport, Option<String>) {
        let check = crate::phase_telemetry::span(stage.check_span());
        // A recorded operation from an earlier catch-up on this thread must
        // never be taken for this one's.
        crate::session_sync::clear_jj_catch_up_op();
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
        if crate::session_push::branch_refusal(&session.branch, &default.branch).is_some() {
            return (report.skip("not_session_branch", None), None);
        }
        let path = Path::new(&session.worktree_path);
        let Ok(worktree) = GitRepo::discover(path) else {
            return (report.skip("worktree_unreadable", None), None);
        };
        let main_root = self.main_root().to_path_buf();
        let jj = crate::vcs::VcsBackend::detect(&main_root)
            .is_ok_and(|backend| backend == crate::vcs::VcsBackend::JjColocated)
            && path.join(".jj").exists();
        // Git publishes refs/heads/<branch>; only rewrite it while the worktree
        // has that branch checked out (a detached HEAD or another branch would
        // be measured and rebased in its place). A jj workspace keeps HEAD
        // detached by design.
        if !jj && worktree.current_branch().ok().as_deref() != Some(session.branch.as_str()) {
            return (
                report.skip(
                    "branch_mismatch",
                    Some(format!(
                        "not freshened: the session worktree does not have {} checked out",
                        session.branch
                    )),
                ),
                None,
            );
        }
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
        // A recorded successful fetch inside the push reuse window stands for
        // a fresh one. Otherwise a read of the remote default branch that
        // finds it where the tracking ref already is proves a fetch would
        // change nothing (what `push` does under its lock); only a branch that
        // moved is fetched, before the staleness decision.
        let needs_fetch = if self
            .reusable_default_branch_fetch_age_ms(&default)
            .is_some()
        {
            false
        } else {
            match self.default_branch_proven_unmoved(&default) {
                Ok(unmoved) => !unmoved,
                Err(note) => {
                    counter("session_freshen_failed");
                    return (
                        report.fail("fetch_failed", format!("warning: not freshened, {note}")),
                        None,
                    );
                }
            }
        };
        if needs_fetch {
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
            FETCHED_BY_FRESHENING
                .with(|slot| *slot.borrow_mut() = Some(default.tracking_ref.clone()));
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
        let catch_up = self.session_catch_up(session_id, &default.remote, &session.branch);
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
        // A jj rebase records conflicts instead of failing, in any rewritten
        // commit. Remember what conflicted already (so only new conflicts
        // refuse) and where the branch stood, to verify an undo.
        let pre_conflicts = if jj {
            jj_conflicted_changes(path, &default)
        } else {
            Default::default()
        };
        let pre_branch = worktree.resolve_ref(&format!("refs/heads/{}", session.branch));
        let synced = self.sync_session_fetching(session_id, false, false);
        let catch_up_op = if jj {
            crate::session_sync::take_jj_catch_up_op()
        } else {
            None
        };
        let new_head = worktree.head_commit().ok();
        let moved = new_head.as_deref().is_some_and(|new| new != head);
        // The sync only looks at `@`; a conflict recorded in an earlier
        // rewritten commit (whose tip still merges cleanly) is found here,
        // also when a later step of the sync failed after the head moved.
        let jj_conflicts = if jj && check_jj_conflicts(synced.is_ok(), moved) {
            jj_new_conflicts(path, &default, &pre_conflicts)
        } else {
            None
        };
        // On jj only the conflicts this catch-up newly made refuse: `@` may carry
        // older ones the sync also reports.
        let sync_conflict = !jj && matches!(&synced, Ok(s) if s.outcome == SyncOutcome::Conflict);
        match synced {
            Ok(_) | Err(_) if sync_conflict || jj_conflicts.is_some() => {
                counter("session_freshen_refused_conflict");
                report.status = "refused_conflict";
                let (sync_conflicts, manual_commands) = match &synced {
                    Ok(synced) => (synced.conflicts.clone(), synced.manual_commands.clone()),
                    Err(_) => (Vec::new(), Vec::new()),
                };
                report.conflicts = if sync_conflicts.is_empty() {
                    jj_conflicts.clone().unwrap_or_default()
                } else {
                    sync_conflicts
                };
                // Undo only our own catch-up operation: other workspaces share
                // the jj operation log and may have committed meanwhile.
                let restored = if jj && (moved || catch_up_op.is_some()) {
                    Some(self.restore_jj_session(
                        path,
                        &worktree,
                        &session,
                        catch_up_op.as_ref(),
                        &head,
                        pre_branch.as_deref(),
                    ))
                } else {
                    None
                };
                let mut text = conflict_text(&report.conflicts, &manual_commands);
                match restored {
                    Some(Ok(())) => text.push_str("\n  the session was restored to where it was"),
                    None if moved => text.push_str("\n  the session was restored to where it was"),
                    None => {}
                    Some(Err(error)) => text.push_str(&format!(
                        "\n  warning: restoring the session failed ({error}); inspect it with \
                         `jj op log` in {} and `aethyme broker status --session {session_id}`",
                        session.worktree_path
                    )),
                }
                report.notice = Some(text.clone());
                (report, Some(text))
            }
            result => match status_by_head(result.is_ok(), moved) {
                "applied" => {
                    counter("session_freshen_applied");
                    report.status = "applied";
                    if let Some(new_head) = &new_head
                        && let Ok((after, _)) =
                            worktree.first_parent_missing(new_head, &default_commit)
                    {
                        report.after_behind = Some(after);
                    }
                    report.notice = Some(match result {
                        Ok(synced) => {
                            report.strategy = Some(synced.strategy);
                            format!(
                                "freshened session {session_id}: {} {default_ref} ({behind} \
                                 commit(s) behind, over the {why} threshold)",
                                match synced.strategy {
                                    SyncStrategy::Merge => "merged into the branch:",
                                    _ => "rebased onto",
                                }
                            )
                        }
                        // The head moved even though a later step failed: say so.
                        Err(error) => format!(
                            "freshened session {session_id} onto {default_ref}, but a later \
                             step failed: {error}"
                        ),
                    });
                    (report, None)
                }
                "current" => {
                    report.status = "current";
                    report.skipped_reason = Some("no_change".into());
                    (report, None)
                }
                _ => {
                    counter("session_freshen_failed");
                    let error = result.err().map(|e| e.to_string()).unwrap_or_default();
                    (
                        report.fail("sync_failed", format!("warning: not freshened, {error}")),
                        None,
                    )
                }
            },
        }
    }

    /// Undo a jj catch-up that left conflicts by reverting the one operation
    /// it made, then verify the head and the session branch are back where
    /// they were before it. `op` is `None` when no operation was recorded,
    /// which is a restore failure: nothing says what to undo.
    fn restore_jj_session(
        &mut self,
        path: &Path,
        worktree: &GitRepo,
        session: &crate::Session,
        op: Option<&crate::session_sync::MarkedJjOp>,
        head: &str,
        pre_branch: Option<&str>,
    ) -> Result<(), String> {
        let op = require_catch_up_op(op)?;
        undo_jj_operation(path, op)?;
        let branch_ref = format!("refs/heads/{}", session.branch);
        let want = pre_branch.unwrap_or(head);
        if let Some(current) = worktree.resolve_ref(&branch_ref)
            && current != want
        {
            worktree
                .reattach_rebased_session_branch(&session.branch, &current, want)
                .map_err(|error| error.to_string())?;
        }
        if let Some(want) = pre_branch
            && worktree.resolve_ref(&branch_ref).as_deref() != Some(want)
        {
            return Err(format!("{} is not back at {want}", session.branch));
        }
        match worktree.head_commit() {
            Ok(now) if now == head => Ok(()),
            Ok(now) => Err(format!("HEAD is {now}, expected {head}")),
            Err(error) => Err(error.to_string()),
        }
    }
}

/// Revert exactly one jj operation, after checking it is the catch-up's own
/// marked rebase. `jj op restore` would reset the whole repository view, which
/// every colocated workspace shares, and so undo other sessions' work done
/// meanwhile. `op revert` needs a jj that has it. Afterwards the session's
/// change must not be divergent.
pub(crate) fn undo_jj_operation(
    path: &Path,
    op: &crate::session_sync::MarkedJjOp,
) -> Result<(), String> {
    crate::session_sync::verify_marked_jj_op(path, &op.id, &op.marker)?;
    crate::vcs::run_jj(path, &["op", "revert", &op.id])
        .map_err(|error| format!("could not revert jj operation {}: {error}", op.id))?;
    let divergent = crate::vcs::run_jj(
        path,
        &[
            "log",
            "-r",
            "divergent() & @",
            "--no-graph",
            "-T",
            "change_id",
        ],
    )
    .unwrap_or_default();
    if divergent.trim().is_empty() {
        Ok(())
    } else {
        Err("the session's change is divergent after the undo".into())
    }
}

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
