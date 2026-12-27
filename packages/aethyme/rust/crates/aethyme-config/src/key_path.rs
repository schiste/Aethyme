//! The spelling of display key paths.

pub(super) fn strip_indices(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut in_index = false;
    let mut in_quote = false;
    for character in path.chars() {
        match character {
            '"' if !in_index => {
                in_quote = !in_quote;
                out.push(character);
            }
            '[' if !in_quote => in_index = true,
            ']' if in_index => in_index = false,
            _ if in_index => {}
            _ => out.push(character),
        }
    }
    out
}

/// Append a key segment to a display key path.
#[must_use]
pub fn join_key_path(parent: &str, key: &str) -> String {
    let bare = !key.is_empty()
        && key
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    let segment = if bare {
        key.to_string()
    } else {
        format!("\"{}\"", key.replace('\\', "\\\\").replace('"', "\\\""))
    };
    if parent.is_empty() {
        segment
    } else {
        format!("{parent}.{segment}")
    }
}

/// Append an array index to a display key path.
#[must_use]
pub fn join_index_path(parent: &str, index: usize) -> String {
    format!("{parent}[{index}]")
}
