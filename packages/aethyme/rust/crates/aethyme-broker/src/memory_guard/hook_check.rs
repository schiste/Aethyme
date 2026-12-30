//! The check before an agent's shell command.

use super::heavy_command::is_heavy;
use super::{service, thresholds};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Verdict {
    Advise(String),
    Refuse(String),
}

/// Check one pre-tool event. Also keeps the watcher running. `None` for
/// anything but a heavy command while memory runs low.
pub(crate) fn before_command(event: &serde_json::Value) -> Option<Verdict> {
    if event.get("tool_name")?.as_str()? != "Bash" || !thresholds::enabled() {
        return None;
    }
    let command = event.get("tool_input")?.get("command")?.as_str()?;
    service::ensure_running();
    crate::command_costs::rehearse(event, command);
    let verdict = verdict(command, thresholds::available_pct()?);
    match verdict {
        Some(Verdict::Refuse(_)) => {
            crate::phase_telemetry::add("hook_memory_refused", std::time::Duration::ZERO);
        }
        Some(Verdict::Advise(_)) => {
            crate::phase_telemetry::add("hook_memory_advised", std::time::Duration::ZERO);
        }
        None => {}
    }
    verdict
}

/// The answer for `command` with `available` percent of memory left.
pub(super) fn verdict(command: &str, available: u32) -> Option<Verdict> {
    if available >= thresholds::STOP_BELOW_PCT || !is_heavy(command) {
        return None;
    }
    let queued = "aethyme broker advanced resources run --units 3 --wait 30m -- <command> \
                  (use `bash -c '...'` for pipes or `&&`)";
    Some(if available < thresholds::SHORT_BELOW_PCT {
        Verdict::Refuse(format!(
            "Aethyme did not start this test or build: only {available}% of this computer's \
             memory is available, and one more could make it freeze or restart. Nothing is \
             wrong with the command. Run it in the shared queue, which starts it when there is \
             room: {queued}. Do not work around this with a script or another tool."
        ))
    } else {
        Verdict::Advise(format!(
            "Aethyme: only {available}% of this computer's memory is available. Run tests and \
             builds one at a time, through the shared queue: {queued}."
        ))
    })
}
