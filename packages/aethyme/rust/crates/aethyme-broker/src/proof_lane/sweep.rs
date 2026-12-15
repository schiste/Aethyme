//! Retire per-target report directories older than 24 hours.
//!
//! `proof run` leaves one directory per target under
//! `<main>/.aethyme/run/proof-runs/`. They are artifacts, not records: the
//! ledger rows are the record and are never touched here. The sweep looks only
//! at direct children of `proof-runs/`, judges them by their own mtime, never
//! follows a symbolic link, and looks at a bounded number of entries per call.

use std::path::Path;
use std::time::{Duration, SystemTime};

/// Report directories older than this are removed.
pub const MAX_AGE: Duration = Duration::from_secs(24 * 60 * 60);
/// Entries examined per sweep, so a runaway directory costs a bounded read.
const MAX_ENTRIES: usize = 1_024;
/// The report directories' parent, relative to the main checkout.
pub const RUNS_DIR: &str = ".aethyme/run/proof-runs";

/// Remove report directories under `main_root` last modified more than
/// [`MAX_AGE`] before `now`. Returns how many were removed.
pub fn sweep_old_runs(main_root: &Path, now: SystemTime) -> u64 {
    let _span = crate::phase_telemetry::span("proof_runs_sweep");
    let Some(cutoff) = now.checked_sub(MAX_AGE) else {
        return 0;
    };
    let Ok(entries) = std::fs::read_dir(main_root.join(RUNS_DIR)) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten().take(MAX_ENTRIES) {
        // `DirEntry` metadata and file type do not follow symbolic links.
        let old = entry
            .metadata()
            .ok()
            .filter(|meta| meta.file_type().is_dir())
            .and_then(|meta| meta.modified().ok())
            .is_some_and(|modified| modified < cutoff);
        if old && std::fs::remove_dir_all(entry.path()).is_ok() {
            removed += 1;
        }
    }
    removed
}
