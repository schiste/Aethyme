//! One supervisor tick of lifecycle work.

use super::{
    LifecycleWork, open, run_budget_outcomes, run_prebuilds, start_proxy, sync_shared_environments,
};

impl super::super::supervisor::SupervisorWork for LifecycleWork {
    fn tick(&mut self) -> super::super::supervisor::TickOutcome {
        if !self.proxy_started {
            // Not started while the port is busy: a supervisor replacing an
            // older build starts before that build has let go of it.
            self.proxy_started = start_proxy();
        }
        if let Ok((mut lifecycle, _)) = open("supervisor", false) {
            crate::warn_unrecorded("renew environment leases", lifecycle.renew_leases());
            crate::warn_unrecorded("sweep orphaned environments", lifecycle.sweep_orphans());
            crate::warn_unrecorded(
                "park idle environments",
                lifecycle.park_idle(super::super::activity::now_ms()),
            );
            self.start_shared_sync(|| {
                if let Ok((mut lifecycle, _)) = open("supervisor shared sync", false) {
                    sync_shared_environments(&mut lifecycle);
                }
            });
            if self
                .last_sample
                .is_none_or(|at| at.elapsed() >= super::super::metrics::SAMPLE_INTERVAL)
            {
                self.last_sample = Some(std::time::Instant::now());
                crate::warn_unrecorded(
                    "sample environment resources",
                    lifecycle.sample_active(super::super::activity::now_ms()),
                );
            }
            if self
                .last_budget_outcomes
                .is_none_or(|at| at.elapsed() >= super::super::budget_outcomes::SUPERVISOR_INTERVAL)
                && self
                    .budget_outcomes
                    .as_ref()
                    .is_none_or(|h| h.is_finished())
            {
                self.last_budget_outcomes = Some(std::time::Instant::now());
                if let Some(finished) = self.budget_outcomes.take()
                    && finished.join().is_err()
                {
                    eprintln!("warning: aethyme env supervisor: budget outcomes panicked");
                }
                let roots: std::collections::BTreeSet<std::path::PathBuf> = lifecycle
                    .store
                    .list(None)
                    .map(|records| {
                        records
                            .into_iter()
                            .filter_map(|r| r.main_root.map(std::path::PathBuf::from))
                            .collect()
                    })
                    .unwrap_or_default();
                if !roots.is_empty() {
                    self.budget_outcomes =
                        Some(std::thread::spawn(move || run_budget_outcomes(&roots)));
                }
            }
            if self
                .last_prebuild
                .is_none_or(|at| at.elapsed() >= super::super::prebuild::SUPERVISOR_INTERVAL)
                && self.prebuild.as_ref().is_none_or(|h| h.is_finished())
            {
                self.last_prebuild = Some(std::time::Instant::now());
                if let Some(finished) = self.prebuild.take()
                    && finished.join().is_err()
                {
                    eprintln!("warning: aethyme env supervisor: prebuild panicked");
                }
                let roots = super::super::prebuild::supervised_roots(&lifecycle);
                if !roots.is_empty() {
                    self.prebuild = Some(std::thread::spawn(move || run_prebuilds(&roots)));
                }
            }
            // Live environments need renewal even when nothing is moving; a
            // prebuild that is building or waiting for its window keeps the
            // supervisor up too, since quiet windows are when nothing is live.
            let live = lifecycle
                .store
                .list(None)
                .map(|records| records.iter().any(|r| r.phase.retains_worktree()))
                .unwrap_or(true)
                || self.prebuild.as_ref().is_some_and(|h| !h.is_finished())
                || super::super::prebuild::any_pending(&lifecycle);
            if live {
                return super::super::supervisor::TickOutcome {
                    needs_supervisor: true,
                };
            }
        }
        self.watch.tick()
    }
}
