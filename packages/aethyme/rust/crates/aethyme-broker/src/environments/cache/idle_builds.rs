//! Pruning builds that have been idle too long.

use super::{
    PRUNE_ENTRY_BUDGET, PRUNE_INVENTORY_BUDGET, PruneReport, attach_prune_counters,
    entries_in_use_until,
};
use crate::environments::lifecycle::Lifecycle;
use std::path::Path;
use std::time::{Duration, Instant};

impl Lifecycle {
    /// Evict one unused build under its own budget, as `gc apply` would:
    /// under its key, never while in use. `Err` is the reason it was kept,
    /// a deadline among them: the caller carries on with the next entry.
    pub(super) fn evict_build_entry(
        &mut self,
        entry: &crate::resources::cache_gc_fs::BuildEntry,
        cache_root: &Path,
        cache_identity: crate::resources::cache_gc_fs::CacheFsIdentity,
    ) -> Result<(), String> {
        let candidate = crate::GcEnvironmentCacheCandidate {
            path: entry.path.to_string_lossy().into_owned(),
            repository: entry.repository.clone(),
            component: entry.component.clone(),
            digest: entry.digest.clone(),
            cache_root: cache_root.to_string_lossy().into_owned(),
            cache_root_device: cache_identity.device,
            cache_root_inode: cache_identity.inode,
            entry_device: entry.identity.device,
            entry_inode: entry.identity.inode,
            cache_key: entry.key.clone(),
            deletion_started: false,
            estimated_bytes: entry.bytes,
            estimated_inodes: Some(entry.inodes),
            last_used_at_ms: entry.last_used_at_ms,
            reason: "unused build selected by environment cache prune".into(),
        };
        if candidate.coordinated_build_lock().is_none() {
            return Err(if candidate.cache_key.is_none() {
                "build has no recorded shared cache lock; retained"
            } else {
                "build's recorded cache lock does not match its path; retained"
            }
            .into());
        }
        let _span = crate::phase_telemetry::span("env_cache_prune_evict_build");
        self.evict_planned_build_with(
            &candidate,
            Some(Instant::now() + PRUNE_ENTRY_BUDGET),
            || Ok(()),
        )
        .map(|_| ())
    }

    /// Unattended prune (the unused-for-a-day rule): evict builds no live
    /// environment uses and nobody used for `min_idle_ms`, least recently
    /// used first, stopping at `deadline`. Entries whose last use is unknown
    /// are kept. When live use cannot be known nothing is evicted.
    pub fn prune_idle_builds(
        &mut self,
        min_idle_ms: i64,
        now_ms: i64,
        deadline: Instant,
        pace: Duration,
    ) -> PruneReport {
        let mut report = PruneReport::default();
        let inventory_deadline = deadline.min(Instant::now() + PRUNE_INVENTORY_BUDGET);
        let inventory_span = crate::phase_telemetry::span("env_cache_idle_prune_inventory");
        let inventory = crate::resources::cache_gc_fs::inventory_for_prune(
            &self.root,
            Some(inventory_deadline),
            false,
        );
        drop(inventory_span);
        let inventory = match inventory {
            Ok(Some(inventory)) => inventory,
            Ok(None) => return report,
            Err(error) => {
                report.refused = Some(error.to_string());
                return report;
            }
        };
        let in_use_span = crate::phase_telemetry::span("env_cache_idle_prune_in_use");
        let in_use = entries_in_use_until(&self.store, &self.root, Some(inventory_deadline));
        drop(in_use_span);
        let in_use = match in_use {
            Ok(entries) => entries,
            Err(reason) => {
                report.refused = Some(reason);
                return report;
            }
        };
        let cache_root = inventory.cache_root.clone();
        let cache_identity = inventory.cache_identity;
        let mut builds = inventory.builds;
        builds.sort_by_key(|entry| entry.last_used_at_ms.unwrap_or(0));
        let mut bytes_evicted = 0_u64;
        for entry in builds {
            let idle = entry
                .last_used_at_ms
                .is_some_and(|used| now_ms.saturating_sub(used) > min_idle_ms);
            if !idle || in_use.contains(&entry.path) {
                continue;
            }
            if Instant::now() >= deadline {
                report
                    .kept
                    .push((entry.path, "not reached before the run's deadline".into()));
                continue;
            }
            // The worker's pacer (a no-op in any foreground caller): wait
            // out memory pressure before starting, hold the machine's single
            // deleter slot for the removal, then charge the removal's
            // entries to the bucket with no lock held.
            use crate::gc::unattended_pacing as pacing;
            if pacing::unattended_pressure_check(Some(deadline))
                == pacing::PressureVerdict::MemoryBackoff
            {
                report
                    .kept
                    .push((entry.path, "memory pressure; retried next run".into()));
                break;
            }
            if !pacing::ensure_host_deleter_slot(Some(deadline)) {
                report.kept.push((
                    entry.path,
                    "another worker is deleting; retried next run".into(),
                ));
                break;
            }
            let started = Instant::now();
            let outcome = self.evict_build_entry(&entry, &cache_root, cache_identity);
            let removal_spent = started.elapsed();
            pacing::release_host_deleter_slot();
            match outcome {
                Ok(()) => {
                    bytes_evicted = bytes_evicted.saturating_add(entry.bytes);
                    let _span = crate::phase_telemetry::span("env_cache_idle_prune_paced_wait");
                    let charge = pacing::charge_bulk_unattended_removal(
                        entry.inodes,
                        removal_spent,
                        Some(deadline),
                    );
                    report.evicted.push(entry.path);
                    if charge.memory_backoff {
                        break;
                    }
                    // Beyond the pacer: a short pause keeps the disk idle.
                    std::thread::sleep(pace);
                }
                Err(reason) => report.kept.push((entry.path, reason)),
            }
        }
        attach_prune_counters("env_cache_idle_prune", &report, bytes_evicted);
        report
    }
}
