//! Bringing a session branch up to the default branch.

use super::*;

impl crate::Broker {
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
}
