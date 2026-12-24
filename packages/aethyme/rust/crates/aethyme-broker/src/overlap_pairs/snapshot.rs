//! The cached pairs, and deferring classification.

use super::*;

impl Broker {
    pub(super) fn overlap_pair_cache(&self) -> BTreeMap<String, CachedPair> {
        read_cache(self.store_ref())
    }

    /// Ranked pairs from the cached classification, running no Git.
    ///
    /// Routine surfaces (`status`, hooks) read this; pairs the last refresh
    /// has not classified are reported as low and unclassified.
    pub fn overlap_pairs_snapshot(&self, overlaps: &[Overlap]) -> Vec<OverlapPair> {
        let cache = self.overlap_pair_cache();
        let mut pairs: Vec<OverlapPair> = group_overlaps(overlaps)
            .into_iter()
            .map(|(key, paths)| build_pair(key, &paths, cache.get(&pair_key_string(key))))
            .collect();
        rank(&mut pairs);
        pairs
    }

    /// Refresh recorded overlap geometry without reading worktrees or simulating
    /// merges. A guard does not need conflict verdicts; mark them unclassified so
    /// status cannot mistake an earlier cached result for a current diagnosis.
    /// Retain announcement signatures to avoid repeating unchanged findings at
    /// the next ordinary refresh, and forget pairs that stopped overlapping.
    pub(crate) fn defer_overlap_classification(
        &mut self,
        overlaps: &[Overlap],
    ) -> Result<(), BrokerOpError> {
        let grouped = group_overlaps(overlaps);
        let mut cache = self.overlap_pair_cache();
        retain_live_pairs(&mut cache, &grouped);
        for key in grouped.keys() {
            let entry = cache.entry(pair_key_string(*key)).or_default();
            entry.input_key.clear();
            entry.severity = None;
            entry.conflicting_paths.clear();
            entry.classified = false;
            entry.reason = "not classified: guarded exec deferred merge diagnostics; run aethyme broker status --refresh".into();
        }
        self.store()
            .meta_set(PAIR_CACHE_META_KEY, &serde_json::to_string(&cache)?)?;
        Ok(())
    }
}
