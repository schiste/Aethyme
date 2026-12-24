//! Exit status masking and equivalence.

use super::*;

pub(super) fn masks_exit_status(command: &str) -> bool {
    command.contains("|| true")
        || command.contains("; true")
        || command.contains("set +e")
        || command.trim_end().ends_with("exit 0")
}

pub(super) fn contains_pipeline(command: &str) -> bool {
    command
        .as_bytes()
        .windows(3)
        .any(|window| window[1] == b'|' && window[0] != b'|' && window[2] != b'|')
}

pub(super) fn equivalence_key(gate: &Gate) -> String {
    let command = gate
        .command
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut triggers = gate.triggers.clone();
    triggers.sort();
    format!("{command}\u{0}{}", triggers.join("\u{0}"))
}
