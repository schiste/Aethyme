//! Classifying and announcing overlaps.

use super::*;

impl Broker {
    /// Classify every overlapping pair whose inputs changed, and emit one
    /// `lease.overlap` event per pair that started overlapping or whose
    /// severity or conflicting paths changed. Returns the ranked pairs.
    pub(crate) fn classify_and_announce_overlaps(
        &mut self,
        overlaps: &[Overlap],
    ) -> Result<Vec<OverlapPair>, BrokerOpError> {
        self.classify_and_announce_overlaps_within(overlaps, CLASSIFY_BUDGET)
    }

    /// [`Broker::classify_and_announce_overlaps`] with an explicit time
    /// budget for the pass.
    pub fn classify_and_announce_overlaps_within(
        &mut self,
        overlaps: &[Overlap],
        budget: std::time::Duration,
    ) -> Result<Vec<OverlapPair>, BrokerOpError> {
        self.classify_pass(overlaps, budget, true)
    }

    /// Classify only the given pairs, leaving every other cached pair as it
    /// is. For a surface that needs a verdict on a few specific pairs, such
    /// as submit judging its own overlaps with sessions a full refresh no
    /// longer pairs because they went stale.
    pub(crate) fn classify_overlap_subset(
        &mut self,
        overlaps: &[Overlap],
    ) -> Result<Vec<OverlapPair>, BrokerOpError> {
        self.classify_pass(overlaps, CLASSIFY_BUDGET, false)
    }
}
