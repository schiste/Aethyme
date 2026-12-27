//! Stripping one idle checkout.

use super::*;

impl Broker {
    pub(super) fn strip_idle_checkout(
        &self,
        session: &Session,
        run: &mut super::super::retire::RetireRun,
        deadline: Instant,
        venv_markers: &[String],
        receipt_stale_before_ms: Option<i64>,
        report: &mut IdleStripReport,
    ) -> IdleStrip {
        use IdleStrip::Refused;
        // Set exactly when the session is idle for the artifact max age.
        let past_max_age = receipt_stale_before_ms.is_some();
        if Instant::now() >= deadline {
            return Refused("deadline");
        }
        let _git_deadline = crate::git::limit_git_until(deadline);
        let preconditions = crate::phase_telemetry::span("checkout_idle_strip_preconditions");
        let worktree = PathBuf::from(&session.worktree_path);
        match std::fs::symlink_metadata(&worktree) {
            Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {}
            _ => return Refused("checkout_missing"),
        }
        let Some(pool) = self.trash_pool_for(session, &worktree) else {
            return Refused("not_owned");
        };
        // Rebuilding must be one command: only a repository that declares
        // its preparation is stripped while a session is still open.
        let Ok(Some(preparation)) = crate::preparation::load_config(&worktree) else {
            return Refused("preparation_not_configured");
        };
        let declared_outputs = preparation
            .steps
            .iter()
            .flat_map(|step| step.outputs.iter().cloned())
            .collect::<Vec<_>>();
        match self.session_operations_unresolved_since_boot(session.id) {
            Ok(false) => {}
            // A session idle for the artifact max age whose only unresolved
            // work is a command's receipt that has not been written for as
            // long never settled. A guarded command that is in fact running
            // is still caught below: by its artifact-use producer marker and
            // lock (`checkout_busy` or `checkout_marker_live`) and by the
            // working-directory and open-file check.
            Ok(true) => match receipt_stale_before_ms {
                Some(stale_before) => {
                    match self.session_operations_unresolved_ignoring_stale_receipts(
                        session.id,
                        stale_before,
                    ) {
                        Ok(false) => crate::phase_telemetry::add(
                            "checkout_idle_strip_stale_receipts_ignored",
                            Duration::ZERO,
                        ),
                        Ok(true) => return Refused("operation_unresolved"),
                        Err(_) => return Refused("operations_unknown"),
                    }
                }
                None => return Refused("operation_unresolved"),
            },
            Err(_) => return Refused("operations_unknown"),
        }
        match crate::gates::checked_running_session_gates_until(
            self.main_root(),
            session.id,
            || Instant::now() >= deadline,
            256,
        ) {
            Some(gates) if gates.is_empty() => {}
            Some(_) => return Refused("gate_running"),
            None => return Refused("gates_unknown"),
        }
        if crate::start_reservation::path_is_reserved(self.main_root(), &worktree) {
            return Refused("start_reserved");
        }
        // Someone working by absolute paths leaves no session activity but
        // does leave modification times.
        let idle_after = Duration::from_millis(
            u64::try_from(crate::auto_cleanup::idle_strip_after_ms(self.main_root())).unwrap_or(0),
        );
        let since = std::time::SystemTime::now()
            .checked_sub(idle_after)
            .unwrap_or(std::time::UNIX_EPOCH);
        let evidence = recent_file_activity(&worktree, since, deadline);
        if evidence == Some(ACTIVITY_UNKNOWN) {
            return Refused("activity_unknown");
        }
        if evidence == Some(ACTIVITY_UNKNOWN_STATUS_TIMEOUT) {
            return Refused("activity_unknown_status_timeout");
        }
        if let Some(evidence) = evidence {
            return self.keep_for_activity(
                report,
                session.id,
                &worktree,
                &declared_outputs,
                evidence,
            );
        }
        drop(preconditions);
        report.strip.checkouts_listed += 1;
        let discover_started = Instant::now();
        let candidates = super::super::strip::regenerable_candidates(&worktree, deadline);
        super::super::strip::note_discovery_outcome(
            super::super::strip::DiscoveryLane::Idle,
            &candidates,
        );
        report.strip.discover_ms = report
            .strip
            .discover_ms
            .saturating_add(super::super::strip::elapsed_ms(discover_started));
        let Ok(candidates) = candidates else {
            return Refused("discovery_failed");
        };
        report.strip.candidates_found += candidates.len();
        let all_candidates = candidates.clone();
        // Only what the session's own preparation recreates: exact outputs
        // and environment roots first; workspace members only together with
        // (or after) their top-level `node_modules`.
        let preparation_window =
            crate::preparation::completed_preparation_window(self.main_root(), session.id);
        let mut primary = Vec::new();
        let mut members = Vec::new();
        let mut not_declared = Vec::new();
        let mut on_demand = Vec::new();
        for candidate in candidates {
            match idle_coverage(&declared_outputs, &candidate) {
                Some(Coverage::Exact) => primary.push(candidate),
                Some(Coverage::EnvironmentRoot) => {
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_covered_environment_root",
                        Duration::ZERO,
                    );
                    primary.push(candidate);
                }
                Some(Coverage::WorkspaceMember) => members.push(candidate),
                // Its step declares files inside the environment but not its
                // interpreter; the recorded preparation still proves it made
                // the environment when `pyvenv.cfg` is dated inside the run.
                Some(Coverage::EnvironmentRootUnproven)
                    if preparation_window.is_some_and(|window| {
                        environment_created_in(&worktree, &candidate.relative, window)
                    }) =>
                {
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_covered_environment_root_recorded",
                        Duration::ZERO,
                    );
                    primary.push(candidate);
                }
                Some(Coverage::EnvironmentRootUnproven) => {
                    *report
                        .strip
                        .refused
                        .entry("environment_root_creation_unproven".to_string())
                        .or_default() += 1;
                    // One directory kept, not a refusal of the checkout.
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_kept_environment_root_creation_unproven",
                        Duration::ZERO,
                    );
                }
                None if rebuilt_on_demand(&candidate, past_max_age) => {
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_covered_cargo_target_max_age",
                        Duration::ZERO,
                    );
                    on_demand.push(candidate.relative.clone());
                    primary.push(candidate);
                }
                None => not_declared.push(candidate),
            }
        }
        let candidates = primary;
        if !not_declared.is_empty() {
            report.kept_not_declared += not_declared.len();
            *report
                .strip
                .refused
                .entry("not_declared_output".to_string())
                .or_default() += not_declared.len();
            for _ in &not_declared {
                crate::phase_telemetry::add(
                    "checkout_idle_strip_kept_not_declared_output",
                    Duration::ZERO,
                );
            }
        }
        if candidates.is_empty() && members.is_empty() {
            tally_kinds(report, &all_candidates, &[], &BTreeMap::new());
            if all_candidates.is_empty() {
                report.samples.insert(session.id, 0);
            }
            return IdleStrip::Done(Vec::new(), Vec::new());
        }
        // A complete open-file observation (shared by the run): any process
        // with its working directory or an open file inside keeps it.
        let snapshot = match run.process_use() {
            Ok(snapshot) => snapshot,
            Err(_) => return Refused("process_use_unknown"),
        };
        if crate::reclaim::open_file_snapshot_blocker_for_worktree(&snapshot, &worktree).is_some() {
            return Refused("process_using_checkout");
        }
        let _claim = match self.try_claim_worktree_lifecycle("retire") {
            Ok(Some(claim)) => claim,
            Ok(None) | Err(_) => return Refused("lifecycle_busy"),
        };
        // Under the claim: still the same open, idle session at the same
        // path, and no start holding the folder.
        match self.store_ref().session(session.id) {
            Ok(current)
                if current.cleanup_state == crate::SessionCleanupState::Open
                    && current.worktree_path == session.worktree_path
                    && current.last_activity_at == session.last_activity_at => {}
            _ => return Refused("changed"),
        }
        if crate::start_reservation::path_is_reserved(self.main_root(), &worktree) {
            return Refused("start_reserved");
        }
        // `submit prepare` holds this lock shared while it writes the
        // directories; busy means a preparation is running. A durable marker
        // left by a producer proved gone (PID/start token and process group
        // absent) does not keep the checkout: such markers leak when a
        // guarded command is killed.
        let _checkout_lock =
            match crate::file_lock::artifact_use::try_artifact_use_reclaimer_past_exited_producers(
                self.main_root(),
                &worktree,
            ) {
                Ok((
                    crate::file_lock::artifact_use::ArtifactUseReclaimTry::Acquired(lock),
                    passed,
                )) => {
                    for _ in 0..passed {
                        crate::phase_telemetry::add(
                            "checkout_idle_strip_exited_producer_marker_passed",
                            Duration::ZERO,
                        );
                    }
                    lock
                }
                Ok((crate::file_lock::artifact_use::ArtifactUseReclaimTry::Blocked(block), _)) => {
                    return Refused(match block {
                        crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                            ..
                        } => "checkout_marker_live",
                        _ => "checkout_busy",
                    });
                }
                Err(_) => return Refused("checkout_lock_unknown"),
            };
        // The run's observation may be minutes old: look again right before
        // the moves unless it is fresh.
        if run
            .process_use_age()
            .is_none_or(|age| age > PROCESS_USE_FRESH_FOR)
        {
            let started = Instant::now();
            let fresh = crate::session_holder::retirement_run_process_use_snapshot(
                deadline.saturating_duration_since(Instant::now()),
            );
            crate::phase_telemetry::add("checkout_idle_strip_fresh_process_use", started.elapsed());
            match fresh {
                crate::reclaim::OpenFileSnapshot::Complete(_) => {
                    if crate::reclaim::open_file_snapshot_blocker_for_worktree(&fresh, &worktree)
                        .is_some()
                    {
                        return Refused("process_using_checkout");
                    }
                }
                crate::reclaim::OpenFileSnapshot::Incomplete { .. } => {
                    return Refused("fresh_process_use_unknown");
                }
            }
        }
        // Bytes of what is being removed or kept by the proofs (covered
        // candidates only), within this checkout's share of the pass budget.
        let mut covered = candidates.clone();
        covered.extend(members.iter().cloned());
        if recent_regenerable_root(&worktree, &covered, since) {
            return self.keep_for_activity(
                report,
                session.id,
                &worktree,
                &declared_outputs,
                "regenerable_root",
            );
        }
        let sizes = self.measure_covered(report, &worktree, &covered, deadline);
        // Every covered candidate is proved before anything moves (a
        // pnpm member by its own shims, not the top-level `.bin`).
        let prove_started = Instant::now();
        let mut verdicts =
            super::super::strip::prove_strippable_all(&worktree, &covered, deadline, venv_markers);
        report.strip.prove_ms = report
            .strip
            .prove_ms
            .saturating_add(super::super::strip::elapsed_ms(prove_started));
        let member_verdicts = verdicts.split_off(candidates.len());
        let root_present = std::fs::symlink_metadata(worktree.join("node_modules")).is_ok();
        let mut stripped = self.move_proven(
            StripTarget {
                session_id: session.id,
                worktree: &worktree,
                pool: &pool,
            },
            &candidates,
            verdicts,
            deadline,
            venv_markers,
            &mut report.strip,
        );
        // Workspace members move only once the top-level `node_modules`
        // actually moved (or was already absent), so the declared root
        // install recreates root and members together; otherwise they stay
        // as `member_root_kept`.
        if !members.is_empty() {
            let root_gone =
                !root_present || stripped.iter().any(|relative| relative == "node_modules");
            if root_gone {
                stripped.extend(self.move_proven(
                    StripTarget {
                        session_id: session.id,
                        worktree: &worktree,
                        pool: &pool,
                    },
                    &members,
                    member_verdicts,
                    deadline,
                    venv_markers,
                    &mut report.strip,
                ));
            } else {
                *report
                    .strip
                    .refused
                    .entry("member_root_kept".to_string())
                    .or_default() += members.len();
                for _ in &members {
                    crate::phase_telemetry::add(
                        "checkout_idle_strip_refused_member_root_kept",
                        Duration::ZERO,
                    );
                }
            }
        }
        tally_kinds(report, &all_candidates, &stripped, &sizes);
        // What the checkout still holds, when every covered directory was
        // measured (a partial measurement would understate it).
        if sizes.len() == covered.len() {
            let remaining = covered
                .iter()
                .filter(|candidate| !stripped.contains(&candidate.relative))
                .filter_map(|candidate| sizes.get(&candidate.relative))
                .fold(0_u64, |sum, bytes| sum.saturating_add(*bytes));
            report.samples.insert(session.id, remaining);
        }
        let on_demand = on_demand
            .into_iter()
            .filter(|relative| stripped.contains(relative))
            .collect();
        IdleStrip::Done(stripped, on_demand)
    }
}
