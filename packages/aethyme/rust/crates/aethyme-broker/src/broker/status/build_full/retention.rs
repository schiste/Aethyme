//! What closed work keeps on disk, and the housekeeping rows.

use super::*;

pub(super) fn retention_phase(
    broker: &Broker,
    (now_ms, refresh): (i64, bool),
    budget_cut: &mut Vec<&'static str>,
    phase_timings_ms: &mut std::collections::BTreeMap<String, u64>,
) -> Result<CleanupRetention, BrokerOpError> {
    let retention_started = std::time::Instant::now();
    let cleanup_retention = broker.cleanup_retention_with_audit(now_ms, refresh)?;
    if refresh && cleanup_retention.gate_headroom_deferred {
        budget_cut.push("gate_headroom");
    }
    if refresh && !cleanup_retention.inventory_complete {
        budget_cut.push("cleanup_eligibility");
    }
    if !cleanup_retention.reconciliation.complete {
        budget_cut.push("unclaimed_worktrees");
    }
    phase_timings_ms.insert(
        "retention".into(),
        retention_started.elapsed().as_millis() as u64,
    );
    Ok(cleanup_retention)
}

pub(super) fn add_housekeeping_advice(
    broker: &Broker,
    cleanup_retention: &CleanupRetention,
    (now_ms, refresh): (i64, bool),
    advice: &mut Vec<StatusAdvice>,
) {
    if !refresh {
        advice.push(StatusAdvice {
                id: "status.recorded-observations", severity: StatusAdviceSeverity::Notice,
                reason: "routine status does not run Git conflict or cleanup eligibility audits",
                summary: "Recorded leases/overlaps only; dirty worktrees, unpushed commits, Git conflicts, branch drift and cleanup eligibility were not checked".into(),
                session_id: None, queue_entry_id: None,
                evidence: vec![format!("oldest recorded size: {:?}", cleanup_retention.sizes_measured_at_ms)],
                commands: vec!["aethyme broker status --refresh".into(), "aethyme broker gc plan".into()],
            });
    }
    if let Some(config_advice) = retention_config_advice(&cleanup_retention.retention_config) {
        advice.insert(0, config_advice);
    }
    // A starved volume is its own row, emitted whether or not this
    // repository retains anything: no gate here can start, which is a
    // reason nothing runs at all rather than a housekeeping backlog, and a
    // repository with nothing retained must not stay silent about it.
    if let Some(headroom_advice) = gate_headroom_advice(
        cleanup_retention.host_available_bytes,
        cleanup_retention.host_volume_probe.as_deref(),
        cleanup_retention.inodes_free,
        cleanup_retention.host_inode_volume_probe.as_deref(),
        crate::disk_headroom::DEFAULT_GATE_HEADROOM_BYTES,
        crate::disk_headroom::MIN_GATE_HEADROOM_INODES,
    ) {
        advice.insert(0, headroom_advice);
    }
    // Transcript archiving whose session links stayed unreadable for
    // several passes, and the default-on notice that starts the 24-hour
    // first-run wait (no-ops while the host has archiving turned off).
    advice.extend(crate::transcripts::status_advice());
    advice.extend(crate::main_checkout_sync::status_advice(
        &broker.store,
        &broker.main_root,
        now_ms,
    ));
    advice.extend(crate::merged_branches::status_advice(&broker.store));
    advice.extend(crate::cleanup_config::status_advice(&broker.store));
    advice.extend(crate::jj_op_history::status_advice(&broker.store));
    // Only with `[proof] enabled`; otherwise one config read and nothing.
    advice.extend(crate::proof_lane::status_advice(&broker.main_root, now_ms));
}
