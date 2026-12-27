//! Pure operations on managed policy and exclude blocks.

mod upsert;

use upsert::normalize_trailing_newline;
pub(crate) use upsert::upsert_block;

pub const BRIDGE_BEGIN: &str = "<!-- aethyme-local:begin -->";

pub const BRIDGE_END: &str = "<!-- aethyme-local:end -->";

pub const BRIDGE_BLOCK: &str = r#"<!-- aethyme-local:begin -->
## Optional local Aethyme activation

Before repository work, check whether `.aethyme/local/enabled` exists. If it
does, read `.aethyme/local/AGENTS.md` and follow that complete policy as
mandatory. If it does not exist, continue normally: do not run Aethyme, probe
for its binary, install it, or mention its absence.
<!-- aethyme-local:end -->"#;

/// Remove the exact inert bridge when it is the only appended extension to a
/// generated policy. The returned policy is normalized to one trailing
/// newline, matching generated-policy receipt hashing.
pub(crate) fn strip_appended_bridge(content: &str) -> Option<String> {
    if content.matches(BRIDGE_BEGIN).count() != 1 || content.matches(BRIDGE_END).count() != 1 {
        return None;
    }
    let start = content.find(BRIDGE_BEGIN)?;
    let end_start = content.find(BRIDGE_END)?;
    if end_start < start {
        return None;
    }
    let end = end_start + BRIDGE_END.len();
    if &content[start..end] != BRIDGE_BLOCK || !content[end..].trim().is_empty() {
        return None;
    }
    let prefix = content[..start].strip_suffix("\n\n")?;
    Some(normalize_trailing_newline(prefix.trim_end().to_string()))
}

pub(crate) fn bridge_block_is_valid(content: &str) -> bool {
    let has_begin = content.contains(BRIDGE_BEGIN);
    let has_end = content.contains(BRIDGE_END);
    if !has_begin && !has_end {
        return true;
    }
    strip_appended_bridge(content).is_some()
}

pub(crate) fn preserve_appended_bridge(existing: &str, generated: &str) -> Result<String, String> {
    if strip_appended_bridge(existing).is_none() || generated.contains(BRIDGE_BLOCK) {
        return Ok(generated.to_string());
    }
    upsert_block(generated, BRIDGE_BEGIN, BRIDGE_END, BRIDGE_BLOCK)
}
