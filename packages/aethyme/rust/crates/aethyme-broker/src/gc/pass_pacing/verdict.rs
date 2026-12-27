//! Whether an unattended pass should run.

use super::*;

/// Whether an admission that only soft lanes asked for starts a pass now.
pub(in super::super) fn decide(
    last: Option<&LastPass>,
    now_ms: i64,
    current: &Fingerprint,
) -> Verdict {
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
pub(in super::super) fn trigger_counter(trigger: &str) -> Option<&'static str> {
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
pub(in super::super) fn is_hard_trigger(trigger: &str) -> bool {
    !matches!(trigger, "compact" | "steady_removal" | "retirement_timer")
}
