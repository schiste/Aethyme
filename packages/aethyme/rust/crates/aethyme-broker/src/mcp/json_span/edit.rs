use super::*;

/// Apply non-overlapping edits.
pub fn apply(source: &str, mut edits: Vec<Edit>) -> Result<String, String> {
    edits.sort_by_key(|edit| edit.start);
    for pair in edits.windows(2) {
        if pair[0].end > pair[1].start {
            return Err("overlapping edits".into());
        }
    }
    let mut out = String::with_capacity(source.len() + 256);
    let mut cursor = 0;
    for edit in &edits {
        if edit.start < cursor || edit.end > source.len() || edit.start > edit.end {
            return Err("edit out of range".into());
        }
        out.push_str(&source[cursor..edit.start]);
        out.push_str(&edit.text);
        cursor = edit.end;
    }
    out.push_str(&source[cursor..]);
    Ok(out)
}

/// A JSON string literal for `text`.
pub fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".into())
}
