//! Modification times of the store and its fragments.

use super::*;

pub(in crate::explore) fn matching_paths(paths: &[String], patterns: &[&str]) -> Vec<String> {
    let mut matches: Vec<String> = paths
        .iter()
        .filter(|path| {
            let match_text = surface_path_match_text(path);
            patterns.iter().any(|pattern| match_text.contains(pattern))
        })
        .cloned()
        .collect();
    matches.sort_by(
        |a, b| match surface_hint_priority(a).cmp(&surface_hint_priority(b)) {
            std::cmp::Ordering::Equal => a.cmp(b),
            other => other,
        },
    );
    matches
}

pub(in crate::explore) fn capped_path_hints(paths: &[String]) -> Vec<String> {
    paths
        .iter()
        .take(SURFACE_FLOW_MAX_PATH_HINTS)
        .cloned()
        .collect()
}

pub(in crate::explore) fn surface_path_match_text(path: &str) -> String {
    let lowered = path.to_ascii_lowercase();
    let logical = surface_logical_path(path);
    if logical != lowered {
        return format!("{lowered}\n{logical}");
    }
    lowered
}

pub(in crate::explore) fn surface_hint_priority(path: &str) -> u8 {
    let logical = surface_logical_path(path);
    let hidden = logical.split('/').any(|part| part.starts_with('.'));
    let implementation_file = strip_known_source_extension(&logical).is_some();
    match (hidden, implementation_file) {
        (false, true) => 0,
        (true, true) => 1,
        (false, false) => 2,
        (true, false) => 3,
    }
}
