//! Recording measured sizes.

use super::*;

impl SizeRecords {
    pub fn get(&self, path: &str) -> Option<SizeRecord> {
        self.records.get(path).copied()
    }

    pub fn record(&mut self, path: &str, bytes: u64, measured_at_ms: i64) {
        self.record_usage(path, bytes, None, measured_at_ms);
    }

    pub fn record_usage(
        &mut self,
        path: &str,
        bytes: u64,
        inodes: Option<u64>,
        measured_at_ms: i64,
    ) {
        self.records.insert(
            path.to_string(),
            SizeRecord {
                bytes,
                inodes,
                measured_at_ms,
            },
        );
    }

    /// Forget measurements for paths the broker no longer tracks, returning
    /// how many went.
    ///
    /// Only a pass that enumerated everything may call this: a routine check
    /// sees whichever subset it was asked about, and pruning against that
    /// would throw away exactly the records it could not afford to remeasure.
    pub fn retain_paths(&mut self, live: &BTreeSet<String>) -> usize {
        let before = self.records.len();
        self.records.retain(|path, _| live.contains(path));
        before.saturating_sub(self.records.len())
    }
}
