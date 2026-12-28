//! The lane process and its slices.

use super::*;

impl Broker {
    /// Whether the worker should start the retirement lane process: the
    /// last strip pass counted closed checkouts on disk, the last lane run
    /// left something or something changed since, and no lane process of
    /// this repository is alive.
    pub(crate) fn checkout_retirement_lane_needed(&self, host_dir: &Path) -> bool {
        if self
            .checkout_retirement_progress()
            .strip
            .backlog
            .closed_folders
            == 0
        {
            return false;
        }
        let signal = match self
            .store_ref()
            .meta_get(crate::gc::pass_pacing::WORK_SIGNAL_KEY)
        {
            Ok(None) => 0,
            Ok(Some(value)) => value.parse().unwrap_or(i64::MAX),
            Err(_) => i64::MAX,
        };
        if self
            .checkout_retirement_lane_record()
            .nothing_new(signal, crate::clock::epoch_ms())
        {
            crate::phase_telemetry::add("checkout_retirement_lane_nothing_new", Duration::ZERO);
            return false;
        }
        !self.checkout_retirement_lane_present(host_dir)
    }

    /// Run the retirement lane for this repository until the closed backlog
    /// is judged, the cap, or critical memory pressure (see the module
    /// documentation). `sample` reads host pressure.
    pub(crate) fn run_checkout_retirement_lane_process(
        &mut self,
        host_dir: &Path,
        sample: fn() -> crate::checkout_trash::HostPressure,
    ) -> RetirementLaneReport {
        let started = Instant::now();
        let mut lane = RetirementLaneReport::default();
        let end_reason = self.run_checkout_retirement_lane_slices(host_dir, sample, &mut lane);
        lane.end_reason = end_reason;
        lane.elapsed_ms = u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX);
        crate::phase_telemetry::add(
            match lane.end_reason {
                "backlog_done" => "checkout_retirement_lane_end_backlog_done",
                "cap" => "checkout_retirement_lane_end_cap",
                "pressure" => "checkout_retirement_lane_end_pressure",
                "process_use_unknown" => "checkout_retirement_lane_end_process_use_unknown",
                "open_paths_unresolved" => "checkout_retirement_lane_end_open_paths_unresolved",
                "lane_present" => "checkout_retirement_lane_end_lane_present",
                "no_pool" => "checkout_retirement_lane_end_no_pool",
                "process_listing_refused" => "checkout_retirement_lane_end_process_listing_refused",
                _ => "checkout_retirement_lane_end_error",
            },
            Duration::ZERO,
        );
        self.record_checkout_retirement_lane_run(&lane);
        // Retiring checkouts creates trash and cleanup work for the paced
        // background pass; a lane that hit its cap left a backlog.
        if lane.retired > 0 || lane.end_reason == "cap" {
            record_unattended_work_signal_in(self.store_ref());
        }
        crate::phase_telemetry::attach(
            "checkout_retirement_lane",
            serde_json::to_value(&lane).unwrap_or_default(),
        );
        lane
    }

    fn run_checkout_retirement_lane_slices(
        &mut self,
        host_dir: &Path,
        sample: fn() -> crate::checkout_trash::HostPressure,
        lane: &mut RetirementLaneReport,
    ) -> &'static str {
        let _span = crate::phase_telemetry::span("checkout_retirement_lane");
        // One lane process per repository, exclusive with the worker's own
        // laps: it waits while the worker's laps hold the lock, and a
        // second lane process ends once the wait runs out.
        let _repository_lock = match take_lane_lock(
            &self.checkout_retirement_lane_lock_path(host_dir),
            self.main_root(),
        ) {
            Ok(Some(lock)) => lock,
            Ok(None) => return "lane_present",
            Err(_) => return "error",
        };
        let Ok(pool) = self.require_bound_repository_worktree_root("checkout retirement lane")
        else {
            return "no_pool";
        };
        // A lane that cannot list processes judges nothing: it ends before
        // spending a slice (a sandboxed worker should not have started it).
        if self.checkout_retirement_listing_refused() {
            return "process_listing_refused";
        }
        let volume_turn = host_dir.join(format!(
            "checkout-retirement-volume-{}.lock",
            volume_key(&pool)
        ));
        let cap = Instant::now() + RETIRE_LANE_MAX;
        loop {
            // Too little left for an inspection: slices would only defer.
            if Instant::now() + RETIRE_INSPECTION_MIN_LEFT >= cap {
                return "cap";
            }
            let pressure = {
                let _span = crate::phase_telemetry::span("checkout_retirement_lane_pressure");
                sample()
            };
            if pressure.memory_critical {
                return "pressure";
            }
            if pressure.loaded || pressure.memory_warning {
                lane.paced_slices += 1;
                let _span = crate::phase_telemetry::span("checkout_retirement_lane_paced");
                std::thread::sleep(RETIRE_LANE_LOADED_GAP);
            }
            let slice_deadline = (Instant::now() + RETIRE_LANE_SLICE).min(cap);
            lane.slices += 1;
            // The same scopes as a worker run: one worktree listing and one
            // live-path cache per slice.
            let _inventory = crate::git::WorktreeInventoryRunScope::enter();
            let _lane_scope = RetirementLaneScope::enter();
            let begun = match self.begin_checkout_retirement_run(slice_deadline) {
                Ok(begun) => begun,
                Err(_) => return "error",
            };
            let Some(mut run) = begun else {
                return "open_paths_unresolved";
            };
            run.volume_turn = Some(volume_turn.clone());
            let mut report = CheckoutRetirementReport::default();
            let closed_complete =
                match self.retirement_lap(&mut run, &mut report, false, slice_deadline) {
                    Ok(complete) => complete,
                    Err(_) => return "error",
                };
            let cleaned_complete = closed_complete
                && !report.process_use_unavailable
                && match self.retirement_lap(&mut run, &mut report, true, slice_deadline) {
                    Ok(complete) => complete,
                    Err(_) => return "error",
                };
            lane.examined += report.examined;
            lane.retired += report.retired_clean;
            self.count_lane_retirements(&report);
            lane.adopted.absorb(&report.adopted);
            for (code, count) in &report.kept {
                *lane.kept.entry(code.clone()).or_default() += count;
            }
            if report.process_use_unavailable {
                return "process_use_unknown";
            }
            // The turn lock cannot be opened: no slice could judge anything.
            if report.kept.contains_key("volume_turn_error") {
                return "error";
            }
            if closed_complete && cleaned_complete {
                return "backlog_done";
            }
        }
    }
}
