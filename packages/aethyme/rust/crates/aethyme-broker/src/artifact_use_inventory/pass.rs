//! One inventory pass over the runtime directory.

use super::*;

/// Reconcile the whole artifact-use inventory of the repository at
/// `primary_root`. See the module documentation for the rules.
pub(crate) fn reconcile_inventory(
    primary_root: &Path,
    world: &dyn InventoryWorld,
    limits: &InventoryLimits,
    pacing: &mut InventoryPacing<'_>,
) -> io::Result<InventoryReport> {
    let _span = crate::phase_telemetry::span("artifact_use_reconcile");
    let mut report = InventoryReport {
        applied: limits.apply,
        ..InventoryReport::default()
    };
    if !cfg!(unix) {
        return Ok(report);
    }
    let Some(runtime_dir) = existing_runtime_directory(primary_root)? else {
        return Ok(report);
    };
    let keys = list_keys(&runtime_dir, &mut report)?;
    let primary_device = directory_identity(&primary_root_of(&runtime_dir)?)?.device;
    // The slow, lock-free preparation: one host open-file snapshot, taken
    // only when some marker could need it.
    if needs_process_snapshot(&runtime_dir, &keys, limits.quiet, world) {
        world.prepare_process_use();
    }
    let mut run = Run {
        runtime_dir: &runtime_dir,
        world,
        limits,
        pacing,
        report,
        stop: false,
        primary_device,
        permits: 0,
        key_removed: 0,
    };
    // Resume at the cursor, then wrap round to the keys before it.
    let split = limits.start_at.as_deref().map_or(0, |start| {
        keys.partition_point(|(key, _)| key.as_str() < start)
    });
    for (key, parts) in keys[split..].iter().chain(keys[..split].iter()) {
        if run.stop {
            break;
        }
        if limits
            .deadline
            .is_some_and(|deadline| Instant::now() >= deadline)
        {
            run.report.capped = true;
            run.report.next_start = Some(key.clone());
            break;
        }
        // The proofs and the key's removal candidates are read with no lock
        // held. The pacer is asked only for a key that has something to
        // delete, one permit per file, before the key's locks are taken: a
        // key with nothing to remove costs it nothing and never takes the
        // host deleter slot.
        let gathered = {
            let _gather = crate::phase_telemetry::span("artifact_use_reconcile_gather");
            run.gather(key, parts)
        };
        run.permits = 0;
        run.key_removed = 0;
        let planned = if limits.apply {
            let _plan = crate::phase_telemetry::span("artifact_use_reconcile_plan");
            run.candidate_files(key, parts, &gathered)
        } else {
            0
        };
        if planned > 0 && !run.go_ahead(planned) {
            run.report.next_start = Some(key.clone());
            break;
        }
        run.report.examined += 1;
        run.key(key, parts, &gathered);
        if run.stop {
            // The cap ended the key's work part-way: resume at it.
            run.report.next_start = Some(key.clone());
        }
    }
    let report = run.report;
    for (name, count) in [
        ("artifact_use_reconcile_examined", report.examined),
        ("artifact_use_reconcile_kept_live", report.kept_live),
        (
            "artifact_use_reconcile_kept_producer_alive",
            report.kept_producer_alive,
        ),
        ("artifact_use_reconcile_kept_unproven", report.kept_unproven),
        (
            "artifact_use_reconcile_markers_removed",
            report.markers_removed,
        ),
        (
            "artifact_use_reconcile_layout_removed",
            report.layout_removed,
        ),
        (
            "artifact_use_reconcile_layout_repaired",
            report.layout_repaired,
        ),
        (
            "artifact_use_reconcile_kept_repair_unproven",
            report.kept_repair_unproven,
        ),
        ("artifact_use_reconcile_failed", report.failed),
        (
            "artifact_use_reconcile_kept_volume_absent",
            report.kept_volume_absent,
        ),
    ] {
        // Counters are one event each; a pass bounds how many it emits.
        for _ in 0..count.min(20_000) {
            crate::phase_telemetry::add(name, Duration::ZERO);
        }
    }
    Ok(report)
}
