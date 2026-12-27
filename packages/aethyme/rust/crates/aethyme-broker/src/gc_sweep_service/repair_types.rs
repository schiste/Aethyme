//! The repair advice and the next action.

use super::*;

/// A `broker status` advice row about this repository's scheduled GC
/// service: each is a way for the service to be silently gone.
#[derive(Debug, Clone, PartialEq, Eq)]
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
pub(crate) struct RepairAdvice {
    pub(crate) id: &'static str,
    pub(crate) reason: &'static str,
    pub(crate) summary: &'static str,
    pub(crate) evidence: Vec<String>,
    pub(crate) commands: Vec<String>,
}

/// What `gc service status` names next: `refresh` when the runtime or its
/// ticks need it; otherwise, when launchd reports the label not loaded
/// (`not_loaded`) but the last acknowledged control left it loaded, the
/// exact activation (scheduled sweeps stopped, and `refresh` keeps an
/// unloaded job unloaded). Nothing is activated here.
pub(super) fn status_next_action(
    refresh_needed: bool,
    not_loaded: bool,
    last_acknowledged: impl FnOnce() -> Option<String>,
    digest: &str,
) -> Option<String> {
    if refresh_needed {
        return Some(REFRESH_COMMAND.to_string());
    }
    (not_loaded && last_acknowledged().as_deref() == Some("loaded"))
        .then(|| activate_command(digest))
}

/// The command that loads this plan's job again.
pub(super) fn activate_command(digest: &str) -> String {
    format!("aethyme broker gc service activate --confirm {digest}")
}

/// The scheduler state the newest acknowledged control receipt left the
/// job in (`loaded` or `unloaded`), from the current record and the
/// archived ones a refresh moves aside (a refresh publishes a new plan with
/// no control receipt of its own). Refused, unknown and attempted controls
/// state no intent and are skipped. `None` when no receipt acknowledged one.
pub(super) fn last_acknowledged_scheduler_state(plan: &Plan) -> Option<String> {
    let archives = fs::read_dir(plan.directory.join(RECORD_ARCHIVE_DIRECTORY))
        .into_iter()
        .flatten()
        .flatten()
        .filter(|entry| {
            entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.parse::<u64>().is_ok())
        })
        .map(|entry| entry.path().join("control.json"));
    std::iter::once(plan.directory.join("control.json"))
        .chain(archives)
        .filter_map(|path| {
            let bytes = read_receipt_bytes(&path, plan.uid).ok()??;
            serde_json::from_slice::<ControlReceipt>(&bytes).ok()
        })
        .filter(|receipt| {
            receipt.schema == CONTROL_SCHEMA && receipt.operation_result == "acknowledged"
        })
        .max_by_key(|receipt| receipt.observed_at_unix_ms)
        .map(|receipt| receipt.scheduler_state)
}

/// Whether the last control receipt meant the job to be loaded and nothing
/// confirmed it: an activation or refresh refused, unknown or interrupted.
pub(super) fn load_unconfirmed(control: &ControlReceipt) -> bool {
    matches!(control.action.as_str(), "activate" | "refresh")
        && !matches!(
            control.operation_result.as_str(),
            "acknowledged" | "observed_loaded"
        )
}
