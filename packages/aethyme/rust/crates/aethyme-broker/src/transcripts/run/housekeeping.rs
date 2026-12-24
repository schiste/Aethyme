//! Keeping the index and the run log in step.

use super::*;

/// Whether an archive file is still where the index says.
pub(super) fn archive_present(row: &ArchiveRow) -> bool {
    !matches!(
        std::fs::symlink_metadata(&row.archive_path),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound
    )
}

/// Drop index rows whose archive was moved away; returns how many.
pub(super) fn reconcile_index(index: &Index) -> Result<u64, String> {
    let mut dropped = 0;
    for row in index.archives()? {
        if !archive_present(&row) {
            index.remove_archive(&row.original_path)?;
            dropped += 1;
        }
    }
    Ok(dropped)
}

/// Append one line to `<host dir>/runs.jsonl`, rotating it past its cap.
/// The line holds counts, reasons, timings and session ids: never a path
/// (project directory names encode repository paths) and never content.
pub(super) fn append_run_log(host_dir: &Path, report: &RunReport) {
    let path = host_dir.join(RUN_LOG);
    if std::fs::metadata(&path).is_ok_and(|metadata| metadata.len() > RUN_LOG_MAX_BYTES) {
        super::super::best_effort(std::fs::rename(
            &path,
            host_dir.join(format!("{RUN_LOG}.1")),
        ));
    }
    let skipped_sessions: Vec<serde_json::Value> = report
        .skipped_examples
        .iter()
        .map(|example| {
            serde_json::json!({
                "agent_session_id": example.agent_session_id,
                "reason": example.reason,
            })
        })
        .collect();
    let line = serde_json::json!({
        "at_ms": super::super::now_ms(),
        "apply": report.apply,
        "enabled_source": report.enabled_source,
        "first_run_gate": report.first_run_gate,
        "examined": report.examined,
        "record_tails_read": report.record_tails_read,
        "kept_by_known_links": report.kept_by_known_links,
        "kept_by_processes": report.kept_by_processes,
        "link_discovery": report.link_discovery,
        "scan_entries_listed": report.scan_entries_listed,
        "scan_entries_stated": report.scan_entries_stated,
        "eligible": report.eligible.len(),
        "eligible_bytes": report.eligible_bytes,
        "archived": report.archived.len(),
        "bytes_in": report.bytes_in,
        "bytes_out": report.bytes_out,
        "resumed": report.resumed,
        "verify_failures": report.verify_failures,
        "skipped": report.skipped,
        "skipped_sessions": skipped_sessions,
        "linkage_degraded": report.linkage_degraded,
        "linkage_issues": report.linkage_issues,
        "insufficient_space": report.insufficient_space,
        "full_sync_fallbacks": report.full_sync_fallbacks,
        "open_listings": report.open_listings,
        "open_observation_refreshes": report.open_observation_refreshes,
        "open_files_judged": report.open_files_judged,
        "open_files_judged_max_per_observation": report.open_files_judged_max_per_observation,
        "removal_batches": report.removal_batches,
        "removals_refused_open": report.removals_refused_open,
        "removals_refused_unobserved": report.removals_refused_unobserved,
        "removals_refused_changed": report.removals_refused_changed,
        "budget_exhausted": report.budget_exhausted,
        "paced_bytes_per_second": report.paced_bytes_per_second,
        "pacing_slept_ms": report.pacing_slept_ms,
        "phases_ms": report.phases_ms,
    });
    let written = super::super::ensure_private_file(&path)
        .and_then(|()| OpenOptions::new().append(true).open(&path))
        .and_then(|mut file| writeln!(file, "{line}"));
    crate::warn_unrecorded("record the transcript archive run", written);
}

/// The last run the log recorded.
pub(super) fn last_run(host_dir: &Path) -> Option<serde_json::Value> {
    let text = std::fs::read_to_string(host_dir.join(RUN_LOG)).ok()?;
    text.lines()
        .rev()
        .find_map(|line| serde_json::from_str(line).ok())
}
