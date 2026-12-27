//! One classification pass.

use super::*;

impl Broker {
    pub(super) fn classify_pass(
        &mut self,
        overlaps: &[Overlap],
        budget: std::time::Duration,
        // A full pass sees every current overlap, so it may forget pairs
        // that stopped overlapping; a subset pass must not.
        full: bool,
    ) -> Result<Vec<OverlapPair>, BrokerOpError> {
        let grouped = group_overlaps(overlaps);
        let mut cache = self.overlap_pair_cache();
        // A pair that stopped overlapping is forgotten, so overlapping again
        // later counts as a new start.
        if full {
            retain_live_pairs(&mut cache, &grouped);
        }
        let order = self.classify_into(&grouped, budget, &mut cache)?;

        let mut pairs = Vec::new();
        for key in order {
            let paths = &grouped[&key];
            let entry = cache.entry(pair_key_string(key)).or_default();
            let pair = build_pair(key, paths, Some(entry));
            let signature = announcement_signature(&pair);
            // Only a full pass announces: a subset pass judges pairs a full
            // refresh no longer tracks (a stale holder), and the next full
            // pass forgets them, so announcing would repeat on every submit.
            if full && entry.announced.as_deref() != Some(signature.as_str()) {
                let payload = serde_json::json!({
                    "session_a": pair.session_a,
                    "session_b": pair.session_b,
                    // The first sample path, kept so readers of the old
                    // one-event-per-path payload still find a path here.
                    "path": pair.sample_paths.first(),
                    "severity": pair.severity,
                    "paths_count": pair.paths_count,
                    "conflicting_paths": pair.conflicting_paths,
                    "sample_paths": pair.sample_paths,
                    "classified": pair.classified,
                    "reason": pair.reason,
                });
                self.store().append_event(
                    crate::events::LEASE_OVERLAP,
                    Some(pair.session_a),
                    Some(&payload.to_string()),
                )?;
                entry.announced = Some(signature);
            }
            pairs.push(pair);
        }
        self.store()
            .meta_set(PAIR_CACHE_META_KEY, &serde_json::to_string(&cache)?)?;
        rank(&mut pairs);
        Ok(pairs)
    }

    /// Classify `overlaps` now, from no cached verdict, writing nothing:
    /// no cache update and no announcement. For read-only callers (#663).
    pub(crate) fn classify_overlaps_now(
        &self,
        overlaps: &[Overlap],
    ) -> Result<Vec<OverlapPair>, BrokerOpError> {
        let grouped = group_overlaps(overlaps);
        let mut cache = BTreeMap::new();
        self.classify_into(&grouped, CLASSIFY_BUDGET, &mut cache)?;
        let mut pairs: Vec<OverlapPair> = grouped
            .iter()
            .map(|(key, paths)| build_pair(*key, paths, cache.get(&pair_key_string(*key))))
            .collect();
        rank(&mut pairs);
        Ok(pairs)
    }
}
