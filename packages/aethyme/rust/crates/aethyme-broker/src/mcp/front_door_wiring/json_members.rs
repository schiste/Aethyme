use super::*;

/// Edits that add `members` (key, value) to the object `object`.
pub(super) fn append_members(text: &str, object: &Node, members: &[(String, Value)]) -> Vec<Edit> {
    if members.is_empty() {
        return Vec::new();
    }
    let multiline = is_multiline(text, object);
    let unit = json_span::indent_unit(text);
    let newline = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let existing = object.members();
    let (child_indent, closing_indent) = match existing.last() {
        Some(last) => (
            json_span::line_indent(text, last.key_start).to_string(),
            json_span::line_indent(text, object.start).to_string(),
        ),
        None => {
            let closing = json_span::line_indent(text, object.start).to_string();
            (format!("{closing}{unit}"), closing)
        }
    };
    let rendered: Vec<String> = members
        .iter()
        .map(|(key, value)| {
            format!(
                "{}: {}",
                json_span::quote(key),
                pretty(value, multiline, &child_indent)
            )
        })
        .collect();
    match existing.last() {
        Some(last) => {
            let joiner = if multiline {
                format!(",{newline}{child_indent}")
            } else {
                ", ".to_string()
            };
            vec![Edit {
                start: last.value.end,
                end: last.value.end,
                text: format!("{joiner}{}", rendered.join(&joiner)),
            }]
        }
        None => {
            let body = if multiline {
                format!(
                    "{{{newline}{child_indent}{}{newline}{closing_indent}}}",
                    rendered.join(&format!(",{newline}{child_indent}"))
                )
            } else {
                format!("{{{}}}", rendered.join(", "))
            };
            vec![Edit {
                start: object.start,
                end: object.end,
                text: body,
            }]
        }
    }
}

pub(super) fn claude_entry(wiring: &Wiring, name: &str) -> Value {
    json!({
        "type": "http",
        "url": wiring.url(name),
        "headers": {"Authorization": wiring.bearer_value(true)},
    })
}
