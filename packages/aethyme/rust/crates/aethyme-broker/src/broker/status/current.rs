//! The status of the current session.

use super::*;

impl Broker {
    /// Routine reporting uses persisted leases and recorded sizes. It never
    /// proves cleanup eligibility or reclassifies Git conflicts. Explicit
    /// refresh and all mutation paths still perform their own checks.
    pub fn status_current(&mut self, now_ms: i64) -> Result<StatusView, BrokerOpError> {
        let started = std::time::Instant::now();
        let deadline = started + status_inspection_budget();
        let _git_deadline = crate::git::limit_git_until(deadline);
        let overlaps = self.lease_overlaps_snapshot()?;
        let leases_ms = started.elapsed().as_millis() as u64;
        let sessions_started = std::time::Instant::now();
        let agents = self.agents(now_ms)?;
        let sessions_ms = sessions_started.elapsed().as_millis() as u64;
        let integration = match self.verification_head() {
            Ok(integration) => integration,
            Err(_) if std::time::Instant::now() >= deadline => {
                (PromoteConfig::load(&self.main_root).branch, String::new())
            }
            Err(error) => return Err(error),
        };
        {
            let _span = crate::phase_telemetry::span("status_gone_lease_holders");
            self.record_gone_lease_holders()?;
        }
        {
            let _span = crate::phase_telemetry::span("status_stale_lease_requests");
            self.grant_stale_lease_requests()?;
        }
        let mut view = self.build_status(agents, overlaps, integration, now_ms, false)?;
        let auto_cleanup = self.last_auto_cleanup_report();
        view.landed_session_retirement = auto_cleanup
            .as_ref()
            .and_then(crate::AutoCleanupReport::landed_session_retirement_view);
        view.capacity_removal = auto_cleanup
            .as_ref()
            .and_then(|report| report.capacity_removal.clone());
        push_auto_cleanup_advice(&mut view, auto_cleanup);
        push_landed_proof_unprovable_advice(&mut view, &self.landed_proof_unprovable_sessions());
        {
            let _span = crate::phase_telemetry::span("status_stale_session_advice");
            self.push_stale_session_advice(&mut view, now_ms);
        }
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
        {
            let _span = crate::phase_telemetry::span("status_checkout_capacity_advice");
            self.push_checkout_capacity_advice(&mut view, deadline);
        }
        {
            let _span = crate::phase_telemetry::span("status_shared_cache_advice");
            self.push_shared_cache_inventory_advice(&mut view);
        }
        {
            let _span = crate::phase_telemetry::span("status_package_store_advice");
            self.push_package_store_volume_advice(&mut view);
        }
        {
            let _span = crate::phase_telemetry::span("status_runtime_probe_advice");
            self.push_unstable_runtime_probe_advice(&mut view);
            self.push_unverified_runtime_probe_advice(&mut view);
        }
        {
            let _span = crate::phase_telemetry::span("status_gc_service_advice");
            view.advice
                .extend(self.gc_service_status_advice(true, true));
            view.advice.extend(self.pr_watch_service_status_advice());
        }
        {
            let _span = crate::phase_telemetry::span("status_environment_advice");
            push_environment_minimum_advice(&mut view, deadline);
        }
        {
            let _span = crate::phase_telemetry::span("status_record_advisories");
            self.store.record_advisories_shown(
                &view.outstanding_advisories,
                crate::AdvisoryDeliverySurface::Status,
            )?;
        }
        {
            let _span = crate::phase_telemetry::span("status_advisory_summary");
            view.advisory_delivery = self.store.advisory_delivery_summary()?;
        }
        view.phase_timings_ms.insert("leases".into(), leases_ms);
        view.phase_timings_ms.insert("sessions".into(), sessions_ms);
        view.phase_timings_ms
            .insert("total".into(), started.elapsed().as_millis() as u64);
        Ok(view)
    }
}
