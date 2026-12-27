//! Whether a preparation is known to be short, from the preparation records
//! the repository's sessions already keep (`.aethyme/run/preparation`): no
//! new file, so nothing more that can fail to be written.

use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{PreparationRecord, PreparationState, read_record};

/// A finished preparation whose steps took less than this in all is short.
pub(super) const SHORT_INSTALL_MAX: Duration = Duration::from_secs(30);
/// How many of the most recently written records are read.
const HISTORY_RECORDS: usize = 64;

/// Whether the latest finished preparation of this repository with the same
/// input `digest` succeeded in under [`SHORT_INSTALL_MAX`] of step time.
/// Anything else is "no": no such record, a failed one, a step that was not
/// run (resumed after an interruption), or a history that cannot be read.
pub(super) fn known_short(main_root: &Path, digest: &str) -> bool {
    let _span = crate::phase_telemetry::span("install_lane_history");
    let Some(records) = recent_records(&main_root.join(".aethyme/run/preparation")) else {
        return false;
    };
    records
        .into_iter()
        .filter(|record| record.digest == digest && record.completed_at.is_some())
        .max_by_key(|record| record.completed_at)
        .is_some_and(|record| {
            let total = record
                .steps
                .iter()
                .fold(0_u64, |sum, step| sum.saturating_add(step.duration_ms));
            record.state == PreparationState::Current
                && !record.steps.is_empty()
                && record.steps.iter().all(|step| {
                    step.duration_ms > 0 && matches!(step.outcome.as_str(), "ok" | "restored")
                })
                && u128::from(total) < SHORT_INSTALL_MAX.as_millis()
        })
}

/// The newest [`HISTORY_RECORDS`] session records, or `None` when the history
/// cannot be read whole.
fn recent_records(directory: &Path) -> Option<Vec<PreparationRecord>> {
    let mut files: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
    for entry in std::fs::read_dir(directory).ok()? {
        let entry = entry.ok()?;
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("session-") && name.ends_with(".json") {
            files.push((entry.metadata().ok()?.modified().ok()?, entry.path()));
        }
    }
    files.sort_unstable();
    files
        .iter()
        .rev()
        .take(HISTORY_RECORDS)
        .map(|(_, path)| read_record(path).ok()?)
        .collect()
}

#[cfg(test)]
#[path = "preparation_install_history/tests.rs"]
mod tests;
