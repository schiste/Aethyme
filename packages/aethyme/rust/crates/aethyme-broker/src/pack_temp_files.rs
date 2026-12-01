//! Removal of abandoned Git pack temp files.
//!
//! Git writes `objects/pack/tmp_pack_*`, `tmp_idx_*` and `tmp_rev_*` only
//! while a pack operation (fetch, `index-pack`, `repack`) is running, and
//! removes them when it ends; a killed or interrupted operation leaves them,
//! and `git count-objects -v` reports them as garbage. On the busiest
//! repository 226 such files (46 MB) had piled up, 150 older than a day.
//!
//! A file is removed only when it is a regular file directly in
//! `objects/pack/`, its name starts with `tmp_`, and it was last modified
//! more than 24 hours ago, which no live pack operation approaches. Anything
//! else (a directory, a link, a young file, a final `pack-*` file, a file whose
//! age cannot be read) is kept and counted. The rule never reads outside that
//! one directory.

use std::path::Path;
use std::time::{Duration, SystemTime};

use crate::ref_backlog::RuleSummary;

/// A temp file must be at least this old.
pub(crate) const MIN_AGE: Duration = Duration::from_secs(24 * 3600);
/// Files one pass removes at most.
pub(crate) const FILES_PER_PASS: usize = 2_000;
const PREFIX: &str = "tmp_";

/// Remove the stale temp files of `pack_dir`, at most `cap`.
pub(crate) fn remove_stale(
    pack_dir: &Path,
    now: SystemTime,
    min_age: Duration,
    cap: usize,
) -> RuleSummary {
    let _span = crate::phase_telemetry::span("ref_backlog_pack_tmp");
    let mut rule = RuleSummary {
        ran: true,
        ..RuleSummary::default()
    };
    let entries = {
        let _span = crate::phase_telemetry::span("ref_backlog_pack_tmp_scan");
        match std::fs::read_dir(pack_dir) {
            Ok(entries) => entries,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return rule,
            Err(_) => {
                rule.skip("pack_directory_unreadable");
                return rule;
            }
        }
    };
    let _span = crate::phase_telemetry::span("ref_backlog_pack_tmp_remove");
    for entry in entries {
        let Ok(entry) = entry else {
            rule.keep("entry_unreadable");
            continue;
        };
        let name = entry.file_name();
        let Some(name) = name.to_str() else { continue };
        if !name.starts_with(PREFIX) {
            continue;
        }
        rule.examined += 1;
        let path = entry.path();
        // `symlink_metadata`: a link is never followed or removed.
        let Ok(metadata) = std::fs::symlink_metadata(&path) else {
            rule.keep("metadata_unreadable");
            continue;
        };
        if !metadata.file_type().is_file() {
            rule.keep("not_a_regular_file");
            continue;
        }
        let Ok(modified) = metadata.modified() else {
            rule.keep("age_unknown");
            continue;
        };
        // A modification time in the future counts as young.
        if now.duration_since(modified).is_ok_and(|age| age >= min_age) {
            if rule.removed as usize >= cap {
                rule.keep("pass_cap");
                continue;
            }
            match std::fs::remove_file(&path) {
                Ok(()) => rule.removed += 1,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => rule.keep("remove_failed"),
            }
        } else {
            rule.keep("too_young");
        }
    }
    rule
}

#[cfg(test)]
mod tests;
