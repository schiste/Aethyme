//! The trust command a refusal tells the user to run.

use super::*;

/// The exact command a human runs to approve this repository's policy.
pub(crate) fn trust_command(main_root: &Path) -> String {
    format!(
        "aethyme broker advanced trust --repo {}",
        shell_word(&main_root.to_string_lossy())
    )
}

pub(super) fn shell_word(value: &str) -> String {
    let safe = !value.is_empty()
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "/._-+=:,@%".contains(c));
    if safe {
        value.to_string()
    } else {
        format!("'{}'", value.replace('\'', r"'\''"))
    }
}
