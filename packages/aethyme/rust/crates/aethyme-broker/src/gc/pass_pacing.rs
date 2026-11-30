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

/// Broker meta key holding the last unattended pass's summary.
pub(super) const LAST_PASS_KEY: &str = "gc.unattended_pass.last";
/// Broker meta key a closed session or a trash entry bumps (epoch ms): new
/// work for the retirement lane that the cleanup revisions do not show.
pub(crate) const WORK_SIGNAL_KEY: &str = "gc.unattended_pass.work_signal_ms";
/// Environment variable carrying the admission's trigger names (comma
/// separated) to the worker, so its metrics row says why it ran.
pub(super) const TRIGGER_ENV: &str = "AETHYME_GC_PASS_TRIGGER";
/// Window after a pass that removed, moved or queued something: work likely
/// continues, so the next pass is soon.
pub(super) const ACTED_WINDOW_MS: i64 = 30_000;
/// Window after a pass that changed nothing and saw nothing new.
pub(super) const IDLE_WINDOW_MS: i64 = 180_000;

/// What can create work for the soft lanes, read in a few cheap queries.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct Fingerprint {
    pub(super) revision: i64,
    pub(super) witness_revision: i64,
    pub(super) work_signal_ms: i64,
    pub(super) default_tip: Option<String>,
}

/// One unattended pass, as the next admission needs it.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(super) struct LastPass {
    pub(super) ended_ms: i64,
    pub(super) acted: bool,
    pub(super) fingerprint: Fingerprint,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Verdict {
    Run(&'static str),
    Skip(&'static str),
}

impl Verdict {
    /// The counter recorded for this verdict.
    pub(super) fn counter(self) -> &'static str {
        match self {
            Self::Run("no_prior_pass") => "gc_pass_pacing_ran_no_prior_pass",
            Self::Run("clock_went_back") => "gc_pass_pacing_ran_clock_went_back",
            Self::Run("new_work") => "gc_pass_pacing_ran_new_work",
            Self::Run(_) => "gc_pass_pacing_ran_window_elapsed",
            Self::Skip("acted_window") => "gc_pass_pacing_skipped_acted_window",
            Self::Skip(_) => "gc_pass_pacing_skipped_idle_window",
        }
    }
}

/// Whether an admission that only soft lanes asked for starts a pass now.
pub(super) fn decide(last: Option<&LastPass>, now_ms: i64, current: &Fingerprint) -> Verdict {
    let Some(last) = last else {
        return Verdict::Run("no_prior_pass");
    };
    if now_ms < last.ended_ms {
        return Verdict::Run("clock_went_back");
    }
    if last.fingerprint != *current {
        return Verdict::Run("new_work");
    }
    let (window, reason) = if last.acted {
        (ACTED_WINDOW_MS, "acted_window")
    } else {
        (IDLE_WINDOW_MS, "idle_window")
    };
    if now_ms - last.ended_ms >= window {
        Verdict::Run("window_elapsed")
    } else {
        Verdict::Skip(reason)
    }
}

/// The counter for one admission trigger.
pub(super) fn trigger_counter(trigger: &str) -> Option<&'static str> {
    Some(match trigger {
        "cache_backlog" => "gc_pass_trigger_cache_backlog",
        "checkout_cleanup" => "gc_pass_trigger_checkout_cleanup",
        "session_retirement" => "gc_pass_trigger_session_retirement",
        "compact" => "gc_pass_trigger_compact",
        "capacity_pressure" => "gc_pass_trigger_capacity_pressure",
        "steady_removal" => "gc_pass_trigger_steady_removal",
        "measurement" => "gc_pass_trigger_measurement",
        "retirement_timer" => "gc_pass_trigger_retirement_timer",
        "main_checkout_sync" => "gc_pass_trigger_main_checkout_sync",
        "recovery_request" => "gc_pass_trigger_recovery_request",
        _ => return None,
    })
}

/// Triggers that are explicit requests or timers with their own limit: never
/// paced here.
pub(super) fn is_hard_trigger(trigger: &str) -> bool {
    !matches!(trigger, "compact" | "steady_removal" | "retirement_timer")
}

/// Whether a pass acted: it removed or moved something, deferred a deletion,
/// changed what can create work while it ran, or left requests behind.
pub(super) fn pass_acted(
    start: Option<&Fingerprint>,
    end: &Fingerprint,
    pacing: Option<&super::UnattendedPacingSummary>,
    requests_held: bool,
) -> bool {
    start != Some(end)
        || requests_held
        || pacing.is_some_and(|summary| {
            summary.entries_removed > 0
                || summary.host_slot_acquisitions > 0
                || summary.host_slot_busy > 0
                || summary.pressure_yields > 0
        })
}

/// Whether the trash catch-up lane, which runs in its own process and so is
/// invisible to the worker's pacer summary, did or left work: it removed
/// something, or stopped on its cap with the trash still behind.
pub(crate) fn trash_lane_left_activity(
    unlinks: usize,
    entries_removed: usize,
    capped: bool,
) -> bool {
    unlinks > 0 || entries_removed > 0 || capped
}

pub(super) fn read_last_pass(store: &BrokerStore) -> Option<LastPass> {
    store
        .meta_get(LAST_PASS_KEY)
        .ok()
        .flatten()
        .and_then(|raw| serde_json::from_str(&raw).ok())
}

pub(super) fn write_last_pass(store: &BrokerStore, last: &LastPass) {
    crate::warn_unrecorded(
        "record the unattended pass summary",
        store.meta_set(
            LAST_PASS_KEY,
            &serde_json::to_string(last).unwrap_or_default(),
        ),
    );
}

/// Read the fingerprint; `None` when the store cannot answer (the caller
/// then runs: pacing never holds work back on a guess).
pub(super) fn read_fingerprint(
    store: &BrokerStore,
    default_tip: Option<String>,
) -> Option<Fingerprint> {
    let (revision, witness_revision) = store.cleanup_authority_revisions().ok()?;
    let work_signal_ms = store
        .meta_get(WORK_SIGNAL_KEY)
        .ok()?
        .and_then(|raw| raw.parse().ok())
        .unwrap_or(0);
    Some(Fingerprint {
        revision,
        witness_revision,
        work_signal_ms,
        default_tip,
    })
}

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
        // Removals, a taken slot, a deferred deletion, a pressure yield.
        for summary in [
            summary_with(|s| s.entries_removed = 1),
            summary_with(|s| s.host_slot_acquisitions = 1),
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
