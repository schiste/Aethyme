//! Prune old gate logs from `<repo>/.aethyme/logs/gates/`.
//!
//! Every gate run writes a log there. The reviewed `gc plan` removes the log
//! of a gate result row once the row ages out, but a log whose row is gone,
//! never existed (a cache hit, a failed start) or was renamed by the failed-run
//! preservation never had a row to age out, and nothing else listed the
//! directory. On the busiest repository 2,303 files older than 24 h (1.3 GB,
//! the oldest from September) had piled up.
//!
//! The detached worker runs this lane once an hour at most: a regular file in
//! the gate log directory whose modification time is more than 24 h old is
//! unlinked unless a gate result row still names it. A row names it when its
//! session is open, or when the row is itself less than 24 h old (a cache hit
//! reuses an older log in a fresh row). Symbolic links, directories and other
//! entry types are never touched, the directory is never left, and a pass
//! examines and removes a bounded number of files.

use std::collections::HashSet;
use std::ffi::OsString;
use std::path::Path;
use std::time::{Duration, SystemTime};

/// Broker meta key: when the last complete pass finished (epoch ms).
pub(crate) const LAST_PASS_KEY: &str = "gate_logs.last_pass_ms";
/// A log is kept until it is older than this.
pub(crate) const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// A complete pass is not repeated sooner than this.
pub(crate) const PASS_INTERVAL: Duration = Duration::from_secs(60 * 60);
/// Directory entries one pass examines at most.
pub(crate) const EXAMINE_CAP: usize = 5_000;
/// Files one pass removes at most.
pub(crate) const REMOVE_CAP: usize = 500;

const GATE_LOG_DIR: &str = ".aethyme/logs/gates";

/// What one pass did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub(crate) struct GateLogPass {
    pub(crate) examined: u64,
    pub(crate) removed: u64,
    pub(crate) kept_referenced: u64,
    pub(crate) bytes_removed: u64,
    /// The pass hit a cap before the listing ended; the next run continues.
    pub(crate) capped: bool,
}

/// The file names (never paths) that live gate result rows name.
pub(crate) type ReferencedLogs = HashSet<OsString>;

/// Remove the unreferenced gate logs under `main_root` older than `max_age`
/// at `now`. Never follows a symbolic link and never leaves the directory.
pub(crate) fn prune(
    main_root: &Path,
    referenced: &ReferencedLogs,
    now: SystemTime,
    max_age: Duration,
    examine_cap: usize,
    remove_cap: usize,
) -> GateLogPass {
    let mut pass = GateLogPass::default();
    let dir = main_root.join(GATE_LOG_DIR);
    // The directory itself must be a real directory inside the repository:
    // a link anywhere on the way would let an unlink leave it.
    match (
        std::fs::canonicalize(&dir),
        std::fs::canonicalize(main_root),
    ) {
        (Ok(resolved), Ok(root)) if resolved == root.join(GATE_LOG_DIR) => {}
        _ => return pass,
    }
    let Ok(entries) = std::fs::read_dir(&dir) else {
        return pass;
    };
    for entry in entries {
        if pass.examined as usize >= examine_cap || pass.removed as usize >= remove_cap {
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
        if now.duration_since(modified).is_ok_and(|age| age > max_age) {
            if referenced.contains(&entry.file_name()) {
                pass.kept_referenced += 1;
                continue;
            }
            if std::fs::remove_file(entry.path()).is_ok() {
                pass.removed += 1;
                pass.bytes_removed += metadata.len();
            }
        }
    }
    pass
}

/// Whether a complete pass at `last_pass_ms` leaves the next one not due.
pub(crate) fn not_due(last_pass_ms: Option<i64>, now_ms: i64) -> bool {
    last_pass_ms.is_some_and(|last| {
        now_ms.saturating_sub(last) >= 0 && (now_ms - last) < PASS_INTERVAL.as_millis() as i64
    })
}

impl crate::Broker {
    /// One bounded pass of the gate log lane. Cheap when not due: one meta
    /// read and no directory listing.
    pub(crate) fn run_gate_log_retention_lane(&self) -> Option<GateLogPass> {
        let now_ms = crate::clock::epoch_ms();
        let last = self
            .store_ref()
            .meta_get(LAST_PASS_KEY)
            .ok()
            .flatten()
            .and_then(|text| text.parse::<i64>().ok());
        if not_due(last, now_ms) {
            crate::phase_telemetry::add("gate_log_retention_skipped_not_due", Duration::ZERO);
            return None;
        }
        let _span = crate::phase_telemetry::span("gate_log_retention");
        let referenced = {
            let _span = crate::phase_telemetry::span("gate_log_retention_referenced");
            match self.referenced_gate_logs(now_ms) {
                Ok(referenced) => referenced,
                Err(error) => {
                    // Unknown references keep every log.
                    crate::phase_telemetry::add(
                        "gate_log_retention_references_unreadable",
                        Duration::ZERO,
                    );
                    crate::warn_unrecorded("read gate log references", Err::<(), _>(error));
                    return None;
                }
            }
        };
        let pass = {
            let _span = crate::phase_telemetry::span("gate_log_retention_prune");
            prune(
                self.main_root(),
                &referenced,
                SystemTime::now(),
                MAX_AGE,
                EXAMINE_CAP,
                REMOVE_CAP,
            )
        };
        crate::phase_telemetry::attach(
            "gate_log_retention",
            serde_json::to_value(&pass).unwrap_or_default(),
        );
        if !pass.capped {
            crate::warn_unrecorded(
                "record the gate log pass",
                self.store_ref()
                    .meta_set(LAST_PASS_KEY, &now_ms.to_string())
                    .map_err(|error| error.to_string()),
            );
        }
        Some(pass)
    }

    fn referenced_gate_logs(&self, now_ms: i64) -> Result<ReferencedLogs, String> {
        let cutoff = now_ms.saturating_sub(MAX_AGE.as_millis() as i64);
        let conn = self.store_ref().connection();
        let mut statement = conn
            .prepare(
                "SELECT r.log_path FROM gate_results r
                 WHERE r.log_path IS NOT NULL
                   AND (r.created_at >= ?1
                        OR EXISTS (SELECT 1 FROM sessions s
                                   WHERE s.id = r.session_id
                                     AND s.cleanup_state = 'open'))",
            )
            .map_err(|error| error.to_string())?;
        let rows = statement
            .query_map([cutoff], |row| row.get::<_, String>(0))
            .map_err(|error| error.to_string())?;
        let mut names = ReferencedLogs::new();
        for path in rows {
            let path = path.map_err(|error| error.to_string())?;
            if let Some(name) = Path::new(&path).file_name() {
                names.insert(name.to_os_string());
            }
        }
        Ok(names)
    }
}

#[cfg(test)]
mod tests;
