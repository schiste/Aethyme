//! Stating the size of the output inside the output.

use super::*;

pub(super) fn fixed_point_output_size(compact: &str, which: Occurrence) -> String {
    fixed_point_pretty(&pretty_json(compact), which)
}

pub(super) fn fixed_point_pretty(pretty: &str, which: Occurrence) -> String {
    let mut current = pretty.to_string();
    for _ in 0..5 {
        let size = current.len();
        let (existing, updated) = replace_output_size(&current, size, which);
        if existing == Some(size) {
            break;
        }
        current = updated;
    }
    current
}

/// Insert an `"output_size_bytes":null` slot at the end of the answer's
/// own observability object (Python's dict assignment appended it).
pub(super) fn inject_answer_size_slot(raw: &str) -> String {
    let Some(start) = raw.find("\"observability\":{") else {
        return raw.to_string();
    };
    let open = start + "\"observability\":".len();
    let mut depth = 0usize;
    let mut in_string = false;
    let mut escaped = false;
    for (offset, c) in raw[open..].char_indices() {
        if in_string {
            if escaped {
                escaped = false;
            } else if c == '\\' {
                escaped = true;
            } else if c == '"' {
                in_string = false;
            }
            continue;
        }
        match c {
            '"' => in_string = true,
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    let end = open + offset;
                    let empty = raw[open + 1..end].trim().is_empty();
                    let comma = if empty { "" } else { "," };
                    return format!(
                        "{}{comma}\"output_size_bytes\":null{}",
                        &raw[..end],
                        &raw[end..]
                    );
                }
            }
            _ => {}
        }
    }
    raw.to_string()
}

/// Returns (existing value if numeric, text with the value replaced).
pub(super) fn replace_output_size(
    text: &str,
    size: usize,
    which: Occurrence,
) -> (Option<usize>, String) {
    let marker = "\"output_size_bytes\": ";
    let found = match which {
        Occurrence::First => text.find(marker),
        Occurrence::Last => text.rfind(marker),
    };
    let Some(i) = found else {
        return (None, text.to_string());
    };
    let value_start = i + marker.len();
    let value_end = text[value_start..]
        .find([',', '\n', '}'])
        .map(|off| value_start + off)
        .unwrap_or(text.len());
    let existing = text[value_start..value_end].trim().parse::<usize>().ok();
    (
        existing,
        format!("{}{size}{}", &text[..value_start], &text[value_end..]),
    )
}
