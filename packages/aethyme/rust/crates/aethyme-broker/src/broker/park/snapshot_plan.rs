//! Dropping report-only refusals and planning the park snapshot.

use super::*;

impl Broker {
    /// While dirty parking is on, drop the remembered `would_park_dirty`
    /// refusals from `refused` and from storage, so those sessions are judged
    /// again at once instead of after the back-off, and count each
    /// (`checkout_park_refusal_discarded_switch`).
    pub(super) fn discard_report_only_refusals(&self, refused: &mut BTreeMap<i64, (i64, i64)>) {
        if !self.park_dirty_enabled() {
            return;
        }
        let report_only: std::collections::BTreeSet<i64> =
            self.meta_json(CHECKOUT_PARK_REPORT_ONLY_KEY);
        if report_only.is_empty() {
            return;
        }
        let mut discarded = 0usize;
        for id in &report_only {
            if refused.remove(id).is_some() {
                discarded += 1;
            }
        }
        crate::warn_unrecorded(
            "discard report-only park refusals",
            self.update_meta_json(
                CHECKOUT_PARK_REFUSED_KEY,
                |stored: &mut BTreeMap<i64, (i64, i64)>| {
                    stored.retain(|id, _| !report_only.contains(id));
                },
            ),
        );
        crate::warn_unrecorded(
            "forget report-only park refusals",
            self.store_ref()
                .meta_set(CHECKOUT_PARK_REPORT_ONLY_KEY, "[]"),
        );
        for _ in 0..discarded {
            crate::phase_telemetry::add("checkout_park_refusal_discarded_switch", Duration::ZERO);
        }
    }

    /// Snapshot the judged checkout, outside any claim and under its own
    /// budget ([`PARK_SNAPSHOT_BUDGET`], fresh after the verdict, like the
    /// move's 30 s), and say what the
    /// snapshot holds. Any failure is a hard stop: nothing is removed that is
    /// not held in `refs/aethyme/snapshots`. A checkout holding unsaved work
    /// (more than its HEAD, or a HEAD off the session branch) is planned only
    /// for a session idle long enough ([`ParkPlan::idle_quiet`]) and only once
    /// enforcement is on ([`PARK_DIRTY_ENABLED_KEY`]); until then
    /// report-only means no dirty checkout leaves, and it is counted
    /// (`checkout_park_would_park_dirty`).
    pub(super) fn park_snapshot_plan(
        &self,
        session: &Session,
        mut plan: ParkPlan,
        deadline: Instant,
        overran_share: &mut bool,
    ) -> Result<ParkPlan, ParkRefusal> {
        // What the pass's share used to grant: a snapshot that needs more than
        // this is the one that spends the fresh budget.
        let share = super::super::snapshot::lap_budget(deadline);
        let budget = if neutered(ParkCheck::SnapshotBudget) {
            share
        } else {
            PARK_SNAPSHOT_BUDGET
        };
        #[cfg(test)]
        SNAPSHOT_BUDGET_GRANTED.with(|granted| granted.borrow_mut().push(budget));
        let started = Instant::now();
        let snapshot = {
            let _span = crate::phase_telemetry::span("checkout_park_snapshot");
            self.snapshot_for_retirement_within(session, &plan.worktree, budget)
        };
        // What the pass's share would have granted, and how far the snapshot
        // ran past the checkout's deadline (the extra time the fresh budget
        // bought); values, not time spent.
        crate::phase_telemetry::value("checkout_park_snapshot_pass_share", share);
        let past_deadline = Instant::now().saturating_duration_since(deadline);
        if !past_deadline.is_zero() {
            crate::phase_telemetry::value("checkout_park_snapshot_past_deadline", past_deadline);
        }
        #[cfg(test)]
        let snapshot = if SNAPSHOT_FAILS_DEADLINE.with(|fails| fails.replace(false)) {
            Err(super::super::snapshot::SnapshotError::Deadline)
        } else {
            snapshot
        };
        *overran_share = started.elapsed() > share;
        #[cfg(test)]
        if SNAPSHOT_OVERRAN.with(std::cell::Cell::get) {
            *overran_share = true;
        }
        let snapshot = snapshot.map_err(|error| ParkRefusal::from_snapshot(&error))?;
        if snapshot.unborn {
            return Err(ParkRefusal::SnapshotFailed);
        }
        let dirty = super::super::snapshot::holds_more_than_head(&plan.worktree, &snapshot)
            .unwrap_or(true)
            || self.snapshot_head_off_branch(session, &snapshot);
        if dirty {
            if !plan.idle_quiet {
                return Err(ParkRefusal::DirtyNotIdle);
            }
            if !self.park_dirty_enabled() {
                crate::phase_telemetry::add("checkout_park_would_park_dirty", Duration::ZERO);
                return Err(ParkRefusal::WouldParkDirty);
            }
        }
        plan.head = snapshot.head;
        plan.snapshot = Some((snapshot.envelope, snapshot.working_tree_hash));
        plan.dirty = dirty;
        Ok(plan)
    }
}
