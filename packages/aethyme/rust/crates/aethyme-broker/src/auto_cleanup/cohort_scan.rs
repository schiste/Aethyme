//! Scanning session rows into checkout cohorts.

use super::*;

impl Broker {
    /// Advance one durable, bounded page of checkout-path discovery. The
    /// indexed rows are candidate evidence only; selected worktrees still go
    /// through the full lifecycle, alias, witness, and filesystem checks.
    pub(crate) fn advance_cleanup_cohort_scan(
        &mut self,
        deadline: Option<Instant>,
    ) -> Result<Option<crate::store::cleanup_cohort::CleanupCohortScanState>, BrokerOpError> {
        let page = {
            let _span = crate::phase_telemetry::span("cleanup_cohort_page");
            self.store().cleanup_cohort_scan_page(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                cleanup_cohort_scan_page_size(),
                now_ms(),
            )?
        };
        if !page.dirty_sessions.is_empty() {
            let resolve = crate::phase_telemetry::span("cleanup_cohort_dirty_resolve");
            let mut dirty_rows = Vec::with_capacity(page.dirty_sessions.len());
            for dirty in &page.dirty_sessions {
                if deadline_expired(deadline) {
                    break;
                }
                let row = dirty.session.as_ref().map(|session| {
                    let resolved = ResolvedWorktreePath::resolve(Path::new(&session.worktree_path));
                    let mut errors = resolved.resolution_errors;
                    let canonical_path = match resolved.canonical_or_raw.to_str() {
                        Some(path) => path.to_owned(),
                        None => {
                            errors.push("canonical checkout path is not Unicode".into());
                            session.worktree_path.clone()
                        }
                    };
                    let git_dir = resolved.git_dir.and_then(|path| match path.to_str() {
                        Some(path) => Some(path.to_owned()),
                        None => {
                            errors.push("Git directory path is not Unicode".into());
                            None
                        }
                    });
                    crate::store::cleanup_cohort::CleanupCohortResolvedRow {
                        session_id: session.id,
                        raw_path: session.worktree_path.clone(),
                        canonical_path,
                        git_dir,
                        resolution_error: (!errors.is_empty()).then(|| errors.join("; ")),
                        cleanup_state: session.cleanup_state.as_str().to_owned(),
                    }
                });
                dirty_rows.push(
                    crate::store::cleanup_cohort::CleanupCohortDirtyResolvedRow {
                        session_id: dirty.session_id,
                        revision: dirty.revision,
                        row,
                    },
                );
            }
            drop(resolve);
            if dirty_rows.is_empty() {
                return Ok(self.store().cleanup_cohort_scan_state(
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                )?);
            }
            let outcome = {
                let _span = crate::phase_telemetry::span("cleanup_cohort_dirty_persist");
                self.store().persist_cleanup_cohort_dirty_page(
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                    page.state.generation,
                    page.state.alias_refresh_generation,
                    &dirty_rows,
                    now_ms(),
                )?
            };
            if outcome == crate::store::cleanup_cohort::CleanupCohortPersistOutcome::Changed {
                return Ok(self.store().cleanup_cohort_scan_state(
                    crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                )?);
            }
            return Ok(self.store().cleanup_cohort_scan_state(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            )?);
        }
        if page.sessions.is_empty() {
            return Ok(Some(page.state));
        }
        let expected_after = page.state.after_session_id;
        let mut resolved_rows = Vec::with_capacity(page.sessions.len());
        let resolve_started = Instant::now();
        for session in &page.sessions {
            if deadline_expired(deadline) {
                break;
            }
            crate::phase_telemetry::add("cleanup_cohort_scan_rows_resolved", Duration::ZERO);
            let resolved = ResolvedWorktreePath::resolve(Path::new(&session.worktree_path));
            let mut errors = resolved.resolution_errors;
            let canonical_path = match resolved.canonical_or_raw.to_str() {
                Some(path) => path.to_owned(),
                None => {
                    errors.push("canonical checkout path is not Unicode".into());
                    session.worktree_path.clone()
                }
            };
            let git_dir = resolved.git_dir.and_then(|path| match path.to_str() {
                Some(path) => Some(path.to_owned()),
                None => {
                    errors.push("Git directory path is not Unicode".into());
                    None
                }
            });
            resolved_rows.push(crate::store::cleanup_cohort::CleanupCohortResolvedRow {
                session_id: session.id,
                raw_path: session.worktree_path.clone(),
                canonical_path,
                git_dir,
                resolution_error: (!errors.is_empty()).then(|| errors.join("; ")),
                cleanup_state: session.cleanup_state.as_str().to_owned(),
            });
        }
        crate::phase_telemetry::add("cleanup_cohort_scan_resolve", resolve_started.elapsed());
        if resolved_rows.is_empty() {
            return Ok(self.store().cleanup_cohort_scan_state(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            )?);
        }
        let reached_high_water = resolved_rows
            .last()
            .is_some_and(|row| row.session_id >= page.state.high_water_session_id);
        let _persist = crate::phase_telemetry::span("cleanup_cohort_scan_persist");
        let outcome = self.store().persist_cleanup_cohort_scan_page(
            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            page.state.revision,
            page.state.generation,
            page.state.alias_refresh_generation,
            expected_after,
            &resolved_rows,
            reached_high_water,
            now_ms(),
        )?;
        if outcome == crate::store::cleanup_cohort::CleanupCohortPersistOutcome::Changed {
            return Ok(self.store().cleanup_cohort_scan_state(
                crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
            )?);
        }
        Ok(self
            .store()
            .cleanup_cohort_scan_state(crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE)?)
    }

