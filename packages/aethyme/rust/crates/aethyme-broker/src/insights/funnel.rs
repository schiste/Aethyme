//! Accumulating the session funnel.

use super::*;

impl FunnelAccumulator {
    pub(super) fn stage_times(&mut self, reached: Stage, stage: Stage, elapsed_ms: i64) {
        if reached < stage {
            return;
        }
        match stage {
            Stage::Submitted => {
                self.funnel.to_submit_ms.push(elapsed_ms);
                self.to_submit.push(elapsed_ms);
            }
            Stage::Verified => {
                self.funnel.to_verify_ms.push(elapsed_ms);
                self.to_verify.push(elapsed_ms);
            }
            Stage::Landed => {
                self.funnel.to_land_ms.push(elapsed_ms);
                self.to_land.push(elapsed_ms);
            }
            Stage::PullRequestMerged => {
                self.funnel.to_pr_merge_ms.push(elapsed_ms);
                self.to_pr_merge.push(elapsed_ms);
            }
            Stage::Registered | Stage::PullRequestOpened => {}
        }
    }

    /// Fill every duration's mean and percentiles from the values collected.
    pub(super) fn finish(&mut self) {
        let (to_submit, to_verify, to_land, to_pr_merge) = (
            std::mem::take(&mut self.to_submit),
            std::mem::take(&mut self.to_verify),
            std::mem::take(&mut self.to_land),
            std::mem::take(&mut self.to_pr_merge),
        );
        self.funnel.to_submit_ms.finish(to_submit);
        self.funnel.to_verify_ms.finish(to_verify);
        self.funnel.to_land_ms.finish(to_land);
        self.funnel.to_pr_merge_ms.finish(to_pr_merge);
    }

    pub(super) fn rates(&self, window: Window) -> FunnelRates {
        let days = window.days();
        let per_day = |count: u64| count as f64 / days;
        FunnelRates {
            window_days: days,
            registered: per_day(self.funnel.registered),
            submitted: per_day(self.funnel.submitted),
            verified: per_day(self.funnel.verified),
            landed: per_day(self.funnel.landed),
            pr_merged: per_day(self.funnel.pr_merged),
        }
    }
}
