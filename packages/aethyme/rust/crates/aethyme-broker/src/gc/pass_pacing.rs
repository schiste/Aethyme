//! Pacing for unattended maintenance passes with nothing new to do.
//!
//! Any broker command can admit the detached `gc __continue-artifacts`
//! worker when a lane reports itself due. Three lanes stay due without an
//! outside cause: the compaction index (its rows come due again ten minutes
//! after progress), the closed-checkout retirement timer, and the steady
//! removal of landed checkouts. A pass that ended with none of them acting
//! left them due, so the next broker command started the next pass at once:
//! on Mockup, 0.8.202 ran a worker about every 22 s (median gap), most of
//! them judging the same sessions and finding nothing.
//!
//! The worker records a [`LastPass`] when it ends: when, whether it acted,
//! and the [`Fingerprint`] of what can create work. An admission that only
//! soft lanes asked for runs the pass when the fingerprint moved (a session
//! closed or a checkout went to the trash, cleanup authority or cohort rows
//! changed, the default branch tip moved) or the window passed: a short one
//! after a pass that acted, a longer one after a pass that changed nothing.
//! Explicit work is never paced: a cleanup or retirement request, the cache
//! backlog, capacity pressure, a queued measurement, the main-checkout sync
//! timer and a pressure recovery request all start a worker as before, and
//! so does every foreground command (they do not go through admission).
//! Pacing skips the spawn only; the due state stays durable.

use crate::BrokerStore;

mod activity_verdict;
mod limits;
mod state;
mod types;
mod verdict;

pub(super) use activity_verdict::pass_acted;
pub(crate) use activity_verdict::trash_lane_left_activity;
pub(crate) use limits::WORK_SIGNAL_KEY;
pub(super) use limits::{ACTED_WINDOW_MS, IDLE_WINDOW_MS, LAST_PASS_KEY, TRIGGER_ENV};
pub(super) use state::{read_fingerprint, read_last_pass, write_last_pass};
pub(super) use types::{Fingerprint, LastPass, Verdict};
pub(super) use verdict::{decide, is_hard_trigger, trigger_counter};

#[cfg(test)]
mod tests {
    use super::*;

    fn fingerprint(signal: i64) -> Fingerprint {
        Fingerprint {
            revision: 3,
            witness_revision: 4,
            work_signal_ms: signal,
            default_tip: Some("abc".into()),
        }
    }

    fn pass(ended_ms: i64, acted: bool, signal: i64) -> LastPass {
        LastPass {
            ended_ms,
            acted,
            fingerprint: fingerprint(signal),
        }
    }

    #[test]
    fn an_idle_pass_inside_the_window_is_skipped() {
        let last = pass(1_000_000, false, 5);
        assert_eq!(
            decide(Some(&last), 1_000_000 + IDLE_WINDOW_MS - 1, &fingerprint(5)),
            Verdict::Skip("idle_window")
        );
        assert_eq!(
            decide(Some(&last), 1_000_000 + IDLE_WINDOW_MS, &fingerprint(5)),
            Verdict::Run("window_elapsed")
        );
    }

    #[test]
    fn an_acted_pass_gets_the_short_window() {
        let last = pass(1_000_000, true, 5);
        assert_eq!(
            decide(
                Some(&last),
                1_000_000 + ACTED_WINDOW_MS - 1,
                &fingerprint(5)
            ),
            Verdict::Skip("acted_window")
        );
        assert_eq!(
            decide(Some(&last), 1_000_000 + ACTED_WINDOW_MS, &fingerprint(5)),
            Verdict::Run("window_elapsed")
        );
    }

    #[test]
    fn every_new_work_signal_runs_at_once() {
        let last = pass(1_000_000, false, 5);
        let now = 1_000_001;
        let mut closed = fingerprint(5);
        closed.work_signal_ms = 6;
        let mut revised = fingerprint(5);
        revised.revision += 1;
        let mut witnessed = fingerprint(5);
        witnessed.witness_revision += 1;
        let mut moved = fingerprint(5);
        moved.default_tip = Some("def".into());
        for current in [closed, revised, witnessed, moved] {
            assert_eq!(decide(Some(&last), now, &current), Verdict::Run("new_work"));
        }
    }

