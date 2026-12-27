//! Writing the last pass receipt.

use super::*;

pub(super) fn bounded_error(error: &str) -> String {
    error
        .chars()
        .filter(|character| !character.is_control())
        .take(256)
        .collect()
}

pub(super) fn write_last_pass(
    plan: &Plan,
    started_at_unix_ms: u64,
    report: Option<&crate::ArtifactSweepReport>,
    error: Option<&str>,
) -> io::Result<()> {
    // Parse and bind any previous receipt before replacing it.
    let previous_pass = read_last_pass(plan)?;
    let finished_at_unix_ms = now_unix_ms()?;
    let previous_trash = previous_pass.as_ref().and_then(|previous| previous.trash);
    let drain = report
        .and_then(|report| trash_drain_since(previous_trash.as_ref(), &report.checkout_trash));
    // A failed pass neither extends nor resets the run of empty passes.
    let reclaimed = report.map(|report| pass_reclaimed(report, drain));
    let (passes_without_reclaim, unreclaimed_since_unix_ms) = match (reclaimed, &previous_pass) {
        (Some(true), _) => (0, None),
        (Some(false), Some(previous)) if previous.passes_without_reclaim > 0 => (
            previous.passes_without_reclaim.saturating_add(1),
            previous
                .unreclaimed_since_unix_ms
                .or(Some(started_at_unix_ms)),
        ),
        (Some(false), _) => (1, Some(started_at_unix_ms)),
        (None, Some(previous)) => (
            previous.passes_without_reclaim,
            previous.unreclaimed_since_unix_ms,
        ),
        (None, None) => (0, None),
    };
    let receipt = LastPassReceipt {
        schema: RECEIPT_SCHEMA.to_string(),
        repository_uuid: plan.repository_uuid.clone(),
        generation: plan.generation.clone(),
        started_at_unix_ms,
        finished_at_unix_ms,
        outcome: match (report, error) {
            (_, Some(_)) => "error".to_string(),
            (Some(report), None) if report.complete => "sweep_complete".to_string(),
            (Some(_), None) => "sweep_paused".to_string(),
            _ => "unknown".to_string(),
        },
        directories_reclaimed: report.map(|report| report.directories_reclaimed),
        budget_ms: report.map(|report| report.budget_ms),
        disk_pressured: report.map(|report| report.disk_pressured),
        legacy_unscoped_state: report.map(|report| match report.legacy_unscoped_state {
            crate::ArtifactSweepLegacyUnscopedState::Clear => "clear".to_string(),
            crate::ArtifactSweepLegacyUnscopedState::UnknownPending => {
                "unknown_pending".to_string()
            }
        }),
        error: error.map(bounded_error),
        artifact_lane: report.map(|report| report.artifact_lane.as_str().to_string()),
        entries_reclaimed: report.map(|report| report.entries_reclaimed),
        bytes_reclaimed: report.map(|report| {
            report
                .observed_logical_file_bytes
                .saturating_add(report.preparation_cache_bytes_reclaimed)
        }),
        checkouts_removed: report
            .and_then(|report| report.auto_cleanup.as_ref())
            .map(|cleanup| cleanup.removed.len()),
        checkouts_kept: report
            .and_then(|report| report.auto_cleanup.as_ref())
            .map(|cleanup| cleanup.kept.len()),
        // A failed pass keeps the last observation, so the next pass still
        // measures the deleter against it.
        trash: report
            .map(|report| report.checkout_trash)
            .or(previous_trash),
        trash_entries_drained: drain.map(|drain| drain.entries),
        trash_entries_held_back: drain.map(|drain| drain.held_back),
        reclaimed_nothing_because: report
            .filter(|report| !pass_reclaimed(report, drain))
            .and_then(|report| reclaimed_nothing_because(report, drain))
            .map(str::to_string),
        passes_without_reclaim,
        unreclaimed_since_unix_ms,
    };
    let bytes = serde_json::to_vec(&receipt).map_err(io::Error::other)?;
    if bytes.len() > MAX_RECEIPT_BYTES {
        return Err(invalid(
            "GC service last-pass receipt exceeds its write budget",
        ));
    }
    crate::atomic_file::with_synced_temporary(&plan.receipt_path, &bytes, |temporary| {
        fs::rename(temporary, &plan.receipt_path)
    })?;
    fs::File::open(&plan.directory)?.sync_all()
}
