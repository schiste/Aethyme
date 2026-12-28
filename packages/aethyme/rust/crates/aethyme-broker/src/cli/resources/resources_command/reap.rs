//! Previewing and reclaiming the leases of dead holders.

use super::*;

pub(super) fn preview_reap(parsed: &Parsed) -> Result<(), UsageError> {
    let coordinator = crate::HostResourceCoordinator::open_read_only_default()?;
    let preview = coordinator.preview_dead_holders()?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&preview)?);
    } else {
        print_reap_preview(&preview);
    }
    Ok(())
}

fn print_reap_preview(preview: &crate::HostResourceReapPreview) {
    out!(
        "Dry run: {} dead-holder lease(s); {} capacity unit(s) could be reclaimed. No changes made.",
        preview.candidates.len(),
        preview.would_reclaim_capacity_units,
    );
    for lease in &preview.candidates {
        out!(
            "  lease {} generation {} pid {} — {} capacity unit(s), projected {}",
            lease.lease_id,
            lease.generation,
            lease.holder_pid,
            lease.capacity_units,
            lease.state.as_str(),
        );
    }
    for lease in &preview.not_reaped {
        out!(
            "  lease {} retained — {}",
            lease.lease_id,
            lease.reason.as_str()
        );
    }
    out!("Named resources remain quarantined. This preview stops no processes or containers.");
}

pub(super) fn reap_dead_holders(parsed: &Parsed) -> Result<(), UsageError> {
    let mut coordinator = crate::HostResourceCoordinator::open_default()?;
    let report = coordinator.reap_dead_holders_with_diagnostics()?;
    if parsed.json {
        out!("{}", serde_json::to_string_pretty(&report)?);
    } else {
        print_reap_report(&report);
    }
    Ok(())
}

fn print_reap_report(report: &crate::HostResourceReapReportWithDiagnostics) {
    out!(
        "Reaped {} dead holder(s): {} capacity unit(s) reclaimed, {} lease(s) released, {} lease(s) retained for cleanup.",
        report.report.dead_holders_seen,
        report.report.reclaimed_capacity_units,
        report.report.released_leases,
        report.report.retained_quarantined_leases,
    );
    for lease in &report.report.leases {
        out!(
            "  lease {} generation {} pid {} — reclaimed {} capacity unit(s), {}",
            lease.lease_id,
            lease.generation,
            lease.holder_pid,
            lease.capacity_units,
            lease.state.as_str(),
        );
    }
    for lease in &report.not_reaped {
        out!(
            "  lease {} not reaped — {}",
            lease.lease_id,
            lease.reason.as_str(),
        );
    }
}