    /// Advance discovery pages until the lap completes, the deadline passes,
    /// or the page cap is reached. When `paced`, every page first goes
    /// through the unattended pacer: in the detached worker it is held to
    /// [`CLEANUP_COHORT_SCAN_ROWS_PER_SECOND`], waits a bounded time under
    /// load or a memory warning, and stops resumably at critical memory
    /// pressure. Foreground callers install no pacer and never wait.
    pub(super) fn complete_cleanup_cohort_scan(
        &mut self,
        deadline: Option<Instant>,
        paced: bool,
    ) -> Result<CleanupCohortScanProgress, BrokerOpError> {
        let mut pages = 0usize;
        let mut previous_page_rows = 0u64;
        loop {
            if !paced {
                let Some(state) = self.advance_cleanup_cohort_scan(deadline)? else {
                    return Ok(CleanupCohortScanProgress {
                        state: None,
                        pressure_stopped: false,
                    });
                };
                pages += 1;
                if state.complete
                    || deadline_expired(deadline)
                    || pages >= cleanup_cohort_page_cap()
                {
                    return Ok(CleanupCohortScanProgress {
                        state: Some(state),
                        pressure_stopped: false,
                    });
                }
                continue;
            }
            let pacer_started = Instant::now();
            let verdict = crate::gc::unattended_pacing::before_unattended_scan_batch(
                deadline,
                previous_page_rows,
                CLEANUP_COHORT_SCAN_ROWS_PER_SECOND,
            );
            crate::phase_telemetry::add("cleanup_cohort_scan_pacer_wait", pacer_started.elapsed());
            match verdict {
                crate::gc::unattended_pacing::PressureVerdict::Clear => {}
                crate::gc::unattended_pacing::PressureVerdict::LoadThrottled => {
                    crate::phase_telemetry::add(
                        "cleanup_cohort_scan_load_throttled",
                        Duration::ZERO,
                    );
                }
                crate::gc::unattended_pacing::PressureVerdict::MemoryWarningThrottled => {
                    crate::phase_telemetry::add(
                        "cleanup_cohort_scan_memory_warning_throttled",
                        Duration::ZERO,
                    );
                }
                crate::gc::unattended_pacing::PressureVerdict::MemoryBackoff => {
                    crate::phase_telemetry::add(
                        "cleanup_cohort_scan_memory_backoff",
                        Duration::ZERO,
                    );
                    return Ok(CleanupCohortScanProgress {
                        state: self.store().cleanup_cohort_scan_state(
                            crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE,
                        )?,
                        pressure_stopped: true,
                    });
                }
            }
            let Some(state) = self.advance_cleanup_cohort_scan(deadline)? else {
                return Ok(CleanupCohortScanProgress {
                    state: None,
                    pressure_stopped: false,
                });
            };
            pages += 1;
            // The next page pays for this one as a full page: a short last
            // page only makes the wait before a page that is not taken.
            previous_page_rows = cleanup_cohort_scan_page_size() as u64;
            if state.complete || deadline_expired(deadline) || pages >= cleanup_cohort_page_cap() {
                return Ok(CleanupCohortScanProgress {
                    state: Some(state),
                    pressure_stopped: false,
                });
            }
        }
    }
}
