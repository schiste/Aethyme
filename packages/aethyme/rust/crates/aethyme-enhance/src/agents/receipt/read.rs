//! Reading a stamped document's receipt back.

use super::*;

pub fn generated_policy_receipt(content: &str) -> Option<GeneratedPolicyReceipt> {
    let absolute_marker_start = content.find(GENERATED_POLICY_PREFIX)?;
    let (region_start, region_end) = match (
        content[..absolute_marker_start].rfind(BLOCK_BEGIN),
        content[absolute_marker_start..].find(BLOCK_END),
    ) {
        (Some(begin), Some(relative_end)) => {
            let after_begin = content[begin..]
                .find('\n')
                .map(|offset| begin + offset + 1)
                .unwrap_or(begin + BLOCK_BEGIN.len());
            (after_begin, absolute_marker_start + relative_end)
        }
        _ => (0, content.len()),
    };
    let region = &content[region_start..region_end];
    let marker_start = region.find(GENERATED_POLICY_PREFIX)?;
    let marker_end = region[marker_start..].find('\n')? + marker_start;
    let marker = region[marker_start..marker_end].trim_end_matches('\r');
    let payload = marker
        .strip_prefix(GENERATED_POLICY_PREFIX)?
        .strip_suffix(GENERATED_POLICY_SUFFIX)?
        .trim();
    let mut generator_version = None;
    let mut policy_hash = None;
    for field in payload.split(';').map(str::trim) {
        if let Some(value) = field.strip_prefix("version=") {
            generator_version = Some(value.to_string());
        } else if let Some(value) = field.strip_prefix("policy-sha256=") {
            policy_hash = Some(value.to_string());
        }
    }
    let marker_line_start = region[..marker_start]
        .rfind('\n')
        .map(|offset| offset + 1)
        .unwrap_or(0);
    let body = format!(
        "{}{}",
        &region[..marker_line_start],
        &region[marker_end + 1..]
    );
    Some(GeneratedPolicyReceipt {
        generator_version: generator_version?,
        policy_sha256: policy_hash?,
        policy_body: normalized_policy_body(&body),
    })
}

/// Whether `content` is a whole generated policy document (`AGENTS.md`,
/// `CLAUDE.md`) exactly as a generator wrote it: it carries the generated
/// receipt, its body still hashes to the receipt's `policy-sha256`, and it
/// has no hand-maintained region around a generated block. Any edit to the
/// body, or any text outside it, makes this false.
pub fn is_unedited_generated_policy(content: &str) -> bool {
    if content.contains(BLOCK_BEGIN) || content.contains(BLOCK_END) {
        return false;
    }
    generated_policy_receipt(content)
        .is_some_and(|receipt| policy_sha256(&receipt.policy_body) == receipt.policy_sha256)
}
