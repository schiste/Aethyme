//! The coordinated run of one operation.

use super::*;

impl Broker {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run_coordinated_operation_observing<P, F>(
        &mut self,
        mut request: CoordinatedCommand,
        cwd: &Path,
        queue_wait: QueueWait,
        pre_execute: P,
        on_success: F,
        observe_default: Option<&str>,
        tip_check: Option<RemoteTipCheck<'_>>,
        jj_transport: Option<JjTransport<'_>>,
    ) -> Result<CoordinatedOperationReport, BrokerOpError>
    where
        P: FnOnce() -> Result<(), String>,
        F: FnOnce(&CapturedOutput, i64) -> Result<Option<serde_json::Value>, String>,
    {
        // Starts before any preparation, so what preparation spends is taken
        // out of what the lock may wait (#219).
        let admission = AdmissionDeadline::start(queue_wait);
        normalize_repeated_program_name(request.provider, &mut request.args);
        if request.provider == OperationProvider::Git {
            git_scopes::apply_fetch_defaults(&mut request.args);
        }
        if request.args.is_empty() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "broker {} requires arguments after --",
                    request.provider.as_str()
                ),
            });
        }
        if request.provider == OperationProvider::Git {
            refuse_code_executing_git_options(&request.args)?;
        }
        let push_stages = request.provider == OperationProvider::Git && is_push(&request.args);
        let prepare_span = push_stage_span(push_stages, "push_git_prepare");
        if request.provider == OperationProvider::Git
            && let Some(directory) = git_explicit_directory(&request.args, cwd)?
        {
            let selected = crate::GitRepo::discover(&directory)?;
            if selected.git_common_dir()? != self.repo_handle().git_common_dir()? {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: format!(
                        "git -C target {:?} is outside this broker repository; run the operation through that repository's broker",
                        directory
                    ),
                });
            }
        }
        let github_target = if request.provider == OperationProvider::Github {
            request
                .repository
                .as_deref()
                .map(|repository| crate::resolve_github_target(repository, &request.args))
                .transpose()?
        } else {
            None
        };
        let inferred = match request.provider {
            OperationProvider::Git => classify_git(&request.args),
            OperationProvider::Github => classify_gh(&request.args),
        };
        let (effect, classification) = resolve_effect(inferred, request.declared_effect)?;
        let mut admission = admission.bounded_for(
            effect,
            is_long_running_read(request.provider, &request.args),
            request.provider,
        );
        if effect == OperationEffect::Destructive && !request.destructive_confirmed {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: DESTRUCTIVE_FLAG_REQUIRED.into(),
            });
        }
        let mut authorization_reason =
            validate_authorization_reason(request.authorization_reason.as_deref())?;
        if effect != OperationEffect::Read && authorization_reason.is_none() {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "coordinated writes require --reason identifying their authorization"
                    .into(),
            });
        }
        if request.provider == OperationProvider::Github && effect != OperationEffect::Read {
            validate_gh_file_arguments(&request.args, cwd)?;
        }
        // A session id is all a caller needs to name a session, so it proves
        // nothing about whose branch is being deleted or rewritten. Before
        // anything is journaled: the refusal leaves no operation behind (#393).
        if request.ref_write_acknowledged {
            authorization_reason =
                authorization_reason.map(|reason| format!("{reason} [ref-write-acknowledged]"));
        }
        let mut gh_targets = if request.provider == OperationProvider::Github {
            let (targets, bound_args) =
                self.check_gh_ref_write(&request, cwd, github_target.as_ref())?;
            if let Some(args) = bound_args {
                // The argv journaled and run is the one just checked.
                request.args = args;
            }
            targets
        } else {
            GhRefTargets::default()
        };
        // Branches this GitHub command deletes, rewrites or advances, kept
        // for the write-block check below.
        let gh_named: Vec<String> = gh_targets
            .rewrite
            .iter()
            .chain(&gh_targets.advance)
            .cloned()
            .collect();
        let acceptance_candidate = gh_targets.acceptance_candidate.take();
        if let Some(owner) = self.refuse_foreign_session_branches(&request, effect, gh_targets)? {
            // Recorded with the authorization, so the journal says which
            // session's branch this operation was allowed to touch.
            authorization_reason =
                authorization_reason.map(|reason| format!("{reason} [cross-session {owner}]"));
        }

        let git_operation =
            (request.provider == OperationProvider::Git).then(|| git_operation_kind(&request.args));
        let is_remote_git = git_operation == Some(GitOperationKind::Remote);
        let resolved_target = match (
            &request.resolved_target,
            &request.repository,
            request.provider,
        ) {
            (Some(expected), None, OperationProvider::Git) if is_remote_git => {
                let repo = crate::GitRepo::discover(cwd)?;
                let actual = repo.resolve_remote_command_target(
                    git_subcommand_args(&request.args).expect("remote Git command was parsed"),
                    None,
                )?;
                if actual.remote_name != expected.remote_name
                    || actual.coordination_key != expected.coordination_key
                {
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: format!(
                            "Git command resolved to {} via remote {:?}, but the internal workflow authorized {} via remote {:?}",
                            actual.coordination_key,
                            actual.remote_name,
                            expected.coordination_key,
                            expected.remote_name
                        ),
                    });
                }
                Some(actual)
            }
            (Some(_), _, _) => {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: "a resolved remote target is only valid for internal Git operations without a second repository assertion".into(),
                });
            }
            (None, Some(repository), OperationProvider::Git) if is_remote_git => {
                validate_repository(repository)?;
                let repo = crate::GitRepo::discover(cwd)?;
                Some(repo.resolve_remote_command_target(
                    git_subcommand_args(&request.args).expect("remote Git command was parsed"),
                    Some(repository),
                )?)
            }
            (None, Some(_), OperationProvider::Github) => {
                debug_assert!(github_target.is_some());
                None
            }
            (None, Some(repository), OperationProvider::Git) => {
                validate_repository(repository)?;
                None
            }
            (None, None, OperationProvider::Github) => {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: GH_REPO_REQUIRED.into(),
                });
            }
            (None, None, OperationProvider::Git) if is_remote_git => {
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: REMOTE_GIT_REPO_REQUIRED.into(),
                });
            }
            (None, None, OperationProvider::Git) => None,
        };
        // Before anything is journaled, queued or sent, because that is the
        // whole value of the check: a refusal leaves no operation to reconcile
        // and no question about what reached GitHub (#184).
        if let Some(target) = &github_target
            && effect != OperationEffect::Read
        {
            refuse_undefined_labels(&request.args, &target.display_slug, cwd)?;
        }
        // One repository has exactly one coordination key. The head-of-line
        // check below matches `repository` exactly, so a second spelling is not
        // cosmetic: a wedged operation journaled as `owner/Name` would not block
        // a later push journaled as `github.com/owner/name`, and the check that
        // exists to fail closed would fail open instead (issue #166).
        let (repository, canonical_identity) =
            match (&resolved_target, &request.repository, request.provider) {
                (Some(target), _, OperationProvider::Git) => {
                    (target.coordination_key.clone(), true)
                }
                (None, Some(_), OperationProvider::Github) => (
                    github_target
                        .as_ref()
                        .expect("resolved GitHub target")
                        .coordination_key
                        .clone(),
                    true,
                ),
                // A local Git command selects no remote, so it cannot resolve its
                // own identity the way `push` does. Anchoring it to `origin` --
                // the same anchor gates already use -- gives `tag -a` and the
                // `push` that publishes that tag one key instead of two.
                (None, assertion, OperationProvider::Git) => {
                    match canonical_local_repository(cwd, assertion.as_deref())? {
                        Some(key) => (key, true),
                        None => (
                            assertion
                                .clone()
                                .unwrap_or_else(|| format!("local:{}", self.main_root().display())),
                            false,
                        ),
                    }
                }
                (Some(_), _, OperationProvider::Github) => unreachable!("validated above"),
                (None, None, OperationProvider::Github) => unreachable!("validated above"),
            };
        // Canonical identities must not be confused with derived host-resource
        // keys. Preserve existing records; reject before any new write journals.
        if request.provider == OperationProvider::Git
            && effect != OperationEffect::Read
            && resolved_target.is_some()
            && repository.contains("::git-ref/")
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "the canonical remote identity contains a reserved coordination marker; use a remote path without that marker before retrying".into(),
            });
        }
        // Derived before anything queues, from the command line alone. A
        // recognized comment or review write coordinates per resource; every
        // other command stays repository-wide (#181).
        let resource_scope = if effect == OperationEffect::Read {
            None
        } else {
            resource_lock_scope(request.provider, &request.args)
        };
        if request
            .scope
            .as_deref()
            .is_some_and(|scope| scope.starts_with(git_scopes::SESSION_COMMIT_SCOPE_PREFIX))
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "scope prefix {:?} is reserved for commits the broker proves are confined to their session branch",
                    git_scopes::SESSION_COMMIT_SCOPE_PREFIX
                ),
            });
        }
        if request
            .scope
            .as_deref()
            .is_some_and(|scope| scope.starts_with(git_scopes::SESSION_RESCUE_SCOPE_PREFIX))
        {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: format!(
                    "scope prefix {:?} is reserved for rescue pushes the broker proves are confined to their session's rescue ref",
                    git_scopes::SESSION_RESCUE_SCOPE_PREFIX
                ),
            });
        }
        // A push proven by its command line to write only this session's
        // rescue ref is recorded under the reserved scope derived here.
        let rescue_ref = (request.provider == OperationProvider::Git
            && effect == OperationEffect::Write)
            .then(|| git_scopes::rescue_push_ref(&request.args, request.session_id))
            .flatten();
        let main_root = self.main_root().to_path_buf();
        let session_hooks_hold_lock = request.provider == OperationProvider::Git
            && effect != OperationEffect::Read
            && session_hooks_hold_repository_lock_enabled(&main_root);
        // The caller's own live session, the only branch a session lane may
        // name. A missing or closed session keeps the repository lane.
        let own_session =
            if request.provider == OperationProvider::Git && effect != OperationEffect::Read {
                self.store()
                    .session(request.session_id)
                    .ok()
                    .filter(|session| !session.status.is_closed())
            } else {
                None
            };
        // A commit proven to run in the session's own linked worktree on the
        // session's own branch writes only that branch: it takes that branch's
        // lane, hooks included, unless the repository opted out. Anything
        // unproven (main checkout, detached or foreign HEAD, a declared scope)
        // keeps the repository-wide lane.
        let commit_lane = (request.provider == OperationProvider::Git
            && effect != OperationEffect::Read
            && git_scopes::is_plain_commit(&request.args))
        .then(|| match &own_session {
            None => Err(git_scopes::LANE_NO_LIVE_SESSION),
            Some(_) if session_hooks_hold_lock => Err(git_scopes::LANE_SESSION_HOOKS_HOLD_LOCK),
            Some(_) if request.scope.is_some() => Err(git_scopes::LANE_DECLARED_SCOPE),
            Some(session) => git_scopes::validate_session_commit(
                cwd,
                &main_root,
                Path::new(&session.worktree_path),
                &session.branch,
                admission,
                &repository,
            )
            .map_err(|error| git_scopes::lane_unavailable_code(&error)),
        });
        let session_commit_ref = commit_lane
            .as_ref()
            .and_then(|lane| lane.as_ref().ok())
            .cloned();
        // A strict push of the caller's own session branch is not widened by
        // the repository's `pre-push` hook unless the repository opted out.
        // The hooks still run inside the push exactly as before.
        let session_branch_hooks = !session_hooks_hold_lock
            && own_session.as_ref().is_some_and(|session| {
                git_scopes::strict_push_destination(&request.args).is_some_and(|destination| {
                    destination == format!("refs/heads/{}", session.branch)
                })
            });
        // A strict fetch or push spelling narrows only when this repository's
        // configuration proves its footprint. Otherwise it runs on the
        // repository-wide lane, as every such spelling did before, instead of
        // being refused; it is journaled `repository` so a recomputed scope
        // stays wide too. A configuration that changes while the operation
        // queues is still refused under the lane.
        let profile_unavailable = (request.provider == OperationProvider::Git
            && session_commit_ref.is_none()
            && resource_scope.is_some())
        .then(|| {
            git_scopes::validate_repository(
                cwd,
                &request.args,
                admission,
                &repository,
                session_branch_hooks,
            )
            .err()
            .map(|error| session_lane_reason(&error, session_hooks_hold_lock))
        })
        .flatten();
        let profile_unproven = profile_unavailable.is_some();
        let resource_scope = if profile_unproven {
            None
        } else {
            session_commit_ref
                .as_deref()
                .map(|branch_ref| format!("git-ref/{branch_ref}"))
                .or(resource_scope)
        };
        let lock_key = coordination_lock_key(&repository, resource_scope.as_deref());
        // Which lane this write asked for and, when it stays wide, why: a
        // lane that is never taken must say so instead of collapsing into
        // "wide" (the busiest repository ran on 0.8.85 with no session lane
        // ever taken and nothing recording the reason).
        let narrow_lane = narrow_lane_kind(request.provider, effect, &request.args).map(|kind| {
            NarrowLaneDecision {
                kind,
                unavailable: if resource_scope.is_some() {
                    None
                } else {
                    Some(
                        profile_unavailable
                            .or_else(|| {
                                commit_lane
                                    .as_ref()
                                    .and_then(|lane| lane.as_ref().err().copied())
                            })
                            .unwrap_or_else(|| {
                                if kind == "push" {
                                    wide_push_lane_reason(
                                        &main_root,
                                        cwd,
                                        &request.args,
                                        own_session.as_ref(),
                                    )
                                } else {
                                    git_scopes::LANE_NOT_STRICT_SPELLING
                                }
                            }),
                    )
                },
            }
        });
        if let Some(lane) = narrow_lane {
            crate::phase_telemetry::add(lane.phase(), Duration::ZERO);
        }
        let mut lanes = LaneTelemetry {
            narrow_lane,
            ..LaneTelemetry::default()
        };

        let scope_was_declared = request.scope.is_some();
        // The derived scope is also the audit scope, so the journal names the
        // resource the lock actually protects. A caller-declared scope still
        // wins for the record, but never changes which lock is taken.
        let scope = if profile_unproven {
            "repository".to_string()
        } else {
            request
                .scope
                .or_else(|| {
                    session_commit_ref
                        .as_deref()
                        .map(git_scopes::session_commit_record_scope)
                })
                .or_else(|| {
                    rescue_ref
                        .as_deref()
                        .map(git_scopes::session_rescue_record_scope)
                })
                .or_else(|| resource_scope.clone())
                .unwrap_or_else(|| "repository".into())
        };
        validate_scope(&scope)?;
        if inferred.is_none() && !scope_was_declared {
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "ambiguous operation requires an explicit --scope as well as --effect"
                    .into(),
            });
        }

        let is_remote_write = effect != OperationEffect::Read
            && (resolved_target.is_some() || github_target.is_some());
        // A fetch of one branch into its own tracking ref touches nothing but
        // that local ref and is safe to repeat, so no ending of it -- error,
        // timeout or crash -- leaves anything for an operator to inspect.
        let repeatable_fetch = request.provider == OperationProvider::Git
            && git_scopes::is_repeatable_tracking_fetch(&request.args);
        let remote_outcome_uncertain = is_remote_write && !repeatable_fetch;

        // Register before queueing, not after acquiring. An operation that only
        // existed once it held the lock was invisible for the whole wait, so a
        // caller could not tell a queued command from one that never started and
        // re-issued it (issue #138).
        let command_json = redacted_command(request.provider, &request.args)?;

        // What the push's hooks are told it is (#264). A delete-only push sends
        // nothing a pre-push gate could verify, so the broker runs no dry run
        // of its own for it; the repository's hook still runs, once, inside the
        // push, and can short-circuit on `AETHYME_PUSH_KIND=delete-only`.
        let push_shape = (request.provider == OperationProvider::Git)
            .then(|| classify_push(&request.args))
            .flatten();
        // A push runs the repository's pre-push hook (in the dry run below,
        // in the push itself, or both): its commands get a temp directory of
        // this session's, so what they leave under `$TMPDIR` goes with the
        // run. Held until both commands ended; dropping it ends the run.
        let command_temp = (effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
            && is_push(&request.args))
        .then(|| self.command_temp_for_session(request.session_id))
        .flatten();
        let hooks_eligible = effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
            && is_push(&request.args)
            && !push_sets_upstream(&request.args)
            && push_shape
                .as_ref()
                .is_none_or(|shape| shape.kind != PushKind::DeleteOnly);
        // A strict push of the caller's own session branch runs its hook
        // before every lock unless the repository said otherwise. Inside the
        // push, the hook held the shared repository lane for its whole run: a
        // repository-wide writer then waited for it while holding its
        // wide-intent lock, and every later session push queued behind both
        // (the busiest repository: 60 s refusals behind a 219 s hook). Inside
        // the push it also spent the push's 60 s deadline, and a slow hook
        // timed the transfer out as `outcome_unknown`.
        let session_push_hook_default = hooks_eligible
            && session_branch_hooks
            && resource_scope.is_some()
            && git_scopes::pre_push_hook_installed(cwd, admission, &repository) == Some(true);
        // JJ does not run Git pre-push hooks. Run the exact Git dry-run
        // before taking the lane and compare its push plan again under lock.
        let hooks_ran_outside_lock = hooks_eligible
            && (matches!(&jj_transport, Some(JjTransport::BookmarkPush { .. }))
                || match hooks_outside_lock_setting(self.main_root()) {
                    Some(setting) => setting,
                    None => session_push_hook_default,
                });

        // Two identical commands from one session cannot both be intended: the
        // second would fire against state the first already changed. Now that a
        // queued operation is recorded, refusing the duplicate is possible before
        // it is queued rather than after both have run (issue #138).
        if effect != OperationEffect::Read
            && let Some(pending) = self
                .store()
                .unresolved_coordinated_operations(&repository)?
                .into_iter()
                .find(|pending| {
                    pending.session_id == request.session_id
                        && pending.command_json == command_json
                        && matches!(
                            pending.status,
                            OperationStatus::Prepared | OperationStatus::Running
                        )
                        && !process_is_gone(pending.pid)
                })
        {
            return Err(BrokerOpError::DuplicatePendingOperation {
                operation_id: pending.id,
                status: pending.status.as_str(),
                liveness: operation_liveness_summary(&pending),
            });
        }

        let operation = self
            .store()
            .create_coordinated_operation(&NewCoordinatedOperation {
                session_id: request.session_id,
                provider: request.provider,
                repository: repository.clone(),
                scope,
                effect,
                authorization_reason,
                command_json,
                pid: i64::from(std::process::id()),
                // Not known until the lock is held and the host guard begins.
                host_operation_id: None,
                identity_provenance: if canonical_identity {
                    OperationIdentityProvenance::VerifiedCanonical
                } else {
                    OperationIdentityProvenance::LocalRepository
                },
            })?;

        let queued_operation_id = operation.id;

        let ref_determination = measure_pr_merge_ref_determination(
            self.main_root(),
            cwd,
            &request.args,
            github_target.as_ref(),
        );

        // Run the push's local hooks before queueing for the lock, when the
        // repository opts in. A dry run executes `pre-push` against exactly the
        // commits the real push will send, so the expensive part happens outside
        // the lock and the fleet no longer serialises on the slowest gate
        // (issues #138, #146).
        let mut pinned_push_args = None;
        // Two pushes of one branch must not interleave between one's hook and
        // its transfer. A narrow push whose hook runs before the lanes holds
        // this branch-only lane from before the hook to the end: it is taken
        // first, while nothing else is held, so it cannot join a lock cycle.
        let mut _push_hook_lane = None;
        let prechecked_plan = if hooks_ran_outside_lock {
            // The hook gets its own generous budget: it holds no shared lane,
            // so a slow one delays only this push. The queue and transfer
            // deadline starts afresh once it has passed.
            let hook_deadline = match queue_wait {
                QueueWait::Forever => AdmissionDeadline::start_with_budget(None),
                QueueWait::Refuse | QueueWait::Seconds(_) => AdmissionDeadline::start_with_budget(
                    Some(pre_push_hook_budget(self.main_root())),
                ),
            };
            if session_push_hook_default {
                crate::phase_telemetry::add("push_hook_outside_lock_default", Duration::ZERO);
            }
            if resource_scope.is_some() {
                let _lane_span = push_stage_span(push_stages, "push_git_hook_lane_wait");
                let key = format!("{lock_key}::pre-push");
                match RepositoryWriteLock::acquire(
                    &main_root,
                    &key,
                    queued_operation_id,
                    Some(request.session_id),
                    || Ok("another push of this branch running its pre-push hook".to_string()),
                    hook_deadline.remaining_queue_wait(queue_wait),
                    |holder, elapsed| {
                        eprintln!(
                            "[coordination] waiting behind {holder} ({})",
                            humanize_duration(elapsed.as_secs())
                        )
                    },
                ) {
                    Ok(guard) => _push_hook_lane = Some(guard),
                    Err(error) => {
                        self.resolve_lane_refusal(
                            queued_operation_id,
                            "push_hook_lane_unavailable",
                            &key,
                            unidentified_lock_holder(),
                            None,
                            &lanes,
                        );
                        return Err(error);
                    }
                }
            }
            let _hook_span = push_stage_span(push_stages, "push_git_hook_dry_run");
            let plan = {
                let _read_span = push_stage_span(push_stages, "push_git_remote_read_before_lock");
                // Bounded: it now runs by default. A remote that does not
                // answer leaves the plan unavailable and refuses the push
                // before anything is queued or sent.
                crate::git::with_git_deadline(PRE_LANE_REMOTE_READ_BUDGET, || {
                    plan_exact_push(cwd, &request.args, resolved_target.as_ref())
                })
            };
            let pinned = match &plan {
                PushPlanning::Planned(exact) => pin_push_sources(&request.args, exact),
                _ => None,
            };
            let Some(pinned) = pinned else {
                self.resolve_unstarted_operation(
                    queued_operation_id,
                    "pre_push_sources_unavailable",
                );
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: "cannot bind the pre-push hook to exact source objects; use an explicit remote and refspec".into(),
                });
            };
            let mut dry_run = crate::git::git_command();
            remove_inherited_git_config_overrides(&mut dry_run);
            let command_index =
                git_subcommand_index(&request.args).expect("push command was parsed");
            dry_run.args(&pinned[..command_index]);
            dry_run.arg("push").arg("--dry-run");
            dry_run.args(&pinned[command_index + 1..]);
            dry_run.current_dir(cwd);
            // The same environment the push's own hook run would see, short
            // of an operation id: the operation is not running yet, so a hook
            // cannot vouch for a protected-branch write from here.
            dry_run.env("AETHYME_BROKER_SESSION_ID", request.session_id.to_string());
            export_push_shape(&mut dry_run, push_shape.as_ref());
            if let Some(temp) = &command_temp {
                temp.apply(&mut dry_run);
            }
            match output_within(
                dry_run,
                hook_deadline,
                &repository,
                "running the pre-push dry run",
                None,
            ) {
                Ok(output) if output.status.success() => {}
                Ok(output) => {
                    // Failing here is the point: nothing is queued, and no other
                    // session waited on a gate that was going to refuse anyway.
                    let mut details = json!({ "reason": "pre_push_refused" });
                    add_failure_stderr_if_complete(
                        &mut details,
                        &output.stderr,
                        output.stderr_truncated,
                    );
                    if output.stdout_truncated || output.stderr_truncated {
                        details["output_truncated"] = json!({
                            "stdout": output.stdout_truncated,
                            "stderr": output.stderr_truncated,
                        });
                    }
                    self.resolve_unstarted_operation_with_details(queued_operation_id, details);
                    let safe_stderr = if output.stderr_truncated {
                        "provider stderr exceeded the broker capture limit; captured diagnostic is incomplete".into()
                    } else {
                        redacted_failure_stderr(&output.stderr)
                    };
                    return Err(BrokerOpError::InvalidCoordinatedOperation {
                        reason: format!(
                            "the repository's pre-push hook refused this push before the lock was taken: {}",
                            safe_stderr.trim()
                        ),
                    });
                }
                Err(error) => {
                    let reason = if matches!(&error, BrokerOpError::AdmissionTimedOut { .. }) {
                        "admission_timed_out"
                    } else {
                        "pre_push_unavailable"
                    };
                    self.resolve_unstarted_operation(queued_operation_id, reason);
                    return Err(error);
                }
            }
            pinned_push_args = Some(pinned);
            // The queue and transfer budget the caller asked for starts now.
            admission = AdmissionDeadline::start_with_budget(admission.budget);
            Some(plan)
        } else {
            None
        };

        drop(prepare_span);
        let lock_wait_span = push_stage_span(push_stages, "push_git_lock_wait");
        let lock_wait_started_at = (effect != OperationEffect::Read).then(unix_now_ms);
        let waiting_started_at = lock_wait_started_at.unwrap_or_else(unix_now_ms);
        let enqueued_at = operation.created_at;
        // Writer preference. flock grants no queue, so a repository-wide
        // writer polling for an exclusive lane could wait forever while narrow
        // writers keep re-taking it shared. Every writer that touches a
        // shareable lane first passes the matching wide-intent lock: a wide
        // writer holds it exclusively until it holds its lanes, and a narrow
        // writer takes it shared and releases it at once, so no new narrow
        // writer starts while a wide one waits. Order: intent (common, then
        // repository) -> common -> destination -> repository -> lane. A narrow
        // writer holds no lock while it waits for an intent, and flock releases
        // with the process, so a crash cannot leak or deadlock it.
        let wide_writer = resource_scope.is_none();
        let wide_intent_keys = if effect == OperationEffect::Read {
            Vec::new()
        } else {
            let mut keys = Vec::new();
            if request.provider == OperationProvider::Git {
                keys.push(wide_intent_key(&git_scopes::common_lock_key(cwd)?));
            }
            // Narrow GitHub writers share no repository lane; only Git narrow
            // writers and wide writers meet on it.
            if request.provider == OperationProvider::Git || wide_writer {
                keys.push(wide_intent_key(&repository));
            }
            keys
        };
        let wide_intent_started = std::time::Instant::now();
        let mut wide_intent_guards = Vec::new();
        for key in &wide_intent_keys {
            match RepositoryWriteLock::acquire_mode(
                &main_root,
                key,
                (queued_operation_id, Some(request.session_id)),
                || Ok("a repository-wide write waiting for, or taking, its lanes".to_string()),
                admission.remaining_queue_wait(queue_wait),
                OPERATION_LOCK_PROGRESS_INTERVAL,
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] waiting behind {holder} ({})",
                        humanize_duration(elapsed.as_secs())
                    )
                },
                !wide_writer,
            ) {
                // A narrow writer only needed to pass the intent.
                Ok(guard) if wide_writer => wide_intent_guards.push(guard),
                Ok(_) => {}
                Err(error) => {
                    lanes.wide_intent_wait_ms =
                        Some(wide_intent_started.elapsed().as_millis() as i64);
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "wide_intent_unavailable",
                        key,
                        unidentified_lock_holder(),
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        }
        let wide_intent_wait_ms = (!wide_intent_keys.is_empty())
            .then(|| wide_intent_started.elapsed().as_millis() as i64);
        lanes.wide_intent_wait_ms = wide_intent_wait_ms;
        if !wide_intent_keys.is_empty() {
            crate::phase_telemetry::add(
                "coordinated_wide_intent_wait",
                wide_intent_started.elapsed(),
            );
        }
        // Keep the historical exclusive lane as the parent of every narrow
        // Git lane. Holding it shared preserves exclusion with old clients and
        // unknown commands instead of silently fragmenting the lock protocol.
        // Local ref footprint is keyed by the common Git directory, not a
        // selected remote: origin and upstream can share the same local refs.
        // Always acquire this before the historical remote lane.
        let _git_common_guard = if effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
        {
            let common_key = git_scopes::common_lock_key(cwd)?;
            let main_root = self.main_root().to_path_buf();
            match RepositoryWriteLock::acquire_mode(
                &main_root,
                &common_key,
                (queued_operation_id, Some(request.session_id)),
                || {
                    let holder = lock_holder_info_for_domain(
                        self.store(),
                        &repository,
                        None,
                        resource_scope.is_some(),
                        Some(OperationProvider::Git),
                    );
                    self.describe_prepared_operation_wait(
                        queued_operation_id,
                        holder,
                        &common_key,
                        enqueued_at,
                        waiting_started_at,
                    )
                },
                admission.remaining_queue_wait(queue_wait),
                OPERATION_LOCK_PROGRESS_INTERVAL,
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] waiting for local Git common-directory lane: {holder} ({})",
                        humanize_duration(elapsed.as_secs())
                    )
                },
                resource_scope.is_some(),
            ) {
                Ok(guard) => {
                    lanes.git_common_lane_wait_ms = Some(guard.queue_wait_ms);
                    Some(guard)
                }
                Err(error) => {
                    let holder = lock_holder_info_for_domain(
                        self.store(),
                        &repository,
                        None,
                        resource_scope.is_some(),
                        Some(OperationProvider::Git),
                    );
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "local_git_lane_unavailable",
                        &common_key,
                        holder,
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        } else {
            None
        };
        let _git_destination_guard =
            if let Some(destination_ref) = git_scopes::local_destination_ref(&request.args) {
                let key = format!("{}::{}", git_scopes::common_lock_key(cwd)?, destination_ref);
                let main_root = self.main_root().to_path_buf();
                match RepositoryWriteLock::acquire(
                    &main_root,
                    &key,
                    queued_operation_id,
                    Some(request.session_id),
                    || {
                        // Aliases share this local ref; a same-remote operation
                        // does not prove who owns its destination lock.
                        let holder = unidentified_lock_holder();
                        self.describe_prepared_operation_wait(
                            queued_operation_id,
                            holder,
                            &key,
                            enqueued_at,
                            waiting_started_at,
                        )
                    },
                    admission.remaining_queue_wait(queue_wait),
                    |holder, elapsed| {
                        eprintln!(
                            "[coordination] waiting for {key}: {holder} ({})",
                            humanize_duration(elapsed.as_secs())
                        )
                    },
                ) {
                    Ok(guard) => {
                        lanes.local_ref_lane_wait_ms = Some(guard.queue_wait_ms);
                        Some(guard)
                    }
                    Err(error) => {
                        self.resolve_lane_refusal(
                            queued_operation_id,
                            "local_ref_lane_unavailable",
                            &key,
                            unidentified_lock_holder(),
                            lock_wait_started_at,
                            &lanes,
                        );
                        return Err(error);
                    }
                }
            } else {
                None
            };
        let _git_repository_guard = if effect != OperationEffect::Read
            && request.provider == OperationProvider::Git
            && resource_scope.is_some()
        {
            let main_root = self.main_root().to_path_buf();
            match RepositoryWriteLock::acquire_shared(
                &main_root,
                &repository,
                (queued_operation_id, Some(request.session_id)),
                || {
                    let holder = lock_holder_info_for_scope(self.store(), &repository, None, true);
                    self.describe_prepared_operation_wait(
                        queued_operation_id,
                        holder,
                        &repository,
                        enqueued_at,
                        waiting_started_at,
                    )
                },
                admission.remaining_queue_wait(queue_wait),
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] waiting for Git repository compatibility lane: {holder} ({}); local broker commit may proceed in its own session",
                        humanize_duration(elapsed.as_secs())
                    )
                },
            ) {
                Ok(guard) => {
                    lanes.repository_lane_wait_ms = Some(guard.queue_wait_ms);
                    Some(guard)
                }
                Err(error) => {
                    let holder = lock_holder_info_for_scope(self.store(), &repository, None, true);
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "repository_lane_unavailable",
                        &repository,
                        holder,
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        } else {
            None
        };
        let lock = if effect == OperationEffect::Read {
            None
        } else {
            let main_root = self.main_root().to_path_buf();
            if let Err(error) = admission.check(&repository, "preparing the operation") {
                self.resolve_unstarted_operation(queued_operation_id, "admission_timed_out");
                return Err(error);
            }
            match RepositoryWriteLock::acquire(
                &main_root,
                &lock_key,
                queued_operation_id,
                Some(request.session_id),
                || {
                    let holder = lock_holder_info_for_scope(
                        self.store(),
                        &repository,
                        resource_scope.as_deref(),
                        false,
                    );
                    self.describe_prepared_operation_wait(
                        queued_operation_id,
                        holder,
                        &lock_key,
                        enqueued_at,
                        waiting_started_at,
                    )
                },
                admission.remaining_queue_wait(queue_wait),
                |holder, elapsed| {
                    eprintln!(
                        "[coordination] still waiting for the {lock_key} write lock: {holder} (waited {})",
                        humanize_duration(elapsed.as_secs())
                    );
                },
            ) {
                Ok(lock) => Some(lock),
                Err(error) => {
                    // Nothing ran, so the record must not linger as queued.
                    let holder = lock_holder_info_for_scope(
                        self.store(),
                        &repository,
                        resource_scope.as_deref(),
                        false,
                    );
                    self.resolve_lane_refusal(
                        queued_operation_id,
                        "lock_unavailable",
                        &lock_key,
                        holder,
                        lock_wait_started_at,
                        &lanes,
                    );
                    return Err(error);
                }
            }
        };
        // Every lane is held: later narrow writers may queue behind them again.
        drop(wide_intent_guards);
        drop(lock_wait_span);
        let locked_checks_span = push_stage_span(push_stages, "push_git_locked_checks");
        if request.provider == OperationProvider::Git && resource_scope.is_some() {
            // Re-prove the footprint under the lane: a session commit's HEAD
            // or a push's configuration may have changed while it queued.
            let checked = match (&session_commit_ref, &own_session) {
                (Some(branch_ref), Some(session)) => git_scopes::validate_session_commit(
                    cwd,
                    &main_root,
                    Path::new(&session.worktree_path),
                    &session.branch,
                    admission,
                    &repository,
                )
                .and_then(|proven| {
                    if proven == *branch_ref {
                        Ok(())
                    } else {
                        Err(BrokerOpError::InvalidCoordinatedOperation {
                            reason: "the session worktree changed branch while the commit queued"
                                .into(),
                        })
                    }
                }),
                _ => git_scopes::validate_repository(
                    cwd,
                    &request.args,
                    admission,
                    &repository,
                    session_branch_hooks,
                ),
            };
            if let Err(error) = checked {
                self.resolve_unstarted_operation(
                    queued_operation_id,
                    "resource_profile_unavailable",
                );
                return Err(error);
            }
        }
        if effect != OperationEffect::Read {
            // Before the write block is evaluated: an earlier operation whose
            // child finished but whose record stayed pending on a busy
            // database is settled from its journal here, so a journaled
            // success never blocks this write. The earlier holder wrote its
            // journal while it still held this lock, so it is on disk by now
            // even if this broker's open-time replay ran too early to see it.
            // Rows with no journal are untouched (outcome_journal invariant 3).
            crate::warn_unrecorded(
                "replay pending coordinated operation outcomes",
                self.replay_operation_outcome_journals("write_block_check"),
            );
            let unresolved = if request.provider == OperationProvider::Git {
                // Every Git operation in this broker executes in a worktree of
                // the same common directory. Unknown broad writes on another
                // remote therefore still fence local ref uncertainty.
                self.store()
                    .pending_coordinated_operations()?
                    .into_iter()
                    .filter(|operation| {
                        operation.provider == OperationProvider::Git
                            || operation.repository == repository
                    })
                    .collect::<Vec<_>>()
            } else {
                self.store()
                    .unresolved_coordinated_operations(&repository)?
            };
            for operation in unresolved {
                // Two operations block each other only where they would have
                // serialised. An unknown-outcome comment write leaves no ref
                // ambiguous, so it must not write-block a push -- and a stalled
                // push says nothing about a comment thread (#181).
                let recorded_scope = stored_resource_scope(&operation);
                if request.provider == OperationProvider::Git
                    && operation.provider == OperationProvider::Git
                    && recorded_scope.is_some()
                    && resource_scope.is_some()
                    && operation.repository != repository
                {
                    let recorded: Option<Vec<String>> =
                        serde_json::from_str(&operation.command_json).ok();
                    let recorded_destination = recorded
                        .as_ref()
                        .and_then(|args| args.get(1..))
                        .and_then(git_scopes::local_destination_ref);
                    let requested_destination = git_scopes::local_destination_ref(&request.args);
                    if !matches!((recorded_destination, requested_destination), (Some(left), Some(right))
                        if left == right)
                    {
                        continue;
                    }
                }
                if !git_scopes::scopes_conflict(
                    request.provider,
                    recorded_scope.as_deref(),
                    resource_scope.as_deref(),
                ) {
                    continue;
                }
                // A session's rescue ref is written only by that session's
                // rescue push, so an ambiguous rescue leaves only that ref in
                // doubt: it blocks that session's writes and any write naming
                // the ref, never another session's.
                if operation.session_id != request.session_id
                    && matches!(
                        operation.status,
                        OperationStatus::Running | OperationStatus::OutcomeUnknown
                    )
                    && let Some(rescue_ref) = own_rescue_ref(&operation)
                    && !request_may_touch_rescue_ref(
                        request.provider,
                        &request.args,
                        &gh_named,
                        &rescue_ref,
                    )
                {
                    crate::phase_telemetry::add(
                        "unknown_session_rescue_write_not_blocking",
                        Duration::ZERO,
                    );
                    continue;
                }
                // A session's own branch is written only by that session's
                // lanes, so an ambiguous write there leaves only that branch
                // in doubt. It blocks that session's writes and every write on
                // that branch's lane; another session's writes elsewhere,
                // repository-wide and GitHub ones included, go ahead. An
                // ambiguous write anywhere else still blocks everything.
                if operation.session_id != request.session_id
                    && matches!(
                        operation.status,
                        OperationStatus::Running | OperationStatus::OutcomeUnknown
                    )
                    && let Some(branch_scope) = own_session_branch_scope(self, &operation)
                    && resource_scope.as_deref() != Some(branch_scope.as_str())
                    && !request_names_branch(
                        request.provider,
                        &request.args,
                        &gh_named,
                        branch_scope.trim_start_matches("git-ref/refs/heads/"),
                    )
                {
                    crate::phase_telemetry::add(
                        "unknown_session_branch_write_not_blocking",
                        Duration::ZERO,
                    );
                    continue;
                }
                // A row whose run left a journal with a definite outcome is
                // decided even when the replay above could not write it yet
                // (its owner may still be retrying after releasing its
                // locks): never mark it unknown or block on it.
                if matches!(
                    operation.status,
                    OperationStatus::Running | OperationStatus::OutcomeUnknown
                ) && self.has_decided_outcome_journal(&operation)
                {
                    continue;
                }
                match operation.status {
                    // A prepared record now also covers an operation queued for
                    // this lock, so only a record whose owner is gone is abandoned.
                    // Resolving a live one would fail an operation that is merely
                    // waiting its turn (issue #138).
                    OperationStatus::Prepared if process_is_gone(operation.pid) => {
                        self.store().transition_coordinated_operation(
                            operation.id,
                            OperationStatus::Failed,
                            None,
                            Some(r#"{"reason":"abandoned_before_start"}"#),
                        )?;
                    }
                    OperationStatus::Prepared => {}
                    OperationStatus::Running => {
                        let blocking = self.store().transition_coordinated_operation(
                            operation.id,
                            OperationStatus::OutcomeUnknown,
                            operation.exit_code,
                            Some(r#"{"reason":"process_ended_without_outcome"}"#),
                        )?;
                        if git_scopes::try_reconcile(self, &blocking, cwd, admission)?
                            || try_reconcile_session_push(self, &blocking, admission)?
                            || self.auto_resolve_repeatable_fetch(&blocking, admission.at)
                        {
                            continue;
                        }
                        self.resolve_unstarted_operation(queued_operation_id, "repository_blocked");
                        return Err(BrokerOpError::CoordinatedOperationBlocked {
                            repository,
                            operation_id: blocking.id,
                            recovery: UnknownOutcomeRecovery::from_operation(&blocking),
                        });
                    }
                    OperationStatus::OutcomeUnknown => {
                        if git_scopes::try_reconcile(self, &operation, cwd, admission)?
                            || try_reconcile_session_push(self, &operation, admission)?
                            || self.auto_resolve_repeatable_fetch(&operation, admission.at)
                        {
                            continue;
                        }
                        let recovery = UnknownOutcomeRecovery::from_operation(&operation);
                        self.resolve_unstarted_operation(queued_operation_id, "repository_blocked");
                        return Err(BrokerOpError::CoordinatedOperationBlocked {
                            repository,
                            operation_id: operation.id,
                            recovery,
                        });
                    }
                    _ => {}
                }
            }
        }
        let mut fetch_journal = if request.provider == OperationProvider::Git {
            match git_scopes::FetchJournal::prepare(
                queued_operation_id,
                cwd,
                &request.args,
                admission,
                &repository,
            ) {
                Ok(journal) => journal,
                Err(error) => {
                    self.resolve_unstarted_operation(
                        queued_operation_id,
                        "fetch_evidence_unavailable",
                    );
                    return Err(error);
                }
            }
        } else {
            None
        };
        let mut host_guard = if is_remote_write {
            match crate::HostOperationGuard::begin_with_deadline(
                &self.host_operation_database_path()?,
                &lock_key,
                request.provider,
                effect,
                admission.at,
            ) {
                Ok(guard) => Some(guard),
                Err(error) => {
                    self.resolve_unstarted_operation(queued_operation_id, "host_lane_unavailable");
                    return Err(error.into());
                }
            }
        } else {
            None
        };
        if let Err(reason) = pre_execute() {
            self.resolve_unstarted_operation(queued_operation_id, "revalidation_failed");
            return Err(BrokerOpError::InvalidCoordinatedOperation { reason });
        }
        drop(locked_checks_span);
        let mut remote_default_observation = None;
        let push_planning = if request.provider == OperationProvider::Git {
            let _read_span = push_stage_span(push_stages, "push_git_remote_read_under_lock");
            plan_exact_push_observing(
                cwd,
                &request.args,
                resolved_target.as_ref(),
                observe_default,
                &mut remote_default_observation,
            )
        } else {
            PushPlanning::NotApplicable
        };
        let jj_command = if let Some(transport) = jj_transport {
            let checked = (|| -> Result<Command, String> {
                let target = resolved_target
                    .as_ref()
                    .ok_or("cannot prove the exact JJ remote")?;
                let checkout = crate::GitRepo::discover(cwd).map_err(|error| error.to_string())?;
                let current = checkout
                    .resolve_remote_target(&target.remote_name, None)
                    .map_err(|error| error.to_string())?;
                if current.fetch_url != target.fetch_url || current.push_url != target.push_url {
                    return Err("the JJ operation remote changed while it was queued".into());
                }
                let git = crate::git::git_command();
                let program = git
                    .get_program()
                    .to_str()
                    .ok_or("the verified Git executable path is not UTF-8")?;
                let git_config = format!("git.executable-path={}", json!(program));
                let mut command = crate::vcs::jj_command();
                command.args(["--config", &git_config]);
                match transport {
                    JjTransport::BookmarkPush {
                        operation,
                        bookmark,
                        head,
                        gated_base,
                    } => {
                        let Some(observed) = &remote_default_observation else {
                            return Err(
                                "cannot verify the train base on the remote default branch".into(),
                            );
                        };
                        if observed.oid.as_deref() != Some(gated_base) {
                            let tip = observed.oid.as_deref().unwrap_or("a missing ref");
                            return Err(format!(
                                "train gates used {gated_base}, but {} now reports {tip}; retry broker train against the current default branch",
                                observed.remote_ref
                            ));
                        }
                        if prechecked_plan.is_none() {
                            return Err("the train push was not verified by a Git dry run".into());
                        }
                        let PushPlanning::Planned(plan) = &push_planning else {
                            return Err("cannot prove the exact remote train push".into());
                        };
                        let destination = format!("refs/heads/{bookmark}");
                        if !matches!(
                            plan.destinations.as_slice(),
                            [update] if update.destination_ref == destination
                                && update.pre_push_sha.is_none() && update.proposed_sha == head
                        ) || plan.remote != target.remote_name
                        {
                            return Err(
                                "train push must create one new remote bookmark at the gated commit".into(),
                            );
                        }
                        let bookmark = format!("exact:{bookmark}");
                        command.args([
                            "--at-operation",
                            operation,
                            "git",
                            "push",
                            "--remote",
                            &target.remote_name,
                            "--bookmark",
                            &bookmark,
                        ]);
                    }
                }
                Ok(command)
            })();
            match checked {
                Ok(command) => Some(command),
                Err(reason) => {
                    self.resolve_unstarted_operation(
                        queued_operation_id,
                        "jj_remote_revalidation_failed",
                    );
                    return Err(BrokerOpError::InvalidCoordinatedOperation { reason });
                }
            }
        } else {
            None
        };
        // The counterpart for GitHub: what a create would produce, and the
        // number the repository already stands at. Taken here and not earlier
        // so the watermark is as close to the spawn as the lock allows --
        // every number assigned after it is a candidate for "this run did
        // that" (#184).
        let mut create_planning =
            if request.provider == OperationProvider::Github && effect != OperationEffect::Read {
                plan_github_create(&request.args, cwd)
            } else {
                CreatePlanning::NotApplicable
            };
        if let Some(target) = &github_target
            && let Err(error) =
                observe_create_watermark(&mut create_planning, &target.display_slug, cwd, admission)
        {
            self.resolve_unstarted_operation(queued_operation_id, "create_observation_failed");
            return Err(error);
        }

        // The hook verified specific commits. If any local ref moved while this
        // operation waited for the lock, that verification no longer describes
        // what would be sent, and the push must not proceed with hooks skipped.
        if let Some(prechecked) = &prechecked_plan
            && !push_planning.matches_prechecked(prechecked)
        {
            self.resolve_unstarted_operation(queued_operation_id, "refs_moved_after_pre_push");
            return Err(BrokerOpError::InvalidCoordinatedOperation {
                reason: "a local ref moved between the pre-push hook and acquiring the lock, so \
                         the hook no longer describes what would be pushed; re-run the command"
                    .into(),
            });
        }

        // A caller that chose how to push against a remote tip re-checks that
        // choice against the tip this read saw, under the lock the push holds,
        // so no brokered write can move the branch between check and push.
        if let Some((destination_ref, check)) = tip_check
            && let PushPlanning::Planned(plan) = &push_planning
            && let Some(destination) = plan
                .destinations
                .iter()
                .find(|destination| destination.destination_ref == destination_ref)
            && let Err(reason) = check(destination.pre_push_sha.as_deref())
        {
            self.resolve_unstarted_operation_with_details(
                queued_operation_id,
                json!({
                    "reason": "remote_tip_revalidation_failed",
                    "destination_ref": destination_ref,
                    "observed_sha": destination.pre_push_sha,
                }),
            );
            return Err(BrokerOpError::InvalidCoordinatedOperation { reason });
        }

        if let Some((number, expected)) = acceptance_candidate {
            let _phase = crate::phase_telemetry::span("pr_merge_acceptance_revalidate");
            let current = verify_github_origin(cwd, github_target.as_ref())
                .and_then(|target| gh_pr_refs(&number, cwd, target));
            if current.as_ref() != Ok(&expected) {
                self.resolve_unstarted_operation(
                    queued_operation_id,
                    "merge_candidate_unconfirmed",
                );
                crate::phase_telemetry::add(
                    "pr_merge_acceptance_candidate_unconfirmed",
                    Duration::ZERO,
                );
                return Err(BrokerOpError::InvalidCoordinatedOperation {
                    reason: format!(
                        "PR #{number} changed or could not be verified after waiting for the merge lane; obtain current evidence and retry"
                    ),
                });
            }
        }
        // A bounded request may spend its entire budget in revalidation or
        // push planning. It has not started the provider command in this
        // case, so leave the prepared journal row failed rather than claiming
        // that a remote write has an unknown outcome.
        if let Err(error) = admission.check(&repository, "preparing the operation") {
            self.resolve_unstarted_operation(queued_operation_id, "admission_timed_out");
            return Err(error);
        }

        if let Some(host_operation_id) = host_guard
            .as_ref()
            .map(|guard| guard.operation().operation_id.clone())
        {
            self.store()
                .attach_host_operation(operation.id, &host_operation_id)?;
        }
        if let Some(guard) = &mut host_guard {
            guard.mark_running()?;
        }
        let operation_db_path = crate::broker_db_path(self.main_root())?;
        let mut operation_heartbeat = OperationHeartbeat::start(
            &operation_db_path,
            operation.id,
            "executing coordinated operation",
        );
        let mut running_details = journal_details(
            classification,
            resolved_target.as_ref(),
            github_target.as_ref(),
            with_push_planning(json!({}), &push_planning),
        );
        if jj_command.is_some() {
            running_details["transport"] = json!("jj");
        }
        if let Some(heartbeat) = operation_heartbeat.as_ref() {
            add_operation_liveness(&mut running_details, heartbeat.liveness(unix_now_ms()));
        }
        if let Some(journal) = &fetch_journal {
            running_details["fetch_reconciliation"] = serde_json::to_value(journal)
                .expect("fetch journal contains only serializable fields");
        }
        // The run nonce binds this run's outcome journal to this row alone.
        let (_, run_nonce) = self
            .store()
            .start_coordinated_operation_run(operation.id, &running_details.to_string())?;

        // This is the spawn that performs the remote mutation, so the binary
        // it names is the whole point -- see `provider_command`.
        let native_jj = jj_command.is_some();
        let executable = if native_jj {
            "jj"
        } else {
            provider_executable(request.provider)
        };
        let mut command = if let Some(command) = jj_command {
            command
        } else {
            let mut command = provider_command(request.provider);
            let mut provider_args = pinned_push_args.unwrap_or_else(|| request.args.clone());
            // The hook already ran against these exact commits in the dry
            // run, and the plan was re-proven unchanged under the lock.
            if hooks_ran_outside_lock {
                let after_subcommand = git_subcommand_index(&provider_args)
                    .map_or(provider_args.len(), |index| index + 1);
                provider_args.insert(after_subcommand, "--no-verify".into());
            }
            command.args(&provider_args);
            command
        };
        if request.provider == OperationProvider::Git {
            export_push_shape(&mut command, push_shape.as_ref());
        }
        if let Some(temp) = &command_temp {
            temp.apply(&mut command);
        }
        // Trace2 gives us process-level evidence for the one useful
        // pre-transfer distinction Git itself does not expose in its exit
        // status: a local pre-push hook can reject the command before any
        // transport child starts. Keep the trace private and use it only for
        // the journal; it must not alter the command's user-facing output.
        let git_trace = (!native_jj
            && request.provider == OperationProvider::Git
            && is_remote_git
            && effect != OperationEffect::Read)
            .then(|| tempfile::NamedTempFile::new().ok())
            .flatten();
        if let Some(trace) = &git_trace {
            command.env("GIT_TRACE2_EVENT", trace.path());
        }
        // gh's child gets its own command-scope git config from
        // `github_command`; stripping it here would undo those overrides.
        if request.provider == OperationProvider::Git {
            remove_inherited_git_config_overrides(&mut command);
        }
        command
            .current_dir(cwd)
            .stdin(Stdio::inherit())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .env("AETHYME_BROKER_SESSION_ID", request.session_id.to_string());
        // The pre-push hook treats the operation id as coordination for
        // protected branches, so a read never carries one.
        if effect != OperationEffect::Read {
            command.env("AETHYME_BROKER_OPERATION_ID", operation.id.to_string());
        }
        if let Some(heartbeat) = operation_heartbeat.as_ref() {
            command.env(BROKER_OPERATION_PROGRESS_ENV, heartbeat.path());
        }
        if request.provider == OperationProvider::Github {
            command.env(
                "GH_REPO",
                &github_target
                    .as_ref()
                    .expect("resolved GitHub target")
                    .display_slug,
            );
        }
        // Split the budget a read spent by phase, so a timeout says whether
        // the broker or the provider used it (#555).
        let preparation_ms = admission.elapsed_ms();
        // A push that holds its lanes gets the whole process budget it asked
        // for. The queue wait spent part of `admission`; charging the git
        // process (its hook and its transfer) with what the lock wait left
        // killed pushes mid-hook right after a long wait. Refusing a push
        // whose queue wait ran out stays in the `admission.check` above.
        let process_budget_restarted = push_stages && admission.budget.is_some();
        let process_deadline = if process_budget_restarted {
            crate::phase_telemetry::add("push_process_budget_restarted", Duration::ZERO);
            AdmissionDeadline::start_with_budget(admission.budget)
        } else {
            admission
        };
        // `provider_wait_ms` is measured on the deadline that bounded the
        // process: from its own start for a restarted one, after preparation
        // for the shared one.
        let provider_wait_baseline_ms = if process_budget_restarted {
            0
        } else {
            preparation_ms
        };
        let process_span = push_stage_span(push_stages, "push_git_process");
        let process_started = std::time::Instant::now();
        let provider_output = {
            let records_fetch = fetch_journal.is_some();
            // A Git write records who carries it out, so a later writer that
            // settles its unknown outcome can prove that process and its
            // group gone first (see `try_reconcile_session_push_inner`).
            let records_provider =
                request.provider == OperationProvider::Git && effect != OperationEffect::Read;
            let mut provider_recorded = false;
            let mut observe_provider = |observation: ProviderObservation| {
                if records_provider
                    && !provider_recorded
                    && let Some(identity) = &observation.identity
                {
                    provider_recorded = true;
                    let identity = serde_json::to_string(identity)
                        .expect("a process identity contains only serializable fields");
                    let update = self
                        .store()
                        .record_provider_process(operation.id, &identity);
                    crate::warn_unrecorded("persisting the provider process identity", update);
                }
                if let Some(journal) = &mut fetch_journal {
                    journal.observe(observation);
                    let serialized = serde_json::to_string(&*journal)
                        .expect("fetch journal contains only serializable fields");
                    let update = self
                        .store()
                        .record_fetch_observation(operation.id, &serialized);
                    crate::warn_unrecorded("persisting exact fetch provider evidence", update);
                }
            };
            output_within_observed(
                command,
                process_deadline,
                &repository,
                "executing coordinated operation",
                operation_heartbeat.as_ref(),
                MAX_COORDINATED_OUTPUT_BYTES,
                if records_fetch || records_provider {
                    Some(&mut observe_provider)
                } else {
                    None
                },
            )
        };
        drop(process_span);
        let process_elapsed = process_started.elapsed();
        // The hook has ended with the push: end its run now.
        self.finish_command_temp(request.session_id, command_temp);
        let _record_span = push_stage_span(push_stages, "push_git_record");
        let output = match provider_output {
            Ok(output) => output,
            Err(BrokerOpError::AdmissionTimedOut {
                repository,
                stage,
                budget,
            }) => {
                let operation_liveness =
                    operation_heartbeat.as_mut().map(OperationHeartbeat::finish);
                // A cut-off push whose destinations already hold what it
                // proposed has succeeded; recording it unknown would block
                // writes until an operator read the same remote by hand.
                let timeout_trace = git_trace
                    .as_ref()
                    .map(|trace| inspect_git_transfer_trace(trace.path()));
                // Killed while its own pre-push hook still ran, Git never
                // reached `push_refs`, the one place a ref update is sent.
                let killed_in_hook = remote_outcome_uncertain
                    && push_stages
                    && timeout_trace
                        .as_ref()
                        .is_some_and(GitTransferTrace::killed_in_pre_push_hook);
                let observed_push = (remote_outcome_uncertain
                    && request.provider == OperationProvider::Git)
                    .then(|| {
                        observe_timed_out_push(self.repo_handle(), &repository, &push_planning)
                    })
                    .flatten();
                let settled = settle_timed_out_push(
                    observed_push.as_ref().map(|(outcome, _)| *outcome),
                    killed_in_hook,
                );
                if remote_outcome_uncertain && request.provider == OperationProvider::Git {
                    crate::phase_telemetry::add(
                        match (observed_push.is_some(), settled) {
                            (_, Some(OperationStatus::Succeeded)) => {
                                "push_timeout_proven_succeeded"
                            }
                            (_, Some(_)) => "push_timeout_proven_not_sent",
                            (true, None) => "push_timeout_left_unknown",
                            (false, None) => "push_timeout_not_observed",
                        },
                        Duration::ZERO,
                    );
                }
                let proven_push = settled.and(observed_push).map(|(_, value)| value);
                let killed_in_hook = settled == Some(OperationStatus::Failed);
                let status = if settled == Some(OperationStatus::Succeeded) {
                    OperationStatus::Succeeded
                } else if killed_in_hook {
                    OperationStatus::Failed
                } else if remote_outcome_uncertain {
                    OperationStatus::OutcomeUnknown
                } else {
                    OperationStatus::Failed
                };
                if is_remote_write {
                    crate::phase_telemetry::add(
                        match status {
                            OperationStatus::OutcomeUnknown => {
                                "remote_write_outcome_unknown_timeout"
                            }
                            OperationStatus::Succeeded => "remote_write_succeeded_timeout",
                            _ if killed_in_hook => "remote_write_failed_timeout_in_pre_push_hook",
                            _ => "remote_write_failed_timeout",
                        },
                        Duration::ZERO,
                    );
                }
                let mut details = journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    with_push_planning(
                        json!({
                            "failure_class": "coordinated_operation_timeout",
                            "stage": stage,
                            "budget": budget,
                            "remote_outcome": if status == OperationStatus::Succeeded {
                                "succeeded"
                            } else if killed_in_hook {
                                "not_sent"
                            } else if remote_outcome_uncertain {
                                "unknown"
                            } else {
                                "not_applicable"
                            },
                            "preparation_ms": preparation_ms,
                            "provider_wait_ms": process_deadline.elapsed_ms().saturating_sub(provider_wait_baseline_ms),
                        }),
                        &push_planning,
                    ),
                );
                if native_jj {
                    details["transport"] = json!("jj");
                }
                if let Some(proof) = proven_push {
                    details["push_reconciliation"] = proof;
                }
                if push_stages && let Some(trace) = &timeout_trace {
                    let _span = crate::phase_telemetry::span("push_git_timeout_trace");
                    details["push_timeout_timing"] = push_timeout_timing(trace, process_elapsed);
                }
                if let Some(liveness) = operation_liveness {
                    add_operation_liveness(&mut details, liveness);
                }
                add_coordination_timing(
                    &mut details,
                    &lock_key,
                    lock_wait_started_at,
                    lock.as_ref(),
                    hooks_ran_outside_lock,
                    ref_determination,
                    &lanes,
                );
                let recorded = self.record_coordinated_outcome(
                    &operation,
                    &run_nonce,
                    status,
                    None,
                    &details.to_string(),
                    || Ok(()),
                )?;
                if let Some(pending) = &recorded.pending {
                    eprintln!("warning: {}", pending.message(status));
                }
                if let Some(conflict) = &recorded.conflict {
                    eprintln!("warning: {}", conflict.message());
                }
                let operation = recorded.operation;
                if should_invalidate_open_pr_listing(
                    request.provider,
                    &request.args,
                    operation.status,
                ) {
                    self.invalidate_cached_open_pr_listing();
                }
                if let Some(guard) = &mut host_guard {
                    guard.finish(operation.status)?;
                }
                if status == OperationStatus::OutcomeUnknown {
                    return Err(BrokerOpError::CoordinatedOperationBlocked {
                        repository,
                        operation_id: operation.id,
                        recovery: UnknownOutcomeRecovery::from_operation(&operation),
                    });
                }
                if effect == OperationEffect::Read {
                    return Err(BrokerOpError::ReadOperationTimedOut {
                        provider: provider_executable(request.provider),
                        operation_id: operation.id,
                        repository,
                        budget,
                        preparation_ms,
                        provider_wait_ms: process_deadline
                            .elapsed_ms()
                            .saturating_sub(provider_wait_baseline_ms),
                    });
                }
                if killed_in_hook && operation.status == OperationStatus::Failed {
                    return Err(BrokerOpError::PrePushHookTimedOut {
                        operation_id: operation.id,
                        repository,
                        budget,
                    });
                }
                return Err(BrokerOpError::CoordinatedOperationTimedOut {
                    provider: request.provider.as_str(),
                    operation_id: operation.id,
                    repository,
                    stage,
                    budget,
                });
            }
            Err(BrokerOpError::OperationIo { source, .. }) => {
                let operation_liveness =
                    operation_heartbeat.as_mut().map(OperationHeartbeat::finish);
                let mut details = journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    with_push_planning(
                        json!({
                            "reason": "spawn_failed",
                            "remote_contact": "not_contacted",
                            "remote_not_contacted": true,
                        }),
                        &push_planning,
                    ),
                );
                if native_jj {
                    details["transport"] = json!("jj");
                }
                if let Some(liveness) = operation_liveness {
                    add_operation_liveness(&mut details, liveness);
                }
                add_coordination_timing(
                    &mut details,
                    &lock_key,
                    lock_wait_started_at,
                    lock.as_ref(),
                    hooks_ran_outside_lock,
                    ref_determination,
                    &lanes,
                );
                let recorded = self.record_coordinated_outcome(
                    &operation,
                    &run_nonce,
                    OperationStatus::Failed,
                    None,
                    &details.to_string(),
                    || Ok(()),
                )?;
                if let Some(pending) = &recorded.pending {
                    eprintln!("warning: {}", pending.message(OperationStatus::Failed));
                }
                if let Some(conflict) = &recorded.conflict {
                    eprintln!("warning: {}", conflict.message());
                }
                let operation = recorded.operation;
                if let Some(guard) = &mut host_guard {
                    guard.finish(operation.status)?;
                }
                return Err(BrokerOpError::OperationSpawn {
                    executable: executable.into(),
                    source,
                });
            }
            Err(error) => {
                let _ = operation_heartbeat.as_mut().map(OperationHeartbeat::finish);
                return Err(error);
            }
        };
        // The heartbeat deliberately outlives the child. Everything below --
        // `on_success`, and the push and GitHub reconciles -- runs while the
        // row is still `running`, and one of those reconciles is an unbounded
        // `git ls-remote`. Stopping the heartbeat here left a healthy
        // operation looking `heartbeat_stale` after 30s, so every blocked
        // caller was told the holder may have died: the #138 failure this
        // machinery exists to prevent, restated more confidently.
        let transfer_trace = git_trace
            .as_ref()
            .map(|trace| inspect_git_transfer_trace(trace.path()));
        if push_stages && let Some(trace) = transfer_trace.as_ref() {
            // Counters, so a missing split reads as "no hook in this push" or
            // "the trace could not be split", never as a silent zero.
            if !trace.pre_push_hook {
                crate::phase_telemetry::add(
                    "push_git_trace_without_hook",
                    std::time::Duration::ZERO,
                );
            }
            match push_process_split(trace, process_elapsed) {
                Some(split) => {
                    for (name, elapsed) in split {
                        crate::phase_telemetry::add(name, elapsed);
                    }
                }
                None => crate::phase_telemetry::add(
                    "push_git_process_split_unavailable",
                    std::time::Duration::ZERO,
                ),
            }
        }
        let push_never_listed_remote_refs = push_provably_sent_no_update(
            &request.args,
            transfer_trace.as_ref(),
            cwd,
            resolved_target
                .as_ref()
                .map(|target| target.remote_name.as_str()),
        );
        let remote_contact = transfer_trace.and_then(GitTransferTrace::remote_contact);
        let exit_code = output.status.code().map(i64::from);
        let (status, mut details) = if output.status.success() {
            match on_success(&output, operation.id) {
                Ok(Some(result)) => (
                    OperationStatus::Succeeded,
                    journal_details(
                        classification,
                        resolved_target.as_ref(),
                        github_target.as_ref(),
                        with_push_planning(json!({ "result": result }), &push_planning),
                    ),
                ),
                Ok(None) => (
                    OperationStatus::Succeeded,
                    journal_details(
                        classification,
                        resolved_target.as_ref(),
                        github_target.as_ref(),
                        with_push_planning(json!({}), &push_planning),
                    ),
                ),
                Err(reason) => (
                    OperationStatus::OutcomeUnknown,
                    journal_details(
                        classification,
                        resolved_target.as_ref(),
                        github_target.as_ref(),
                        with_push_planning(
                            json!({
                                "reason": "success_result_not_recorded",
                                "diagnosis": reason,
                            }),
                            &push_planning,
                        ),
                    ),
                ),
            }
        } else if effect == OperationEffect::Read {
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({}),
                ),
            )
        } else if request.provider == OperationProvider::Git
            && git_operation == Some(GitOperationKind::Local)
        {
            // A local Git command can leave the worktree or index in a
            // conflict state, but it cannot have an uncertain remote effect.
            // Keeping it as `outcome_unknown` write-blocked the canonical
            // repository and told the operator to inspect remote state that
            // the command could never have touched (#185).
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({
                        "failure_class": "local_git_command_failed",
                        "remote_contact": "not_applicable",
                        "recovery": "inspect_or_abort_local_worktree_state",
                    }),
                ),
            )
        } else if repeatable_fetch {
            // A failed fetch moved at most its own tracking ref to a value the
            // remote really held. Fetching again is the whole recovery, so
            // `outcome_unknown` would write-block every session for nothing.
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({
                        "failure_class": "repeatable_fetch_failed",
                        "remote_outcome": "not_applicable",
                        "recovery": "fetch_again",
                        "message": fetch_settlement::FAILED_FETCH_MESSAGE,
                    }),
                ),
            )
        } else if let Some(settlement) = (request.provider == OperationProvider::Git)
            .then(|| {
                fetch_settlement::settle_exited_fetch(
                    &request.args,
                    output.status.code(),
                    cwd,
                    resolved_target
                        .as_ref()
                        .map(|target| target.remote_name.as_str()),
                )
            })
            .flatten()
        {
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    settlement,
                ),
            )
        } else if push_never_listed_remote_refs {
            // Git's own trace shows the push died before any remote answered
            // with its refs, so no ref update was ever sent. Recording that as
            // unknown write-blocked every session over a DNS failure that
            // could not have reached the remote (2026-11-13). Decided before
            // the post-failure remote read, which fails the same way while
            // the network is down.
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    push_failed_before_remote_refs(&push_planning),
                ),
            )
        } else if let Some(unsent) = (request.provider == OperationProvider::Github)
            .then(|| {
                classify_github_unsent_request_if_complete(
                    &request.args,
                    inferred.is_some(),
                    output.status.code(),
                    &output.stderr,
                    output.stderr_truncated,
                )
            })
            .flatten()
        {
            // gh sent no request, so there is nothing to observe: proof
            // before the create observation, which needs the same network.
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    unsent,
                ),
            )
        } else if let Some((status, push_reconciliation)) =
            reconcile_failed_push(cwd, &push_planning, remote_contact)
        {
            (
                status,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({ "push_reconciliation": push_reconciliation }),
                ),
            )
        } else if let Some((status, create_reconciliation)) = match github_target.as_ref() {
            Some(target) => reconcile_failed_github_create_with_deadline(
                cwd,
                &target.display_slug,
                &create_planning,
                &output.stdout,
                output.stdout_truncated,
                admission,
            )
            .ok()
            .flatten(),
            None => None,
        } {
            (
                status,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    json!({ "create_reconciliation": create_reconciliation }),
                ),
            )
        } else if let Some(refusal) = (request.provider == OperationProvider::Github)
            .then(|| {
                classify_github_refusal_if_complete(
                    &request.args,
                    output.status.code(),
                    &output.stderr,
                    output.stderr_truncated,
                )
            })
            .flatten()
        {
            // GitHub said no to the command's only mutation, so nothing was
            // applied. Recording that as unknown write-blocked the repository
            // over a refusal the PR head itself proved (2026-10-03).
            (
                OperationStatus::Failed,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    refusal,
                ),
            )
        } else {
            // A mutating command may have applied a subset of its effects
            // before returning non-zero. Treating that as safely failed would
            // make a blind retry possible, so require external inspection.
            (
                OperationStatus::OutcomeUnknown,
                journal_details(
                    classification,
                    resolved_target.as_ref(),
                    github_target.as_ref(),
                    remote_contact.map_or_else(
                        || json!({}),
                        |remote_contact| {
                            json!({
                                "remote_contact": remote_contact.remote_contact,
                                "remote_write_contact": remote_contact.remote_write_contact,
                                "remote_not_contacted": remote_contact.remote_not_contacted,
                            })
                        },
                    ),
                ),
            )
        };
        if native_jj {
            details["transport"] = json!("jj");
        }
        if details["message"] == fetch_settlement::FAILED_FETCH_MESSAGE {
            eprintln!("warning: {}", fetch_settlement::FAILED_FETCH_MESSAGE);
        }
        // One counter per way a failed remote write was settled, so the share
        // that still write-blocks is measurable.
        if is_remote_write && !output.status.success() {
            crate::phase_telemetry::add(
                failed_remote_write_outcome(status, &details),
                Duration::ZERO,
            );
        }
        // Keep complete stderr for failed Git writes: a failed local
        // `merge --ff-only` (main reconcile) is as undiagnosable without it as
        // a refused push (#415). A truncated capture is a prefix, not a tail.
        if request.provider == OperationProvider::Git && !output.status.success() {
            add_failure_stderr_if_complete(&mut details, &output.stderr, output.stderr_truncated);
        }
        if output.stdout_truncated || output.stderr_truncated {
            details["output_truncated"] = json!({
                "stdout": output.stdout_truncated,
                "stderr": output.stderr_truncated,
            });
        }
        // The row leaves `running` on the next statement, after which liveness
        // is no longer consulted, so this is the first moment the heartbeat is
        // redundant rather than load-bearing.
        if let Some(liveness) = operation_heartbeat.as_mut().map(OperationHeartbeat::finish) {
            add_operation_liveness(&mut details, liveness);
        }
        add_coordination_timing(
            &mut details,
            &lock_key,
            lock_wait_started_at,
            lock.as_ref(),
            hooks_ran_outside_lock,
            ref_determination,
            &lanes,
        );
        // The child's result is known from here on. It is journaled to disk
        // before the database is asked, and a busy database is retried and
        // then left to replay instead of losing the result (and write-
        // blocking every session over a write that may have succeeded).
        //
        // Once the journal is on disk, the host lane is finished with the
        // observed outcome and every coordination lock is dropped before the
        // database retries: other sessions' writes then replay this journal
        // before their write-block check instead of queueing behind it.
        let lanes_to_release = (
            lock,
            _git_repository_guard,
            _git_destination_guard,
            _git_common_guard,
        );
        let host_guard_slot = &mut host_guard;
        let recorded = self.record_coordinated_outcome(
            &operation,
            &run_nonce,
            status,
            exit_code,
            &details.to_string(),
            move || {
                if let Some(mut guard) = host_guard_slot.take() {
                    guard.finish(status)?;
                }
                drop(lanes_to_release);
                Ok(())
            },
        )?;
        let outcome_record_pending = recorded.pending;
        let outcome_conflict = recorded.conflict;
        let operation = recorded.operation;
        if should_invalidate_open_pr_listing(request.provider, &request.args, operation.status) {
            self.invalidate_cached_open_pr_listing();
        }
        let created_pull_request_number = (output.status.success()
            && request.provider == OperationProvider::Github
            && !output.stdout_truncated
            && crate::creates_pull_request(&request.args))
        .then(|| crate::pull_request_number_from_output(&String::from_utf8_lossy(&output.stdout)))
        .flatten();
        Ok(CoordinatedOperationReport {
            operation,
            classification,
            resolved_target,
            github_target,
            command_success: output.status.success(),
            stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
            stdout_truncated: output.stdout_truncated,
            stderr_truncated: output.stderr_truncated,
            post_merge_cleanup: None,
            representing_commit: None,
            created_pull_request: created_pull_request_number,
            outcome_record_pending,
            outcome_conflict,
            remote_default_observation,
            pushed_refs: if output.status.success() {
                match &push_planning {
                    PushPlanning::Planned(plan) => plan
                        .destinations
                        .iter()
                        .map(|destination| PushedRef {
                            destination_ref: destination.destination_ref.clone(),
                            proposed_sha: destination.proposed_sha.clone(),
                        })
                        .collect(),
                    _ => Vec::new(),
                }
            } else {
                Vec::new()
            },
        })
    }
}
