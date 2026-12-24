//! Writing the bridge block into an instructions file.

use super::*;

pub(crate) fn upsert_block(
    existing: &str,
    begin: &str,
    end: &str,
    block: &str,
) -> Result<String, String> {
    match (existing.find(begin), existing.find(end)) {
        (Some(start), Some(end_start)) if end_start >= start => {
            let end_index = end_start + end.len();
            let mut updated = String::with_capacity(existing.len() + block.len());
            updated.push_str(&existing[..start]);
            updated.push_str(block);
            updated.push_str(&existing[end_index..]);
            Ok(normalize_trailing_newline(updated))
        }
        (None, None) => {
            let mut updated = existing.trim_end().to_string();
            if !updated.is_empty() {
                updated.push_str("\n\n");
            }
            updated.push_str(block);
            Ok(normalize_trailing_newline(updated))
        }
        _ => Err(format!(
            "malformed managed block: expected both {begin} and {end}"
        )),
    }
}

pub(in crate::bridge) fn normalize_trailing_newline(mut text: String) -> String {
    while text.ends_with("\n\n") {
        text.pop();
    }
    if !text.ends_with('\n') {
        text.push('\n');
    }
    text
}
