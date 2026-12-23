//! What the retirement lane process retired, by UTC day.
//!
//! The daily counters of `CheckoutStripProgress` are written by the
//! worker's own retirement run, which rewrites the whole record when it
//! ends. The lane process (`gc __retire-lane`) retires nearly every closed
//! checkout and never touched them, so `aethyme storage status` said "0
//! retired" on a day the lane had retired 120. The lane keeps its own
//! counters under its own key, written only while it holds its repository's
//! lane lock, and readers add the two.

use std::collections::BTreeMap;

use crate::broker::strip::{CheckoutStripDay, DAY_MS, STRIP_DAYS_KEPT};

/// Broker meta key: [`LaneDays`] of the retirement lane process.
const LANE_DAYS_KEY: &str = "checkout_retirement.lane_days";

/// One UTC day of the lane process.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct LaneDay {
    #[serde(default)]
    retired: usize,
    /// Of those, leftover folders of sessions already recorded as cleaned.
    #[serde(default)]
    leftovers: usize,
}

type LaneDays = BTreeMap<i64, LaneDay>;

impl super::Broker {
    /// Add one lane slice to today's count. Per slice, so a lane that is
    /// killed loses at most the slice it was in. Call under the lane lock.
    pub(super) fn count_lane_retirements(&self, report: &super::CheckoutRetirementReport) {
        if report.retired_clean == 0 {
            return;
        }
        let mut days: LaneDays = self.meta_json(LANE_DAYS_KEY);
        let day = days
            .entry(crate::clock::epoch_ms().div_euclid(DAY_MS))
            .or_default();
        day.retired += report.retired_clean;
        day.leftovers += report.retired_cleaned_leftovers;
        while days.len() > STRIP_DAYS_KEPT {
            days.pop_first();
        }
        crate::warn_unrecorded(
            "record the checkouts the retirement lane retired",
            self.store_ref().meta_set(
                LANE_DAYS_KEY,
                &serde_json::to_string(&days).unwrap_or_default(),
            ),
        );
    }

    /// `days` with the lane's retirements added, for reports only: storing
    /// the sum would count the lane twice.
    pub(super) fn days_with_lane_retirements(
        &self,
        mut days: BTreeMap<i64, CheckoutStripDay>,
    ) -> BTreeMap<i64, CheckoutStripDay> {
        let lane: LaneDays = self.meta_json(LANE_DAYS_KEY);
        for (number, lane) in lane {
            let day = days.entry(number).or_default();
            day.checkouts_retired += lane.retired;
            day.cleaned_leftovers_retired += lane.leftovers;
        }
        days
    }

    /// [`Self::checkout_retirement_progress`] for `broker status`: both
    /// retirers' counts, and only today's row left as the last day.
    pub(crate) fn reported_checkout_retirement_progress(
        &self,
    ) -> super::CheckoutRetirementProgress {
        let mut progress = self.checkout_retirement_progress();
        progress.strip.days = self.days_with_lane_retirements(progress.strip.days);
        let today = crate::clock::epoch_ms().div_euclid(DAY_MS);
        progress.strip.days.retain(|day, _| *day == today);
        progress
    }
}
