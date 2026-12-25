//! Bounding the text taken from another process.

use super::*;

pub(super) fn bounded_process_command(command: &str) -> String {
    bounded_reason(&format!("{command:?}"), 120)
}

pub(super) fn bounded_open_path(path: &Path) -> String {
    bounded_reason(&format!("{path:?}"), 360)
}

pub(super) fn bounded_reason(reason: &str, max_bytes: usize) -> String {
    let mut bounded = String::new();
    for character in reason.chars() {
        if bounded.len() + character.len_utf8() + '…'.len_utf8() > max_bytes {
            bounded.push('…');
            break;
        }
        bounded.push(character);
    }
    bounded
}
