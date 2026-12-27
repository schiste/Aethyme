//! Removing and replacing the managed block inside a hook file.

use super::*;

/// Remove the marker block from `text`. `None` when no block is present;
/// `Some(remainder)` otherwise (everything outside the markers, order
/// preserved).
pub(super) fn strip_marker_block(text: &str) -> Option<String> {
    if !text.contains(MARKER_BEGIN) {
        return None;
    }
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim() == MARKER_BEGIN {
            inside = true;
            continue;
        }
        if line.trim() == MARKER_END {
            inside = false;
            continue;
        }
        if !inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    Some(out)
}

/// Replace the existing marker block in `text` with `block` in place,
/// preserving everything outside the markers.
pub(super) fn replace_marker_block(text: &str, block: &str) -> String {
    let mut out = String::new();
    let mut inside = false;
    for line in text.lines() {
        if line.trim() == MARKER_BEGIN && !inside {
            inside = true;
            out.push_str(block);
            continue;
        }
        if inside {
            if line.trim() == MARKER_END {
                inside = false;
            }
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// True when nothing but whitespace and a shebang remains — the "we can
/// delete the file on uninstall" test.
pub(super) fn only_shebang_left(text: &str) -> bool {
    text.lines()
        .all(|line| line.trim().is_empty() || line.starts_with("#!"))
}
