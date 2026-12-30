//! The full status and its entry point.

use super::*;

impl Broker {
    /// The whole picture in one call: refreshed leases + overlaps, agent
    /// views, promoted/unmerged conflicts, the merge queue, and the
    /// integration branch head.
    pub fn status(&mut self, now_ms: i64) -> Result<StatusView, BrokerOpError> {
        let started = std::time::Instant::now();
        let deadline = started + status_inspection_budget();
        let _git_deadline = crate::git::limit_git_until(deadline);
        let leases_started = std::time::Instant::now();
        let overlaps = match self.refresh_leases() {
            Ok(overlaps) => overlaps,
            Err(_) if std::time::Instant::now() >= deadline => self.lease_overlaps_snapshot()?,
            Err(error) => return Err(error),
        };
        let lease_refresh_complete = std::time::Instant::now() < deadline;
        let leases_ms = leases_started.elapsed().as_millis() as u64;
        let agents = self.agents(now_ms)?;
        let integration = match self.verification_head() {
            Ok(integration) => integration,
            Err(_) if std::time::Instant::now() >= deadline => {
                (PromoteConfig::load(&self.main_root).branch, String::new())
            }
            Err(error) => return Err(error),
        };
        let mut view = self.build_status(agents, overlaps, integration, now_ms, true)?;
        if !lease_refresh_complete {
            view.leases_refreshed = false;
            if !view
                .deferred_checks
                .iter()
                .any(|check| check == "lease_refresh")
            {
                view.deferred_checks.push("lease_refresh".into());
            }
        }
        let auto_cleanup = self.last_auto_cleanup_report();
        view.landed_session_retirement = auto_cleanup
            .as_ref()
            .and_then(crate::AutoCleanupReport::landed_session_retirement_view);
        view.capacity_removal = auto_cleanup
            .as_ref()
            .and_then(|report| report.capacity_removal.clone());
        push_auto_cleanup_advice(&mut view, auto_cleanup);
        push_landed_proof_unprovable_advice(&mut view, &self.landed_proof_unprovable_sessions());
        self.push_stale_session_advice(&mut view, now_ms);
        push_checkout_retirement_advice(
            &mut view,
            &self.reported_checkout_retirement_progress(),
            &self.checkout_retirement_too_large(),
            &self.checkout_retirement_in_progress(),
        );
        push_trash_identity_changed_advice(&mut view, &self.checkout_trash_identity_changed());
        push_retirement_keeps_advice(&mut view, &self.checkout_retirement_keeps());
        push_retirement_sandboxed_advice(
            &mut view,
            self.checkout_retirement_sandboxed_at_ms(),
            self.checkout_retirement_unsandboxed_lap_ms(),
            crate::clock::epoch_ms(),
            self.gc_sweep_service_sweeping_recently(),
        );
        push_retirement_lane_advice(
            &mut view,
            &self.checkout_retirement_lane_record(),
            self.checkout_retirement_progress()
                .strip
                .backlog
                .closed_folders,
        );
        self.push_checkout_capacity_advice(&mut view, deadline);
        self.push_shared_cache_inventory_advice(&mut view);
        self.push_package_store_volume_advice(&mut view);
        self.push_unstable_runtime_probe_advice(&mut view);
        self.push_unverified_runtime_probe_advice(&mut view);
        view.advice
            .extend(self.gc_service_status_advice(true, true));
        view.advice.extend(self.pr_watch_service_status_advice());
        push_environment_minimum_advice(&mut view, deadline);
        self.store.record_advisories_shown(
            &view.outstanding_advisories,
            crate::AdvisoryDeliverySurface::Status,
        )?;
        view.advisory_delivery = self.store.advisory_delivery_summary()?;
        view.phase_timings_ms
            .insert("lease_refresh".into(), leases_ms);
        view.phase_timings_ms
            .insert("total".into(), started.elapsed().as_millis() as u64);
        Ok(view)
    }
}
