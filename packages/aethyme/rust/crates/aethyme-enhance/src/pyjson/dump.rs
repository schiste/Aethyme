//! Serializing a value compactly or indented.

use super::*;

mod layout;

pub(in crate::pyjson) use layout::push_item_separator;
pub(in crate::pyjson) use layout::push_newline_indent;
pub(in crate::pyjson) use layout::write_json_string;

// ── serialization ───────────────────────────────────────────────────────────

/// `json.dumps(value)` — Python's default separators `", "` / `": "`.
pub fn dumps_compact(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, None, 0);
    out
}

/// `json.dumps(value, indent=2)`.
pub fn dumps_indent2(value: &Value) -> String {
    let mut out = String::new();
    write_value(&mut out, value, Some(2), 0);
    out
}

fn write_value(out: &mut String, value: &Value, indent: Option<usize>, level: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(true) => out.push_str("true"),
        Value::Bool(false) => out.push_str("false"),
        Value::Int(n) => {
            let _ = write!(out, "{n}");
        }
        Value::BigInt(digits) => out.push_str(digits),
        Value::Float(f) => out.push_str(&py_json_float(*f)),
        Value::Str(s) => write_json_string(out, s),
        Value::Array(items) => {
            if items.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in items.iter().enumerate() {
                if i > 0 {
                    push_item_separator(out, indent);
                }
                push_newline_indent(out, indent, level + 1);
                write_value(out, item, indent, level + 1);
            }
            push_newline_indent(out, indent, level);
            out.push(']');
        }
        Value::Object(entries) => {
            if entries.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (key, item)) in entries.iter().enumerate() {
                if i > 0 {
                    push_item_separator(out, indent);
                }
                push_newline_indent(out, indent, level + 1);
                write_json_string(out, key);
                out.push_str(": ");
                write_value(out, item, indent, level + 1);
            }
            push_newline_indent(out, indent, level);
            out.push('}');
        }
    }
}
