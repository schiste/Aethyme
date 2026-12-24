//! The usage blocks of one command.

use super::*;

/// The `USAGE` blocks for internal command `internal`, with the command
/// spelling on each usage line rewritten to `public`.
pub(super) fn blocks(internal: &str, public: &str) -> String {
    blocks_with_prefix(
        &format!("  aethyme broker {internal}"),
        &format!("aethyme broker {internal}"),
        public,
    )
}

pub(super) fn blocks_with_prefix(prefix: &str, spelling: &str, public: &str) -> String {
    let mut text = String::new();
    let mut in_block = false;
    for line in USAGE.lines() {
        let is_usage = line.starts_with("  aethyme ");
        if is_usage {
            let rest = line.strip_prefix(prefix);
            in_block = rest.is_some_and(|rest| rest.is_empty() || rest.starts_with(' '));
            if in_block {
                text.push_str(&line.replacen(spelling, public, 1));
                text.push('\n');
            }
            continue;
        }
        if in_block && line.starts_with("      ") {
            text.push_str(line);
            text.push('\n');
        } else {
            in_block = false;
        }
    }
    text
}
