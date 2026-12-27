//! Pruning gate logs.

use super::*;

/// Remove the gate logs under `main_root` older than `max_age` at `now` that
/// no row in `referenced` names. Never follows a symbolic link and never
/// leaves the directory it resolved at the start.
pub(crate) fn prune(
    main_root: &Path,
    referenced: &ReferencedLogs,
    now: SystemTime,
    max_age: Duration,
    limits: Limits,
    pacing: Pacing<'_>,
) -> GateLogPass {
    let mut pass = GateLogPass::default();
    let deadline = Instant::now() + limits.budget;
    let Some(dir) = GateDir::resolve(main_root) else {
        pass.dir_unresolved += 1;
        return pass;
    };
    let resolved = dir.resolved.clone();
    let entries = {
        let _span = crate::phase_telemetry::span("gate_log_retention_open_dir");
        std::fs::read_dir(&resolved)
    };
    let Ok(entries) = entries else {
        pass.read_dir_failed += 1;
        return pass;
    };
    let Pacing { before, after } = pacing;
    let mut unlink_time = Duration::ZERO;
    for entry in entries {
        if pass.examined as usize >= limits.examine
            || pass.removed as usize >= limits.remove
            || Instant::now() >= deadline
        {
            pass.capped = true;
            break;
        }
        let Ok(entry) = entry else { continue };
        pass.examined += 1;
        // `DirEntry::file_type` does not follow a link.
        if !entry.file_type().is_ok_and(|kind| kind.is_file()) {
            continue;
        }
        let Ok(metadata) = entry.metadata() else {
            continue;
        };
        let Ok(modified) = metadata.modified() else {
            continue;
        };
        // A modification time in the future is not old.
        if !now.duration_since(modified).is_ok_and(|age| age > max_age) {
            continue;
        }
        if referenced.contains(&entry.file_name()) {
            pass.kept_referenced += 1;
            continue;
        }
        if !before(Some(deadline)) {
            pass.paced_stop += 1;
            pass.capped = true;
            break;
        }
        // Still the directory the pass resolved: a swap since then (a link
        // put in place of an ancestor, the directory replaced) ends the pass.
        if !dir.unchanged() {
            pass.dir_changed += 1;
            pass.capped = true;
            break;
        }
        let started = Instant::now();
        let removed = std::fs::remove_file(entry.path());
        unlink_time += started.elapsed();
        match removed {
            Ok(()) => {
                pass.removed += 1;
                pass.bytes_removed += metadata.len();
                after(metadata.len());
            }
            Err(_) => pass.remove_failed += 1,
        }
    }
    crate::phase_telemetry::add("gate_log_retention_unlink", unlink_time);
    pass
}

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
}