    #[test]
    fn no_prior_pass_and_a_clock_that_went_back_run() {
        assert_eq!(
            decide(None, 10, &fingerprint(1)),
            Verdict::Run("no_prior_pass")
        );
        let last = pass(1_000_000, false, 1);
        assert_eq!(
            decide(Some(&last), 999_999, &fingerprint(1)),
            Verdict::Run("clock_went_back")
        );
    }

    #[test]
    fn explicit_requests_and_timers_are_never_paced() {
        for hard in [
            "cache_backlog",
            "checkout_cleanup",
            "session_retirement",
            "capacity_pressure",
            "measurement",
            "main_checkout_sync",
            "recovery_request",
        ] {
            assert!(is_hard_trigger(hard), "{hard}");
        }
        for soft in ["compact", "steady_removal", "retirement_timer"] {
            assert!(!is_hard_trigger(soft), "{soft}");
        }
    }

    fn summary_with(
        change: impl FnOnce(&mut crate::gc::UnattendedPacingSummary),
    ) -> crate::gc::UnattendedPacingSummary {
        let mut summary = crate::gc::UnattendedPacingSummary::default();
        change(&mut summary);
        summary
    }

    #[test]
    fn a_pass_acted_when_it_removed_deferred_changed_or_left_work() {
        let start = fingerprint(5);
        let quiet = summary_with(|_| {});
        // A do-nothing pass did not act.
        assert!(!pass_acted(
            Some(&start),
            &fingerprint(5),
            Some(&quiet),
            false
        ));
        assert!(!pass_acted(Some(&start), &fingerprint(5), None, false));
        // So did not one that only took the deletion slot.
        let looked = summary_with(|s| s.host_slot_acquisitions = 1);
        assert!(!pass_acted(
            Some(&start),
            &fingerprint(5),
            Some(&looked),
            false
        ));
        // Removals, a deferred deletion, a pressure yield.
        for summary in [
            summary_with(|s| s.entries_removed = 1),
            summary_with(|s| s.host_slot_busy = 1),
            summary_with(|s| s.pressure_yields = 1),
        ] {
            assert!(pass_acted(
                Some(&start),
                &fingerprint(5),
                Some(&summary),
                false
            ));
        }
        // A fingerprint change, or an unknown start.
        assert!(pass_acted(
            Some(&start),
            &fingerprint(6),
            Some(&quiet),
            false
        ));
        assert!(pass_acted(None, &fingerprint(5), Some(&quiet), false));
        // Requests still held.
        assert!(pass_acted(
            Some(&start),
            &fingerprint(5),
            Some(&quiet),
            true
        ));
    }

    #[test]
    fn the_trash_lane_counts_removals_and_a_capped_backlog() {
        assert!(!trash_lane_left_activity(0, 0, false));
        assert!(trash_lane_left_activity(10, 0, false));
        assert!(trash_lane_left_activity(0, 1, false));
        assert!(trash_lane_left_activity(0, 0, true));
    }

    #[test]
    fn every_verdict_and_trigger_has_a_counter() {
        for verdict in [
            Verdict::Run("no_prior_pass"),
            Verdict::Run("new_work"),
            Verdict::Run("window_elapsed"),
            Verdict::Run("clock_went_back"),
            Verdict::Skip("idle_window"),
            Verdict::Skip("acted_window"),
        ] {
            assert!(verdict.counter().starts_with("gc_pass_pacing_"));
        }
        for trigger in [
            "cache_backlog",
            "checkout_cleanup",
            "session_retirement",
            "compact",
            "capacity_pressure",
            "steady_removal",
            "measurement",
            "retirement_timer",
            "main_checkout_sync",
            "recovery_request",
        ] {
            assert!(trigger_counter(trigger).is_some(), "{trigger}");
        }
    }
}
