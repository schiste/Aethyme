//! One attempt at pushing a session branch.

use super::*;

impl Broker {
    /// One decision and push for [`Self::push_session`]. `known_tip`, when
    /// given, is the tip a previous attempt read on the remote under the lock
    /// (`Some(None)`: the branch does not exist there).
    pub(super) fn push_session_attempt(
        &mut self,
        session_id: i64,
        open_pr: bool,
        known_tip: Option<Option<String>>,
    ) -> Result<PushAttempt, BrokerOpError> {
        let push_started = std::time::Instant::now();
        let mut phase_timings_ms = std::collections::BTreeMap::new();
        let phase_started = std::time::Instant::now();
        let session = self.store().session(session_id)?;
        if session.status.is_closed() {
            return Err(BrokerOpError::ClosedSessionOperation {
                session_id,
                repository_root: self.main_root().display().to_string(),
            });
        }
        let main_root = self.main_root().to_path_buf();
        let session_worktree = Path::new(&session.worktree_path);
        if !session_worktree.is_dir() {
            return Err(refused(format!(
                "session {session_id} worktree is missing; broker push needs the session checkout to run its pre-push hook"
            )));
        }
        let repo = self.repo_handle();
        let default = tracked_default(repo).ok_or_else(|| {
            refused(
                "the main checkout's branch has no fetched upstream, so there is no trusted \
                 default branch to read the push policy from; set one with \
                 `git branch --set-upstream-to <remote>/<branch>`",
            )
        })?;
        if let Some(reason) = branch_refusal(&session.branch, &default.branch) {
            return Err(refused(reason));
        }
        let policy = policy_text(repo, &default)?;
        if !push_authorized_by(policy.as_deref())? {
            return Err(refused(format!(
                "repository policy {SESSION_PUSH_POLICY_KEY} is not enabled on {} ({}); add \
                 `push_session_branches = true` under `[delivery]` in .aethyme/config.toml on \
                 the default branch, or publish explicitly with `aethyme broker advanced git \
                 --session {session_id} --reason <authorization> -- push ...`",
                default.tracking_ref,
                &default.commit[..default.commit.len().min(12)],
            )));
        }
        // Parse the PR mode before the first remote write. A bad preference
        // must not leave a branch pushed when opening the requested PR refuses.
        let pr_open_as = if open_pr {
            Some(
                SessionPullRequestPolicy::from_config_text(
                    policy
                        .as_deref()
                        .expect("authorized policy has committed text"),
                )
                .map_err(refused)?,
            )
        } else {
            None
        };
        let review_size_policy = if open_pr {
            Some(
                crate::ChangeClassificationPolicy::from_toml_str(
                    policy
                        .as_deref()
                        .expect("authorized policy has committed text"),
                    ".aethyme/config.toml",
                )
                .map_err(|error| refused(format!("{error}; nothing was pushed")))?,
            )
        } else {
            None
        };
        // A stacked session's pull request targets its parent branch, which
        // must already be published; refuse before anything is pushed.
        let stacked_base = if open_pr {
            self.stacked_pull_request_base(session_id, &default)?
        } else {
            None
        };
        let target = repo
            .resolve_remote_target(&default.remote, None)
            .map_err(|error| refused(format!("remote {:?}: {error}", default.remote)))?;
        // The push reads the remote under the lock anyway; asking it for the
        // default branch too can prove the fetch after the push unnecessary.
        // `--pr` keeps fetching after it opens the pull request, as before.
        let remote_default_ref = format!("refs/heads/{}", default.branch);
        let observe_default = !open_pr
            && push_fetch_skip_unmoved_enabled()
            && fetch_and_push_share_endpoint(repo, &default.remote);
        let branch_ref = format!("refs/heads/{}", session.branch);
        let (head, tracking) = self.session_push_tips(&session, Some(&default))?;
        let size_error = review_size_policy
            .as_ref()
            .is_some_and(|policy| policy.pr_size_level == crate::PrSizeLevel::Error);
        let boundary_error = review_size_policy
            .as_ref()
            .and_then(|policy| policy.boundaries.as_ref())
            .is_some_and(|boundaries| boundaries.level == crate::BoundaryLevel::Error);
        // A stacked session's pull request is measured against its parent
        // branch, the same base the pull request targets, so the parent's
        // crossing is not charged to the child and the parent's exemption does
        // not cover it.
        let boundary_base: String = stacked_base.as_ref().map_or_else(
            || default.tracking_ref.clone(),
            |stacked| stacked.compare_ref.clone(),
        );
        let mut measured_boundary: Option<crate::BoundaryFinding> = None;
        let mut measured_imports: Option<crate::ImportBoundaryFinding> = None;
        if size_error || boundary_error {
            let enforced = match (size_error, boundary_error) {
                (true, true) => "[review] pr_size and [review.boundaries]",
                (true, false) => "[review] pr_size",
                _ => "[review.boundaries]",
            };
            self.fetch_default_branch(session_id, &default, Some(&target), &main_root)
                .map_err(|error| {
                    refused(format!(
                        "could not refresh the default branch to enforce {enforced} in error mode: \
                         {error}; nothing was pushed"
                    ))
                })?;
        }
        if let Some(size_policy) = review_size_policy.as_ref().filter(|_| size_error) {
            let size = measure_pr_size(
                &main_root,
                &default.tracking_ref,
                &head,
                size_policy,
            )
            .map_err(|error| {
                refused(format!(
                    "could not measure [review] pr_size in error mode: {error}; nothing was pushed"
                ))
            })?;
            if size.over_threshold {
                return Err(refused(format!(
                    "pull request size exceeds the [review] pr_size error limit after review-policy exclusions \
                     ({} files, {} changed lines; limit {} files and {} lines); split the change or \
                     raise the limits in .aethyme/config.toml. Nothing was pushed",
                    size.files, size.changed_lines, size.max_files, size.max_changed_lines
                )));
            }
        }
        if let Some(size_policy) = review_size_policy.as_ref().filter(|_| boundary_error) {
            let _span = crate::phase_telemetry::span("review_boundary_enforce");
            let boundaries = size_policy
                .boundaries
                .as_ref()
                .expect("boundary error mode implies a boundary policy");
            let measure = |labels: &[String]| {
                measure_boundary(&main_root, &boundary_base, &head, size_policy, labels).map_err(
                    |error| {
                        refused(format!(
                            "could not measure [review.boundaries] in error mode: {error}; \
                             nothing was pushed"
                        ))
                    },
                )
            };
            let mut finding = measure(&[])?.ok_or_else(|| {
                refused("could not measure [review.boundaries] in error mode; nothing was pushed")
            })?;
            if finding.is_unexempted_crossing() && !boundaries.exempt_labels.is_empty() {
                // The pull request may already exist and carry an exemption
                // label. Read it only now, on the refusal path, so the common
                // push pays for no provider read.
                if let Some(labels) = read_branch_pull_request_labels(
                    &main_root,
                    &target.display_slug,
                    &session.branch,
                    self.recorded_open_pull_request(session_id, &target.display_slug),
                ) {
                    finding = measure(&labels)?.unwrap_or(finding);
                }
            }
            if finding.refuses_in_error_mode() {
                return Err(refused(format!(
                    "{}\nNothing was pushed.",
                    finding.refusal_message(boundaries)
                )));
            }
            measured_boundary = Some(finding);
            // Imports the change adds across a forbidden direction. A graph
            // that cannot answer reports `unavailable` and lets the push
            // through; a violation it saw, or a change it cannot check
            // because of the change itself (`unknown`), refuses.
            let mut imports =
                measure_import_boundary(&main_root, &boundary_base, &head, size_policy, &[])
                    .map_err(|error| {
                        refused(format!(
                            "could not read the exemptions for [review.boundaries] in error mode: \
                     {error}; nothing was pushed"
                        ))
                    })?;
            if imports
                .as_ref()
                .is_some_and(|finding| finding.needs_exemption())
                && !boundaries.exempt_labels.is_empty()
                && let Some(labels) = read_branch_pull_request_labels(
                    &main_root,
                    &target.display_slug,
                    &session.branch,
                    self.recorded_open_pull_request(session_id, &target.display_slug),
                )
            {
                // Same as the group check: read the pull request's labels only
                // on the refusal path, so the common push pays for no read.
                // The graph answer is kept; only the exemptions are redone.
                if let Ok(evidence) = boundary_evidence(&main_root, &boundary_base, &head, &labels)
                {
                    imports = imports.map(|finding| finding.with_exemptions(boundaries, &evidence));
                }
            }
            if let Some(finding) = imports.as_ref().filter(|f| f.refuses_in_error_mode()) {
                return Err(refused(format!(
                    "{}\nNothing was pushed.",
                    finding.refusal_message(boundaries)
                )));
            }
            measured_imports = imports;
        }
        // `[review.file_rules]`, on by default: every push, `--pr` or not,
        // refuses a blocking violation, after the
        // opt-in `[review]` checks above, before anything is pushed.
        let file_rules_base = self.file_rules_base(session_id, &default);
        let file_rules = crate::file_rules::enforce_before_push(
            &main_root,
            &file_rules_base,
            &head,
            policy.as_deref(),
        )
        .map_err(refused)?;
        let new_commits = self.repo_handle().commits_not_on_remotes(&head)?.len();
        let uncommitted = session_worktree
            .is_dir()
            .then(|| GitRepo::discover(session_worktree).ok())
            .flatten()
            .and_then(|worktree| worktree.uncommitted_summary().ok())
            .unwrap_or_default();
        let recorded = self.store().meta_get(&pushed_oid_key(session_id))?;
        let repo = self.repo_handle();

        // A plain push when the remote only moves forward: Git itself refuses
        // anything else. A rewritten branch (rebase, amend) needs a lease, and
        // the lease is only ever against an oid this broker recorded pushing
        // for this session -- never one merely seen in a fetch, which could be
        // someone else's work under the same name. "Recorded" is the oid the
        // last `broker push` stored, or one a succeeded journaled push of this
        // session sent to this branch on this remote (`broker advanced git`).
        // Which applies is decided against the tip the remote is believed to
        // hold, and re-checked under the push lock against the tip it holds.
        let believed_tip = match known_tip {
            Some(tip) => tip,
            None => believed_remote_tip(repo, recorded.as_deref(), tracking.as_deref()),
        };
        let path = self.push_path(
            session_id,
            &session.branch,
            &default.remote,
            &target.coordination_key,
            &head,
            recorded.as_deref(),
            believed_tip.as_deref(),
        )?;
        crate::phase_telemetry::add(path.counter(), std::time::Duration::ZERO);
        let fast_forward = path == PushPath::FastForward;
        let (args, effect) = if fast_forward {
            // The strict spelling holds only this branch's lane (and its one
            // tracking ref), so pushes of different session branches do not
            // queue behind each other. A repository whose configuration
            // cannot prove that footprint keeps the repository-wide spelling;
            // the coordinated operation journals why (`narrow_lane_unavailable_reason`).
            let strict = crate::operations::strict_push_args(&default.remote, &head, &branch_ref);
            let args = if crate::operations::session_branch_push_lane(
                self.main_root(),
                session_worktree,
                &strict,
            )
            .is_ok()
            {
                strict
            } else {
                vec![
                    "push".to_string(),
                    default.remote.clone(),
                    format!("{head}:{branch_ref}"),
                ]
            };
            (args, OperationEffect::Write)
        } else if let Some(pushed) = path.lease() {
            (
                vec![
                    "push".to_string(),
                    format!("--force-with-lease={branch_ref}:{pushed}"),
                    default.remote.clone(),
                    format!("{head}:{branch_ref}"),
                ],
                OperationEffect::Destructive,
            )
        } else {
            // `push_path` refuses every tip it can neither fast-forward nor
            // lease, so this is unreachable; refusing keeps it harmless.
            return Err(foreign_remote_tip_refusal(
                session_id,
                &session.branch,
                &default.remote,
                believed_tip.as_deref().unwrap_or_default(),
            ));
        };
        phase_timings_ms.insert(
            "push_preflight".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();
        let push_command = CoordinatedCommand {
            session_id,
            provider: OperationProvider::Git,
            repository: None,
            resolved_target: Some(target.clone()),
            scope: Some(format!("session-push:{branch_ref}")),
            declared_effect: Some(effect),
            // The lease is the confirmation: it can only replace this
            // session's own last push, on this session's own branch.
            destructive_confirmed: effect == OperationEffect::Destructive,
            cross_session: None,
            ref_write_acknowledged: false,
            authorization_reason: Some(format!("repository policy {SESSION_PUSH_POLICY_KEY}")),
            args,
        };
        // What the push lock's remote read saw, when it no longer allows the
        // path chosen above. Git did not run; the caller decides again.
        let moved_tip = std::cell::RefCell::new(None::<Option<String>>);
        // What that read saw, reported with the push.
        let observed_tip = std::cell::RefCell::new(None::<Option<String>>);
        let check_repo = GitRepo::discover(&main_root)?;
        let tip_check: &dyn Fn(Option<&str>) -> Result<(), String> = &|observed| {
            *observed_tip.borrow_mut() = Some(observed.map(str::to_owned));
            if path.holds(&check_repo, &head, observed) {
                return Ok(());
            }
            *moved_tip.borrow_mut() = Some(observed.map(str::to_owned));
            Err(format!(
                "remote branch {} is at {}, not where broker push decided to push against; \
                 nothing was pushed",
                session.branch,
                observed.unwrap_or("nothing")
            ))
        };
        let push = self.run_coordinated_session_push(
            push_command,
            session_worktree,
            push_operation_wait(),
            observe_default.then_some(remote_default_ref.as_str()),
            (branch_ref.as_str(), tip_check),
        );
        if let Some(tip) = moved_tip.borrow_mut().take() {
            return Ok(PushAttempt::RemoteTipMoved {
                remote: default.remote,
                tip,
            });
        }
        // Git's own check is the last line: the remote moved after the lock's
        // read (or before an outside-the-lock hook dry run), outside the
        // broker. Read what it holds instead of relaying the raw rejection,
        // and decide again against it.
        let rejected = match &push {
            Ok(push) => {
                !push.ok()
                    && (remote_tip_rejection(&push.stderr) || remote_tip_rejection(&push.stdout))
            }
            Err(error) => remote_tip_rejection(&error.to_string()),
        };
        if rejected {
            crate::phase_telemetry::add("push_remote_tip_rejected", std::time::Duration::ZERO);
            return match self
                .repo_handle()
                .remote_ref_oids(&default.remote, std::slice::from_ref(&branch_ref))
            {
                Ok(tips) => Ok(PushAttempt::RemoteTipMoved {
                    tip: tips.get(&branch_ref).cloned().flatten(),
                    remote: default.remote,
                }),
                Err(error) => Err(refused(format!(
                    "Git refused the push because remote branch {}/{} is no longer where \
                     broker push expected it, and reading where it is failed ({error}); \
                     nothing was pushed. {}",
                    default.remote,
                    session.branch,
                    remote_tip_next_steps(
                        session_id,
                        &session.branch,
                        &default.remote,
                        "FETCH_HEAD"
                    ),
                ))),
            };
        }
        let push = push?;
        if !push.ok() {
            return Err(operation_failure("push", &push));
        }
        let pre_push_observation = observed_tip.borrow_mut().take();
        let pushed_refs = push.pushed_refs.clone();
        self.store().meta_set(&pushed_oid_key(session_id), &head)?;
        // Sessions stacked on this one learn that their parent moved.
        self.note_stack_children_after_push(session_id, &head);
        phase_timings_ms.insert(
            "push_git".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();

        let mut pr = if let Some(policy) = pr_open_as {
            Some(self.open_session_pull_request(
                &session,
                &default,
                &target.display_slug,
                &head,
                policy.open_as,
                stacked_base.as_ref(),
                &main_root,
            )?)
        } else {
            None
        };
        // The review run on push needs the open pull request even when this
        // push did not ask to open one. Looked up after the overlap check,
        // whose fresh open-PR listing usually names it already.
        let pr_lookup_for_review = pr_open_as.is_none()
            && crate::ReviewPolicy::load(&main_root).is_ok_and(|policy| policy.run_on_push);

        // Association happens only after --pr confirms this session's PR.
        // A push that already succeeded must not become an error if watching fails.
        let (pr_watch_id, pr_watch_note) = match (pr_open_as, pr.as_ref()) {
            (Some(policy), Some(pr)) if policy.watch_on_start => {
                match self.ensure_session_pull_request_watch(
                    session_id,
                    &target.display_slug,
                    pr.number,
                    &crate::GithubCliPullRequestWatchProvider,
                    crate::clock::epoch_ms(),
                ) {
                    Ok(id) => (Some(id), None),
                    Err(error) => (
                        None,
                        Some(format!(
                            "push succeeded, but automatic PR watch was not established: {error}; \
                         retry broker push --session {session_id} --pr"
                        )),
                    ),
                }
            }
            _ => (None, None),
        };

        phase_timings_ms.insert(
            "push_pr_and_watch".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();

        // Advisory and best-effort, like the overlap check below: the default
        // branch moved under this session whenever another PR merged, and
        // that is only visible after fetching it. When the push's own remote
        // read showed the remote default branch exactly where the tracking
        // ref is, there is nothing to fetch. Otherwise, unless that read
        // proved it moved, a fetch any broker command made within the last
        // minute is reused, except with `--pr`, whose size measurement should
        // see the current default branch.
        let fetched_by_freshening =
            crate::session_freshen::fetched_by_freshening(&default.tracking_ref);
        let proof = if observe_default && !fetched_by_freshening {
            let _span = crate::phase_telemetry::span("default_branch_unmoved_check");
            let tracking_oid = self.repo_handle().resolve_ref(&default.tracking_ref);
            default_branch_proof(
                push.remote_default_observation.as_ref(),
                &remote_default_ref,
                tracking_oid.as_deref(),
            )
        } else {
            DefaultBranchProof::Unavailable
        };
        let reused_fetch_age_ms = match proof {
            // Freshening fetched moments ago in this command: that is this
            // push's fetch, so it is neither repeated nor reported as reused.
            _ if fetched_by_freshening => {
                crate::phase_telemetry::add(
                    "default_branch_fetch_shared_with_freshening",
                    std::time::Duration::ZERO,
                );
                None
            }
            DefaultBranchProof::Unmoved { read_started_at_ms } => {
                crate::phase_telemetry::add(
                    "default_branch_fetch_skipped_unmoved",
                    std::time::Duration::ZERO,
                );
                self.record_default_branch_unmoved(&default, read_started_at_ms);
                Some(
                    crate::clock::epoch_ms()
                        .saturating_sub(read_started_at_ms)
                        .max(0),
                )
            }
            DefaultBranchProof::Moved => None,
            DefaultBranchProof::Unavailable if open_pr => None,
            DefaultBranchProof::Unavailable => {
                let reused = self.reusable_default_branch_fetch_age_ms(&default);
                if reused.is_some() {
                    crate::phase_telemetry::add(
                        "default_branch_fetch_reused",
                        std::time::Duration::ZERO,
                    );
                }
                reused
            }
        };
        let skipped_unmoved = matches!(proof, DefaultBranchProof::Unmoved { .. });
        let (default_branch, default_branch_note, _) =
            if fetched_by_freshening || reused_fetch_age_ms.is_some() {
                self.measure_default_branch(session_id, &session.branch, &default, &head, None)
            } else {
                self.fetch_and_measure_default_branch(
                    session_id,
                    &session.branch,
                    &default,
                    Some(&target),
                    &head,
                    &main_root,
                )
            };

        phase_timings_ms.insert(
            "push_default_branch".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let phase_started = std::time::Instant::now();

        // Advisory and best-effort: a listing or diff that cannot be read
        // degrades to "unknown" and never fails a push that already happened.
        let (overlap, listed_pr) = self.check_pr_overlaps_for_push(
            session_id,
            &session.branch,
            &head,
            &target.display_slug,
            &main_root,
            crate::clock::epoch_ms(),
        );

        phase_timings_ms.insert(
            "push_overlap".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        let mut pr_lookup_listing_age_seconds = None;
        if pr_lookup_for_review {
            let _span = crate::phase_telemetry::span("push_pr_lookup");
            pr = match listed_pr {
                Some(listed) => {
                    crate::phase_telemetry::add("push_pr_lookup_reused", std::time::Duration::ZERO);
                    pr_lookup_listing_age_seconds = Some(listing_age_seconds(
                        listed.listed_at_ms,
                        crate::clock::epoch_ms(),
                    ));
                    Some(SessionPullRequest {
                        url: listed.url,
                        number: listed.number,
                        state: "OPEN".into(),
                        created: false,
                        ci_skips_drafts: false,
                        draft: listed.draft,
                    })
                }
                // A failed lookup only means no review runs; the push
                // already happened.
                None => self
                    .find_session_pull_request(
                        session_id,
                        &target.display_slug,
                        &session.branch,
                        &main_root,
                    )
                    .ok()
                    .flatten(),
            };
        }
        let phase_started = std::time::Instant::now();
        let payload = serde_json::json!({
            "session_id": session_id,
            "branch": session.branch,
            "oid": head,
            "pr_url": pr.as_ref().map(|pr| pr.url.clone()),
        })
        .to_string();
        {
            let _span = crate::phase_telemetry::span("push_finalization_event");
            self.store().append_event(
                crate::events::BROKER_SESSION_PUSHED,
                Some(session_id),
                Some(&payload),
            )?;
        }
        if open_pr {
            let mut event = crate::audit::NewBrokerEvent::new(
                crate::audit::BrokerStage::PrPush,
                if pr.is_some() {
                    crate::audit::BrokerOutcome::Ok
                } else {
                    crate::audit::BrokerOutcome::Error
                },
                i64::try_from(push_started.elapsed().as_millis()).unwrap_or(i64::MAX),
            );
            event.session_id = Some(session_id);
            event.base_target_sha = Some(default.commit.clone());
            event.head_commit_sha = Some(head.clone());
            event.metadata = serde_json::json!({
                "pr_number": pr.as_ref().map(|pull_request| pull_request.number),
                "pr_url": pr.as_ref().map(|pull_request| pull_request.url.as_str()),
                "pr_mode": "session",
            });
            crate::warn_unrecorded(
                "record pull request push telemetry",
                self.store().record_broker_event(&main_root, event),
            );
        }

        let pr_size = if open_pr {
            review_size_policy.as_ref().and_then(|policy| {
                measure_pr_size(&main_root, &default.tracking_ref, &head, policy).ok()
            })
        } else {
            None
        };
        let boundary = if open_pr {
            measured_boundary.or_else(|| {
                let _span = crate::phase_telemetry::span("review_boundary_warning_measure");
                review_size_policy.as_ref().and_then(|policy| {
                    measure_boundary(&main_root, &boundary_base, &head, policy, &[])
                        .ok()
                        .flatten()
                })
            })
        } else {
            None
        };
        let boundary_imports = if open_pr {
            measured_imports.or_else(|| {
                let _span = crate::phase_telemetry::span("review_boundary_warning_measure");
                review_size_policy.as_ref().and_then(|policy| {
                    measure_import_boundary(&main_root, &boundary_base, &head, policy, &[])
                        .ok()
                        .flatten()
                })
            })
        } else {
            None
        };
        let duplicate_work = {
            let _span = crate::phase_telemetry::span("push_finalization_duplicate_work");
            self.duplicate_work_for(&session)
        };
        phase_timings_ms.insert(
            "push_finalization".into(),
            phase_started.elapsed().as_millis() as u64,
        );
        Ok(PushAttempt::Pushed(Box::new(SessionPushReport {
            session_id,
            branch: session.branch,
            remote: default.remote,
            pushed_oid: head,
            previous_remote_oid: believed_tip,
            pre_push_remote_observed: pre_push_observation.is_some(),
            pre_push_remote_oid: pre_push_observation.flatten(),
            pushed_refs,
            commits_pushed: u32::try_from(new_commits).unwrap_or(u32::MAX),
            uncommitted_files: u32::try_from(uncommitted.len()).unwrap_or(u32::MAX),
            uncommitted: UncommittedCounts::from(&uncommitted),
            pr,
            pr_watch_id,
            pr_watch_note,
            pr_overlaps: overlap.overlaps,
            pr_overlaps_unknown: overlap.unknown_prs,
            pr_overlap_listing_unavailable: overlap.listing_unavailable,
            duplicate_work,
            default_branch,
            default_branch_note,
            default_branch_fetch_age_seconds: reused_fetch_age_ms
                .map(|age_ms| u64::try_from(age_ms / 1000).unwrap_or(0)),
            pr_lookup_listing_age_seconds,
            default_branch_fetch_skipped_unmoved: skipped_unmoved,
            pr_size,
            boundary,
            boundary_imports,
            file_rules,
            review_run: None,
            proof_run: None,
            freshened: None,
            phase_timings_ms,
            repository: target.display_slug.clone(),
        })))
    }
}
