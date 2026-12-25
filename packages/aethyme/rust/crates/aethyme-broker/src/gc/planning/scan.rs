//! The plan itself.

use super::*;

impl Broker {
    pub(in super::super) fn gc_plan_scanned_until_scope(
        &mut self,
        scan: crate::SizeScan,
        include_active_gate_cache: bool,
        deadline: Option<std::time::Instant>,
        exclude_orphans: bool,
    ) -> Result<GcPlan, BrokerOpError> {
        let _git_deadline = deadline.map(crate::git::limit_git_until);
        // The budget is cooperative: loops and stage boundaries check it, but
        // an in-flight SQLite query or filesystem syscall cannot be cancelled
        // by this deadline and may finish after it.
        let evaluated_at = now_ms();
        let age_anchor_ms = utc_day_floor_ms(evaluated_at);
        let main_root = self.main_root().to_path_buf();
        // Each step below has its own span: `broker status` spent most of its
        // `retention` phase in this plan with only part of it attributed.
        let step = crate::phase_telemetry::span("gc_plan_retention_policy");
        let retention_config = load_retention_policy_report(&main_root)?;
        drop(step);
        let policy = retention_config.policy;
        let retention_config_warnings = retention_config.warnings;
        let exposure_cutoff = cutoff(age_anchor_ms, policy.publication_exposure_days);
        let step = crate::phase_telemetry::span("gc_plan_cleanup_inventory");
        let (cleanup, cleanup_size_records_complete) = match deadline {
            Some(deadline) => self.cleanup_plan_scanned_until(scan, deadline)?,
            None => (self.cleanup_plan_scanned(scan)?, true),
        };
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_store_reads");
        let mut deferred_checks = Vec::new();
        if !cleanup_size_records_complete {
            deferred_checks.push("cleanup_size_records".into());
        }
        if cleanup.eligibility_not_inspected_count > 0 {
            deferred_checks.push("cleanup_eligibility".into());
        }
        let sessions = if deadline_expired(deadline) {
            deferred_checks.push("closed_sessions".into());
            BTreeMap::new()
        } else {
            self.store()
                .cleaned_sessions()?
                .into_iter()
                .map(|session| (session.id, session))
                .collect::<BTreeMap<_, _>>()
        };
        let mut rows = if deadline_expired(deadline) {
            deferred_checks.push("gc_rows".into());
            Vec::new()
        } else if deadline.is_some() {
            self.store().gc_row_candidates_for_health(
                cutoff(age_anchor_ms, policy.terminal_events_days),
                cutoff(age_anchor_ms, policy.gate_results_days),
                cutoff(age_anchor_ms, policy.terminal_merge_queue_days),
            )?
        } else {
            self.store().gc_row_candidates(
                cutoff(age_anchor_ms, policy.terminal_events_days),
                cutoff(age_anchor_ms, policy.gate_results_days),
                cutoff(age_anchor_ms, policy.terminal_merge_queue_days),
            )?
        };
        let checkpoint_pin_releases = if deadline_expired(deadline) {
            deferred_checks.push("checkpoint_pins".into());
            Vec::new()
        } else {
            self.store().gc_checkpoint_pin_candidates()?
        };
        let live_sessions = if deadline_expired(deadline) {
            deferred_checks.push("live_sessions".into());
            Vec::new()
        } else {
            self.store().live_sessions()?
        };
        let advisories = if deadline_expired(deadline) {
            deferred_checks.push("advisories".into());
            Vec::new()
        } else {
            self.store().advisories(false)?
        };
        let exposures = if deadline_expired(deadline) {
            deferred_checks.push("entry_path_exposures".into());
            Vec::new()
        } else {
            self.store().outstanding_entry_path_exposures()?
        };
        let operations = if deadline_expired(deadline) {
            deferred_checks.push("coordinated_operations".into());
            Vec::new()
        } else {
            self.store().gc_unresolved_operations()?
        };
        drop(step);
        let publication_exposure_expiries = exposures
            .iter()
            .filter(|exposure| exposure.created_at < exposure_cutoff)
            .map(|exposure| GcPublicationExposureExpiry {
                exposure_id: exposure.id,
                queue_entry_id: exposure.queue_entry_id,
                created_at: exposure.created_at,
                age_days: days_between(age_anchor_ms, exposure.created_at),
                reason: format!(
                    "publication exposure exceeded the {} day retention policy; explicit expiry does not claim publication was verified",
                    policy.publication_exposure_days
                ),
            })
            .collect::<Vec<_>>();
        let mut blockers = Vec::new();
        let mut blocked_worktree_bytes = BTreeMap::<(String, Option<i64>), u64>::new();
        for pin in &checkpoint_pin_releases {
            blockers.push(GcBlocker {
                kind: "accepted_checkpoint".into(),
                id: Some(pin.queue_entry_id),
                reason: format!("session {}: {}", pin.session_id, pin.reason),
            });
        }
        for session in sessions.values() {
            if let Some(queue_entry_id) = session.accepted_queue_entry_id {
                if checkpoint_pin_releases
                    .iter()
                    .any(|pin| pin.session_id == session.id && pin.queue_entry_id == queue_entry_id)
                {
                    continue;
                }
                blockers.push(GcBlocker {
                    kind: "accepted_checkpoint".into(),
                    id: Some(queue_entry_id),
                    reason: format!(
                        "session {} still names this queue entry as accepted provenance",
                        session.id
                    ),
                });
            }
        }
        for session in &live_sessions {
            blockers.push(GcBlocker {
                kind: "live_session".into(),
                id: Some(session.id),
                reason: "live sessions and their rows are never aged out".into(),
            });
        }
        for advisory in &advisories {
            blockers.push(GcBlocker {
                kind: "outstanding_advisory".into(),
                id: Some(advisory.id),
                reason: "outstanding and acknowledged advisories remain authoritative".into(),
            });
        }
        for exposure in &exposures {
            blockers.push(GcBlocker {
                kind: "publication_exposure".into(),
                id: Some(exposure.id),
                reason: "publication has not been verified".into(),
            });
        }
        for operation in &operations {
            blockers.push(GcBlocker {
                kind: "unresolved_operation".into(),
                id: Some(operation.id),
                reason: "unresolved external outcome remains write-blocking".into(),
            });
        }

        let step = crate::phase_telemetry::span("gc_plan_gate_logs");
        let gate_root = main_root.join(".aethyme/logs/gates");
        let mut files = BTreeMap::<String, GcFileCandidate>::new();
        let mut retained_rows = Vec::with_capacity(rows.len());
        let mut gate_log_inventory_deferred = false;
        for row in rows.drain(..) {
            if deadline_expired(deadline) {
                gate_log_inventory_deferred = true;
                retained_rows.push(row);
                continue;
            }
            let Some(log) = row.gate_log_path.as_deref() else {
                retained_rows.push(row);
                continue;
            };
            let path = PathBuf::from(log);
            if !path.exists() {
                retained_rows.push(row);
                continue;
            }
            let metadata = match std::fs::symlink_metadata(&path) {
                Ok(metadata) => metadata,
                Err(error) => {
                    blockers.push(GcBlocker {
                        kind: "gate_log".into(),
                        id: Some(row.id),
                        reason: format!("cannot inspect gate log: {error}"),
                    });
                    continue;
                }
            };
            let Some(relative) = repo_relative(&main_root, &path) else {
                blockers.push(GcBlocker {
                    kind: "gate_log".into(),
                    id: Some(row.id),
                    reason: "gate result names a log outside the repository runtime directory"
                        .into(),
                });
                continue;
            };
            if !path.starts_with(&gate_root)
                || metadata.file_type().is_symlink()
                || !metadata.is_file()
            {
                blockers.push(GcBlocker {
                    kind: "gate_log".into(),
                    id: Some(row.id),
                    reason: format!("{relative} is not a regular broker-owned gate log"),
                });
                continue;
            }
            if let Some(file) = files.get_mut(&relative) {
                file.source_row_ids.push(row.id);
                retained_rows.push(row);
                continue;
            }
            let (before_sha256, bytes_before) = if deadline.is_some() {
                match sha256_file_until(&path, deadline) {
                    Ok(Some((digest, bytes))) => (digest, bytes),
                    Ok(None) => {
                        gate_log_inventory_deferred = true;
                        retained_rows.push(row);
                        continue;
                    }
                    Err(error) => {
                        blockers.push(GcBlocker {
                            kind: "gate_log".into(),
                            id: Some(row.id),
                            reason: format!(
                                "cannot read gate log for bounded health scan: {error}"
                            ),
                        });
                        gate_log_inventory_deferred = true;
                        retained_rows.push(row);
                        continue;
                    }
                }
            } else {
                let bytes = std::fs::read(&path).map_err(|source| crate::BrokerError::Io {
                    path: path.clone(),
                    source,
                })?;
                (sha256(&bytes), bytes.len() as u64)
            };
            files.insert(
                relative.clone(),
                GcFileCandidate {
                    path: relative,
                    action: GcFileAction::Delete,
                    before_sha256,
                    after_sha256: None,
                    bytes_before,
                    bytes_after: 0,
                    source_row_ids: vec![row.id],
                },
            );
            retained_rows.push(row);
        }
        rows = retained_rows;
        if gate_log_inventory_deferred {
            deferred_checks.push("gate_log_inventory".into());
        }
        drop(step);

        let step = crate::phase_telemetry::span("gc_plan_command_metrics");
        match metrics_rewrite(
            &main_root,
            cutoff(age_anchor_ms, policy.command_metrics_days),
            &mut blockers,
            deadline,
        )? {
            MetricsRewrite::Complete(Some(metrics)) => {
                files.insert(metrics.path.clone(), metrics);
            }
            MetricsRewrite::Complete(None) => {}
            MetricsRewrite::Deferred => deferred_checks.push("command_metrics".into()),
        }
        drop(step);

        let step = crate::phase_telemetry::span("gc_plan_worktree_blockers");
        let worktree_cutoff = cutoff(age_anchor_ms, policy.closed_worktrees_days);
        let live_worktrees = live_sessions
            .iter()
            .map(|session| PathBuf::from(&session.worktree_path))
            .collect::<Vec<_>>();
        let mut worktrees = Vec::new();
        for item in cleanup.worktrees.iter().cloned() {
            let Some(session) = sessions.get(&item.session_id) else {
                continue;
            };
            let closed_at = session.closed_at.unwrap_or(session.updated_at);
            let retained_bytes = item.estimated_bytes.unwrap_or(0);
            // A closed session's directory can be adopted again, by `start
            // --replace-stale` or by hand, which leaves this row naming a
            // checkout a live session is working in. Its cleanliness and
            // provenance then describe the live session's work, not this
            // one's, and no proof about a closed row authorizes removing it.
            if item.worktree_present
                && overlaps_live_worktree(Path::new(&item.worktree_path), &live_worktrees)
            {
                let blocker = GcBlocker {
                    kind: "live_worktree".into(),
                    id: Some(item.session_id),
                    reason: "the worktree is the checkout of a live session".into(),
                };
                blocked_worktree_bytes.insert((blocker.kind.clone(), blocker.id), retained_bytes);
                blockers.push(blocker);
                continue;
            }
            // Cleanup eligibility is the representation proof. Once it holds,
            // GC must schedule the same worktree regardless of its age; an
            // age gate here made `cleanup --all-cleaned` and `gc` disagree.
            // The one exception is a short grace period after a state-only
            // close: that close keeps the checkout on purpose, so GC waits
            // before second-guessing it. Explicit `finish cleanup` does not.
            if item.eligible()
                && item.worktree_present
                && policy.closed_worktree_in_grace(session, evaluated_at)
            {
                let blocker = GcBlocker {
                    kind: "closed_worktree_grace".into(),
                    id: Some(item.session_id),
                    reason: format!(
                        "closed less than the {} hour grace period ago; eligible afterwards: {}",
                        policy.closed_worktree_grace_hours, item.reason
                    ),
                };
                blocked_worktree_bytes.insert((blocker.kind.clone(), blocker.id), retained_bytes);
                blockers.push(blocker);
                continue;
            }
            if item.eligible() {
                worktrees.push(GcWorktreeCandidate {
                    session_id: item.session_id,
                    worktree_path: item.worktree_path,
                    worktree_present: item.worktree_present,
                    branch_ref: item.branch_ref,
                    branch_tip: item.branch_tip,
                    estimated_bytes: retained_bytes,
                    estimated_inodes: item.estimated_inodes,
                    closed_at,
                });
                continue;
            }
            // Without representation proof, the age policy is the first
            // bounded protection. Once that window has elapsed, retain the
            // more specific provenance blocker instead of ever scheduling
            // the contribution for whole-worktree removal.
            let blocker = if closed_at >= worktree_cutoff {
                GcBlocker {
                    kind: "retention_age".into(),
                    id: Some(item.session_id),
                    reason: format!(
                        "closed worktree is younger than the {} day policy; cleanup eligibility: {}",
                        policy.closed_worktrees_days, item.reason
                    ),
                }
            } else {
                GcBlocker {
                    kind: "unproven_contribution".into(),
                    id: Some(item.session_id),
                    reason: item.reason,
                }
            };
            blocked_worktree_bytes.insert((blocker.kind.clone(), blocker.id), retained_bytes);
            blockers.push(blocker);
        }

        // Adopted checkouts were never created by the broker, so neither
        // cleanup nor GC removes them; `cleanup_plan` skips them entirely.
        // Saying so is the whole of the lane: otherwise a closed adopted
        // checkout is disk nobody's arithmetic mentions.
        let canonical_main =
            std::fs::canonicalize(&main_root).unwrap_or_else(|_| main_root.clone());
        for session in sessions.values() {
            if session.origin != crate::SessionOrigin::Adopted
                || session.cleanup_state != crate::SessionCleanupState::Closed
                || session.cleanup_completed_at.is_some()
            {
                continue;
            }
            let path = Path::new(&session.worktree_path);
            if !is_real_directory(path)
                || std::fs::canonicalize(path).is_ok_and(|path| path == canonical_main)
                || overlaps_live_worktree(path, &live_worktrees)
            {
                continue;
            }
            blockers.push(GcBlocker {
                kind: "adopted_worktree".into(),
                id: Some(session.id),
                reason: format!(
                    "adopted checkout {} was not created by the broker and is never removed by GC",
                    session.worktree_path
                ),
            });
        }
        drop(step);

        let step = crate::phase_telemetry::span("gc_plan_artifact_candidates");
        let removed_sessions = worktrees
            .iter()
            .map(|worktree| worktree.session_id)
            .collect::<Vec<_>>();
        let ArtifactCandidates {
            candidates: mut artifacts,
            declined: declined_artifacts,
            not_scanned: artifact_worktrees_not_scanned,
        } = match deadline {
            Some(deadline) => self.artifact_candidates_within(
                age_anchor_ms,
                &policy,
                &cleanup.worktrees,
                &sessions,
                ArtifactExclusions {
                    already_removed: &removed_sessions,
                    live_worktrees: &live_worktrees,
                },
                scan,
                None,
                Some(deadline),
            ),
            None => self.artifact_candidates(
                age_anchor_ms,
                &policy,
                &cleanup.worktrees,
                &sessions,
                ArtifactExclusions {
                    already_removed: &removed_sessions,
                    live_worktrees: &live_worktrees,
                },
                scan,
            ),
        };
        if artifact_worktrees_not_scanned > 0 {
            deferred_checks.push("artifact_scan".into());
        }
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_orphan_roots");
        let (mut orphans, orphans_complete) = if exclude_orphans {
            blockers.push(GcBlocker {
                kind: "orphans_excluded".into(),
                id: None,
                reason: "orphan worktree roots are outside this plan and will not be removed"
                    .into(),
            });
            (Vec::new(), true)
        } else {
            self.orphan_candidates(age_anchor_ms, &policy, &mut blockers, scan, deadline)?
        };
        if !orphans_complete {
            deferred_checks.push("orphan_scan".into());
        }
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_recovery_archives");
        let (recovery_archives, recovery_archive_inventory, archives_complete) =
            self.recovery_archive_candidates(age_anchor_ms, &policy, scan, deadline)?;
        if !archives_complete {
            deferred_checks.push("recovery_archives".into());
        }
        drop(step);
        let step = crate::phase_telemetry::span("gc_plan_gate_cache");
        // Rooted at the per-user cache directory, not at any worktree: that
        // is why no total here ever counted it (#295).
        let (mut size_records, size_records_complete) = match deadline {
            Some(deadline) => {
                match crate::measurement::load_size_records_until(&main_root, deadline) {
                    Some(records) => (records, true),
                    None => (crate::measurement::SizeRecords::default(), false),
                }
            }
            None => (crate::measurement::load_size_records(&main_root), true),
        };
        let (gate_cache, gate_caches) = if !size_records_complete || deadline_expired(deadline) {
            deferred_checks.push("gate_cache_inventory".into());
            (None, Vec::new())
        } else {
            // A configuration that does not load names no key, which leaves
            // every kind to the most-recent-use fallback.
            let configured_keys = crate::gates::load_gates(&main_root)
                .map(|gates| {
                    gates
                        .into_iter()
                        .filter_map(|gate| gate.managed_cache.map(|cache| cache.key))
                        .collect()
                })
                .unwrap_or_default();
            let gate_storage = self.storage_context().gate_storage_locations();
            match crate::gate_cache_gc::location_in(&main_root, &gate_storage) {
                Some(location) => {
                    if let Some(deadline) = deadline {
                        let (inventory, candidates, complete) = crate::gate_cache_gc::inspect_until(
                            &main_root,
                            &location,
                            crate::gate_cache_gc::KeepRule {
                                budget_bytes: policy.gate_cache_bytes_budget,
                                include_active: include_active_gate_cache,
                                configured_keys: &configured_keys,
                            },
                            crate::gate_cache_gc::AgeReference {
                                evaluated_at,
                                age_anchor_ms,
                            },
                            scan,
                            &mut size_records,
                            deadline,
                        );
                        if complete {
                            (inventory, candidates)
                        } else {
                            deferred_checks.push("gate_cache_inventory".into());
                            (None, Vec::new())
                        }
                    } else {
                        let (inventory, candidates) = crate::gate_cache_gc::inspect(
                            &main_root,
                            &location,
                            crate::gate_cache_gc::KeepRule {
                                budget_bytes: policy.gate_cache_bytes_budget,
                                include_active: include_active_gate_cache,
                                configured_keys: &configured_keys,
                            },
                            crate::gate_cache_gc::AgeReference {
                                evaluated_at,
                                age_anchor_ms,
                            },
                            scan,
                            &mut size_records,
                        );
                        (Some(inventory), candidates)
                    }
                }
                None => {
                    if deadline.is_some() {
                        deferred_checks.push("gate_cache_inventory".into());
                    }
                    (None, Vec::new())
                }
            }
        };
        drop(step);
        // The host environment build cache, this repository's part (#1275).
        // Inventory has fixed entry and time caps; an expired pass defers it
        // like the gate cache.
        let step = crate::phase_telemetry::span("gc_plan_environment_cache");
        let (environment_cache, environment_caches) = if deadline_expired(deadline) {
            deferred_checks.push("environment_cache_inventory".into());
            (None, Vec::new())
        } else {
            match GitRepo::discover(&main_root) {
                Ok(repo) => crate::environments::cache::host_gc_inventory_in(
                    self.storage_context().host_state_dir.as_deref(),
                    &crate::gates::git_origin_fingerprint(&repo),
                    deadline,
                ),
                Err(_) => (None, Vec::new()),
            }
        };
        if environment_cache
            .as_ref()
            .is_some_and(|cache| cache.refusal_code.as_deref() == Some("deadline_exceeded"))
        {
            deferred_checks.push("environment_cache_inventory".into());
        }
        drop(step);
        if scan.measures() && size_records_complete {
            crate::warn_unrecorded(
                "record gate cache sizes",
                crate::measurement::save_size_records(&main_root, &size_records),
            );
        }

        rows.sort_by_key(|row| (row.kind, row.id));
        let mut files = files.into_values().collect::<Vec<_>>();
        files.sort_by(|left, right| left.path.cmp(&right.path));
        // Ordered below, once the budget is known: which rule applies is a
        // function of how much is retained, so it cannot be decided yet.
        worktrees.sort_by_key(|worktree| worktree.session_id);
        blockers.sort_by(|left, right| {
            (&left.kind, left.id, &left.reason).cmp(&(&right.kind, right.id, &right.reason))
        });
        blockers.dedup();
        let mut blocker_facts = BTreeMap::<(String, Option<i64>), (u64, i64)>::new();
        for pin in &checkpoint_pin_releases {
            blocker_facts.insert(
                ("accepted_checkpoint".into(), Some(pin.queue_entry_id)),
                (pin.estimated_bytes, pin.recorded_at),
            );
        }
        for session in &live_sessions {
            blocker_facts.insert(
                ("live_session".into(), Some(session.id)),
                (0, session.created_at),
            );
        }
        for advisory in &advisories {
            blocker_facts.insert(
                ("outstanding_advisory".into(), Some(advisory.id)),
                (0, advisory.created_at),
            );
        }
        for exposure in &exposures {
            let estimated_bytes = exposure
                .promotion_sha
                .len()
                .saturating_add(exposure.paths.iter().map(String::len).sum::<usize>())
                .saturating_add(96) as u64;
            blocker_facts.insert(
                ("publication_exposure".into(), Some(exposure.id)),
                (estimated_bytes, exposure.created_at),
            );
        }
        for operation in &operations {
            blocker_facts.insert(
                ("unresolved_operation".into(), Some(operation.id)),
                (0, operation.created_at),
            );
        }
        for ((kind, id), retained_bytes) in &blocked_worktree_bytes {
            if let Some(session_id) = id
                && let Some(session) = sessions.get(session_id)
            {
                blocker_facts.insert(
                    (kind.clone(), *id),
                    (
                        *retained_bytes,
                        session.closed_at.unwrap_or(session.updated_at),
                    ),
                );
            }
        }
        let mut grouped = BTreeMap::<String, (usize, u64, Option<(i64, Option<i64>)>)>::new();
        for blocker in &blockers {
            let (retained_bytes, recorded_at) = blocker_facts
                .get(&(blocker.kind.clone(), blocker.id))
                .copied()
                .unwrap_or((0, 0));
            let entry = grouped.entry(blocker.kind.clone()).or_default();
            entry.0 += 1;
            entry.1 = entry.1.saturating_add(retained_bytes);
            if recorded_at > 0 {
                let member = (recorded_at, blocker.id);
                entry.2 = Some(entry.2.map_or(member, |oldest| {
                    if member.0 < oldest.0 || (member.0 == oldest.0 && member.1 < oldest.1) {
                        member
                    } else {
                        oldest
                    }
                }));
            }
        }
        let mut blocker_summary = grouped
            .into_iter()
            .map(|(kind, (count, retained_bytes, oldest))| {
                let age_policy_days = match kind.as_str() {
                    "accepted_checkpoint" => Some(0),
                    "publication_exposure" => Some(policy.publication_exposure_days),
                    "retention_age" => Some(policy.closed_worktrees_days),
                    _ => None,
                };
                let oldest_id = oldest.and_then(|(_, id)| id);
                let oldest_recorded_at = oldest.map(|(recorded_at, _)| recorded_at);
                let oldest_age_days =
                    oldest_recorded_at.map(|recorded_at| days_between(age_anchor_ms, recorded_at));
                let age_exceeded = age_policy_days
                    .zip(oldest_age_days)
                    .is_some_and(|(policy_days, age_days)| age_days >= policy_days);
                GcBlockerSummary {
                    kind,
                    count,
                    retained_bytes,
                    oldest_id,
                    oldest_recorded_at,
                    oldest_age_days,
                    age_policy_days,
                    age_exceeded,
                }
            })
            .collect::<Vec<_>>();
        blocker_summary.sort_by(|left, right| {
            right
                .retained_bytes
                .cmp(&left.retained_bytes)
                .then_with(|| right.count.cmp(&left.count))
                .then_with(|| left.kind.cmp(&right.kind))
        });
        let mut worktree_blocker_summary = blocked_worktree_bytes
            .iter()
            .filter_map(|((kind, id), retained_bytes)| {
                let blocker = blockers
                    .iter()
                    .find(|blocker| blocker.kind == *kind && blocker.id == *id)?;
                Some((blocker.kind.clone(), *retained_bytes))
            })
            .fold(
                BTreeMap::<String, (usize, u64)>::new(),
                |mut summary, (kind, bytes)| {
                    let entry = summary.entry(kind).or_default();
                    entry.0 += 1;
                    entry.1 = entry.1.saturating_add(bytes);
                    summary
                },
            )
            .into_iter()
            .map(|(kind, (count, retained_bytes))| GcWorktreeBlockerSummary {
                kind,
                count,
                retained_bytes,
            })
            .collect::<Vec<_>>();
        worktree_blocker_summary.sort_by(|left, right| {
            right
                .retained_bytes
                .cmp(&left.retained_bytes)
                .then_with(|| left.kind.cmp(&right.kind))
        });
        let estimated_reclaimable_bytes = rows
            .iter()
            .map(|row| row.estimated_bytes)
            .chain(
                files
                    .iter()
                    .map(|file| file.bytes_before.saturating_sub(file.bytes_after)),
            )
            .chain(worktrees.iter().map(|worktree| worktree.estimated_bytes))
            .chain(artifacts.iter().map(|artifact| artifact.estimated_bytes))
            .chain(orphans.iter().map(|orphan| orphan.estimated_bytes))
            .chain(gate_caches.iter().map(|cache| cache.estimated_bytes))
            .chain(environment_caches.iter().map(|cache| cache.estimated_bytes))
            .fold(0_u64, u64::saturating_add);
        let estimated_build_output_reclaimable_bytes = artifacts
            .iter()
            .map(|artifact| artifact.estimated_bytes)
            .chain(gate_caches.iter().map(|cache| cache.estimated_bytes))
            .chain(environment_caches.iter().map(|cache| cache.estimated_bytes))
            .fold(0_u64, u64::saturating_add);
        let estimated_declined_artifact_bytes = declined_artifacts
            .iter()
            .map(|artifact| artifact.estimated_bytes)
            .fold(0_u64, u64::saturating_add);
        let estimated_reclaimable_inodes = sum_inode_estimates(
            worktrees
                .iter()
                .map(|worktree| worktree.estimated_inodes)
                .chain(artifacts.iter().map(|artifact| artifact.estimated_inodes))
                .chain(orphans.iter().map(|orphan| orphan.estimated_inodes))
                .chain(gate_caches.iter().map(|cache| cache.estimated_inodes))
                .chain(
                    environment_caches
                        .iter()
                        .map(|cache| cache.estimated_inodes),
                ),
        );
        let estimated_build_output_reclaimable_inodes = sum_inode_estimates(
            artifacts
                .iter()
                .map(|artifact| artifact.estimated_inodes)
                .chain(gate_caches.iter().map(|cache| cache.estimated_inodes))
                .chain(
                    environment_caches
                        .iter()
                        .map(|cache| cache.estimated_inodes),
                ),
        );
        let estimated_declined_artifact_inodes = sum_inode_estimates(
            declined_artifacts
                .iter()
                .map(|artifact| artifact.estimated_inodes),
        );
        // Retained bytes describe disk pressure, not authorized work: every
        // byte held by a retained worktree plus every orphaned host root.
        let estimated_retained_bytes = orphans
            .iter()
            .map(|orphan| orphan.estimated_bytes)
            .fold(cleanup.estimated_retained_bytes, u64::saturating_add);
        let estimated_retained_inodes = sum_inode_estimates(
            cleanup
                .worktrees
                .iter()
                .map(|worktree| worktree.estimated_inodes)
                .chain(orphans.iter().map(|orphan| orphan.estimated_inodes)),
        );
        // Blocked bytes compare like with like: only worktree-scoped totals.
        // Row and file candidates live in the repository runtime directory and
        // were never counted as retained, so subtracting them would understate
        // what policy is actually holding back.
        let worktree_scoped_reclaimable = worktrees
            .iter()
            .map(|worktree| worktree.estimated_bytes)
            .chain(artifacts.iter().map(|artifact| artifact.estimated_bytes))
            .chain(orphans.iter().map(|orphan| orphan.estimated_bytes))
            .fold(0_u64, u64::saturating_add);
        let estimated_blocked_bytes =
            estimated_retained_bytes.saturating_sub(worktree_scoped_reclaimable);
        let worktree_scoped_reclaimable_inodes = sum_inode_estimates(
            worktrees
                .iter()
                .map(|worktree| worktree.estimated_inodes)
                .chain(artifacts.iter().map(|artifact| artifact.estimated_inodes))
                .chain(orphans.iter().map(|orphan| orphan.estimated_inodes)),
        );
        let estimated_blocked_inodes = estimated_retained_inodes
            .zip(worktree_scoped_reclaimable_inodes)
            .map(|(retained, reclaimable)| retained.saturating_sub(reclaimable));

        // Being over budget now decides what a bounded `gc apply` spends its
        // time on, rather than only setting a flag somebody reads (#176).
        // `gc_apply_bounded` drains these lists in order and stops at its
        // deadline, so the front of the list is the part that is real.
        let policy_budget = policy.retained_bytes_budget;
        // Orphaned roots that were not sized are unknown bytes too, so they
        // count against the total's completeness exactly as unmeasured
        // worktrees do. Only `Over` is conclusive from a floor (#176).
        let unmeasured_directory_count =
            cleanup.unmeasured_worktree_count + if scan.measures() { 0 } else { orphans.len() };
        let retained_total = crate::MeasuredTotal {
            bytes: estimated_retained_bytes,
            measured: cleanup
                .worktrees
                .len()
                .saturating_sub(cleanup.unmeasured_worktree_count),
            unmeasured: unmeasured_directory_count,
            oldest_measured_at_ms: cleanup.sizes_measured_at_ms,
        };
        let mut budget_verdict = crate::budget_verdict(&retained_total, policy_budget);
        let reclaim_order =
            crate::reclaim_order::order_for(estimated_retained_bytes, policy_budget);
        crate::reclaim_order::sort_by_order(&mut worktrees, reclaim_order, |worktree| {
            crate::ReclaimRanking {
                id: worktree.session_id,
                retained_since_ms: worktree.closed_at,
                estimated_bytes: worktree.estimated_bytes,
            }
        });
        crate::reclaim_order::sort_by_order(&mut artifacts, reclaim_order, |artifact| {
            crate::ReclaimRanking {
                id: artifact.session_id,
                // Build caches record idleness, not a closing time. Converting
                // it back to an instant keeps one comparison rule for every
                // kind of reclamation instead of a second rule for this one.
                retained_since_ms: evaluated_at
                    .saturating_sub(i64::from(artifact.idle_days).saturating_mul(MILLIS_PER_DAY)),
                estimated_bytes: artifact.estimated_bytes,
            }
        });
        // Orphaned roots carry no age -- their owning database is gone, which
        // is what makes them orphans -- so the budget rule has nothing extra
        // to say about them and routing them through it would be ordering
        // theatre. Bytes are the only fact available, and the largest
        // abandoned root is the one a bounded apply should reach first either
        // way. Path breaks ties so the plan stays byte-identical run to run.
        orphans.sort_by(|left, right| {
            right
                .estimated_bytes
                .cmp(&left.estimated_bytes)
                .then_with(|| left.worktree_root.cmp(&right.worktree_root))
        });

        let step = crate::phase_telemetry::span("gc_plan_worktree_reconciliation");
        let reconciliation =
            self.reconcile_worktree_directories_until(scan.measures(), deadline)?;
        drop(step);
        if !reconciliation.complete {
            deferred_checks.push("unclaimed_worktrees".into());
        }
        // A partial inventory can only establish that the recorded floor is
        // over budget. It cannot turn an under-budget floor into a pass.
        if (exclude_orphans || !deferred_checks.is_empty())
            && budget_verdict == crate::BudgetVerdict::Within
        {
            budget_verdict = crate::BudgetVerdict::Unknown;
        }
        deferred_checks.sort();
        deferred_checks.dedup();
        if deadline_expired(deadline) {
            deferred_checks.push("plan_deadline".into());
            deferred_checks.sort();
            deferred_checks.dedup();
        }
        let clears_retained_bytes_budget = !exclude_orphans
            && deferred_checks.is_empty()
            && crate::reclaim_order::clears_budget(
                estimated_retained_bytes,
                policy_budget,
                worktree_scoped_reclaimable,
            );

        let mut plan = GcPlan {
            schema_version: GC_PLAN_SCHEMA_VERSION,
            digest: String::new(),
            evaluated_at,
            age_anchor_ms: Some(age_anchor_ms),
            policy,
            retention_config_warnings,
            rows,
            files,
            worktrees,
            artifacts,
            orphans,
            gate_caches,
            environment_caches,
            recovery_archives,
            blockers,
            checkpoint_pin_releases,
            publication_exposure_expiries,
            blocker_summary,
            worktree_blocker_summary,
            declined_artifacts,
            estimated_reclaimable_bytes,
            estimated_reclaimable_inodes,
            estimated_retained_bytes,
            estimated_retained_inodes,
            estimated_blocked_bytes,
            estimated_blocked_inodes,
            estimated_declined_artifact_bytes,
            estimated_declined_artifact_inodes,
            gate_cache,
            environment_cache,
            estimated_build_output_reclaimable_bytes,
            estimated_build_output_reclaimable_inodes,
            reclaim_order,
            retained_bytes_deficit: crate::reclaim_order::deficit_bytes(
                estimated_retained_bytes,
                policy_budget,
            ),
            clears_retained_bytes_budget,
            // Sizing unclaimed directories is another full walk, so it
            // belongs to whichever pass was already paying for walks.
            reconciliation: Some(reconciliation),
            closed_worktrees: crate::retention::ClosedWorktreeSummary::from_cleanup(
                &cleanup,
                &sessions.values().cloned().collect::<Vec<_>>(),
                &main_root,
            ),
            unmeasured_directory_count,
            sizes_measured_at_ms: cleanup.sizes_measured_at_ms,
            budget_verdict,
            recovery_archive_inventory,
            artifact_worktrees_not_scanned,
            deferred_checks: deferred_checks.clone(),
            auto_cleanup: None,
            checkout_retirement_keeps: Vec::new(),
            checkout_retirement_would_force: Vec::new(),
        };
        // Reporting only and outside the digest: what the last unattended
        // pass removed and why it kept the rest (#588).
        let step = crate::phase_telemetry::span("gc_plan_cleanup_reports");
        plan.auto_cleanup = self.last_auto_cleanup_report();
        plan.checkout_retirement_keeps = self.checkout_retirement_keep_report();
        plan.checkout_retirement_would_force = self.checkout_retirement_would_force_report();
        drop(step);
        if scan.measures() && plan.deferred_checks.is_empty() {
            plan.finish_digest()?;
        }
        if deadline_expired(deadline) {
            plan.digest.clear();
            plan.deferred_checks.push("plan_deadline".into());
            plan.deferred_checks.sort();
            plan.deferred_checks.dedup();
            if plan.budget_verdict == crate::BudgetVerdict::Within {
                plan.budget_verdict = crate::BudgetVerdict::Unknown;
            }
            plan.clears_retained_bytes_budget = false;
        }
        Ok(plan)
    }
}
