//! The sweep itself.

use super::*;

impl Broker {
    pub(in super::super) fn sweep_artifacts_autonomously_with_deadlines(
        &mut self,
        policy: &RetentionPolicy,
        scope: ArtifactSweepScope,
        discovery_deadline_override: Option<Instant>,
        removal_deadline_override: Option<Instant>,
        checkout_cleanup_deadline_override: Option<Instant>,
        discovery_entry_budget: usize,
    ) -> Result<(ArtifactSweepOutcome, usize), BrokerOpError> {
        let main_root = self.main_root().to_path_buf();
        let now = now_ms();
        let (budget_ms, urgency) = {
            let _span = crate::phase_telemetry::span("artifact_sweep_budget_probe");
            self.artifact_sweep_budget(policy, scope)
        };
        // Below gate headroom, freeing space is the priority: lift the
        // unattended rate limit for this pass (priority stays lowered and the
        // memory/load back-off stays on). No-op without an installed pacer.
        unattended_pacing::set_disk_pressure(
            urgency == crate::disk_headroom::SweepUrgency::Pressured,
        );
        // The total pass budget still covers both lanes. General sweeps reserve
        // a bounded tail for whole-checkout cleanup so cache discovery cannot
        // consume the entire foreground budget first.
        let budget_started_at = Instant::now();
        note_artifact_sweep_lane(ArtifactSweepLane::Ran);
        if scope == ArtifactSweepScope::Inline
            && self.inline_artifact_sweep_is_spaced(policy, now, urgency)?
            && policy.artifact_sweep_budget_ms != 0
        {
            note_artifact_sweep_lane(ArtifactSweepLane::Spaced);
            return Ok((ArtifactSweepOutcome::no_work(true, None), 0));
        }
        if policy.artifact_sweep_budget_ms == 0 {
            note_artifact_sweep_lane(ArtifactSweepLane::Disabled);
            if scope_runs_checkout_cleanup(scope) {
                // The cache lane can be disabled while session retirement is
                // still enabled. Its single-row zero-timeout CAS can enqueue
                // without waiting behind the cache worker's lifecycle lock.
                crate::warn_unrecorded(
                    "enqueue bounded session-retirement request",
                    self.request_session_retirement_if_due(policy, scope),
                );
            }
            return Ok((ArtifactSweepOutcome::no_work(true, None), 0));
        }
        let namespace = self.ensure_artifact_sweep_namespace()?;
        let closed_session_id = match scope {
            ArtifactSweepScope::ClosedSession(session_id) => Some(session_id),
            ArtifactSweepScope::Inline
            | ArtifactSweepScope::Drain
            | ArtifactSweepScope::FinishDrain
            | ArtifactSweepScope::AutomaticContinuation => None,
        };
        // Avoid reading cleanup policy on broker opens whose inline pass is
        // already spaced out. The original start still anchors the total cap.
        let cleanup_policy_snapshot = crate::AutoCleanupPolicy::load(self.main_root()).ok();
        let auto_remove_enabled = scope_runs_checkout_cleanup(scope)
            && cleanup_policy_snapshot
                .as_ref()
                .is_some_and(|policy| policy.auto_remove);
        let ignored_directory_policy = cleanup_policy_snapshot
            .as_ref()
            .filter(|policy| policy.ignored_directory_sweep && !policy.strict)
            .cloned();
        let checkout_cleanup_reserve =
            foreground_checkout_cleanup_reserve(budget_ms, scope, auto_remove_enabled);
        let deadlines = artifact_sweep_deadlines(
            budget_started_at,
            budget_ms,
            checkout_cleanup_reserve,
            discovery_deadline_override,
            removal_deadline_override,
            checkout_cleanup_deadline_override,
        );
        let discovery_deadline = deadlines.discovery;
        let removal_deadline = deadlines.removal;
        let checkout_cleanup_deadline = deadlines.checkout_cleanup;
        let deadline = discovery_deadline.min(removal_deadline);
        // This is one zero-timeout CAS row update. It is counted inside the
        // existing sweep budget and can be admitted while another worker owns
        // GcLock for cache work.
        let session_retirement_request = match self.request_session_retirement_if_due(policy, scope)
        {
            Ok(request) => request,
            Err(error) => {
                crate::warn_unrecorded(
                    "enqueue bounded session-retirement request",
                    Err::<(), _>(error),
                );
                None
            }
        };
        if !crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root()) {
            // Strict mode pauses the artifact lane without consuming its pending
            // generation. Ignored-free checkouts may still satisfy their own
            // cleanup policy, under the same bounded lock/proof discipline.
            note_artifact_sweep_lane(ArtifactSweepLane::PausedByStrictCleanup);
            let auto_cleanup = if scope_runs_checkout_cleanup(scope) {
                if let Ok(_lock) = GcLock::acquire(self.main_root()) {
                    let report =
                        self.auto_remove_disposable_checkouts(Some(checkout_cleanup_deadline))?;
                    self.persist_auto_checkout_cleanup_request(scope, &report)?;
                    if report.retirement_deferred_reasons.is_empty()
                        && let Some(request_generation) = session_retirement_request
                    {
                        crate::warn_unrecorded(
                            "complete abandoned-session retirement request",
                            self.complete_session_retirement_request(request_generation),
                        );
                    }
                    if scope == ArtifactSweepScope::Inline {
                        self.artifact_sweep_meta_set(
                            ARTIFACT_SWEEP_PROGRESS_KEY,
                            &now.to_string(),
                        )?;
                    }
                    Some(report)
                } else {
                    None
                }
            } else {
                None
            };
            let outcome = ArtifactSweepOutcome::no_work(false, auto_cleanup);
            self.record_last_artifact_sweep_report(now, scope, &outcome);
            return Ok((outcome, 0));
        }
        // A concurrent GC owns the artifact namespace; skip rather than race.
        let Ok(_lock) = GcLock::acquire(&main_root) else {
            note_artifact_sweep_lane(ArtifactSweepLane::GcLockHeld);
            crate::phase_telemetry::add("artifact_sweep_gc_lock_held", Duration::ZERO);
            if closed_session_id.is_some() {
                // A just-closed session's build output is due now, under
                // `artifact_reclaim_days`, not when the closed-worktree grace
                // lets its checkout go. The pages below are the same for every
                // scope, so a durable request for another lap covers it: the
                // lock holder (normally the detached worker) re-reads the
                // request after its current lap, and any later broker open
                // admits a worker for it.
                crate::phase_telemetry::add(
                    "closed_session_artifact_reclaim_deferred_gc_locked",
                    Duration::ZERO,
                );
                crate::warn_unrecorded(
                    "request a sweep lap for build output deferred by a held GC lock",
                    self.persist_artifact_sweep_recovery_request(),
                );
            }
            return Ok((
                ArtifactSweepOutcome::no_work(
                    // An explicit sweep did not inspect the namespace and
                    // must remain retryable while another GC owns its lock.
                    closed_session_id.is_none()
                        && !matches!(
                            scope,
                            ArtifactSweepScope::AutomaticContinuation | ArtifactSweepScope::Drain
                        ),
                    None,
                ),
                0,
            ));
        };
        let live_sessions = self.store().live_sessions()?;
        let live = live_sessions
            .iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let live_worktrees = live_sessions
            .iter()
            .map(|session| PathBuf::from(&session.worktree_path))
            .collect::<Vec<_>>();
        let mut closed_cohort_index_failed = false;
        let closed_cohort_index_unresolved = if ignored_directory_policy.is_some() {
            let cohort_scan = {
                let _span = crate::phase_telemetry::span("artifact_sweep_cohort_scan");
                self.advance_cleanup_cohort_scan(Some(discovery_deadline))?
            };
            match cohort_scan {
                Some(state) if state.complete => {
                    closed_cohort_index_failed = state.unresolved_rows > 0;
                    state.unresolved_rows
                }
                Some(state) => {
                    closed_cohort_index_failed = true;
                    state.unresolved_rows
                }
                None => {
                    closed_cohort_index_failed = true;
                    0
                }
            }
        } else {
            0
        };
        let mut preparation_entries_reclaimed = 0usize;
        let mut preparation_cache_bytes_reclaimed = 0u64;
        let mut preparation_bytes_accounting_complete = true;
        let mut scan_completed = !closed_cohort_index_failed;
        if closed_session_id.is_none() {
            // Cache roots are shared across repositories and clones, while the
            // selected worktree roots belong to this repository. Recover
            // witnessed rotations from independently validated bindings, but
            // do not infer a complete cache consumer set from this repo alone.
            let storage_context = self.storage_context().clone();
            let mut cache_bindings = Vec::new();
            let mut bindings_fully_enumerated = true;
            {
                let _span = crate::phase_telemetry::span("artifact_sweep_cache_bindings");
                match storage_context.preparation_cache_root_binding() {
                    Ok(Some(binding)) => cache_bindings.push(binding),
                    Ok(None) => {}
                    Err(_) => bindings_fully_enumerated = false,
                }
                match self.worktree_volume_preparation_cache_root_bindings() {
                    Ok(bindings) => cache_bindings.extend(bindings),
                    Err(_) => bindings_fully_enumerated = false,
                }
            }
            cache_bindings.sort_by(|left, right| left.path.cmp(&right.path));
            cache_bindings.dedup_by(|left, right| left.path == right.path);
            let preparation_recovery_span =
                crate::phase_telemetry::span("artifact_sweep_cache_recovery");
            let preparation_sweep = match storage_context.host_resource_db_path.as_deref() {
                Some(resource_db_path) => {
                    crate::storage::recover_preparation_caches_for_bindings(
                        &cache_bindings,
                        resource_db_path,
                        deadline,
                        bindings_fully_enumerated,
                    )
                }
                None => crate::storage::PreparationCacheSweepReport {
                    entries_removed: 0,
                    bytes_reclaimed: 0,
                    filesystem_entries_reclaimed: 0,
                    complete: false,
                    coverage_deferral: Some(
                        crate::storage::PreparationCacheCoverageDeferral::CacheBindingsNotFullyEnumerated,
                    ),
                },
            };
            drop(preparation_recovery_span);
            preparation_entries_reclaimed = preparation_sweep.filesystem_entries_reclaimed;
            preparation_cache_bytes_reclaimed = preparation_sweep.bytes_reclaimed;
            preparation_bytes_accounting_complete = preparation_sweep.complete;
            scan_completed &= preparation_sweep.complete;
            if preparation_sweep.entries_removed > 0 {
                let payload = serde_json::json!({
                    "entries": preparation_sweep.entries_removed,
                    "bytes": preparation_sweep.bytes_reclaimed,
                    "urgency": format!("{urgency:?}"),
                    "complete": preparation_sweep.complete,
                })
                .to_string();
                self.store().append_event(
                    crate::events::BROKER_GC_PREPARATION_SWEPT,
                    None,
                    Some(&payload),
                )?;
            }
        }
        let mut removed = Vec::new();
        let mut entries_reclaimed = preparation_entries_reclaimed;
        let mut direct_allowance_ends = None;
        let mut observed_logical_file_bytes = 0u64;
        let mut bytes_accounting_complete = preparation_bytes_accounting_complete;
        let mut eligible_worktree_seen = false;
        let cursor = self
            .artifact_sweep_meta_get(ARTIFACT_SWEEP_CURSOR_KEY)?
            .and_then(|value| value.parse::<i64>().ok())
            .unwrap_or(0);
        let mut last_visited = cursor;
        let mut pages = ClosedSessionPages::new(cursor, closed_session_id);
        let mut sessions = std::collections::VecDeque::new();
        let interrupted_value = self.artifact_sweep_meta_get(ARTIFACT_SWEEP_INTERRUPTED_KEY)?;
        let mut interrupted_paths_valid = true;
        let mut blocked_interrupted_paths = Vec::<BlockedInterruptedPath>::new();
        if closed_cohort_index_failed {
            blocked_interrupted_paths.push(BlockedInterruptedPath {
                path: None,
                reason: if closed_cohort_index_unresolved > 0 {
                    "closed_checkout_path_resolution_unavailable"
                } else {
                    "closed_checkout_cohort_index_unavailable"
                },
            });
        }
        let mut interrupted_paths = match decode_interrupted_paths(interrupted_value.as_deref()) {
            Ok(paths) => paths,
            Err(()) => {
                // Preserve malformed or over-cap state as a durable blocker.
                // Do not delete new trees while we cannot prove the queue has
                // room to remember a partial removal.
                interrupted_paths_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "queue_invalid_or_oversized",
                });
                Vec::new()
            }
        };
        let ignored_directory_queue_value =
            self.artifact_sweep_meta_get(ARTIFACT_SWEEP_IGNORED_DIR_INTERRUPTED_KEY)?;
        let mut ignored_directory_queue_valid = true;
        let mut ignored_directory_paths = match decode_interrupted_ignored_directories(
            ignored_directory_queue_value.as_deref(),
        ) {
            Ok(paths) => paths,
            Err(()) => {
                ignored_directory_queue_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "ignored_directory_queue_invalid_or_oversized",
                });
                Vec::new()
            }
        };
        if ignored_directory_queue_valid {
            let previous_paths = ignored_directory_paths.clone();
            let unavailable = prune_absent_interrupted_paths(&mut ignored_directory_paths);
            if !unavailable.is_empty() {
                scan_completed = false;
                blocked_interrupted_paths.extend(unavailable.into_iter().map(|path| {
                    BlockedInterruptedPath {
                        path: Some(path),
                        reason: "ignored_directory_metadata_unavailable",
                    }
                }));
            }
            if ignored_directory_paths != previous_paths
                && !persist_interrupted_ignored_directories(
                    self.store(),
                    &namespace,
                    &ignored_directory_paths,
                )?
            {
                ignored_directory_queue_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "ignored_directory_queue_update_unavailable",
                });
            }
        }
        if !ignored_directory_paths.is_empty() && ignored_directory_policy.is_none() {
            scan_completed = false;
            blocked_interrupted_paths.extend(ignored_directory_paths.iter().map(|path| {
                BlockedInterruptedPath {
                    path: Some(path.clone()),
                    reason: "ignored_directory_sweep_disabled",
                }
            }));
        }
        let mut revoked_interrupted_paths = Vec::<RevokedInterruptedPath>::new();
        if interrupted_paths_valid {
            // A queued path containing `..` can never be a deletion witness.
            // Retire it before checking liveness or touching the referenced
            // filesystem path, so a malformed marker cannot poison recovery
            // while its session remains open.
            let structurally_revoked = interrupted_paths
                .iter()
                .filter(|path| has_parent_dir_component(Path::new(path)))
                .cloned()
                .collect::<Vec<_>>();
            if !structurally_revoked.is_empty() {
                let mut updated_paths = interrupted_paths.clone();
                updated_paths.retain(|path| !structurally_revoked.contains(path));
                if persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                    interrupted_paths = updated_paths;
                    revoked_interrupted_paths.extend(structurally_revoked.into_iter().map(
                        |path| RevokedInterruptedPath {
                            path,
                            reason: "unsafe_path_components",
                            canonical_path: None,
                        },
                    ));
                } else {
                    interrupted_paths_valid = false;
                    scan_completed = false;
                    blocked_interrupted_paths.extend(structurally_revoked.into_iter().map(
                        |path| BlockedInterruptedPath {
                            path: Some(path),
                            reason: "queue_update_unavailable",
                        },
                    ));
                }
            }
        }
        if interrupted_paths_valid {
            let previous_paths = interrupted_paths.clone();
            let unavailable = prune_absent_interrupted_paths(&mut interrupted_paths);
            if !unavailable.is_empty() {
                scan_completed = false;
                blocked_interrupted_paths.extend(unavailable.into_iter().map(|path| {
                    BlockedInterruptedPath {
                        path: Some(path),
                        reason: "metadata_unavailable",
                    }
                }));
            }
            if interrupted_paths != previous_paths
                && !persist_interrupted_paths(self.store(), &namespace, &interrupted_paths)?
            {
                interrupted_paths_valid = false;
                scan_completed = false;
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: None,
                    reason: "queue_update_unavailable",
                });
            }
        }
        blocked_interrupted_paths.extend(
            interrupted_paths
                .iter()
                .filter(|path| {
                    let path = Path::new(path);
                    live_worktrees.iter().any(|root| path.starts_with(root))
                })
                .map(|path| BlockedInterruptedPath {
                    path: Some(path.clone()),
                    reason: "live_session",
                }),
        );
        // Resolved once: per session it cost a path resolution for every live
        // checkout, most of a pass over a long history. The removal below asks
        // again under the lifecycle claim.
        let live_canonical = canonical_worktrees(&live_worktrees);
        let mut visited_any = false;
        let mut lap_exhausted = false;
        loop {
            // Checked before the session is taken, so the cursor names the
            // last session actually visited and the next pass starts here.
            // The first session is always visited: a budget spent before the
            // loop must still buy ground, or a backlog never converges.
            if visited_any && check_deadline(Some(discovery_deadline)) {
                scan_completed = false;
                break;
            }
            if sessions.is_empty() {
                let _span = crate::phase_telemetry::span("artifact_sweep_session_page");
                sessions.extend(pages.next_page(self.store())?);
            }
            let Some(session) = sessions.pop_front() else {
                // The pages ran out: no budget stopped this walk.
                lap_exhausted = true;
                break;
            };
            crate::phase_telemetry::add("artifact_sweep_sessions_visited", Duration::ZERO);
            visited_any = true;
            last_visited = session.id;
            let mut session_scan_complete = true;
            let root = PathBuf::from(&session.worktree_path);
            if live.contains(&session.id) {
                continue;
            }
            let closed_at = session.closed_at.unwrap_or(session.updated_at);
            if days_between(now, closed_at) < policy.artifact_reclaim_days {
                continue;
            }
            let sheltered = overlaps_canonical_worktrees(&root, &live_canonical);
            if sheltered {
                blocked_interrupted_paths.push(BlockedInterruptedPath {
                    path: Some(root.to_string_lossy().into_owned()),
                    reason: "live_session",
                });
                // Retention is a deferral, not completion: revisit this
                // closed checkout after its live alias releases ownership.
                scan_completed = false;
                continue;
            }
            let expected_ignored_cohort = if ignored_directory_policy.is_some() {
                let cohort = if closed_cohort_index_failed {
                    None
                } else {
                    let _span = crate::phase_telemetry::span("artifact_sweep_cohort_lookup");
                    self.closed_artifact_checkout_cohort_for_session(
                        session.id,
                        &root,
                        Some(discovery_deadline),
                    )?
                };
                if cohort
                    .as_ref()
                    .is_some_and(|cohort| cohort.owner_session_id() != session.id)
                {
                    // The canonical group is processed once at its spawned
                    // owner row, regardless of how many closed aliases name it.
                    continue;
                }
                cohort
            } else {
                None
            };
            match std::fs::symlink_metadata(&root) {
                Ok(metadata) if metadata.file_type().is_dir() => {}
                Ok(_) => {
                    // A present non-directory root may be a replacement or a
                    // symlink. Keep interrupted intent and never follow it.
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "worktree_root_replaced",
                    });
                    scan_completed = false;
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    // An absent worktree proves its queued descendants are
                    // absent too. Retire only those intents; no replacement
                    // path is opened or removed.
                    let mut sweep_writer = ScopedArtifactSweepWriter {
                        store: self.store(),
                        namespace: &namespace,
                    };
                    if !revoke_interrupted_paths_under_root(
                        &mut sweep_writer,
                        &mut interrupted_paths,
                        &mut interrupted_paths_valid,
                        &root,
                        "worktree_root_absent",
                        &mut revoked_interrupted_paths,
                        &mut blocked_interrupted_paths,
                    )? {
                        scan_completed = false;
                    }
                    continue;
                }
                Err(_) => {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "worktree_metadata_unavailable",
                    });
                    scan_completed = false;
                    continue;
                }
            }
            // A reused checkout keeps one row per session that held it. The
            // removal below only ever acts for a retained (`closed`) row, so
            // walking the folder for a row already cleaned cannot end in one:
            // the retained row gets its own visit. An interrupted removal
            // under the folder is still judged, and so is the opt-in ignored
            // directory sweep, which acts for a whole cohort.
            if session.cleanup_state == crate::SessionCleanupState::Cleaned
                && ignored_directory_policy.is_none()
                && interrupted_paths_valid
                && !interrupted_paths
                    .iter()
                    .any(|path| Path::new(path.as_str()).starts_with(&root))
            {
                crate::phase_telemetry::add("artifact_sweep_cleaned_row_skipped", Duration::ZERO);
                continue;
            }
            let ownership = {
                let _span = crate::phase_telemetry::span("artifact_sweep_ownership_proof");
                let _git_deadline = crate::git::limit_git_until(discovery_deadline);
                self.is_broker_owned_worktree_checked(&session, &root)
            };
            match ownership {
                Ok(true) => {}
                Ok(false) => {
                    let mut sweep_writer = ScopedArtifactSweepWriter {
                        store: self.store(),
                        namespace: &namespace,
                    };
                    if !revoke_interrupted_paths_under_root(
                        &mut sweep_writer,
                        &mut interrupted_paths,
                        &mut interrupted_paths_valid,
                        &root,
                        "worktree_ownership_revoked",
                        &mut revoked_interrupted_paths,
                        &mut blocked_interrupted_paths,
                    )? {
                        scan_completed = false;
                    }
                    continue;
                }
                Err(_) => {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "worktree_ownership_unavailable",
                    });
                    scan_completed = false;
                    continue;
                }
            }
            let checkout_result = {
                let _span = crate::phase_telemetry::span("artifact_sweep_git_discover");
                let _git_deadline = crate::git::limit_git_until(discovery_deadline);
                GitRepo::discover(&root)
            };
            let checkout = match checkout_result {
                Ok(checkout) => checkout,
                Err(_) => {
                    // Git discovery is part of the proof that the candidate
                    // belongs to this checkout. A timeout or any other
                    // failure leaves the session unclassified, so retain the
                    // unfinished pass, then let later sessions make progress.
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(root.to_string_lossy().into_owned()),
                        reason: "git_discovery_unavailable",
                    });
                    scan_completed = false;
                    continue;
                }
            };
            eligible_worktree_seen = true;
            let mut ignored_directory_discovery = None;
            let mut ignored_directory_candidates = BTreeSet::new();
            let mut ignored_directory_discovery_complete = true;
            if let Some(cleanup_policy) = ignored_directory_policy.as_ref() {
                let ignored_discovery_span =
                    crate::phase_telemetry::span("artifact_sweep_ignored_discovery");
                let ignored_discovery_result = discover_ignored_directory_roots_bounded(
                    &root,
                    &checkout,
                    &policy.artefact_directories,
                    discovery_deadline,
                    discovery_entry_budget,
                );
                drop(ignored_discovery_span);
                match ignored_discovery_result {
                    Ok(discovery) => {
                        ignored_directory_discovery_complete = discovery.complete;
                        if expected_ignored_cohort.is_some()
                            && ignored_directory_sweep_policy_allows_checkout(cleanup_policy, &root)
                        {
                            ignored_directory_candidates
                                .extend(discovery.generic_roots.iter().cloned());
                            for queued in &ignored_directory_paths {
                                let queued_path = PathBuf::from(queued);
                                if !queued_path.starts_with(&root) {
                                    continue;
                                }
                                let relative = repo_relative(&root, &queued_path);
                                if relative.as_deref().is_some_and(|relative| {
                                    ignored_listing_has_directory_root(&discovery.entries, relative)
                                }) {
                                    ignored_directory_candidates.insert(queued_path);
                                } else if std::fs::symlink_metadata(&queued_path).is_ok() {
                                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                                        path: Some(queued.clone()),
                                        reason: "ignored_directory_not_currently_opaque",
                                    });
                                    ignored_directory_discovery_complete = false;
                                }
                            }
                        } else if !discovery.generic_roots.is_empty() {
                            let reason = if expected_ignored_cohort.is_some() {
                                "checkout_pinned_by_cleanup_policy"
                            } else {
                                "closed_checkout_cohort_unavailable"
                            };
                            for path in &discovery.generic_roots {
                                blocked_interrupted_paths.push(BlockedInterruptedPath {
                                    path: Some(path.to_string_lossy().into_owned()),
                                    reason,
                                });
                            }
                            ignored_directory_discovery_complete = false;
                        }
                        ignored_directory_discovery = Some(discovery);
                    }
                    Err(()) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(root.to_string_lossy().into_owned()),
                            reason: "ignored_directory_listing_unavailable",
                        });
                        ignored_directory_discovery_complete = false;
                        session_scan_complete = false;
                    }
                }
            }
            let artifact_walk_span = crate::phase_telemetry::span("artifact_sweep_artifact_walk");
            let discovery = match ignored_directory_discovery.as_ref() {
                Some(ignored) => collect_artifact_dirs_bounded_with_opaque_ignored_roots(
                    &root,
                    &policy.artefact_directories,
                    &ignored.opaque_roots,
                    discovery_deadline,
                    discovery_entry_budget.saturating_sub(ignored.entries_examined),
                ),
                None if ignored_directory_policy.is_some() => BoundedArtifactDiscovery {
                    classified: Vec::new(),
                    complete: false,
                    entries_examined: 0,
                    depth_limited: false,
                },
                None => collect_artifact_dirs_bounded(
                    &root,
                    &policy.artefact_directories,
                    discovery_deadline,
                    discovery_entry_budget,
                ),
            };
            drop(artifact_walk_span);
            let discovery_complete = discovery.complete && ignored_directory_discovery_complete;
            let mut found = discovery.classified;
            // Interrupted trees are injected ahead of newly discovered caches:
            // after partial removal their original witness may be gone, but
            // their exact path remains safe to resume after fresh validation.
            let mut pending_in_worktree = Vec::new();
            let mut revoked_in_worktree = Vec::new();
            for path in interrupted_paths
                .iter()
                .map(|path| PathBuf::from(path.as_str()))
                .filter(|path| path.starts_with(&root))
            {
                match interrupted_tree_state(&root, &path, &policy.artefact_directories) {
                    InterruptedTreeState::Resume => pending_in_worktree.push(path),
                    InterruptedTreeState::Revoked(reason) => {
                        if interrupted_paths_valid {
                            let path = path.to_string_lossy().into_owned();
                            revoked_in_worktree.push(RevokedInterruptedPath {
                                canonical_path: std::fs::canonicalize(&path).ok(),
                                path,
                                reason,
                            });
                        } else {
                            blocked_interrupted_paths.push(BlockedInterruptedPath {
                                path: Some(path.to_string_lossy().into_owned()),
                                reason: "queue_unavailable_for_revocation",
                            });
                            session_scan_complete = false;
                        }
                    }
                    InterruptedTreeState::Blocked(reason) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason,
                        });
                        session_scan_complete = false;
                    }
                    InterruptedTreeState::Unavailable(reason) => {
                        // Without a trustworthy queue write, or when the
                        // filesystem cannot be inspected, preserve the marker
                        // and keep the pass incomplete.
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(path.to_string_lossy().into_owned()),
                            reason,
                        });
                        session_scan_complete = false;
                    }
                }
            }
            let revoked_targets = revoked_in_worktree
                .iter()
                .filter_map(|revoked| revoked.canonical_path.clone())
                .collect::<BTreeSet<_>>();
            let revoked_paths = revoked_in_worktree
                .iter()
                .map(|revoked| PathBuf::from(&revoked.path))
                .collect::<BTreeSet<_>>();
            if !revoked_in_worktree.is_empty() {
                let revoked_paths = revoked_in_worktree
                    .iter()
                    .map(|revoked| revoked.path.as_str())
                    .collect::<BTreeSet<_>>();
                let mut updated_paths = interrupted_paths.clone();
                updated_paths.retain(|path| !revoked_paths.contains(path.as_str()));
                if persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                    interrupted_paths = updated_paths;
                    revoked_interrupted_paths.extend(revoked_in_worktree);
                } else {
                    interrupted_paths_valid = false;
                    session_scan_complete = false;
                    blocked_interrupted_paths.extend(revoked_in_worktree.iter().map(|revoked| {
                        BlockedInterruptedPath {
                            path: Some(revoked.path.clone()),
                            reason: "queue_update_unavailable",
                        }
                    }));
                }
            }
            found.retain(|dir| !pending_in_worktree.contains(dir));
            found.retain(|dir| !revoked_paths.contains(dir));
            found.retain(|dir| {
                std::fs::canonicalize(dir)
                    .ok()
                    .is_none_or(|canonical| !revoked_targets.contains(&canonical))
            });
            if !pending_in_worktree.is_empty() {
                crate::phase_telemetry::add(
                    "artifact_sweep_interrupted_paths_resume_attempted",
                    Duration::ZERO,
                );
            }
            pending_in_worktree.extend(found);
            let mut found = pending_in_worktree;
            if !ignored_directory_candidates.is_empty() {
                found.retain(|dir| {
                    !ignored_directory_candidates
                        .iter()
                        .any(|ignored_root| dir.starts_with(ignored_root))
                });
                if let Some(cleanup_policy) = ignored_directory_policy.as_ref() {
                    let _span = crate::phase_telemetry::span("artifact_sweep_ignored_reclaim");
                    let ignored_progress = self.reclaim_ignored_directory_roots_under_claims(
                        &root,
                        expected_ignored_cohort.as_ref(),
                        &ignored_directory_candidates,
                        &namespace,
                        &mut ignored_directory_paths,
                        &mut ignored_directory_queue_valid,
                        cleanup_policy,
                        removal_deadline,
                        &mut blocked_interrupted_paths,
                        &mut removed,
                    )?;
                    entries_reclaimed =
                        entries_reclaimed.saturating_add(ignored_progress.entries_reclaimed);
                    observed_logical_file_bytes = observed_logical_file_bytes
                        .saturating_add(ignored_progress.observed_logical_file_bytes);
                    bytes_accounting_complete &= ignored_progress.bytes_accounting_complete;
                    if !ignored_progress.complete {
                        session_scan_complete = false;
                    }
                }
            }
            for dir in found {
                let Some(relative) = repo_relative(&root, &dir) else {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir.to_string_lossy().into_owned()),
                        reason: "path_not_repository_relative",
                    });
                    session_scan_complete = false;
                    continue;
                };
                let ignored = {
                    let _span = crate::phase_telemetry::span("artifact_sweep_git_ignore_check");
                    let _git_deadline = crate::git::limit_git_until(discovery_deadline);
                    checkout.path_is_ignored_checked(&relative)
                };
                let ignored = match ignored {
                    Ok(ignored) => ignored,
                    Err(_) => {
                        // A Git failure (including a shorter configured Git
                        // timeout) leaves this candidate unclassified. Do not
                        // advance the recovery generation on that basis.
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir.to_string_lossy().into_owned()),
                            reason: "git_ignore_check_unavailable",
                        });
                        session_scan_complete = false;
                        break;
                    }
                };
                let dir_key = dir.to_string_lossy().into_owned();
                let resuming = interrupted_paths.iter().any(|path| path == &dir_key);
                if !ignored {
                    if resuming {
                        if interrupted_paths_valid {
                            let mut updated_paths = interrupted_paths.clone();
                            updated_paths.retain(|path| path != &dir_key);
                            if persist_interrupted_paths(self.store(), &namespace, &updated_paths)?
                            {
                                interrupted_paths = updated_paths;
                                revoked_interrupted_paths.push(RevokedInterruptedPath {
                                    canonical_path: std::fs::canonicalize(&dir).ok(),
                                    path: dir_key,
                                    reason: "no_longer_git_ignored",
                                });
                            } else {
                                interrupted_paths_valid = false;
                                blocked_interrupted_paths.push(BlockedInterruptedPath {
                                    path: Some(dir_key),
                                    reason: "queue_update_unavailable",
                                });
                                session_scan_complete = false;
                            }
                        } else {
                            session_scan_complete = false;
                        }
                    }
                    continue;
                }
                if !interrupted_paths_valid {
                    session_scan_complete = false;
                    continue;
                }
                // A strict-policy switch revokes automatic deletion, including
                // resuming a previously authorized partial artifact removal.
                if !crate::AutoCleanupPolicy::artifact_sweep_allowed(self.main_root()) {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "cleanup_policy_requires_manual_removal",
                    });
                    session_scan_complete = false;
                    continue;
                }
                // These earlier checks remain the cleanup authority. The
                // reclaimer is an additional exclusion for cooperating B1
                // producers; unknown markers and unsupported targets retain
                // the cache. Check both sides of its bounded filesystem work
                // so it cannot start deletion after the sweep budget expires.
                if check_deadline(Some(removal_deadline)) {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "removal_budget_expired_before_admission",
                    });
                    session_scan_complete = false;
                    continue;
                }
                let _lifecycle_claim = match self.try_claim_worktree_lifecycle("gc") {
                    Ok(Some(claim)) => claim,
                    Ok(None) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "worktree_lifecycle_contended",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                    Err(_) => {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "worktree_lifecycle_unavailable",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                };
                let current_session = self.store().session(session.id)?;
                if !current_session.status.is_closed()
                    || current_session.cleanup_state != crate::SessionCleanupState::Closed
                    || current_session.worktree_path != session.worktree_path
                    || current_session.branch != session.branch
                    || current_session.origin != session.origin
                    || current_session.updated_at != session.updated_at
                {
                    // A row that was not retained when the pass read it stays
                    // so; only a change during the pass is worth a retry soon.
                    let reason = if session.cleanup_state == crate::SessionCleanupState::Closed {
                        "closed_checkout_session_changed"
                    } else {
                        "closed_checkout_not_retained"
                    };
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason,
                    });
                    session_scan_complete = false;
                    continue;
                }
                let owned = {
                    let _git_deadline = crate::git::limit_git_until(removal_deadline);
                    self.is_broker_owned_worktree_checked(&current_session, &root)
                };
                if !matches!(owned, Ok(true))
                    || self
                        .refuse_live_checkout_until(session.id, &root, removal_deadline)
                        .is_err()
                {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "closed_checkout_ownership_or_live_alias_changed",
                    });
                    session_scan_complete = false;
                    continue;
                }
                let artifact_use_reclaimer =
                    match crate::file_lock::artifact_use::try_artifact_use_reclaimer(
                        &main_root, &root,
                    ) {
                        Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(
                            reclaimer,
                        )) => reclaimer,
                        Ok(crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(
                            block,
                        )) => {
                            let reason = match block {
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::Contended => {
                                "artifact_use_contended"
                            }
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                                ..
                            } => "artifact_use_unknown_producer",
                            crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                                "artifact_use_protocol_unavailable"
                            }
                        };
                            blocked_interrupted_paths.push(BlockedInterruptedPath {
                                path: Some(dir_key),
                                reason,
                            });
                            session_scan_complete = false;
                            continue;
                        }
                        Err(_) => {
                            blocked_interrupted_paths.push(BlockedInterruptedPath {
                                path: Some(dir_key),
                                reason: "artifact_use_inventory_unavailable",
                            });
                            session_scan_complete = false;
                            continue;
                        }
                    };
                if check_deadline(Some(removal_deadline)) {
                    blocked_interrupted_paths.push(BlockedInterruptedPath {
                        path: Some(dir_key),
                        reason: "removal_budget_expired_after_admission",
                    });
                    session_scan_complete = false;
                    drop(artifact_use_reclaimer);
                    continue;
                }
                // Keep the exclusive reservation alive through the durable
                // interrupted-path update below, then release it before the
                // next checkout key is considered.
                let _artifact_use_reclaimer = artifact_use_reclaimer;
                if !resuming {
                    let mut updated_paths = interrupted_paths.clone();
                    updated_paths.push(dir_key.clone());
                    if encode_interrupted_paths(&updated_paths).is_none() {
                        // The queue is deliberately finite. Leave this cache
                        // intact and let a later pass retry after older paths
                        // have completed; never unlink without a recovery key.
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "queue_capacity_exceeded",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                    if !persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "queue_update_unavailable",
                        });
                        session_scan_complete = false;
                        continue;
                    }
                    interrupted_paths = updated_paths;
                }
                let deferrable =
                    artifact_witness_for_with_extras(&dir, &policy.artefact_directories)
                        .and_then(ArtifactWitness::deferrable_entry);
                let mut before_mutation = || {
                    #[cfg(test)]
                    {
                        tests::before_gc_artifact_removal_mutation(&dir)
                    }
                    #[cfg(not(test))]
                    {
                        Ok(())
                    }
                };
                let mut remove_until = |tree_deadline: Instant| {
                    remove_condemned_tree_with_progress_and_observed_file_bytes_and_guard(
                        &dir,
                        deferrable,
                        Some(tree_deadline),
                        &mut before_mutation,
                    )
                };
                let direct_deadline =
                    direct_removal_deadline(scope, removal_deadline, &mut direct_allowance_ends);
                let mut removal_result = remove_until(direct_deadline);
                if direct_deadline < removal_deadline
                    && let Ok((TreeRemoval::Interrupted, count, bytes)) = &removal_result
                {
                    let (count, bytes) = (*count, *bytes);
                    removal_result = if self.move_closed_session_cache_to_trash(
                        &current_session,
                        &root,
                        &relative,
                    ) {
                        Ok((TreeRemoval::Complete, count, bytes))
                    } else {
                        remove_until(removal_deadline).map(|(state, more, more_bytes)| {
                            (
                                state,
                                count.saturating_add(more),
                                bytes.saturating_add(more_bytes),
                            )
                        })
                    };
                }
                match removal_result {
                    Ok((TreeRemoval::Complete, count, bytes)) => {
                        entries_reclaimed = entries_reclaimed.saturating_add(count);
                        observed_logical_file_bytes =
                            observed_logical_file_bytes.saturating_add(bytes);
                        let mut updated_paths = interrupted_paths.clone();
                        updated_paths.retain(|path| path != &dir_key);
                        match persist_interrupted_paths(self.store(), &namespace, &updated_paths) {
                            Ok(true) => interrupted_paths = updated_paths,
                            Ok(false) | Err(_) => {
                                // The cache is gone, but retain the old queue
                                // entry and retry its absence proof next time.
                                blocked_interrupted_paths.push(BlockedInterruptedPath {
                                    path: Some(dir_key.clone()),
                                    reason: "queue_update_unavailable",
                                });
                                session_scan_complete = false;
                            }
                        }
                        removed.push(dir_key);
                    }
                    // The path was durably queued before any unlink. The next
                    // pass will retry it even if removal consumed its witness.
                    Ok((TreeRemoval::Interrupted, count, bytes)) => {
                        entries_reclaimed = entries_reclaimed.saturating_add(count);
                        observed_logical_file_bytes =
                            observed_logical_file_bytes.saturating_add(bytes);
                        session_scan_complete = false;
                    }
                    Err(error) => {
                        entries_reclaimed =
                            entries_reclaimed.saturating_add(error.entries_reclaimed);
                        bytes_accounting_complete = false;
                        blocked_interrupted_paths.push(BlockedInterruptedPath {
                            path: Some(dir_key),
                            reason: "removal_unavailable",
                        });
                        session_scan_complete = false;
                    }
                }
                // A busy host deleter slot ends the pass too: the next pass
                // retries after the worker's short gap instead of each
                // directory waiting for the slot under the GC lock.
                if check_deadline(Some(discovery_deadline))
                    || check_deadline(Some(removal_deadline))
                    || unattended_pacing::host_deleter_busy_this_pass()
                {
                    session_scan_complete = false;
                    break;
                }
            }
            if !discovery_complete {
                // This worktree is not fully classified. Keep the pass
                // explicitly incomplete, but rotate beyond it so a broad
                // early session cannot starve every later closed session.
                session_scan_complete = false;
            }
            if !session_scan_complete {
                scan_completed = false;
            }
        }
        // A remembered path outside every known session root no longer has
        // broker deletion authority. Retire just that marker; never follow or
        // remove the external path itself. Include live roots so a cache that
        // became active remains queued for a later closed-session pass.
        if interrupted_paths_valid && !interrupted_paths.is_empty() {
            let known_worktrees = self
                .store()
                .session_worktree_paths()?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            let outside_managed_worktrees = interrupted_paths
                .iter()
                .filter(|path| {
                    let path = Path::new(path);
                    !known_worktrees.iter().any(|root| path.starts_with(root))
                })
                .cloned()
                .collect::<BTreeSet<_>>();
            if !outside_managed_worktrees.is_empty() {
                let mut updated_paths = interrupted_paths.clone();
                updated_paths.retain(|path| !outside_managed_worktrees.contains(path));
                if persist_interrupted_paths(self.store(), &namespace, &updated_paths)? {
                    interrupted_paths = updated_paths;
                    revoked_interrupted_paths.extend(outside_managed_worktrees.into_iter().map(
                        |path| RevokedInterruptedPath {
                            path,
                            reason: "outside_managed_worktrees",
                            canonical_path: None,
                        },
                    ));
                } else {
                    interrupted_paths_valid = false;
                    scan_completed = false;
                    blocked_interrupted_paths.extend(outside_managed_worktrees.iter().map(
                        |path| BlockedInterruptedPath {
                            path: Some(path.clone()),
                            reason: "queue_update_unavailable",
                        },
                    ));
                }
            }
        }
        if ignored_directory_queue_valid && !ignored_directory_paths.is_empty() {
            let known_worktrees = self
                .store()
                .session_worktree_paths()?
                .into_iter()
                .map(PathBuf::from)
                .collect::<Vec<_>>();
            let outside_managed_worktrees = ignored_directory_paths
                .iter()
                .filter(|path| {
                    let path = Path::new(path);
                    !known_worktrees.iter().any(|root| path.starts_with(root))
                })
                .cloned()
                .collect::<BTreeSet<_>>();
            if !outside_managed_worktrees.is_empty() {
                let mut updated_paths = ignored_directory_paths.clone();
                updated_paths.retain(|path| !outside_managed_worktrees.contains(path));
                if persist_interrupted_ignored_directories(
                    self.store(),
                    &namespace,
                    &updated_paths,
                )? {
                    ignored_directory_paths = updated_paths;
                    revoked_interrupted_paths.extend(outside_managed_worktrees.into_iter().map(
                        |path| RevokedInterruptedPath {
                            path,
                            reason: "outside_managed_worktrees",
                            canonical_path: None,
                        },
                    ));
                } else {
                    ignored_directory_queue_valid = false;
                    scan_completed = false;
                    blocked_interrupted_paths.extend(outside_managed_worktrees.iter().map(
                        |path| BlockedInterruptedPath {
                            path: Some(path.clone()),
                            reason: "ignored_directory_queue_update_unavailable",
                        },
                    ));
                }
            }
        }
        if !ignored_directory_paths.is_empty() {
            scan_completed = false;
        }
        if ignored_directory_queue_valid
            && !persist_interrupted_ignored_directories(
                self.store(),
                &namespace,
                &ignored_directory_paths,
            )?
        {
            scan_completed = false;
        }
        if !interrupted_paths.is_empty() {
            // A full directory lap is not complete while a path remains
            // blocked or incompletely removed, including a path from a
            // session not visited in this bounded pass.
            scan_completed = false;
        }
        if interrupted_paths_valid
            && !persist_interrupted_paths(self.store(), &namespace, &interrupted_paths)?
        {
            scan_completed = false;
        }
        // Only a completed lap consumes the cadence window. Incomplete work
        // keeps the durable request/cursor pending; inline spacing limits how
        // often ordinary broker opens retry a blocked path.
        if let Some(session_id) = closed_session_id {
            if !scan_completed {
                // Retry this session first on the next ordinary broker open.
                self.artifact_sweep_meta_set(
                    ARTIFACT_SWEEP_CURSOR_KEY,
                    &session_id.saturating_sub(1).to_string(),
                )?;
                // The cursor jumped: the worker's lap starts over from here.
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_EMPTY_LAP_KEY, "")?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, "0")?;
            }
        } else {
            if eligible_worktree_seen && scan_completed {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_STAMP_KEY, &now.to_string())?;
            }
            // A finished lap starts the next one from the top; an interrupted pass
            // remembers where it stopped so the next one advances instead of
            // re-walking what it already cleared, and when, so broker opens
            // space their continuations instead of each paying a budget.
            if scan_completed {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, "0")?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, "0")?;
            } else {
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_CURSOR_KEY, &last_visited.to_string())?;
                self.artifact_sweep_meta_set(ARTIFACT_SWEEP_PROGRESS_KEY, &now.to_string())?;
            }
        }
        blocked_interrupted_paths.sort_by(|left, right| {
            left.path
                .cmp(&right.path)
                .then_with(|| left.reason.cmp(right.reason))
        });
        blocked_interrupted_paths.dedup();
        let blocker_summary = summarize_artifact_sweep_blockers(&blocked_interrupted_paths);
        let omitted_blocked_diagnostics = blocker_summary.omitted_examples > 0;
        let mut blocked = blocker_summary
            .examples
            .iter()
            .map(|blocked| {
                serde_json::json!({
                    "path": blocked.path,
                    "reason": blocked.reason,
                })
            })
            .collect::<Vec<_>>();
        if omitted_blocked_diagnostics {
            blocked.push(serde_json::json!({
                "path": null,
                "reason": "additional_blockers_omitted",
            }));
        }
        let blocked_json = serde_json::Value::Array(blocked.clone()).to_string();
        let blocked_state = if blocked_interrupted_paths.is_empty() {
            String::new()
        } else {
            blocked_json.clone()
        };
        let previous_blocked_state =
            self.artifact_sweep_meta_get(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY)?;
        let blocked_state_changed =
            previous_blocked_state.as_deref().unwrap_or("") != blocked_state;
        if !removed.is_empty() || !revoked_interrupted_paths.is_empty() || blocked_state_changed {
            let mut revoked_interrupted_paths = revoked_interrupted_paths;
            revoked_interrupted_paths.sort_by(|left, right| {
                left.path
                    .cmp(&right.path)
                    .then_with(|| left.reason.cmp(right.reason))
            });
            revoked_interrupted_paths.dedup();
            let revoked = revoked_interrupted_paths
                .iter()
                .map(|revoked| {
                    serde_json::json!({
                        "path": bounded_artifact_diagnostic_path(&revoked.path),
                        "reason": revoked.reason,
                    })
                })
                .collect::<Vec<_>>();
            let payload = serde_json::json!({
                "directories": removed.len(),
                "idle_days": policy.artifact_reclaim_days,
                "closed_session_directories": removed.len(),
                "idle_open_session_directories": 0,
                "idle_session_artifact_hours": policy.idle_session_artifact_hours,
                "complete": scan_completed,
                "revoked_interrupted_paths": revoked,
                "blocked_interrupted_paths": blocked,
            })
            .to_string();
            self.store().append_event(
                crate::events::BROKER_GC_ARTIFACTS_SWEPT,
                None,
                Some(&payload),
            )?;
        }
        if blocked_state_changed {
            self.artifact_sweep_meta_set(ARTIFACT_SWEEP_BLOCKED_PATHS_KEY, &blocked_state)?;
        }
        // Whole checkouts go after their caches, under the same lock and
        // budget, and only on the general sweep: the targeted pass after a
        // close is about one session's build output (#588). Its failure must
        // not stop the sweep any more than the sweep's may stop a command.
        let auto_cleanup = if closed_session_id.is_none() && scope_runs_checkout_cleanup(scope) {
            let checkout_cleanup_span =
                crate::phase_telemetry::span("artifact_sweep_checkout_cleanup");
            let cleanup_result =
                self.auto_remove_disposable_checkouts(Some(checkout_cleanup_deadline));
            drop(checkout_cleanup_span);
            match cleanup_result {
                Ok(report) => {
                    // This runs under the sweep's GC lock. A detached cleanup
                    // pass holds that same lock through generation completion,
                    // so an ordinary deferral cannot race a stale completion.
                    crate::warn_unrecorded(
                        "persist deferred automatic checkout cleanup request",
                        self.persist_auto_checkout_cleanup_request(scope, &report),
                    );
                    if report.retirement_deferred_reasons.is_empty()
                        && let Some(request_generation) = session_retirement_request
                    {
                        crate::warn_unrecorded(
                            "complete abandoned-session retirement request",
                            self.complete_session_retirement_request(request_generation),
                        );
                    }
                    Some(report)
                }
                Err(error) => {
                    crate::warn_unrecorded(
                        "run bounded automatic checkout cleanup",
                        Err::<(), _>(error),
                    );
                    None
                }
            }
        } else {
            None
        };
        let outcome = ArtifactSweepOutcome {
            directories_reclaimed: removed.len(),
            entries_reclaimed,
            observed_logical_file_bytes,
            preparation_cache_bytes_reclaimed,
            bytes_accounting_complete,
            blockers: blocker_summary,
            complete: scan_completed,
            auto_cleanup,
            lap_exhausted: lap_exhausted && !scan_completed,
        };
        if lap_exhausted && !scan_completed {
            crate::phase_telemetry::add("artifact_sweep_lap_exhausted_incomplete", Duration::ZERO);
            // Interrupted removals still queued after every session was
            // examined, and the blockers that held them back.
            for _ in 0..interrupted_paths.len().min(1_000) {
                crate::phase_telemetry::add(
                    "artifact_sweep_interrupted_paths_still_queued",
                    Duration::ZERO,
                );
            }
        }
        self.record_last_artifact_sweep_report(now, scope, &outcome);
        Ok((outcome, entries_reclaimed))
    }
}
