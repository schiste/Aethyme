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

use std::path::Path;

use crate::git::GitRepo;
use crate::main_drift::CatchUp;
use crate::session_push::{TrackedDefault, tracked_default};
use crate::{BrokerOpError, DefaultBranchDrift, Session, SessionStartBase};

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

/// Take the jj operation the last catch-up on this thread made.
pub(crate) fn take_jj_catch_up_op() -> Option<MarkedJjOp> {
    LAST_JJ_CATCH_UP_OP.with(|slot| slot.borrow_mut().take())
}

/// Forget any operation recorded by an earlier catch-up on this thread.
pub(crate) fn clear_jj_catch_up_op() {
    LAST_JJ_CATCH_UP_OP.with(|slot| *slot.borrow_mut() = None);
}

/// Whether a strategy makes a jj operation to undo. A merge is made through
/// Git, so no jj operation of it exists (jj only imports it later).
pub(crate) fn strategy_makes_jj_op(strategy: SyncStrategy) -> bool {
    matches!(strategy, SyncStrategy::Rebase)
}

/// A marker unique to one catch-up, set as the operation's username.
pub(crate) fn new_jj_marker() -> String {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("aethyme-freshen-{}-{nanos}", std::process::id())
}

/// The newest rebase operation carrying `marker`, read without snapshotting
/// the working copy so no operation of ours is interleaved. An operation of
/// anyone else, however recent, never matches.
pub(crate) fn find_marked_jj_op(path: &Path, marker: &str) -> Option<String> {
    let listed = crate::vcs::run_jj(
        path,
        &[
            "--ignore-working-copy",
            "op",
            "log",
            "--limit",
            "30",
            "--no-graph",
            "-T",
            "id ++ \"\\t\" ++ user ++ \"\\t\" ++ description.first_line() ++ \"\\n\"",
        ],
    )
    .ok()?;
    listed.lines().find_map(|line| {
        let mut fields = line.splitn(3, '\t');
        let (id, user, description) = (fields.next()?, fields.next()?, fields.next()?);
        (user.contains(marker) && description.starts_with("rebase")).then(|| id.to_string())
    })
}

