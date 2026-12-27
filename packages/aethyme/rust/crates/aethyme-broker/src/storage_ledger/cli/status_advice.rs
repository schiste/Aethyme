//! The advice that goes with storage status.

use super::*;

/// `broker status` advice: over budget, below floor, unclassified. Class
/// names and sizes only; archive ids are paths inside Aethyme's own root.
pub fn status_advice(host_state: &Path) -> Vec<crate::StatusAdvice> {
    let summary = Summary::load(host_state);
    let mut advice = Vec::new();
    if let (_, Some(error)) = Budgets::load(host_state) {
        crate::phase_telemetry::add(
            "storage_budget_config_invalid_advised",
            std::time::Duration::ZERO,
        );
        advice.push(budget_config_invalid_advice(error));
    }
    if !summary.over_budget.is_empty() {
        let mut evidence: Vec<String> = summary
            .over_budget
            .iter()
            .map(|(name, bytes, budget)| {
                format!("{name}: {} over a {} budget", human(*bytes), human(*budget))
            })
            .collect();
        evidence.extend(unlanded_archive_evidence(&summary.unlanded_archives));
        advice.push(crate::StatusAdvice {
            id: "storage.over-budget",
            severity: crate::StatusAdviceSeverity::Notice,
            reason: "a class of Aethyme's storage is over its budget; the storage worker evicts what is safe to remove",
            summary: format!("{} storage budget(s) exceeded", summary.over_budget.len()),
            session_id: None,
            queue_entry_id: None,
            evidence,
            commands: vec!["aethyme storage status".into()],
        });
    }
    let floor = summary.floor_bytes;
    let mut short = Vec::new();
    for root in &summary.roots {
        if let Some(free) = crate::disk_headroom::available_bytes(&root.path)
            && floor > 0
            && free < floor
        {
            short.push(format!(
                "{}: {} free, floor {}",
                root_kind_name(root.kind),
                human(free),
                human(floor)
            ));
        }
    }
    if !short.is_empty() {
        advice.push(crate::StatusAdvice {
            id: "storage.below-floor",
            severity: crate::StatusAdviceSeverity::Warning,
            reason: "a volume holding Aethyme's data is below its free-space floor; regenerable data is evicted first and space-hungry commands refuse until it recovers",
            summary: format!("{} volume(s) below the free-space floor", short.len()),
            session_id: None,
            queue_entry_id: None,
            evidence: short,
            commands: vec!["aethyme storage status".into()],
        });
    }
    if summary.archives_expiring_total > 0 {
        let mut evidence: Vec<String> = summary
            .archives_expiring
            .iter()
            .map(|archive| {
                format!(
                    "{} (pool {}, session {}, {}) expires at {} ms",
                    archive.id,
                    archive.pool,
                    archive
                        .session_id
                        .map_or_else(|| "unknown".to_string(), |id| id.to_string()),
                    human(archive.bytes),
                    archive.expires_ms
                )
            })
            .collect();
        if summary.archives_expiring_total > summary.archives_expiring.len() as u64 {
            evidence.push(format!(
                "and {} more",
                summary.archives_expiring_total - summary.archives_expiring.len() as u64
            ));
        }
        advice.push(crate::StatusAdvice {
            id: "storage.archives-expiring",
            severity: crate::StatusAdviceSeverity::Notice,
            reason: "recovery archives expire by age; keep one with the command shown",
            summary: format!(
                "{} recovery archive(s) expire within 7 days",
                summary.archives_expiring_total
            ),
            session_id: None,
            queue_entry_id: None,
            evidence,
            commands: summary
                .archives_expiring
                .first()
                .map(|archive| format!("aethyme storage keep-archive {}", archive.id))
                .into_iter()
                .chain(["aethyme storage archives".to_string()])
                .collect(),
        });
    }
    if let Some(entry) = super::super::host_temp::advice(
        &super::super::host_temp::Reading::load(host_state),
        &Budgets::load(host_state).0,
        super::super::now_ms(),
    ) {
        advice.push(entry);
    }
    let scratch = super::super::session_scratch_usage(host_state);
    if let Some(entry) = session_scratch_advice(&scratch) {
        advice.push(entry);
    }
    if let Some(entry) = command_temp_backlog_advice(&scratch) {
        advice.push(entry);
    }
    advice.extend(recovery_archive_bound_advice(
        &super::super::recovery_archive_usage(host_state),
    ));
    if !summary.unlanded_archives_at_age.is_empty() {
        advice.push(crate::StatusAdvice {
            id: "storage.unlanded-archives-at-age",
            severity: crate::StatusAdviceSeverity::Warning,
            reason: "a recovery archive holding unlanded commits or uncommitted changes reached its retention age; it is kept, never expired by age alone, until its owner restores the work or dismisses it",
            summary: format!(
                "{} recovery archive(s) with unlanded work kept past their retention age",
                summary.unlanded_archives_at_age.len()
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: summary
                .unlanded_archives_at_age
                .iter()
                .take(UNLANDED_ARCHIVE_EXAMPLES)
                .map(|id| unlanded_at_age_line(host_state, id))
                .collect(),
            commands: vec!["aethyme storage archives".into()],
        });
    }
    let refused: usize = scratch.values().map(|usage| usage.refused).sum();
    if refused > 0 {
        advice.push(crate::StatusAdvice {
            id: "storage.session-scratch-unidentified",
            severity: crate::StatusAdviceSeverity::Warning,
            reason: "scratch directories the broker could not prove are the ones it created (also after a remount) are kept and never removed; inspect them by hand",
            summary: format!("{refused} session scratch director{} kept unidentified", if refused == 1 { "y" } else { "ies" }),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![format!("{refused} kept with a refusal keep reason")],
            commands: vec!["aethyme storage status --json".into()],
        });
    }
    if let Some(item) = staged_deletion_advice(
        crate::host_state::default_host_cache_dir()
            .map(|cache| check::staged_deletions(&cache))
            .unwrap_or_default(),
    ) {
        advice.push(item);
    }
    if summary.unclassified_entries > 0 {
        advice.push(crate::StatusAdvice {
            id: "storage.unclassified",
            severity: crate::StatusAdviceSeverity::Notice,
            reason: "entries under Aethyme's roots that match none of its names are listed and never deleted",
            summary: format!(
                "{} unclassified entr{} ({})",
                summary.unclassified_entries,
                if summary.unclassified_entries == 1 { "y" } else { "ies" },
                human(summary.unclassified_bytes)
            ),
            session_id: None,
            queue_entry_id: None,
            evidence: vec![format!("unclassified: {}", human(summary.unclassified_bytes))],
            commands: vec!["aethyme storage status --json".into()],
        });
    }
    advice
}
