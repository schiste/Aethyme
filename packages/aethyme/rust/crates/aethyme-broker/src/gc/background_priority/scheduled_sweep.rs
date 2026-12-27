//! The priority of a scheduled sweep tick.

use super::*;

/// Whether a broker command is the scheduled GC service's tick: `gc sweep`
/// started by its launchd unit, which sets the service markers
/// (`service_marker`). Only that process is raised; an operator's `gc sweep`
/// keeps the priority of the shell it came from.
pub(crate) fn is_scheduled_sweep_tick(args: &[String], service_marker: bool) -> bool {
    service_marker
        && args.first().map(String::as_str) == Some("gc")
        && args.get(1).map(String::as_str) == Some("sweep")
}

/// The scheduled sweep's priority through the three setters (the platform
/// calls, or recorders in tests): the retirement lane's (leave the
/// background band, `IOPOL_IMPORTANT`, CPU niceness 10) for the service
/// tick, `None` with no call made for any other command.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) fn raise_for_scheduled_sweep_with(
    scheduled_tick: bool,
    set_darwin_bg: impl FnOnce(libc::c_int) -> bool,
    set_io_policy: impl FnOnce(libc::c_int, libc::c_int) -> bool,
    set_nice: impl FnOnce(libc::c_int) -> bool,
) -> Option<DeleterPriority> {
    scheduled_tick.then(|| raise_for_retirement_lane_with(set_darwin_bg, set_io_policy, set_nice))
}

/// Lift the scheduled GC service's tick out of launchd's background
/// throttling, first thing in the process. The unit sets no
/// `ProcessType`, so launchd starts the tick throttled: measured on a
/// volume running ~3,500 IOPS of agents' builds, the tick's storage check
/// and broker open spent ~40 minutes blocked in `open` (0.05 s of CPU),
/// and `gc storage` took 125 s under `taskpolicy -b` but 12 s once it left
/// the background band with `IOPOL_IMPORTANT`. Same policy as the
/// retirement lane, CPU niceness 10 included; the sweep's own budget and
/// host-pressure pacing still bound how much it does. The detached workers
/// it starts lower themselves again. `None` for any other command.
pub(crate) fn raise_for_scheduled_sweep(
    args: &[String],
    service_marker: bool,
) -> Option<DeleterPriority> {
    platform::raise_for_scheduled_sweep(is_scheduled_sweep_tick(args, service_marker))
}
