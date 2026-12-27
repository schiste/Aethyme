//! Severity names and pair keys.

use super::*;

impl OverlapSeverity {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::High => "high",
        }
    }
}

/// How many session states classification has read in this process.
#[doc(hidden)]
pub fn overlap_state_reads() -> usize {
    STATE_READS.load(std::sync::atomic::Ordering::Relaxed)
}

pub(super) fn pair_key_string((a, b): PairKey) -> String {
    format!("{a}-{b}")
}

pub(super) fn retain_live_pairs(
    cache: &mut BTreeMap<String, CachedPair>,
    grouped: &BTreeMap<PairKey, Vec<String>>,
) {
    let live: BTreeSet<_> = grouped.keys().copied().map(pair_key_string).collect();
    cache.retain(|key, _| live.contains(key));
}
