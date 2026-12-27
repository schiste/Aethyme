//! Advice for a deactivated or blocked tick.

use super::*;

/// Whether the service's last control receipt is an acknowledged
/// deactivation: an unloaded service runs no tick, so none is blocked.
pub(super) fn service_deactivated(directory: &Path, uid: u32) -> bool {
    read_bounded_json(&directory.join("control.json"), uid).is_some_and(|control| {
        control.get("action").and_then(Value::as_str) == Some("deactivate")
            && control.get("operation_result").and_then(Value::as_str) == Some("acknowledged")
    })
}

/// Signal 0 to `pid` (delivers nothing): exists, no such process, or no
/// answer (`EPERM`, or a pid that cannot be a process).
pub(super) fn signal_probe(pid: u32) -> SignalAnswer {
    let Ok(pid) = libc::pid_t::try_from(pid) else {
        return SignalAnswer::Unanswered;
    };
    if pid <= 0 {
        return SignalAnswer::Unanswered;
    }
    // SAFETY: kill with signal 0 sends no signal; it only reports whether
    // the pid exists and may be signalled by this user.
    if unsafe { libc::kill(pid, 0) } == 0 {
        return SignalAnswer::Exists;
    }
    match io::Error::last_os_error().raw_os_error() {
        Some(libc::ESRCH) => SignalAnswer::NoSuchProcess,
        _ => SignalAnswer::Unanswered,
    }
}

/// The `broker status` advice for a blocked tick (files and one signal-0
/// probe; no launchctl).
pub(super) fn blocked_tick_advice(
    record: &InstallationRecord,
    uid: u32,
    now_unix_ms: u64,
    alive: impl Fn(u32, Option<i64>) -> TickProcess,
) -> Option<RepairAdvice> {
    record.plan_bytes.as_ref()?;
    if service_deactivated(&record.directory, uid) {
        return None;
    }
    let tick = unanswered_tick(&record.directory, uid, now_unix_ms, alive)?;
    match tick.process() {
        TickProcess::Gone => return None,
        TickProcess::Unverified => {
            return Some(RepairAdvice {
                id: "storage.gc-service-tick-unverified",
                reason: TICK_UNVERIFIED_CAUSE,
                summary: "this repository's scheduled GC sweep tick has no receipt since it started, and its process could not be checked from here",
                evidence: vec![
                    format!(
                        "tick started at (ms since epoch) {}, pid {}; no pass or error since",
                        tick.started_at_unix_ms,
                        tick.pid
                            .map_or_else(|| "unknown".to_string(), |pid| pid.to_string())
                    ),
                    format!("what to do: {TICK_UNVERIFIED_ACTION}"),
                ],
                commands: vec!["aethyme broker gc service status --json".into()],
            });
        }
        TickProcess::Alive => {}
    }
    Some(RepairAdvice {
        id: "storage.gc-service-tick-blocked",
        reason: TICK_BLOCKED_CAUSE,
        summary: "this repository's scheduled GC sweep tick has been blocked since it started; a person must answer a prompt",
        evidence: vec![
            format!(
                "tick started at (ms since epoch) {}, pid {}; no pass or error since",
                tick.started_at_unix_ms,
                tick.pid
                    .map_or_else(|| "unknown".to_string(), |pid| pid.to_string())
            ),
            format!(
                "runtime {}",
                record.runtime_version.as_deref().unwrap_or("unknown")
            ),
            format!("what to do: {TICK_BLOCKED_ACTION}"),
        ],
        commands: vec!["aethyme broker gc service status --json".into()],
    })
}

/// Whether a foreground command may refresh this repository's service by
/// itself: the recorded runtime is gone or no longer the installation's
/// current selection (or it is, but its unit came from an earlier
/// [`UnitTemplate`]), the command runs from exactly that current selection
/// (the runtime the refresh binds), the uuid read from the repository's
/// marker is the service's, the recorded plan verifies (its label is
/// exactly `com.aethyme.gc-sweep.<uuid>` and the unit file's bytes equal
/// its rendered unit), and it names this repository.
pub(super) fn automatic_refresh_proof(
    home: &Path,
    uuid: &str,
    marker_uuid: &str,
    repository: &Path,
    running: &Path,
) -> Result<(), &'static str> {
    if uuid != marker_uuid {
        return Err("service_uuid_differs_from_repository_marker");
    }
    let (plan, _) = load(home, uuid).map_err(|_| "recorded_plan_or_unit_not_verified")?;
    if plan.label != format!("com.aethyme.gc-sweep.{uuid}") {
        return Err("label_differs");
    }
    if plan.repository != repository {
        return Err("plan_names_another_repository");
    }
    match runtime_binding(&plan.router, &plan.managed_root) {
        RuntimeBinding::Stale | RuntimeBinding::Gone => {}
        RuntimeBinding::Current if unit_template_outdated(&plan) => {}
        RuntimeBinding::Current => return Err("recorded_runtime_current"),
        RuntimeBinding::Unknown => return Err("installation_selection_unreadable"),
    }
    if !running_is_current_selection(running, &plan.managed_root) {
        return Err("running_runtime_is_not_the_current_selection");
    }
    Ok(())
}
