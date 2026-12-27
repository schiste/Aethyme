//! Grouping closed sessions by checkout.

use super::*;

impl Broker {
    /// Collect one bounded page of complete canonical cohorts from the
    /// revision-bound path index. A partial inventory is never used to choose
    /// a candidate; a complete inventory is paged before per-group Git or
    /// ownership proof begins.
    pub(super) fn auto_cleanup_checkout_groups(
        &mut self,
        cursor: &mut AutoCleanupCursor,
        deadline: Option<Instant>,
        waiting_on: &mut Option<InventoryWait>,
    ) -> Result<Option<AutoCleanupGroupScan>, BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        // A completed, revision-current path index remains useful for planning.
        // The destructive apply path performs a fresh filesystem-only audit of
        // every registered raw path under the lifecycle lock, so routine opens
        // do not needlessly canonicalize the entire history again.
        let existing = self.store().cleanup_cohort_scan_state(namespace)?;
        let index_state = match existing {
            Some(state) if state.complete => state,
            _ => {
                // One refresh call advances a bounded number of pages. A
                // bounded pass keeps resuming the same lap while its deadline
                // allows and each call makes progress: a lap longer than one
                // call (thousands of registered sessions) used to leave every
                // pass without an inventory, so selection judged nothing.
                // Resuming never rewinds a lap; an unbounded pass keeps the
                // single bounded call.
                let _span = crate::phase_telemetry::span("auto_cleanup_cohort_index_refresh");
                let mut last_progress = None;
                loop {
                    // This lane only ever catches an index up: a lap another
                    // walker completed since `existing` was read is kept.
                    let Some(state) = self.resume_cleanup_cohort_aliases(deadline)? else {
                        *waiting_on = Some(InventoryWait::CohortIndex);
                        return Ok(None);
                    };
                    crate::phase_telemetry::add(
                        "auto_cleanup_cohort_index_refresh_calls",
                        Duration::ZERO,
                    );
                    if state.complete
                        || deadline.is_none()
                        || deadline_expired(deadline)
                        || last_progress == Some(state.progress_sequence)
                    {
                        break state;
                    }
                    last_progress = Some(state.progress_sequence);
                }
            }
        };
        if !index_state.complete {
            *waiting_on = Some(InventoryWait::CohortIndex);
            return Ok(None);
        }
        if index_state.unresolved_rows > 0 {
            return Ok(Some(AutoCleanupGroupScan {
                groups: Vec::new(),
                live: Vec::new(),
                live_worktrees: Vec::new(),
                unresolved_rows: index_state.unresolved_rows,
                alias_refresh_generation: index_state.alias_refresh_generation,
            }));
        }
        let maximum_group_id = self
            .store()
            .cleanup_cohort_group_max_session_id(namespace)?;
        if cursor.cohort_generation != index_state.generation {
            *cursor = AutoCleanupCursor {
                cohort_generation: index_state.generation,
                after_session_id: 0,
                high_water_session_id: maximum_group_id,
                ..AutoCleanupCursor::default()
            };
        } else {
            cursor.high_water_session_id = cursor.high_water_session_id.max(maximum_group_id);
            if self
                .store()
                .cleanup_cohort_group_page(
                    namespace,
                    cursor.after_session_id,
                    cursor.high_water_session_id,
                    1,
                )?
                .is_empty()
            {
                cursor.after_session_id = 0;
                cursor.high_water_session_id = maximum_group_id;
            }
        }
        if deadline_expired(deadline) {
            *waiting_on = Some(InventoryWait::GroupPage);
            return Ok(None);
        }
        let indexed_groups = self.store().cleanup_cohort_group_page(
            namespace,
            cursor.after_session_id,
            cursor.high_water_session_id,
            32,
        )?;
        let mut groups = Vec::with_capacity(indexed_groups.len());
        for (canonical_path, first_session_id) in indexed_groups {
            if deadline_expired(deadline) {
                *waiting_on = Some(InventoryWait::GroupPage);
                return Ok(None);
            }
            let (sessions, truncated) = self
                .store()
                .cleanup_cohort_sessions_for_path(namespace, &canonical_path)?;
            groups.push(AutoCleanupCheckoutGroup {
                worktree: PathBuf::from(canonical_path),
                sessions,
                complete: !truncated,
                cursor_session_id: first_session_id,
            });
        }
        let live = self.store().live_sessions()?;
        if deadline_expired(deadline) {
            *waiting_on = Some(InventoryWait::LivePaths);
            return Ok(None);
        }
        let Some(live_worktrees) = resolve_live_worktree_paths(&live, deadline) else {
            *waiting_on = Some(InventoryWait::LivePaths);
            return Ok(None);
        };
        Ok(Some(AutoCleanupGroupScan {
            groups,
            live,
            live_worktrees,
            unresolved_rows: 0,
            alias_refresh_generation: index_state.alias_refresh_generation,
        }))
    }

    /// Up to [`PRIORITY_QUEUE_LIMIT`] complete closed-checkout groups most
    /// likely removable now (see `cleanup_cohort_priority_groups` in the
    /// store; those whose closed-worktree grace of `grace_hours` has passed
    /// come first), skipping one judged within [`PRIORITY_REJUDGE_MS`] with
    /// the same merged state, and one kept for a stable reason whose state
    /// is unchanged ([`StablePriorityKeep`]). The planner judges at most
    /// [`PRIORITY_GROUPS_PER_PASS`] of them with the full proofs; groups the
    /// database or the keep memo decides cost none of that share. Each is
    /// built exactly like a lap group and judged by the same proofs; only
    /// the order changes. Returns each group with its merged state, and how
    /// many candidates the memo skipped.
    pub(super) fn auto_cleanup_priority_groups(
        &mut self,
        memo: &PriorityMemo,
        now_ms: i64,
        grace_hours: u32,
        deadline: Option<Instant>,
    ) -> Result<(Vec<(AutoCleanupCheckoutGroup, bool)>, usize), BrokerOpError> {
        let namespace = crate::store::cleanup_cohort::CLEANUP_COHORT_NAMESPACE;
        let in_grace_after_ms =
            now_ms.saturating_sub(i64::from(grace_hours).saturating_mul(3_600_000));
        let candidates = self.store().cleanup_cohort_priority_groups(
            namespace,
            now_ms,
            in_grace_after_ms,
            PRIORITY_CANDIDATE_LIMIT,
        )?;
        let mut groups = Vec::new();
        let mut memo_skips = 0_usize;
        for (canonical_path, first_session_id, merged) in candidates {
            if groups.len() >= PRIORITY_QUEUE_LIMIT || deadline_expired(deadline) {
                break;
            }
            let stable = if memo.recently_judged(&canonical_path, merged, now_ms) {
                match memo
                    .entries
                    .get(&canonical_path)
                    .and_then(|entry| entry.stable.as_ref())
                {
                    Some(stable) => Some(stable),
                    None => {
                        memo_skips += 1;
                        continue;
                    }
                }
            } else {
                None
            };
            let (sessions, truncated) = self
                .store()
                .cleanup_cohort_sessions_for_path(namespace, &canonical_path)?;
            if stable
                .is_some_and(|stable| stable.still_holds(Path::new(&canonical_path), &sessions))
            {
                // Kept for a reason only a state change lifts, and nothing
                // changed: the lap still judges it when it reaches it.
                memo_skips += 1;
                continue;
            }
            groups.push((
                AutoCleanupCheckoutGroup {
                    worktree: PathBuf::from(canonical_path),
                    sessions,
                    complete: !truncated,
                    cursor_session_id: first_session_id,
                },
                merged,
            ));
        }
        Ok((groups, memo_skips))
    }
}
