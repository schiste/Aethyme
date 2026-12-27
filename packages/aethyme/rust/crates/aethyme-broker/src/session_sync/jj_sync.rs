//! Bringing a jj session up to the default branch.

use super::*;

impl crate::Broker {
    pub(super) fn sync_jj_session(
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
