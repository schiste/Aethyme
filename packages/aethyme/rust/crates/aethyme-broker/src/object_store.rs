//! Loose-object pressure in a repository's Git object store.
//!
//! Every session commit, merge trial and index write leaves loose objects in
//! the shared object directory, and Git's own automatic repack did not keep
//! up in the busiest repository: on 2026-11-10 it held 308,452 loose objects,
//! and repacking them made the object reads behind `finish` and `cleanup`
//! 8 to 40 times faster (2,000 `cat-file` lookups 1.7-2.4 s to 0.07 s). The
//! broker therefore estimates the count the way Git does, reports it in
//! status, and starts one detached non-pruning repack a day when a session
//! finishes above the threshold.

use crate::{Broker, BrokerOpError, StatusAdvice, StatusAdviceSeverity};
use std::path::Path;

mod estimate;
mod maintenance;
mod queued;
mod repack_child;
const PENDING_REPACK: &str = "object_store.pending_repack";

pub(crate) use estimate::estimated_loose_objects;

/// Estimated loose objects above which status reports the store and `finish`
/// starts a repack.
pub(crate) const LOOSE_OBJECT_THRESHOLD: u64 = 25_000;

/// At most one repack is started per repository in this window.
const MAINTENANCE_INTERVAL_MS: i64 = 24 * 60 * 60 * 1000;

/// When the last repack was started, in the repository's broker metadata.
const MAINTENANCE_STARTED_KEY: &str = "object_store.maintenance_started_at_ms";

/// `0` turns the automatic repack off; the status advice stays.
pub(crate) const MAINTENANCE_ENV: &str = "AETHYME_OBJECT_STORE_MAINTENANCE";

/// Whether a repack should be started now.
fn maintenance_due(estimate: u64, last_started_ms: Option<i64>, now_ms: i64) -> bool {
    estimate >= LOOSE_OBJECT_THRESHOLD
        && last_started_ms
            .is_none_or(|started| now_ms.saturating_sub(started) >= MAINTENANCE_INTERVAL_MS)
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_millis() as i64)
}

fn shell_quote(value: &str) -> String {
    if value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || "/._-".contains(c))
    {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}

fn maintenance_enabled() -> bool {
    crate::background_config::enabled(MAINTENANCE_ENV)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loose(common: &Path, count: usize) {
        let dir = common.join("objects").join("17");
        std::fs::create_dir_all(&dir).unwrap();
        for index in 0..count {
            std::fs::write(dir.join(format!("{index:038x}")), b"").unwrap();
        }
    }

    #[test]
    fn the_estimate_scales_one_fan_out_directory_and_ignores_other_files() {
        let temp = tempfile::tempdir().unwrap();
        assert_eq!(estimated_loose_objects(temp.path()), None);
        loose(temp.path(), 3);
        std::fs::write(temp.path().join("objects/17/tmp_obj_AbCdEf"), b"").unwrap();
        assert_eq!(estimated_loose_objects(temp.path()), Some(3 * 256));
    }

    #[test]
    fn a_repack_is_due_only_over_the_threshold_and_once_a_day() {
        let now = 10 * MAINTENANCE_INTERVAL_MS;
        assert!(!maintenance_due(LOOSE_OBJECT_THRESHOLD - 1, None, now));
        assert!(maintenance_due(LOOSE_OBJECT_THRESHOLD, None, now));
        assert!(!maintenance_due(
            LOOSE_OBJECT_THRESHOLD,
            Some(now - MAINTENANCE_INTERVAL_MS + 1),
            now
        ));
        assert!(maintenance_due(
            LOOSE_OBJECT_THRESHOLD,
            Some(now - MAINTENANCE_INTERVAL_MS),
            now
        ));
    }
}
