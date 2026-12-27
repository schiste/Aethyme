//! The catch-up of one session branch.

use super::*;

impl Broker {
    pub(super) fn freshen_inner(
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
            if let Err(note) = self.fetch_default_branch(session_id, &default, None, &main_root) {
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
}
