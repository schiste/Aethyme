//! The apply itself.

use super::*;

impl Broker {
    pub(in super::super) fn gc_apply_with_scope(
        &mut self,
        confirm: &str,
        budget_ms: Option<u64>,
        include_active_gate_cache: bool,
        planning_deadline: Option<Instant>,
        exclude_orphans: bool,
        lock_wait: Duration,
    ) -> Result<GcApplyReport, BrokerOpError> {
        if confirm.len() != 64 || !confirm.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(BrokerOpError::GcConfirmationNotSha256);
        }
        let main_root = self.main_root().to_path_buf();
        let _lock = GcLock::acquire_waiting(&main_root, lock_wait)?;
        let journal_path = main_root.join(".aethyme/gc-journal.json");
        let mut journal = match load_journal(&journal_path)? {
            Some(journal) => {
                if !gc_journal_schema_is_resumable(journal.schema_version) {
                    let reason = if journal.schema_version == 2 {
                        format!(
                            "schema 2 is no longer resumable (supported resumable schemas: {} and {}); abandon this journal with `aethyme broker gc abandon --confirm {}` to archive it without removing retained data, then review a fresh `aethyme broker gc plan`",
                            GC_LEGACY_PLAN_SCHEMA_VERSION, GC_PLAN_SCHEMA_VERSION, journal.digest
                        )
                    } else {
                        format!(
                            "schema {} is unsupported (expected {} or {}); this unknown journal version cannot be safely resumed or abandoned",
                            journal.schema_version,
                            GC_LEGACY_PLAN_SCHEMA_VERSION,
                            GC_PLAN_SCHEMA_VERSION
                        )
                    };
                    return Err(BrokerOpError::InvalidGcJournal { reason });
                }
                if !journal.digest.eq_ignore_ascii_case(confirm) {
                    return Err(BrokerOpError::GcResumeConfirmationMismatch {
                        expected: journal.digest,
                        actual: confirm.to_owned(),
                    });
                }
                journal
            }
            None => {
                let plan = self.gc_plan_scanned_until_scope(
                    crate::SizeScan::Measure,
                    include_active_gate_cache,
                    planning_deadline,
                    exclude_orphans,
                )?;
                if !plan.digest.eq_ignore_ascii_case(confirm) {
                    return Err(BrokerOpError::GcConfirmationMismatch {
                        actual: confirm.to_owned(),
                    });
                }
                let journal = GcJournal::from(plan);
                write_journal(&journal_path, &journal)?;
                journal
            }
        };
        let age_reference_ms = gc_journal_age_reference_ms(&journal)?;
        let deadline = budget_ms.map(|budget| Instant::now() + Duration::from_millis(budget));
        let mut failures = Vec::new();

