//! The counters a pass adds to the index.

use super::*;

impl RunReport {
    /// The counters this pass adds to the lane's lifetime totals.
    pub(super) fn counters(&self) -> BTreeMap<String, u64> {
        let mut counters = BTreeMap::new();
        counters.insert("runs".to_string(), 1);
        counters.insert("examined".to_string(), self.examined);
        counters.insert("archived".to_string(), self.archived.len() as u64);
        counters.insert("bytes_in".to_string(), self.bytes_in);
        counters.insert("bytes_out".to_string(), self.bytes_out);
        counters.insert("resumed".to_string(), self.resumed);
        counters.insert("verify_failures".to_string(), self.verify_failures);
        counters.insert(
            "leftover_temps_removed".to_string(),
            self.leftover_temps_removed,
        );
        counters.insert("reconciled_missing".to_string(), self.reconciled_missing);
        counters.insert("full_sync_fallbacks".to_string(), self.full_sync_fallbacks);
        counters.insert(
            "removals_refused_open".to_string(),
            self.removals_refused_open,
        );
        counters.insert(
            "removals_refused_unobserved".to_string(),
            self.removals_refused_unobserved,
        );
        counters.insert(
            "removals_refused_changed".to_string(),
            self.removals_refused_changed,
        );
        for (reason, count) in &self.skipped {
            counters.insert(format!("skipped_{reason}"), *count);
        }
        counters
    }
}
