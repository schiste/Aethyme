//! Reading and shortening build labels.

use super::*;

pub(super) fn commitish_from_label(label: &str) -> Option<String> {
    let clean = label.strip_suffix("-dirty").unwrap_or(label);
    if let Some((_, suffix)) = clean.rsplit_once("-g")
        && !suffix.is_empty()
        && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
    {
        return Some(suffix.to_string());
    }
    Some(clean.to_string())
}

pub(super) fn binary_label(binary: &BinaryBuild) -> String {
    binary
        .revision
        .clone()
        .or_else(|| binary.describe.clone())
        .unwrap_or_else(|| binary.version.clone())
}

pub(super) fn short_commit(commit: &str) -> &str {
    &commit[..12.min(commit.len())]
}