        while !journal.remaining_checkpoint_pin_releases.is_empty() && !check_deadline(deadline) {
            let candidate = journal.remaining_checkpoint_pin_releases[0].clone();
            let consume = match self.store().release_gc_checkpoint_pin(&candidate) {
                Ok(true) => {
                    journal.checkpoint_pins_released.push(candidate.session_id);
                    true
                }
                Ok(false) => {
                    failures.push(format!(
                        "session {} checkpoint pin changed; review a new GC plan",
                        candidate.session_id
                    ));
                    true
                }
                Err(error) => {
                    failures.push(format!(
                        "session {} checkpoint pin release failed: {error}",
                        candidate.session_id
                    ));
                    false
                }
            };
            if !consume {
                break;
            }
            journal.remaining_checkpoint_pin_releases.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        while !journal.remaining_publication_exposure_expiries.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_publication_exposure_expiries[0].clone();
            let consume = match self.store().expire_gc_publication_exposure(&candidate) {
                Ok(true) => {
                    journal
                        .publication_exposures_expired
                        .push(candidate.exposure_id);
                    true
                }
                Ok(false) => {
                    failures.push(format!(
                        "publication exposure {} changed; review a new GC plan",
                        candidate.exposure_id
                    ));
                    true
                }
                Err(error) => {
                    failures.push(format!(
                        "publication exposure {} expiry failed: {error}",
                        candidate.exposure_id
                    ));
                    false
                }
            };
            if !consume {
                break;
            }
            journal.remaining_publication_exposure_expiries.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        while !journal.remaining_rows.is_empty() && !check_deadline(deadline) {
            let count = journal
                .remaining_rows
                .len()
                .min(crate::error::GC_ROW_DELETE_BATCH_SIZE);
            let batch = journal.remaining_rows[..count].to_vec();
            self.store().delete_gc_rows(
                &batch,
                cutoff(age_reference_ms, journal.policy.terminal_events_days),
                cutoff(age_reference_ms, journal.policy.gate_results_days),
                cutoff(age_reference_ms, journal.policy.terminal_merge_queue_days),
            )?;
            journal.rows_removed = journal.rows_removed.saturating_add(batch.len());
            journal.reclaimed_bytes = journal.reclaimed_bytes.saturating_add(
                batch
                    .iter()
                    .map(|row| row.estimated_bytes)
                    .fold(0_u64, u64::saturating_add),
            );
            journal.remaining_rows.drain(..count);
            write_journal(&journal_path, &journal)?;
        }

        // Each file step stands alone: no later step reads a gate log or the
        // metrics log, and the rows naming a gate log were removed above. A
        // file whose content no longer matches the review is therefore
        // retained and recorded, and the run carries on, rather than pinning
        // every remaining step behind it. An I/O failure still stops here,
        // so the journal resumes it once the environment is fixed.
        while !journal.remaining_files.is_empty() && !check_deadline(deadline) {
            let candidate = journal.remaining_files[0].clone();
            let path = runtime_path(&main_root, &candidate.path)?;
            let step = match candidate.action {
                GcFileAction::Delete => delete_reviewed_file(&path, &candidate),
                GcFileAction::Rewrite => trim_reviewed_metrics_log(
                    &main_root,
                    &path,
                    &candidate,
                    cutoff(age_reference_ms, journal.policy.command_metrics_days),
                    metrics_trim::resumable_temporary(self.store_ref(), &path).as_deref(),
                ),
            };
            match step {
                GcFileStep::Completed { reclaimed_bytes } => {
                    journal.reclaimed_bytes =
                        journal.reclaimed_bytes.saturating_add(reclaimed_bytes);
                    journal.files_completed.push(candidate.path);
                }
                GcFileStep::Skipped { reason } => {
                    journal.files_skipped.push(crate::GcSkippedFile {
                        path: candidate.path,
                        reason,
                    });
                }
                GcFileStep::Stopped { failure } => {
                    failures.push(failure);
                    break;
                }
            }
            journal.remaining_files.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        while !journal.remaining_worktrees.is_empty() && !check_deadline(deadline) {
            let candidate = journal.remaining_worktrees[0].clone();
            // A resumed journal was authorized earlier, so each entry is
            // re-proven here -- from its own session row, without the full
            // size walk a whole `cleanup_plan()` costs per iteration. A
            // checkout that became live since is retained and dropped from
            // the journal rather than pinning it: nothing a later run could do
            // would make removing a live checkout right.
            let session = self.store().session(candidate.session_id)?;
            let retained_live = |failures: &mut Vec<String>| {
                failures.push(format!(
                    "session {}: its worktree is now the checkout of a live session and was retained; review a new GC plan",
                    candidate.session_id
                ));
            };
            if !session.status.is_closed() {
                retained_live(&mut failures);
                journal.remaining_worktrees.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // A fresh live-owner observation takes precedence over the old
            // content verdict, so an adopted checkout is retained and does
            // not pin the remaining cleanup journal.
            {
                // Re-check even if the path was absent in the reviewed plan:
                // another session may have recreated and adopted it since.
                match self
                    .refuse_live_checkout(candidate.session_id, Path::new(&candidate.worktree_path))
                {
                    Ok(()) => {}
                    Err(BrokerOpError::WorktreeInUseByLiveSession { .. }) => {
                        retained_live(&mut failures);
                        journal.remaining_worktrees.remove(0);
                        write_journal(&journal_path, &journal)?;
                        continue;
                    }
                    Err(error) => {
                        failures.push(format!("session {}: {error}", candidate.session_id));
                        break;
                    }
                }
            }
            let mut records = crate::measurement::SizeRecords::default();
            let current = if session.origin == crate::SessionOrigin::Spawned {
                self.cleanup_item_scanned(&session, crate::SizeScan::Recorded, &mut records)?
            } else {
                None
            };
            if let Some(current) = current {
                let exact = current.eligible()
                    && current.worktree_path == candidate.worktree_path
                    && current.branch_ref == candidate.branch_ref
                    && current.branch_tip == candidate.branch_tip;
                if !exact {
                    failures.push(format!(
                        "session {} cleanup provenance changed; review a new GC plan",
                        candidate.session_id
                    ));
                    break;
                }
                match self.cleanup(candidate.session_id, false) {
                    Ok(()) => {}
                    Err(BrokerOpError::WorktreeInUseByLiveSession { .. }) => {
                        retained_live(&mut failures);
                        journal.remaining_worktrees.remove(0);
                        write_journal(&journal_path, &journal)?;
                        continue;
                    }
                    Err(error) => {
                        failures.push(format!("session {}: {error}", candidate.session_id));
                        break;
                    }
                }
            }
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal.sessions_cleaned.push(candidate.session_id);
            journal.remaining_worktrees.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        let live_sessions = self.store().live_sessions()?;
        let live = live_sessions
            .iter()
            .map(|session| session.id)
            .collect::<Vec<_>>();
        let live_worktrees = live_sessions
            .iter()
            .map(|session| PathBuf::from(&session.worktree_path))
            .collect::<Vec<_>>();
        let artifacts_git_confirmed = journal.remaining_artifacts.is_empty()
            || crate::git::fresh_git_verdict_or_report(&mut failures);
        while artifacts_git_confirmed
            && !journal.remaining_artifacts.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_artifacts[0].clone();
            let root = PathBuf::from(&candidate.worktree_path);
            let dir = root.join(&candidate.relative_dir);
            // A journal naming a path outside the worktree it claims is one
            // nothing may act on -- but refusing to remove it is the whole of
            // the refusal. Carrying it forward would pin the journal, and a
            // pinned journal is a digest no `gc plan` can reproduce and no
            // command can release.
            if !Path::new(&candidate.relative_dir)
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
                || !dir.starts_with(&root)
            {
                failures.push(format!(
                    "{}: escapes its worktree and was not removed; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // Every other precondition is re-proven per item, because a
            // session may have been reused and rebuilt since the plan was
            // authorized -- and one candidate that no longer qualifies is
            // retained while the run carries on. These are git-ignored build
            // caches whose candidates share no fate; stopping the run on the
            // first of them is what let a single stray file leave a GC that
            // could not be finished at all.
            if !is_real_directory(&dir) {
                // Gone is the outcome this candidate asked for. No bytes are
                // claimed: this run is not what freed them.
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            if live.contains(&candidate.session_id) {
                failures.push(format!(
                    "{}: session {} is live again",
                    candidate.relative_dir, candidate.session_id
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            if overlaps_live_worktree(&root, &live_worktrees) {
                failures.push(format!(
                    "{}: a live session now works in {}",
                    candidate.relative_dir, candidate.worktree_path
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let Ok(checkout) = GitRepo::discover(&root) else {
                failures.push(format!(
                    "{}: its checkout disappeared; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            };
            if !checkout.path_is_ignored(&candidate.relative_dir) {
                failures.push(format!(
                    "{}: is no longer git-ignored; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let Some(witness) =
                artifact_witness_for_with_extras(&dir, &journal.policy.artefact_directories)
            else {
                failures.push(format!(
                    "{}: no longer a reclaimable build directory; review a new GC plan",
                    candidate.relative_dir
                ));
                journal.remaining_artifacts.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            };
            // The operator confirmed this artifact at plan time. On Unix,
            // serialize with gate admission and hold its per-checkout use
            // exclusion through every unlink; confirmation alone cannot
            // authorize removal after a gate has started using the checkout.
            // Keep the established explicit-cleanup behavior on platforms
            // where the artifact-use protocol is unavailable.
            #[cfg(unix)]
            let (_lifecycle_claim, _artifact_use_reclaimer) = {
                let lifecycle_claim = match self.try_claim_worktree_lifecycle("gc") {
                    Ok(Some(claim)) => claim,
                    Ok(None) => {
                        failures.push(format!(
                            "{}: checkout lifecycle is contended; artifact was retained",
                            candidate.relative_dir
                        ));
                        break;
                    }
                    Err(error) => {
                        failures.push(format!(
                            "{}: checkout lifecycle is unavailable ({error}); artifact was retained",
                            candidate.relative_dir
                        ));
                        break;
                    }
                };
                let current_session = self.store().session(candidate.session_id)?;
                if !current_session.status.is_closed()
                    || current_session.cleanup_state != crate::SessionCleanupState::Closed
                    || current_session.worktree_path != candidate.worktree_path
                {
                    failures.push(format!(
                        "{}: checkout session changed; review a new GC plan",
                        candidate.relative_dir
                    ));
                    journal.remaining_artifacts.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
                let live_checkout = match deadline {
                    Some(deadline) => {
                        self.refuse_live_checkout_until(candidate.session_id, &root, deadline)
                    }
                    None => self.refuse_live_checkout(candidate.session_id, &root),
                };
                match live_checkout {
                    Ok(()) => {}
                    Err(BrokerOpError::WorktreeInUseByLiveSession { .. }) => {
                        failures.push(format!(
                            "{}: a live checkout now uses this worktree; review a new GC plan",
                            candidate.relative_dir
                        ));
                        journal.remaining_artifacts.remove(0);
                        write_journal(&journal_path, &journal)?;
                        continue;
                    }
                    Err(error) => {
                        failures.push(format!(
                            "{}: live checkout state is unavailable ({error}); artifact was retained",
                            candidate.relative_dir
                        ));
                        break;
                    }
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
                                    "artifact-use claim is contended"
                                }
                                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::UnknownProducer {
                                    ..
                                } => "an active or unknown gate use was found",
                                crate::file_lock::artifact_use::ArtifactUseReclaimBlock::ProtocolUnavailable => {
                                    "artifact-use protocol is unavailable"
                                }
                            };
                            failures.push(format!(
                                "{}: {reason}; artifact was retained",
                                candidate.relative_dir
                            ));
                            break;
                        }
                        Err(error) => {
                            failures.push(format!(
                                "{}: artifact-use inventory failed ({error}); artifact was retained",
                                candidate.relative_dir
                            ));
                            break;
                        }
                    };
                (lifecycle_claim, artifact_use_reclaimer)
            };
            match remove_condemned_tree(&dir, witness.deferrable_entry(), deadline) {
                Ok(TreeRemoval::Complete) => {}
                // Still present and still classified, so the resume that
                // follows takes it from where this one stopped.
                Ok(TreeRemoval::Interrupted) => break,
                Err(error) => {
                    failures.push(format!("{}: {error}", candidate.relative_dir));
                    journal.remaining_artifacts.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            }
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal
                .artifacts_reclaimed
                .push(dir.to_string_lossy().into_owned());
            journal.remaining_artifacts.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        // Each entry re-proves at removal that no gate uses it, taking the
        // entry's own lease to do so, and that it is still the entry the plan
        // measured; one that fails is retained and the run carries on,
        // because gate cache entries share no fate (#295).
        //
        // Only an operator-invoked apply reaches this. Re-proving an entry
        // walks it -- gigabytes -- which no startup budget absorbs, and the
        // unattended resume on broker open must not be what decides to
        // discard a cache. A journal that still lists gate caches stays
        // incomplete and names the `gc apply --confirm` that finishes it.
        while budget_ms.is_none()
            && !journal.remaining_gate_caches.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_gate_caches[0].clone();
            let gate_storage = self.storage_context().gate_storage_locations();
            let location = crate::gate_cache_gc::location_in(&main_root, &gate_storage);
            let reclaim = match location.as_ref() {
                Some(location) => {
                    crate::gate_cache_gc::reclaim_in(&main_root, location, &candidate, deadline)
                }
                None => {
                    Err("this repository's captured gate cache location cannot be resolved".into())
                }
            };
            match reclaim {
                Ok(crate::gate_cache_gc::GateCacheReclaim::Removed(bytes)) => {
                    journal.reclaimed_bytes = journal.reclaimed_bytes.saturating_add(bytes);
                    journal.gate_caches_reclaimed.push(candidate.path);
                }
                // Gone is the outcome asked for; this run did not free it.
                Ok(crate::gate_cache_gc::GateCacheReclaim::Gone) => {}
                // Already renamed aside, so no gate will use it again; the
                // remainder is a dead rotation the next plan proposes.
                Ok(crate::gate_cache_gc::GateCacheReclaim::Interrupted) => {
                    journal.remaining_gate_caches.remove(0);
                    write_journal(&journal_path, &journal)?;
                    break;
                }
                Err(reason) => failures.push(reason),
            }
            journal.remaining_gate_caches.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        // Environment build cache entries (#1275): each is evicted as `env
        // cache prune` would, under its key, never in use, and only if nobody
        // used it since the plan; one that fails is kept and the run carries
        // on. Operator-invoked only, like the gate cache: the unattended
        // resume must not be what decides to discard a cache.
        let environment_cache_visits = journal.remaining_environment_caches.len();
        for _ in 0..environment_cache_visits {
            if budget_ms.is_some()
                || journal.remaining_environment_caches.is_empty()
                || check_deadline(deadline)
            {
                break;
            }
            let candidate = journal.remaining_environment_caches[0].clone();
            if !candidate.has_identity_bound_location() {
                failures.push(format!(
                    "{}: {}: this saved candidate predates filesystem-identity binding; no identity was inferred from disk. Archive the pending journal with aethyme broker gc abandon --confirm {} and review a fresh aethyme broker gc plan.",
                    candidate.path,
                    crate::retention::GC_ENVIRONMENT_CACHE_IDENTITY_MISSING,
                    journal.digest
                ));
                let pending = journal.remaining_environment_caches.remove(0);
                journal.remaining_environment_caches.push(pending);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let storage = self.storage_context();
            let outcome = crate::environments::cache::host_gc_evict_in(
                storage.host_state_dir.as_deref(),
                storage.host_resource_db_path.as_deref(),
                &candidate,
                deadline,
                || {
                    let current = journal
                        .remaining_environment_caches
                        .first_mut()
                        .ok_or_else(|| {
                            "environment cache candidate disappeared from journal".to_string()
                        })?;
                    if current.path != candidate.path {
                        return Err("environment cache journal order changed during apply".into());
                    }
                    let should_persist_start = !current.deletion_started;
                    if should_persist_start {
                        current.deletion_started = true;
                    }
                    if should_persist_start
                        && let Err(error) = write_journal(&journal_path, &journal)
                    {
                        journal.remaining_environment_caches[0].deletion_started = false;
                        return Err(error.to_string());
                    }
                    Ok(())
                },
            );
            match outcome {
                Ok(true) => {
                    journal.reclaimed_bytes = journal
                        .reclaimed_bytes
                        .saturating_add(candidate.estimated_bytes);
                    journal
                        .environment_caches_reclaimed
                        .push(candidate.path.clone());
                    journal.remaining_environment_caches.remove(0);
                }
                // Gone is the outcome asked for; this run did not free it.
                Ok(false) => {
                    journal.remaining_environment_caches.remove(0);
                }
                Err(reason) => {
                    failures.push(format!("{}: {reason}", candidate.path));
                    let pending = journal.remaining_environment_caches.remove(0);
                    journal.remaining_environment_caches.push(pending);
                }
            }
            write_journal(&journal_path, &journal)?;
        }

        // Visit each candidate at most once per apply. A temporarily unreadable
        // tree stays durable at the tail without starving healthy roots.
        let orphan_visits = journal.remaining_orphans.len();
        for _ in 0..orphan_visits {
            if journal.remaining_orphans.is_empty() || check_deadline(deadline) {
                break;
            }
            let candidate = journal.remaining_orphans[0].clone();
            let root = PathBuf::from(&candidate.worktree_root);
            // Re-checked at removal: an archive may have appeared since review.
            if let Some(reason) = orphan_root_archive_refusal(&root) {
                failures.push(format!(
                    "{}: {reason}; no deletion performed",
                    candidate.worktree_root
                ));
                journal.remaining_orphans.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            let Some(fingerprint) = candidate.ownership_fingerprint.as_deref() else {
                failures.push(format!("{}: legacy orphan authorization revoked; no deletion performed; review a fresh GC plan", candidate.worktree_root));
                journal.remaining_orphans.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            };
            let database = self.host_operation_database_path()?;
            // Keep exclusion through every unlink and journal update. A busy
            // registry or unavailable filesystem leaves durable work pending.
            let mut removal_claim = match crate::worktree_registry::claim_for_removal(
                &database,
                &root,
                fingerprint,
            ) {
                Ok(claim) => claim,
                Err(crate::worktree_registry::ClaimError::Revoked(reason)) => {
                    failures.push(format!("{}: orphan authorization revoked ({reason}); no deletion performed; review a fresh GC plan", candidate.worktree_root));
                    journal.remaining_orphans.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
                Err(crate::worktree_registry::ClaimError::HistoryLost(reason)) => {
                    failures.push(format!("{}: orphan authorization revoked ({reason}); no deletion performed. Saved history cannot safely authorize reclamation; a fresh plan may omit this root. Independently recover ownership before requesting its removal", candidate.worktree_root));
                    journal.remaining_orphans.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
                Err(crate::worktree_registry::ClaimError::Unavailable(error)) => {
                    failures.push(format!(
                        "{}: orphan removal temporarily unavailable ({error}); retained in journal",
                        candidate.worktree_root
                    ));
                    journal.remaining_orphans.rotate_left(1);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            };
            if removal_claim.already_absent {
                journal.remaining_orphans.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // The root marker is the orphan evidence, so it goes last for the
            // same reason a build cache's witness does.
            match removal_claim.remove(deadline) {
                Ok(TreeRemoval::Complete) => {}
                Ok(TreeRemoval::Interrupted) => break,
                Err(error) => {
                    failures.push(format!(
                        "{}: orphan deletion unavailable ({error}); retained in journal",
                        candidate.worktree_root
                    ));
                    journal.remaining_orphans.rotate_left(1);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            }
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal.orphans_removed.push(candidate.worktree_root);
            journal.remaining_orphans.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        let archives_git_confirmed = journal.remaining_recovery_archives.is_empty()
            || crate::git::fresh_git_verdict_or_report(&mut failures);
        while archives_git_confirmed
            && !journal.remaining_recovery_archives.is_empty()
            && !check_deadline(deadline)
        {
            let candidate = journal.remaining_recovery_archives[0].clone();
            let dir = PathBuf::from(&candidate.path);
            if std::fs::symlink_metadata(&dir).is_err() {
                journal.remaining_recovery_archives.remove(0);
                write_journal(&journal_path, &journal)?;
                continue;
            }
            // Re-proved rather than remembered: ownership, the head the plan
            // named, and the age-or-landed rule, all against the journal's
            // policy and the time of removal.
            let evidence = self.owned_recovery_archive(&dir).and_then(|archive| {
                if archive.session_id != candidate.session_id || archive.head != candidate.head {
                    return Err("names a different session or head than the reviewed plan".into());
                }
                recovery_archive_disposition(self, &archive, &journal.policy, now_ms())
                    .ok_or_else(|| {
                        "no longer meets recovery retention or landing requirements".to_string()
                    })?;
                Ok(archive)
            });
            let archive = match evidence {
                Ok(archive) => archive,
                Err(reason) => {
                    failures.push(format!(
                        "{}: {reason}; review a new GC plan",
                        candidate.path
                    ));
                    journal.remaining_recovery_archives.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            };
            // The manifest is the ownership evidence, so it goes last.
            let removal = {
                #[cfg(test)]
                {
                    let mut before_mutation = || tests::before_gc_artifact_removal_mutation(&dir);
                    remove_condemned_tree_with_progress_and_guard(
                        &dir,
                        Some(crate::cleanup_resolve::MANIFEST_FILE),
                        deadline,
                        &mut before_mutation,
                    )
                    .map(|(outcome, _entries_reclaimed)| outcome)
                    .map_err(|error| error.source)
                }
                #[cfg(not(test))]
                {
                    remove_condemned_tree(
                        &dir,
                        Some(crate::cleanup_resolve::MANIFEST_FILE),
                        deadline,
                    )
                }
            };
            match removal {
                Ok(TreeRemoval::Complete) => {}
                Ok(TreeRemoval::Interrupted) => break,
                Err(error) => {
                    failures.push(format!("{}: {error}", candidate.path));
                    journal.remaining_recovery_archives.remove(0);
                    write_journal(&journal_path, &journal)?;
                    continue;
                }
            }
            match std::fs::symlink_metadata(&dir) {
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                    match self.release_recovery_archive_prerequisite_refs_after_removal(&archive) {
                        Ok(()) => {}
                        Err(error) => {
                            failures.push(format!(
                                "{}: archive was removed but its prerequisite refs could not be released ({error}); refs were retained for safety",
                                candidate.path
                            ));
                        }
                    }
                }
                Ok(_) => {
                    failures.push(format!(
                        "{}: archive removal could not be verified; prerequisite refs were retained",
                        candidate.path
                    ));
                    break;
                }
                Err(error) => {
                    failures.push(format!(
                        "{}: could not verify archive removal ({error}); prerequisite refs were retained",
                        candidate.path
                    ));
                    break;
                }
            }
            let payload = serde_json::json!({
                "path": candidate.path,
                "session_id": candidate.session_id,
                "head": candidate.head,
                "landed": candidate.landed,
                "bytes": candidate.estimated_bytes,
            })
            .to_string();
            self.store().append_event(
                crate::events::BROKER_GC_RECOVERY_ARCHIVE_REMOVED,
                Some(candidate.session_id),
                Some(&payload),
            )?;
            journal.reclaimed_bytes = journal
                .reclaimed_bytes
                .saturating_add(candidate.estimated_bytes);
            journal.recovery_archives_removed.push(candidate.path);
            journal.remaining_recovery_archives.remove(0);
            write_journal(&journal_path, &journal)?;
        }

        let deadline_reached = check_deadline(deadline)
            && (!journal.remaining_checkpoint_pin_releases.is_empty()
                || !journal.remaining_publication_exposure_expiries.is_empty()
                || !journal.remaining_rows.is_empty()
                || !journal.remaining_files.is_empty()
                || !journal.remaining_worktrees.is_empty()
                || !journal.remaining_artifacts.is_empty()
                || !journal.remaining_gate_caches.is_empty()
                || !journal.remaining_environment_caches.is_empty()
                || !journal.remaining_orphans.is_empty()
                || !journal.remaining_recovery_archives.is_empty());
        let complete = journal.remaining_rows.is_empty()
            && journal.remaining_checkpoint_pin_releases.is_empty()
            && journal.remaining_publication_exposure_expiries.is_empty()
            && journal.remaining_files.is_empty()
            && journal.remaining_worktrees.is_empty()
            && journal.remaining_artifacts.is_empty()
            && journal.remaining_gate_caches.is_empty()
            && journal.remaining_environment_caches.is_empty()
            && journal.remaining_orphans.is_empty()
            && journal.remaining_recovery_archives.is_empty();
        let recovery_action = gc_recovery_action(&journal, complete);
        let report = GcApplyReport {
            digest: journal.digest.clone(),
            complete,
            deadline_reached,
            rows_removed: journal.rows_removed,
            files_completed: journal.files_completed.clone(),
            files_skipped: journal.files_skipped.clone(),
            sessions_cleaned: journal.sessions_cleaned.clone(),
            artifacts_reclaimed: journal.artifacts_reclaimed.clone(),
            orphans_removed: journal.orphans_removed.clone(),
            gate_caches_reclaimed: journal.gate_caches_reclaimed.clone(),
            environment_caches_reclaimed: journal.environment_caches_reclaimed.clone(),
            checkpoint_pins_released: journal.checkpoint_pins_released.clone(),
            publication_exposures_expired: journal.publication_exposures_expired.clone(),
            recovery_archives_removed: journal.recovery_archives_removed.clone(),
            reclaimed_bytes: journal.reclaimed_bytes,
            failures,
            recovery_action,
        };
        if complete {
            let payload = serde_json::json!({
                "digest": report.digest,
                "rows_removed": report.rows_removed,
                "files_completed": report.files_completed.len(),
                "sessions_cleaned": report.sessions_cleaned.len(),
                "artifacts_reclaimed": report.artifacts_reclaimed.len(),
                "orphans_removed": report.orphans_removed.len(),
                "gate_caches_reclaimed": report.gate_caches_reclaimed.len(),
                "environment_caches_reclaimed": report.environment_caches_reclaimed.len(),
                "checkpoint_pins_released": report.checkpoint_pins_released.len(),
                "publication_exposures_expired": report.publication_exposures_expired.len(),
                "recovery_archives_removed": report.recovery_archives_removed.len(),
                "reclaimed_bytes": report.reclaimed_bytes,
            })
            .to_string();
            self.store()
                .append_event(crate::events::BROKER_GC_APPLIED, None, Some(&payload))?;
            std::fs::remove_file(&journal_path).map_err(|source| crate::BrokerError::Io {
                path: journal_path,
                source,
            })?;
            crate::warn_unrecorded(
                "clear the remembered GC journal resume failure",
                self.forget_gc_resume_failure(),
            );
        }
        Ok(report)
    }
}
