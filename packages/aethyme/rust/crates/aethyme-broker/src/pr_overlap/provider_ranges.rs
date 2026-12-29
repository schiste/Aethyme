//! Reusing a pull request diff GitHub already gave an earlier push.
//!
//! Stored in the pull request's one range row under a base that is never a
//! commit id, so `cached_ranges` cannot take it for a local comparison
//! against the captured default.
use super::*;

impl Broker {
    /// The changed lines of `pr` from GitHub's diff of exactly this head
    /// against `base`, if an earlier push downloaded it.
    pub(super) fn cached_provider_ranges(&self, pr: &OpenPr, base: &str) -> Option<FileRanges> {
        let ranges = self.cached_ranges(pr, &provider_base(base))?;
        crate::phase_telemetry::add("push_overlap_provider_hit", std::time::Duration::ZERO);
        Some(ranges)
    }

    pub(super) fn cache_provider_ranges(&self, pr: &OpenPr, base: &str, ranges: &FileRanges) {
        let Some(head_oid) = pr.head_oid.clone() else {
            return;
        };
        if let Ok(text) = serde_json::to_string(&CachedRanges {
            head_oid,
            base_oid: Some(provider_base(base)),
            ranges: ranges.clone(),
        }) {
            crate::warn_unrecorded(
                "cache a pull request diff",
                self.store_ref().meta_set(&ranges_key(pr.number), &text),
            );
        }
    }
}

fn provider_base(base: &str) -> String {
    format!("provider:{base}")
}