/// Check that `op` is the marked rebase operation before it is reverted.
pub(crate) fn verify_marked_jj_op(path: &Path, op: &str, marker: &str) -> Result<(), String> {
    let shown = crate::vcs::run_jj(
        path,
        &[
            "--ignore-working-copy",
            "op",
            "show",
            op,
            "--no-op-diff",
            "-T",
            "user ++ \"\\t\" ++ description.first_line()",
        ],
    )?;
    if shown.contains(marker) && shown.contains("\trebase") {
        Ok(())
    } else {
        Err(format!(
            "jj operation {op} is not this catch-up's rebase; it was not reverted"
        ))
    }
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

fn start_refresh_budget(configured_git_timeout: std::time::Duration) -> std::time::Duration {
    configured_git_timeout.min(START_REFRESH_MAX_BUDGET)
}

/// What `start` learned refreshing the default branch before choosing a base.
pub(crate) struct StartRefresh {
    fetched: Option<bool>,
    error: Option<String>,
    cached_ref_age_seconds: Option<u64>,
}

impl StartRefresh {
    pub(crate) fn require_fresh_implicit_base(
        &self,
        explicit_base: Option<&str>,
    ) -> Result<(), BrokerOpError> {
        if explicit_base.is_none() && self.fetched == Some(false) {
            return Err(BrokerOpError::StartBaseUnavailable {
                reason: format!(
                    "the remote default branch was not freshly confirmed: {}. No worktree was created. Retry after fetch succeeds, or use --base <commit> for intentional pinned work; cached ref age is not proof of remote freshness",
                    self.error.as_deref().unwrap_or("fetch failed")
                ),
            });
        }
        Ok(())
    }

    /// Copy the refresh outcome onto the chosen base.
    pub(crate) fn record(self, base: &mut SessionStartBase) {
        base.fetched = self.fetched;
        base.fetch_error = self.error;
        base.cached_ref_age_seconds = self.cached_ref_age_seconds;
    }
}

impl crate::Broker {
    /// Fetch exactly the default branch before `start` chooses a base, so a
    /// new worktree starts from the remote's tip rather than the last fetch.
    ///
    /// This runs before the session exists, so it cannot go through the
    /// coordinated operation lane: every coordinated operation is recorded
    /// against a session row, and a session's provenance anchor
    /// (`adopted_head`) is immutable once registered, so the base cannot be
    /// moved after the fact. It is a bounded read of one remote-tracking ref,
    /// which Git's own ref locking keeps safe against a concurrent fetch.
    /// `push`, `sync` and `start --reuse/--adopt` have a session and use the
    /// coordinated lane. Implicit creation requires this fetch to succeed;
    /// explicit pinned bases retain the refresh diagnostic without failing.
    pub(crate) fn refresh_default_branch_before_start(&self) -> StartRefresh {
        let repo = self.repo_handle();
        let Some(default) = tracked_default(repo) else {
            if !matches!(repo.has_configured_remote_default(), Ok(false)) {
                return StartRefresh {
                    fetched: Some(false),
                    error: Some(
                        "the configured remote default ref is unavailable or its configuration could not be verified; fetch the default branch and repair its tracking configuration before retrying".into(),
                    ),
                    cached_ref_age_seconds: None,
                };
            }
            return StartRefresh {
                fetched: None,
                error: None,
                cached_ref_age_seconds: None,
            };
        };
        match repo.fetch_branch_into_tracking_ref(
            &default.remote,
            &default.branch,
            start_refresh_budget(crate::git::git_timeout()),
        ) {
            Ok(()) => StartRefresh {
                fetched: Some(true),
                error: None,
                cached_ref_age_seconds: None,
            },
            Err(error) => StartRefresh {
                fetched: Some(false),
                error: Some(format!(
                    "fetching {} failed ({})",
                    default.tracking_ref,
                    error.to_string().lines().next().unwrap_or("unknown error")
                )),
                cached_ref_age_seconds: repo.ref_age_seconds(&default.tracking_ref),
            },
        }
    }

    /// Refresh the default branch and compare a reused or adopted session's
    /// head with it, exactly as `push` does.
    pub(crate) fn reused_session_drift(
        &mut self,
        session: &Session,
    ) -> (
        Option<DefaultBranchDrift>,
        Option<String>,
        Option<crate::session_push::DefaultBranchRefreshEvidence>,
    ) {
        let main_root = self.main_root().to_path_buf();
        let Some(default) = tracked_default(self.repo_handle()) else {
            return (None, None, None);
        };
        let Some(head) = GitRepo::discover(Path::new(&session.worktree_path))
            .ok()
            .and_then(|worktree| worktree.head_commit().ok())
        else {
            return (
                None,
                Some("the session worktree has no readable HEAD".into()),
                None,
            );
        };
        let (drift, note, refresh) = self.fetch_and_measure_default_branch(
            session.id,
            &session.branch,
            &default,
            None,
            &head,
            &main_root,
        );
        (drift, note, Some(refresh))
    }

    /// How `branch` catches up: merge when it is published, rebase otherwise.
    /// Published means a remote-tracking ref exists, or the broker recorded
    /// pushing it (a pruned tracking ref must never lead to a rebase that then
    /// needs a force push).
    pub(crate) fn session_catch_up(&self, session_id: i64, remote: &str, branch: &str) -> CatchUp {
        let recorded = self
            .store_ref()
            .meta_get(&crate::session_push::pushed_oid_key(session_id))
            .ok()
            .flatten()
            .is_some();
        if recorded {
            return CatchUp::Merge;
        }
        CatchUp::for_branch(self.repo_handle(), remote, branch)
    }

    /// Bring a live session up to the freshly fetched default branch when it
    /// is safe; see the module documentation.
    pub fn sync_session(&mut self, session_id: i64) -> Result<SessionSyncReport, BrokerOpError> {
        self.sync_session_with(session_id, false)
    }

    /// [`Self::sync_session`], optionally first moving a stacked session onto
    /// the default branch (`--unstack`). A stacked session follows its
    /// parent branch until the parent merges; its parent is re-read first, so
    /// a merged parent is retargeted before the sync chooses what to merge.
    pub fn sync_session_with(
        &mut self,
        session_id: i64,
        unstack: bool,
    ) -> Result<SessionSyncReport, BrokerOpError> {
        self.sync_session_fetching(session_id, unstack, true)
    }

    /// [`Self::sync_session_with`]; `fetch: false` trusts a default-branch
    /// tracking ref the caller has just proven fresh (session freshening).
    pub(crate) fn sync_session_fetching(
        &mut self,
        session_id: i64,
        unstack: bool,
        fetch: bool,
    ) -> Result<SessionSyncReport, BrokerOpError> {
        let _span = crate::phase_telemetry::span("sync_session");
        let session = self.store().session(session_id)?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        if crate::vcs::VcsBackend::detect(self.main_root()).map_err(sync_refused)?
            == crate::vcs::VcsBackend::JjColocated
            && Path::new(&session.worktree_path).join(".jj").exists()
        {
            return self.sync_jj_session(session, unstack, fetch);
        }
        let path = Path::new(&session.worktree_path);
        let worktree = GitRepo::discover(path).map_err(|error| {
            sync_refused(format!(
                "session {session_id}'s worktree {} is not a Git checkout ({error})",
                path.display()
            ))
        })?;
        if let Some(operation) = crate::git::worktree_operation_in_progress(path) {
            return Err(sync_refused(format!(
                "a {operation} is already in progress in {}; finish or abort it first",
                path.display()
            )));
        }
        let uncommitted = worktree.uncommitted_summary()?;
        if !uncommitted.modified.is_empty() || !uncommitted.untracked.is_empty() {
            let sample = uncommitted
                .modified
                .iter()
                .chain(&uncommitted.untracked)
                .take(5)
                .cloned()
                .collect::<Vec<_>>();
            return Err(sync_refused(format!(
                "the worktree has {} modified and {} untracked entr(ies) ({}); commit or \
                 set them aside, then sync",
                uncommitted.modified.len(),
                uncommitted.untracked.len(),
                sample.join(", ")
            )));
        }
        let repository_default: TrackedDefault =
            tracked_default(self.repo_handle()).ok_or_else(|| {
                sync_refused(
                    "the main checkout tracks no fetched default branch; set origin/HEAD with \
                     `git remote set-head origin --auto`",
                )
            })?;
        let reader = crate::session_stack::GhCliPullRequestReader;
        let stack_note = if unstack {
            Some(self.unstack_session(session_id, &reader)?)
        } else {
            match self.refresh_session_stack(session_id, &reader) {
                Ok(note) => note,
                Err(error) => Some(format!(
                    "could not re-read the parent pull request ({error}); synced against the \
                     recorded base"
                )),
            }
        };
        let stack_target = self.stack_sync_branch(session_id);
        let force_merge = stack_target.as_ref().is_some_and(|(_, merged)| *merged);
        let default = match stack_target {
            Some((branch, _)) if branch != repository_default.branch => TrackedDefault {
                tracking_ref: format!("refs/remotes/{}/{branch}", repository_default.remote),
                remote: repository_default.remote.clone(),
                branch,
                commit: String::new(),
            },
            _ => repository_default,
        };
        let main_root = self.main_root().to_path_buf();
        let fetch_note = if fetch {
            self.fetch_default_branch(session_id, &default, None, &main_root)
                .err()
        } else {
            None
        };
        let default_commit = self
            .repo_handle()
            .resolve_ref(&default.tracking_ref)
            .ok_or_else(|| sync_refused(format!("{} is not fetched", default.tracking_ref)))?;
        let default_ref = format!("{}/{}", default.remote, default.branch);
        let before = worktree.head_commit()?;
        // Once a parent merged under a stacked session, its commits reach the
        // target branch in another form (a squash or merge commit): merge, so
        // nothing is replayed onto them.
        let catch_up = if force_merge {
            CatchUp::Merge
        } else {
            self.session_catch_up(session_id, &default.remote, &session.branch)
        };
        let drift =
            crate::main_drift::measure(&worktree, &default_ref, &default_commit, &before, catch_up)
                .map_err(|error| {
                    sync_refused(format!(
                        "could not compare the session with {default_ref}: {error}"
                    ))
                })?;
        let mut report = SessionSyncReport {
            session_id,
            branch: session.branch.clone(),
            outcome: SyncOutcome::AlreadyCurrent,
            strategy: SyncStrategy::None,
            before: before.clone(),
            after: before.clone(),
            default_ref: default_ref.clone(),
            default_commit: default_commit.clone(),
            behind_before: drift.behind,
            ahead: drift.ahead,
            conflicts: drift.conflicting_paths.clone(),
            fetched: fetch_note.is_none(),
            fetch_note,
            manual_commands: Vec::new(),
            next_action: None,
            stack_note,
        };
        if drift.behind == 0 {
            return Ok(report);
        }
        if drift.would_conflict {
            report.outcome = SyncOutcome::Conflict;
            report.manual_commands = vec![
                format!("cd {}", shell_quote(&session.worktree_path)),
                match catch_up {
                    CatchUp::Merge => format!("git merge {default_ref}"),
                    CatchUp::Rebase => format!("git rebase {default_ref}"),
                },
                "# resolve the conflicts, commit, then: aethyme broker push --session \
                 <id>"
                    .replace("<id>", &session_id.to_string()),
            ];
            return Ok(report);
        }
        let applied = match catch_up {
            CatchUp::Rebase => worktree.rebase_onto(&default_commit).inspect_err(|_| {
                crate::warn_unrecorded("abort a failed sync rebase", worktree.abort_rebase());
            }),
            CatchUp::Merge => worktree
                .merge_commit_no_edit(
                    &default_commit,
                    &format!("Merge {default_ref} into {}", session.branch),
                )
                .inspect_err(|_| {
                    crate::warn_unrecorded("abort a failed sync merge", worktree.abort_merge());
                }),
        };
        applied?;
        let after = worktree.head_commit()?;
        self.store()
            .set_session_diff_base(session_id, &default_commit)?;
        report.outcome = SyncOutcome::Synced;
        report.strategy = match catch_up {
            CatchUp::Merge => SyncStrategy::Merge,
            CatchUp::Rebase => SyncStrategy::Rebase,
        };
        report.after = after.clone();
        report.next_action = Some(format!("aethyme broker push --session {session_id}"));
        let payload = serde_json::json!({
            "session_id": session_id,
            "branch": session.branch,
            "strategy": report.strategy,
            "from": before,
            "to": after,
            "default_ref": default_ref,
            "default_commit": default_commit,
            "behind_before": report.behind_before,
        })
        .to_string();
        self.store().append_event(
            crate::events::BROKER_SESSION_SYNCED,
            Some(session_id),
            Some(&payload),
        )?;
        Ok(report)
    }

    fn sync_jj_session(
        &mut self,
        session: Session,
        unstack: bool,
        fetch: bool,
    ) -> Result<SessionSyncReport, BrokerOpError> {
        LAST_JJ_CATCH_UP_OP.with(|slot| *slot.borrow_mut() = None);
        let started = std::time::Instant::now();
        let repository_root = self.main_root().to_path_buf();
        let session_id = session.id;
        let path = Path::new(&session.worktree_path);
        let worktree = GitRepo::discover(path).map_err(|error| {
            sync_refused(format!(
                "session {session_id}'s colocated JJ workspace {} is not a Git checkout ({error})",
                path.display()
            ))
        })?;
        if let Some(operation) = crate::git::worktree_operation_in_progress(path) {
            return Err(sync_refused(format!(
                "a {operation} is already in progress in {}; finish or abort it first",
                path.display()
            )));
        }
        // After the check above: an operation in progress detaches HEAD, and
        // naming it says what to do where "identity drifted" does not.
        if session.origin == crate::SessionOrigin::Spawned {
            crate::merge::require_session_checkout_identity(&session, &worktree, None)?;
        }
        let repository_default = tracked_default(self.repo_handle()).ok_or_else(|| {
            sync_refused(
                "the main checkout tracks no fetched default branch; set origin/HEAD with `git remote set-head origin --auto`",
            )
        })?;
        let reader = crate::session_stack::GhCliPullRequestReader;
        let stack_note = if unstack {
            Some(self.unstack_session(session_id, &reader)?)
        } else {
            match self.refresh_session_stack(session_id, &reader) {
                Ok(note) => note,
                Err(error) => Some(format!(
                    "could not re-read the parent pull request ({error}); synced against the recorded base"
                )),
            }
        };
        let stack_target = self.stack_sync_branch(session_id);
        let force_merge = stack_target.as_ref().is_some_and(|(_, merged)| *merged);
        let default = match stack_target {
            Some((branch, _)) if branch != repository_default.branch => TrackedDefault {
                tracking_ref: format!("refs/remotes/{}/{branch}", repository_default.remote),
                remote: repository_default.remote.clone(),
                branch,
                commit: String::new(),
            },
            _ => repository_default,
        };
        let base_before = self.repo_handle().resolve_ref(&default.tracking_ref);
        let fetch_note = if fetch {
            self.fetch_default_branch(session_id, &default, None, &repository_root)
                .err()
        } else {
            None
        };
        crate::vcs::run_jj(path, &["git", "import"]).map_err(sync_refused)?;
        let default_commit = self
            .repo_handle()
            .resolve_ref(&default.tracking_ref)
            .ok_or_else(|| sync_refused(format!("{} is not fetched", default.tracking_ref)))?;
        let base_target = format!("{}@{}", default.branch, default.remote);
        // The import above took this checkout's snapshot; a second one would
        // open every linked worktree of the repository again.
        let change_id = crate::vcs::run_jj_as_recorded(
            path,
            &["log", "-r", "@", "--no-graph", "-T", "change_id"],
        )
        .map_err(sync_refused)?
        .trim()
        .to_string();
        if change_id.is_empty() {
            return Err(sync_refused(format!(
                "JJ returned an empty change id for session {session_id}"
            )));
        }
        let before = worktree.head_commit()?;
        let default_ref = format!("{}/{}", default.remote, default.branch);
        let catch_up = if force_merge {
            crate::main_drift::CatchUp::Merge
        } else {
            self.session_catch_up(session_id, &default.remote, &session.branch)
        };
        let drift =
            crate::main_drift::measure(&worktree, &default_ref, &default_commit, &before, catch_up)
                .map_err(|error| {
                    sync_refused(format!(
                        "could not compare the session with {default_ref}: {error}"
                    ))
                })?;
        let source = format!("roots({base_target}..@)");
        let strategy = if drift.behind == 0 {
            SyncStrategy::None
        } else if catch_up == CatchUp::Merge {
            SyncStrategy::Merge
        } else {
            // -s rewrites every descendant of the selected roots. Preserve
            // shared revisions and work reachable from another session.
            let outside_session = format!("descendants({source}) & (immutable() | ~ancestors(@))");
            let private = crate::vcs::run_jj(
                path,
                &[
                    "--ignore-working-copy",
                    "log",
                    "-r",
                    &outside_session,
                    "--limit",
                    "1",
                    "--no-graph",
                    "-T",
                    "commit_id",
                ],
            )
            .map_err(sync_refused)?
            .trim()
            .is_empty();
            if private {
                SyncStrategy::Rebase
            } else {
                SyncStrategy::Merge
            }
        };
        let merge_conflicts = strategy == SyncStrategy::Merge && drift.would_conflict;
        let jj_marker = new_jj_marker();
        let result = match strategy {
            SyncStrategy::None => Ok(()),
            SyncStrategy::Rebase => crate::vcs::run_jj(
                path,
                &[
                    "--config",
                    &format!("operation.username={jj_marker}"),
                    "rebase",
                    "-s",
                    &source,
                    "-d",
                    &base_target,
                ],
            )
            .map(|_| ()),
            SyncStrategy::Merge if merge_conflicts => Ok(()),
            SyncStrategy::Merge => merge_jj_worktree(
                &worktree,
                &before,
                &default_commit,
                &format!("Merge {default_ref} into {}", session.branch),
            ),
        };
        // Remember the rebase operation, selected by its marker so another
        // workspace's operation landing meanwhile is never taken for it, even
        // when a later step fails.
        if result.is_ok()
            && strategy_makes_jj_op(strategy)
            && let Some(id) = find_marked_jj_op(path, &jj_marker)
        {
            LAST_JJ_CATCH_UP_OP.with(|slot| {
                *slot.borrow_mut() = Some(MarkedJjOp {
                    id,
                    marker: jj_marker.clone(),
                })
            });
        }
        let duration_ms = i64::try_from(started.elapsed().as_millis()).unwrap_or(i64::MAX);
        if let Err(error) = result {
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::RebaseSync,
                crate::audit::BrokerOutcome::Error,
                duration_ms,
            );
            event.session_id = Some(session_id);
            event.jj_change_id = Some(change_id.clone());
            event.base_target_sha = Some(default_commit.clone());
            event.head_commit_sha = Some(before.clone());
            event.metadata = serde_json::json!({
                "base_target_before": &base_before,
                "base_target_after_fetch": &default_commit,
                "rebased": false,
                "strategy": strategy,
                "error": error,
            });
            crate::warn_unrecorded(
                "record failed JJ rebase telemetry",
                self.store().record_broker_event(&repository_root, event),
            );
            return Err(sync_refused(error));
        }

        let _conflict_span = crate::phase_telemetry::span("jj_conflict_attribution");
        let conflict_check_started = std::time::Instant::now();
        // A conflicted ancestor can remain in history after the working-copy
        // revision was resolved. First inspect `@` itself; only attribute
        // ancestor revisions while its current tree still has conflicts.
        let conflict_files = if merge_conflicts {
            worktree
                .merge_tree_simulate(&default_commit, &before)?
                .conflicts
        } else {
            // Git made a merge, so JJ has to import it first. Otherwise JJ's
            // own last command here left its view current.
            let read = if strategy == SyncStrategy::Merge {
                crate::vcs::run_jj
            } else {
                crate::vcs::run_jj_as_recorded
            };
            let current_conflicts = read(
                path,
                &[
                    "log",
                    "-r",
                    "@",
                    "--no-graph",
                    "-T",
                    "json(self.conflicted_files().map(|file| file.path()))",
                ],
            )
            .map_err(sync_refused)?;
            crate::vcs::parse_conflicted_file_paths_json(&current_conflicts)
                .map_err(sync_refused)?
        };
        let mut conflict_ids = if conflict_files.is_empty() || merge_conflicts {
            Vec::new()
        } else {
            let conflicted_revisions = crate::vcs::run_jj_as_recorded(
                path,
                &[
                    "log",
                    "-r",
                    "conflicts() & ancestors(@)",
                    "--no-graph",
                    "-T",
                    "change_id ++ \"\\n\"",
                ],
            )
            .map_err(sync_refused)?;
            conflicted_revisions
                .lines()
                .map(str::trim)
                .filter(|value| !value.is_empty())
                .map(str::to_owned)
                .collect::<Vec<_>>()
        };
        conflict_ids.sort();
        conflict_ids.dedup();
        let mut conflicts_by_change = Vec::new();
        for conflict_id in &conflict_ids {
            let listed = crate::vcs::run_jj_as_recorded(
                path,
                &[
                    "log",
                    "-r",
                    conflict_id.as_str(),
                    "--no-graph",
                    "-T",
                    "json(self.conflicted_files().map(|file| file.path()))",
                ],
            )
            .map_err(sync_refused)?;
            let files =
                crate::vcs::parse_conflicted_file_paths_json(&listed).map_err(sync_refused)?;
            conflicts_by_change.push((conflict_id.clone(), files));
        }
        conflicts_by_change = retain_current_tree_conflicts(conflicts_by_change, &conflict_files);
        conflict_ids = conflicts_by_change
            .iter()
            .map(|(change_id, _)| change_id.clone())
            .collect();
        if !conflict_files.is_empty() && conflict_ids.is_empty() {
            let current_change_id = crate::vcs::run_jj_as_recorded(
                path,
                &["log", "-r", "@", "--no-graph", "-T", "change_id"],
            )
            .map_err(sync_refused)?;
            let current_change_id = current_change_id.trim().to_owned();
            if !current_change_id.is_empty() {
                conflict_ids.push(current_change_id.clone());
                conflicts_by_change.push((current_change_id, conflict_files.clone()));
            }
        }
        let after = worktree.head_commit()?;
        // JJ represents @ as uncommitted changes over the Git-visible parent.
        // Reattach to that parent, never to the auto-snapshot in @.
        if session.origin == crate::SessionOrigin::Spawned && worktree.current_branch()? == "HEAD" {
            worktree.reattach_rebased_session_branch(&session.branch, &before, &after)?;
        }
        if !merge_conflicts {
            self.store()
                .set_session_diff_base(session_id, &default_commit)?;
        }

        let mut report = SessionSyncReport {
            session_id,
            branch: session.branch.clone(),
            outcome: if conflict_ids.is_empty() {
                if before == after {
                    SyncOutcome::AlreadyCurrent
                } else {
                    SyncOutcome::Synced
                }
            } else {
                SyncOutcome::Conflict
            },
            strategy: if before == after {
                SyncStrategy::None
            } else {
                strategy
            },
            before,
            after: after.clone(),
            default_ref,
            default_commit: default_commit.clone(),
            behind_before: drift.behind,
            ahead: drift.ahead,
            conflicts: conflict_files.clone(),
            fetched: fetch_note.is_none(),
            fetch_note,
            manual_commands: Vec::new(),
            next_action: Some(format!("aethyme broker push --session {session_id}")),
            stack_note,
        };

        let mut rebase_event = crate::audit::NewBrokerEvent::new(
            crate::audit::BrokerStage::RebaseSync,
            if conflict_ids.is_empty() {
                crate::audit::BrokerOutcome::Ok
            } else {
                crate::audit::BrokerOutcome::Conflict
            },
            duration_ms,
        );
        rebase_event.session_id = Some(session_id);
        rebase_event.jj_change_id = Some(change_id.clone());
        rebase_event.base_target_sha = Some(default_commit.clone());
        rebase_event.head_commit_sha = Some(after.clone());
        rebase_event.files_touched_count = i64::try_from(conflict_files.len()).unwrap_or(i64::MAX);
        rebase_event.conflicted_files = conflict_files.clone();
        let (previous_rebase_count, _) = self.store_ref().session_vcs_counts(session_id)?;
        let rebased = report.strategy == SyncStrategy::Rebase;
        rebase_event.metadata = serde_json::json!({
            "base_target_before": &base_before,
            "base_target_after_fetch": &default_commit,
            "rebased": rebased,
            "strategy": report.strategy,
            "rebase_count": previous_rebase_count + i64::from(rebased),
            "conflicted_change_ids": &conflict_ids,
        });
        crate::warn_unrecorded(
            "record JJ rebase telemetry",
            self.store()
                .record_broker_event(&repository_root, rebase_event),
        );

        if !conflict_ids.is_empty() {
            let (rebase_count, _) = self.store_ref().session_vcs_counts(session_id)?;
            for (conflicted_change_id, files) in &conflicts_by_change {
                let mut event = crate::audit::NewBrokerEvent::new(
                    crate::audit::BrokerStage::ConflictDetected,
                    crate::audit::BrokerOutcome::Conflict,
                    i64::try_from(conflict_check_started.elapsed().as_millis()).unwrap_or(i64::MAX),
                );
                event.session_id = Some(session_id);
                event.jj_change_id = Some(conflicted_change_id.clone());
                event.base_target_sha = Some(default_commit.clone());
                event.head_commit_sha = Some(after.clone());
                event.files_touched_count = i64::try_from(files.len()).unwrap_or(i64::MAX);
                event.conflicted_files = files.clone();
                event.metadata = serde_json::json!({
                    "conflicted_change_id": conflicted_change_id,
                    "rebase_count": rebase_count,
                });
                crate::warn_unrecorded(
                    "record JJ conflict telemetry",
                    self.store().record_broker_event(&repository_root, event),
                );
            }
            let resolution = if merge_conflicts {
                format!("git merge {}", shell_quote(&report.default_ref))
            } else {
                "jj resolve".into()
            };
            write_jj_action_required(
                path,
                session_id,
                &conflict_ids,
                &conflict_files,
                &resolution,
            )?;
            report.next_action = None;
            report.manual_commands = vec![
                format!("cd {}", shell_quote(&session.worktree_path)),
                resolution,
                format!("aethyme broker sync --session {session_id}"),
            ];
        } else if let Some((conflict_started_at, resolved_files)) =
            self.store_ref().unresolved_conflict(session_id)?
        {
            let duration_ms = crate::audit::utc_now_ms().saturating_sub(conflict_started_at);
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::ConflictResolved,
                crate::audit::BrokerOutcome::Ok,
                duration_ms,
            );
            event.session_id = Some(session_id);
            event.jj_change_id = Some(change_id);
            event.base_target_sha = Some(default_commit);
            event.head_commit_sha = Some(after.clone());
            event.files_touched_count = i64::try_from(resolved_files.len()).unwrap_or(i64::MAX);
            event.conflicted_files = resolved_files;
            crate::warn_unrecorded(
                "record JJ conflict resolution telemetry",
                self.store().record_broker_event(&repository_root, event),
            );
            let notice_dir = path.join(".aethyme");
            let notice = notice_dir.join("broker-action-required.md");
            match std::fs::remove_file(&notice) {
                Ok(()) => {
                    if let Err(error) = std::fs::remove_dir(&notice_dir)
                        && !matches!(
                            error.kind(),
                            std::io::ErrorKind::DirectoryNotEmpty | std::io::ErrorKind::NotFound
                        )
                    {
                        crate::warn_unrecorded(
                            "remove empty JJ action notice directory",
                            Err::<(), _>(error),
                        );
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    crate::warn_unrecorded(
                        "remove resolved JJ action notice",
                        Err::<(), _>(error.to_string()),
                    );
                }
            }
        }
        let payload = serde_json::json!({
            "session_id": session_id,
            "branch": session.branch,
            "strategy": report.strategy,
            "from": report.before,
            "to": report.after,
            "default_ref": report.default_ref,
            "default_commit": report.default_commit,
            "conflicts": report.conflicts,
        })
        .to_string();
        self.store().append_event(
            crate::events::BROKER_SESSION_SYNCED,
            Some(session_id),
            Some(&payload),
        )?;
        Ok(report)
    }
}

