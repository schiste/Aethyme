//! The guarded session commit.

use super::*;

impl Broker {
    /// Run one local Git commit under the session-local cooperative lane.
    /// The command still uses guarded-exec receipts, process supervision and
    /// dirty-path auditing; complete status and committed-tree audits bracket
    /// it so a successful commit cannot make an unauthorized path disappear
    /// from the post-command dirty list.
    pub(crate) fn guarded_commit_for_cli(
        &mut self,
        session_id: i64,
        caller_cwd: &Path,
        commit_args: &[String],
        force_supervised: bool,
        json_mode: bool,
        requested_timeout: Option<std::time::Duration>,
    ) -> Result<GuardedCommitCliReport, BrokerOpError> {
        if session_id <= 0 {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: "session id must be positive; no command ran".into(),
            });
        }
        if commit_args.is_empty() {
            return Err(BrokerOpError::MissingExecCommand);
        }
        validate_session_commit_args(commit_args).map_err(|reason| {
            BrokerOpError::SessionCommitRefused {
                reason: format!("{reason}; no command ran"),
            }
        })?;
        if let Some(reason) = crate::git::session_commit_git_environment_refusal() {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!("{reason}; no command ran"),
            });
        }

        let _session_commit_lock =
            crate::file_lock::try_acquire_session_commit_lock(&self.main_root, session_id)
                .map_err(|error| BrokerOpError::SessionCommitRefused {
                    reason: format!(
                        "could not acquire the non-queueing session-local commit lane: {error}; no command ran"
                    ),
                })?;

        if let Some(reason) = crate::git::session_commit_git_environment_refusal() {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!("{reason}; no command ran"),
            });
        }
        let preflight = crate::phase_telemetry::span("commit_preflight");
        let preflight_deadline = std::time::Instant::now() + SESSION_COMMIT_STATUS_BUDGET;
        let preflight_git_deadline = crate::git::limit_git_until(preflight_deadline);
        let (_session, checkout, head_before) = self
            .session_commit_context(session_id, caller_cwd)
            .map_err(|error| BrokerOpError::SessionCommitRefused {
                reason: format!("pre-commit session verification failed: {error}; no command ran"),
            })?;
        let (dirty, _) = checkout
            .dirty_and_untracked_paths_until_with_limits(
                preflight_deadline,
                SESSION_COMMIT_PATH_OUTPUT_CAP,
                SESSION_COMMIT_PATH_FIELD_CAP,
            )
            .map_err(|error| BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "could not prove a complete pre-commit path census ({error}); no command ran"
                ),
            })?;
        let before_audit = self
            .audit_paths(session_id, &head_before, &head_before, dirty, true, false)
            .map_err(|error| BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "pre-commit ownership verification failed: {error}; no command ran"
                ),
            })?;
        if !before_audit.ok {
            return Err(BrokerOpError::OwnershipViolation {
                summary: format!(
                    "broker commit refused before running: {}",
                    before_audit.failure_summary()
                ),
                report: Box::new(before_audit),
            });
        }
        if let Some(reason) = crate::git::session_commit_git_environment_refusal() {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!("{reason}; no command ran"),
            });
        }
        let (_session_before_dispatch, _checkout_before_dispatch, dispatch_head) = self
            .session_commit_context(session_id, caller_cwd)
            .map_err(|error| BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "final pre-commit session verification failed: {error}; no command ran"
                ),
            })?;
        if dispatch_head != head_before {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: "the session branch moved during commit preflight; no command ran".into(),
            });
        }
        drop(preflight_git_deadline);
        drop(preflight);

        let mut command = Vec::with_capacity(commit_args.len() + 2);
        command.push("git".to_owned());
        command.push("commit".to_owned());
        command.extend(commit_args.iter().cloned());
        let execution = self.guarded_exec_for_cli(
            session_id,
            &command,
            force_supervised,
            json_mode,
            requested_timeout,
        )?;
        let command_ran = execution.command_ran;

        let mut head_after = None;
        let mut committed_paths = None;
        let mut committed_ownership = None;
        let mut post_commit_audit_error = None;
        let post_audit = crate::phase_telemetry::span("commit_post_audit");
        let post_commit_deadline = std::time::Instant::now() + SESSION_COMMIT_STATUS_BUDGET;
        let post_commit_git_deadline = crate::git::limit_git_until(post_commit_deadline);
        let post_context = self.session_commit_context(session_id, caller_cwd);
        match post_context {
            Ok((_session_after, checkout_after, committed_head)) => {
                head_after = Some(committed_head.clone());
                let history_is_one_commit = if committed_head == head_before {
                    true
                } else {
                    match checkout_after.commit_parents_until_with_limit(
                        &committed_head,
                        post_commit_deadline,
                        SESSION_COMMIT_PARENT_OUTPUT_CAP,
                    ) {
                        Ok(parents) if parents == [head_before.clone()] => true,
                        Ok(_) => {
                            post_commit_audit_error = Some(
                                "commit history changed by more than one direct child; complete committed-path audit is unknown".into(),
                            );
                            false
                        }
                        Err(error) => {
                            post_commit_audit_error = Some(format!(
                                "could not prove the committed history shape: {error}"
                            ));
                            false
                        }
                    }
                };
                match checkout_after.changed_between_until_with_limits(
                    &head_before,
                    &committed_head,
                    post_commit_deadline,
                    SESSION_COMMIT_PATH_OUTPUT_CAP,
                    SESSION_COMMIT_PATH_FIELD_CAP,
                ) {
                    Ok(paths) => {
                        committed_paths = Some(paths.clone());
                        match self.audit_paths(
                            session_id,
                            &head_before,
                            &committed_head,
                            paths,
                            true,
                            false,
                        ) {
                            Ok(audit) => committed_ownership = Some(audit),
                            Err(error) => {
                                post_commit_audit_error.get_or_insert_with(|| {
                                    format!(
                                        "could not complete committed-path ownership audit: {error}"
                                    )
                                });
                            }
                        }
                    }
                    Err(error) => {
                        post_commit_audit_error.get_or_insert_with(|| {
                            format!("could not obtain a complete committed-path census: {error}")
                        });
                    }
                }
                if !history_is_one_commit {
                    post_commit_audit_error.get_or_insert_with(|| {
                        "the hook changed commit history outside one direct child; inspect the worktree before retrying".into()
                    });
                }
            }
            Err(error) => {
                post_commit_audit_error = Some(format!(
                    "the command ran, but post-commit session and checkout verification failed: {error}"
                ));
            }
        }
        drop(post_commit_git_deadline);
        drop(post_audit);

        let post_commit_audit_complete = post_commit_audit_error.is_none()
            && committed_paths.is_some()
            && committed_ownership.is_some();
        let ownership_ok = execution.report.ownership_ok
            && post_commit_audit_complete
            && committed_ownership.as_ref().is_some_and(|audit| audit.ok);
        let ok = execution.report.command_success && ownership_ok;
        Ok(GuardedCommitCliReport {
            execution: execution.report,
            execution_receipt_id: execution.receipt_id,
            head_before,
            head_after,
            committed_paths,
            committed_ownership,
            post_commit_audit_error,
            post_commit_audit_complete,
            ok,
            command_ran,
        })
    }

    fn session_commit_context(
        &self,
        session_id: i64,
        caller_cwd: &Path,
    ) -> Result<(crate::Session, GitRepo, String), BrokerOpError> {
        let session = self.store.session(session_id)?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: self.main_root.display().to_string(),
            });
        }
        let caller =
            std::fs::canonicalize(caller_cwd).map_err(|source| crate::BrokerError::Io {
                path: caller_cwd.to_path_buf(),
                source,
            })?;
        let registered_path = Path::new(&session.worktree_path);
        let registered =
            std::fs::canonicalize(registered_path).map_err(|source| crate::BrokerError::Io {
                path: registered_path.to_path_buf(),
                source,
            })?;
        if caller != registered {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "current directory is not session {session_id}'s registered worktree; expected {}",
                    registered.display()
                ),
            });
        }
        let checkout = GitRepo::discover(&registered)?;
        let checkout_root =
            std::fs::canonicalize(checkout.root()).map_err(|source| crate::BrokerError::Io {
                path: checkout.root().to_path_buf(),
                source,
            })?;
        if checkout_root != registered {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "Git discovered a different worktree root for session {session_id}"
                ),
            });
        }
        let primary_common = self.repo.git_common_dir()?;
        let checkout_common = checkout.git_common_dir()?;
        if primary_common != checkout_common {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "session {session_id}'s worktree belongs to a different Git common directory"
                ),
            });
        }
        let head_ref = checkout.symbolic_ref("HEAD");
        let expected_head_ref = format!("refs/heads/{}", session.branch);
        if head_ref.as_deref() != Some(expected_head_ref.as_str()) {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!("session {session_id} is not attached to its recorded branch"),
            });
        }
        let branch = checkout.current_branch()?;
        if branch != session.branch {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!(
                    "session {session_id}'s checked-out branch {branch:?} differs from its recorded branch {:?}",
                    session.branch
                ),
            });
        }
        if crate::hooks::protected_branches(&checkout).contains(&branch) {
            return Err(BrokerOpError::SessionCommitRefused {
                reason: format!("session {session_id}'s branch {branch:?} is protected"),
            });
        }
        let head = checkout.head_commit()?;
        Ok((session, checkout, head))
    }
}
