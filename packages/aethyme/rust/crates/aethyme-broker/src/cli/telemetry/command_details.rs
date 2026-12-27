//! Command-specific fields of the current metric row.

use super::*;

thread_local! {
    static COMMAND_METRIC_DETAILS: RefCell<Option<serde_json::Map<String, serde_json::Value>>> = const {
        RefCell::new(None)
    };
}

/// Attach command-specific fields to the metric written after this command
/// returns. The command runner takes and clears them exactly once.
pub(in super::super) fn set_command_metric_details(details: serde_json::Value) {
    let Some(details) = details.as_object().cloned() else {
        return;
    };
    COMMAND_METRIC_DETAILS.with(|slot| *slot.borrow_mut() = Some(details));
}

pub(super) fn take_command_metric_details() -> Option<serde_json::Map<String, serde_json::Value>> {
    COMMAND_METRIC_DETAILS.with(|slot| slot.borrow_mut().take())
}
