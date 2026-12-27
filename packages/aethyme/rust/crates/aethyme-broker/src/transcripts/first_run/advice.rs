//! The lines and advice shown when a session starts.

use super::*;

/// The notice block `broker start` prints while the worker waits.
pub(crate) fn start_lines(advice: &crate::StatusAdvice) -> Vec<String> {
    let mut lines = vec![format!("Notice ({}): {}", advice.id, advice.summary)];
    lines.extend(
        advice
            .commands
            .iter()
            .map(|command| format!("  run: {command}")),
    );
    lines
}

/// The notice for this host (a no-op in tests and inside the worker).
pub(crate) fn default_on_advice() -> Option<crate::StatusAdvice> {
    if crate::gc::background_process_is_suppressed() {
        return None;
    }
    let (environment, config) = super::super::host_settings()?;
    notice_advice_at(&environment.host_dir, config, super::super::now_ms())
}