fn merge_jj_worktree(
    worktree: &GitRepo,
    head: &str,
    target: &str,
    message: &str,
) -> Result<(), String> {
    let snapshot = crate::vcs::run_jj(
        worktree.root(),
        &["diff", "--from", head, "--to", "@", "--summary"],
    )?;
    let uncommitted = worktree
        .uncommitted_summary()
        .map_err(|error| error.to_string())?;
    if !snapshot.trim().is_empty()
        || !uncommitted.modified.is_empty()
        || !uncommitted.untracked.is_empty()
    {
        return Err("merging a published or shared JJ session requires a clean working copy; commit or set aside its changes, then sync".to_owned());
    }
    worktree
        .merge_commit_no_edit(target, message)
        .inspect_err(|_| {
            crate::warn_unrecorded("abort a failed JJ session merge", worktree.abort_merge());
        })
        .map_err(|error| error.to_string())
}

fn write_jj_action_required(
    worktree: &Path,
    session_id: i64,
    change_ids: &[String],
    conflicted_files: &[String],
    resolution: &str,
) -> Result<(), BrokerOpError> {
    let directory = worktree.join(".aethyme");
    std::fs::create_dir_all(&directory).map_err(|error| {
        sync_refused(format!(
            "could not create action-required notice directory: {error}"
        ))
    })?;
    let payload = serde_json::json!({
        "schema": "aethyme.broker.action-required/v1",
        "kind": "jj_conflict",
        "session_id": session_id,
        "jj_change_ids": change_ids,
        "conflicted_files": conflicted_files,
        "resolution_command": resolution,
        "next_command": format!("aethyme broker sync --session {session_id}"),
    });
    let text = format!(
        "# Broker action required\n\nResolve the sync conflict before submitting this session.\n\n```json\n{}\n```\n",
        serde_json::to_string_pretty(&payload).map_err(|error| sync_refused(error.to_string()))?
    );
    std::fs::write(directory.join("broker-action-required.md"), text).map_err(|error| {
        sync_refused(format!(
            "could not write action-required conflict notice: {error}"
        ))
    })
}

fn retain_current_tree_conflicts(
    conflicts_by_change: Vec<(String, Vec<String>)>,
    current_files: &[String],
) -> Vec<(String, Vec<String>)> {
    conflicts_by_change
        .into_iter()
        .filter_map(|(change_id, mut files)| {
            files.retain(|file| current_files.contains(file));
            (!files.is_empty()).then_some((change_id, files))
        })
        .collect()
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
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
