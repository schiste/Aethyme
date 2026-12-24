//! The command name this process records as a holder.

use super::*;

/// Name the command this process runs, for holder records. `surface` is the
/// command's metric surface, which carries no paths, ids or task text.
pub(crate) fn set_process_command(surface: Option<String>) {
    let slot = PROCESS_COMMAND.get_or_init(|| Mutex::new(None));
    if let Ok(mut command) = slot.lock() {
        *command = surface.map(|label| sanitize_label(&label));
    }
}

pub(super) fn process_command() -> String {
    PROCESS_COMMAND
        .get()
        .and_then(|slot| slot.lock().ok().and_then(|command| command.clone()))
        .unwrap_or_else(|| "unknown".to_owned())
}

pub(super) fn sanitize_label(label: &str) -> String {
    let cleaned: String = label
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
        .take(MAX_COMMAND_LABEL)
        .collect();
    if cleaned.is_empty() {
        "unknown".to_owned()
    } else {
        cleaned
    }
}
