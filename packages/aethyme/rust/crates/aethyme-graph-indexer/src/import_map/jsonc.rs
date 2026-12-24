//! Reading JSON with comments.

use super::*;

/// Strip `//` and `/* */` comments and trailing commas from JSON with comments.
fn strip_jsonc(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    let mut in_string = false;
    while index < bytes.len() {
        let byte = bytes[index];
        if in_string {
            out.push(byte);
            if byte == b'\\' && index + 1 < bytes.len() {
                out.push(bytes[index + 1]);
                index += 2;
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
            index += 1;
            continue;
        }
        match byte {
            b'"' => {
                in_string = true;
                out.push(byte);
                index += 1;
            }
            b'/' if bytes.get(index + 1) == Some(&b'/') => {
                while index < bytes.len() && bytes[index] != b'\n' {
                    index += 1;
                }
            }
            b'/' if bytes.get(index + 1) == Some(&b'*') => {
                index += 2;
                while index + 1 < bytes.len() && !(bytes[index] == b'*' && bytes[index + 1] == b'/')
                {
                    index += 1;
                }
                index += 2;
            }
            _ => {
                out.push(byte);
                index += 1;
            }
        }
    }
    // Trailing commas before `}` or `]`.
    let mut cleaned = Vec::with_capacity(out.len());
    let mut in_string = false;
    let mut index = 0;
    while index < out.len() {
        let byte = out[index];
        if in_string {
            cleaned.push(byte);
            if byte == b'\\' && index + 1 < out.len() {
                cleaned.push(out[index + 1]);
                index += 2;
                continue;
            }
            if byte == b'"' {
                in_string = false;
            }
        } else if byte == b'"' {
            in_string = true;
            cleaned.push(byte);
        } else if byte == b',' {
            let next = out[index + 1..]
                .iter()
                .find(|candidate| !candidate.is_ascii_whitespace());
            if !matches!(next, Some(b'}') | Some(b']')) {
                cleaned.push(byte);
            }
        } else {
            cleaned.push(byte);
        }
        index += 1;
    }
    String::from_utf8_lossy(&cleaned).into_owned()
}

pub(in crate::import_map) fn json_of(bytes: &[u8]) -> Option<serde_json::Value> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(&strip_jsonc(text)).ok()
}

pub(in crate::import_map) fn collect_strings(value: &serde_json::Value, out: &mut Vec<String>) {
    match value {
        serde_json::Value::String(text) => out.push(text.clone()),
        serde_json::Value::Array(items) => items.iter().for_each(|item| collect_strings(item, out)),
        serde_json::Value::Object(map) => map.values().for_each(|item| collect_strings(item, out)),
        _ => {}
    }
}
