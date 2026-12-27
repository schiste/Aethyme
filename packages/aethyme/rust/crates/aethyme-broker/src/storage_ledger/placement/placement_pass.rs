//! The placement work of one pass.

use super::*;

/// One storage worker pass's placement work: resolve both placements, move
/// archives while they go to a storage root, and evict superseded host gate
/// caches while those do. `None` when nothing is placed off the host by
/// configuration (the default): the pass then does nothing here.
pub fn run(
    host_state: &Path,
    ledger: &mut Ledger,
    registry: &Path,
    pace: Duration,
    alive: &mut dyn FnMut() -> bool,
) -> Option<PlacementReport> {
    let _span = crate::phase_telemetry::span("storage_placement");
    let archives = resolve(host_state, Data::RecoveryArchives);
    let gates = resolve(host_state, Data::GateCaches);
    let configured = |resolved: &Resolved| {
        resolved.configured == Location::Storage || resolved.fallback.is_some()
    };
    if !configured(&archives) && !configured(&gates) {
        return None;
    }
    let placed = |resolved: &Resolved| {
        if resolved.on_storage().is_some() {
            Location::Storage
        } else {
            Location::Host
        }
        .as_str()
        .to_string()
    };
    let mut report = PlacementReport {
        recovery_archives: placed(&archives),
        gate_caches: placed(&gates),
        recovery_archives_fallback: archives.fallback.map(|reason| reason.as_str().into()),
        gate_caches_fallback: gates.fallback.map(|reason| reason.as_str().into()),
        storage_root: archives
            .storage_root
            .clone()
            .or_else(|| gates.storage_root.clone()),
        ..PlacementReport::default()
    };
    if let Some(root) = archives.on_storage() {
        let devices: Vec<u64> = [host_state, root]
            .iter()
            .filter_map(|path| crate::foreground_io::device_of(path))
            .collect();
        // The storage worker is its own process (`aethyme storage worker`,
        // or `storage run`): the checkout trash deleter, which sets the same
        // process-scope disk policy, runs only in the `gc __trash-catchup`
        // process and the retirement drain, never here, so the two never
        // overwrite each other's setting. Only a process that began
        // throttled is switched at all.
        let base_policy = crate::gc::current_io_policy();
        let floor = super::super::Budgets::load(host_state).0.free_floor_bytes;
        let mut raised = false;
        let mut sampled: Option<(Instant, MigrationLane)> = None;
        let mut lane = || {
            if let Some((at, lane)) = sampled
                && at.elapsed() < LANE_RESAMPLE
            {
                return lane;
            }
            let _span = crate::phase_telemetry::span("storage_placement_lane_sample");
            let foreground = crate::foreground_io::active_on(&devices);
            let memory_critical = crate::checkout_trash::sample_host_pressure().memory_critical;
            let below_floor =
                super::super::check::statvfs(root).is_some_and(|(free, _)| free < floor);
            if below_floor {
                crate::phase_telemetry::add(
                    "storage_placement_destination_below_floor",
                    Duration::ZERO,
                );
            }
            let lane = migration_lane(foreground, memory_critical, below_floor);
            if foreground {
                crate::phase_telemetry::add(
                    "storage_placement_yielded_to_foreground",
                    Duration::ZERO,
                );
            }
            if let Some(target) = migration_io_switch(base_policy, raised, lane)
                && crate::gc::set_storage_migration_io(target)
            {
                raised = target;
                crate::phase_telemetry::add(
                    if target {
                        "storage_placement_io_raised"
                    } else {
                        "storage_placement_io_throttled"
                    },
                    Duration::ZERO,
                );
            }
            sampled = Some((Instant::now(), lane));
            lane
        };
        migrate_archives(
            host_state,
            root,
            MigrationDeadlines::starting(Instant::now()),
            pace,
            alive,
            &mut lane,
            &mut report,
        );
        // The rest of the pass runs throttled, as the worker began.
        if raised && crate::gc::set_storage_migration_io(false) {
            crate::phase_telemetry::add("storage_placement_io_throttled", Duration::ZERO);
        }
        let moved = std::mem::take(&mut report.moved);
        account_moved_archives(ledger, host_state, root, &moved, &mut || {
            alive();
        });
    }
    if gates.on_storage().is_some() {
        evict_superseded_host_gate_caches(
            ledger,
            registry,
            Instant::now() + GATE_EVICTION_BUDGET,
            pace,
            alive,
            &mut report,
        );
    }
    Some(report)
}
