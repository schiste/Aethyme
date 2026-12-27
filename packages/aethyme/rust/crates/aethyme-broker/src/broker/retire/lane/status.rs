//! Whether the lane runs and what it last did.

use super::*;

impl Broker {
    /// Whether this repository's retirement lane process is alive: its lock
    /// is held (probed by a momentary take that writes nothing).
    pub(crate) fn checkout_retirement_lane_present(&self, host_dir: &Path) -> bool {
        matches!(
            crate::checkout_trash::probe_catchup_lane_lock(
                &self.checkout_retirement_lane_lock_path(host_dir)
            ),
            crate::checkout_trash::CatchupLaneProbe::Held(_)
        )
    }

    /// Whether this process is refused the host-wide process listing the
    /// retirement judgement needs (one bounded `lsof`, judged by how long it
    /// took: an observation that ran out of time is not a refusal). Records
    /// when, as meta `checkout_retirement.listing_refused_at_ms`, and counts
    /// `checkout_retirement_lane_listing_refused`.
    pub(crate) fn checkout_retirement_listing_refused(&self) -> bool {
        let _span = crate::phase_telemetry::span("checkout_retirement_listing_probe");
        let started = Instant::now();
        let observed = crate::session_holder::retirement_run_process_use_snapshot(
            RETIRE_LANE_LISTING_PROBE_BUDGET,
        );
        if matches!(observed, crate::reclaim::OpenFileSnapshot::Complete(_))
            || process_use_failure(started.elapsed(), RETIRE_LANE_LISTING_PROBE_BUDGET)
                == ProcessUseFailure::TimedOut
        {
            return false;
        }
        crate::phase_telemetry::add("checkout_retirement_lane_listing_refused", Duration::ZERO);
        crate::warn_unrecorded(
            "record that the process listing was refused",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_LISTING_REFUSED_KEY,
                &crate::clock::epoch_ms().to_string(),
            ),
        );
        true
    }

    /// The retirement lane's run record.
    pub(crate) fn checkout_retirement_lane_record(&self) -> RetirementLaneRecord {
        self.meta_json(CHECKOUT_RETIREMENT_LANE_RECORD_KEY)
    }

    /// Record `lane`'s run (see [`next_lane_record`]).
    pub(super) fn record_checkout_retirement_lane_run(&self, lane: &RetirementLaneReport) {
        let record = next_lane_record(
            &self.checkout_retirement_lane_record(),
            lane,
            crate::clock::epoch_ms(),
        );
        if record.runs_without_retirement >= RETIRE_LANE_IDLE_ADVICE_AT {
            crate::phase_telemetry::add("checkout_retirement_lane_idle_runs", Duration::ZERO);
        }
        crate::warn_unrecorded(
            "record the checkout retirement lane run",
            self.store_ref().meta_set(
                CHECKOUT_RETIREMENT_LANE_RECORD_KEY,
                &serde_json::to_string(&record).unwrap_or_default(),
            ),
        );
    }
}
