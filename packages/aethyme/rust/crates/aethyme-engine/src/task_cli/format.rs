//! Option values and compact JSON.

use super::*;

pub(super) fn opt_value(rest: &[String], flag: &str) -> Option<String> {
    rest.windows(2)
        .find(|pair| pair[0] == flag)
        .map(|pair| pair[1].clone())
}

pub(super) fn pack_json(repo: &Path, task_text: &str) -> Result<String, String> {
    let store = GraphStore::open_read_only(repo).map_err(|e| e.to_string())?;
    let task = TaskInput::from_task_text(task_text);
    let pack = build_context_pack_redb(repo, &store, task).map_err(|e| e.to_string())?;
    let mut raw = Vec::new();
    crate::json::write_context_pack(&mut raw, &pack).map_err(|e| e.to_string())?;
    String::from_utf8(raw).map_err(|e| e.to_string())
}

/// Python's `json.dumps(obj)` default: compact but with `", "` and
/// `": "` separators. Textual transform of the engine's no-space
/// compact JSON, preserving key order.
pub fn compact_json_python_style(compact: &str) -> String {
    let mut out = String::with_capacity(compact.len() + compact.len() / 8);
    let mut in_string = false;
    let mut escaped = false;
    for c in compact.chars() {
        if in_string {
            out.push(c);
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
            '"' => {
                in_string = true;
                out.push(c);
            }
            ',' => out.push_str(", "),
            ':' => out.push_str(": "),
            _ => out.push(c),
        }
    }
    out
}
