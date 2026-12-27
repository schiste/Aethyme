//! Separators, indentation and string escapes.

use super::*;

pub(in crate::pyjson) fn push_item_separator(out: &mut String, indent: Option<usize>) {
    // With indent, Python uses "," + newline; without, ", ".
    if indent.is_some() {
        out.push(',');
    } else {
        out.push_str(", ");
    }
}

pub(in crate::pyjson) fn push_newline_indent(
    out: &mut String,
    indent: Option<usize>,
    level: usize,
) {
    if let Some(width) = indent {
        out.push('\n');
        for _ in 0..(width * level) {
            out.push(' ');
        }
    }
}

/// Python `json` string escaping with `ensure_ascii=True`.
pub(in crate::pyjson) fn write_json_string(out: &mut String, s: &str) {
    out.push('"');
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{0008}' => out.push_str("\\b"),
            '\u{000C}' => out.push_str("\\f"),
            c if (c as u32) < 0x20 => {
                let _ = write!(out, "\\u{:04x}", c as u32);
            }
            c if (c as u32) < 0x7F => out.push(c),
            c => {
                let code = c as u32;
                if code > 0xFFFF {
                    // Surrogate pair, as Python emits for astral chars.
                    let v = code - 0x10000;
                    let _ = write!(
                        out,
                        "\\u{:04x}\\u{:04x}",
                        0xD800 + (v >> 10),
                        0xDC00 + (v & 0x3FF)
                    );
                } else {
                    let _ = write!(out, "\\u{code:04x}");
                }
            }
        }
    }
    out.push('"');
}
