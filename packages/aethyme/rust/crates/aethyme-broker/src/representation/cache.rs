//! The verdict cache.

use super::*;

impl LandingVerdictCache {
    pub(super) fn get(&mut self, key: &LandingCacheKey) -> Option<LandingVerdict> {
        let verdict = self.verdicts.get(key).cloned();
        #[cfg(test)]
        if verdict.is_some() {
            self.hits += 1;
        }
        verdict
    }

    pub(super) fn insert_complete(&mut self, key: LandingCacheKey, verdict: &LandingVerdict) {
        if matches!(
            verdict,
            LandingVerdict::Landed { .. }
                | LandingVerdict::NotLanded {
                    truncated: false,
                    ..
                }
        ) {
            self.insert_capped(key, verdict.clone(), LANDING_VERDICT_CACHE_CAP);
        }
    }

    /// Insert, clearing the map first when a new key would exceed `cap`.
    pub(super) fn insert_capped(
        &mut self,
        key: LandingCacheKey,
        verdict: LandingVerdict,
        cap: usize,
    ) {
        if self.verdicts.len() >= cap && !self.verdicts.contains_key(&key) {
            self.verdicts.clear();
            crate::phase_telemetry::add(
                "landing_search_verdict_cache_evicted",
                std::time::Duration::ZERO,
            );
        }
        self.verdicts.insert(key, verdict);
    }

    #[cfg(test)]
    pub(crate) fn hits(&self) -> usize {
        self.hits
    }
}
