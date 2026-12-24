//! Which merge method a file gets.

use super::*;

pub(crate) fn supports(path: &[u8]) -> bool {
    path.rsplit(|byte| *byte == b'.')
        .next()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(b"html") || ext.eq_ignore_ascii_case(b"htm"))
}

pub(super) fn selected_method(diagnostic: &str) -> MergeMethod {
    // Only the tool's selected result is evidence; attempted algorithms do
    // not qualify the returned result. Multiple or unknown selections refuse
    // any structural claim.
    let mut methods = diagnostic.lines().filter_map(|line| {
        line.split_once("Selected best merge: ")
            .map(|(_, method)| method.trim())
    });
    let first = methods.next();
    if methods.next().is_some() {
        return MergeMethod::Unknown;
    }
    match first {
        Some("line_based") => MergeMethod::LineBased,
        Some("structured_resolution") => MergeMethod::StructuredResolution,
        Some("fully_structured") => MergeMethod::FullyStructured,
        _ => MergeMethod::Unknown,
    }
}

pub(super) fn timed_fallback(diagnostic: &str) -> bool {
    diagnostic.contains("structured merge took too long, falling back to Git")
}

pub(super) fn digest(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
