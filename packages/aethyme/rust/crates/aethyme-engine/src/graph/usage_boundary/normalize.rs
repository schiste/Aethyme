//! Compacting and comparing text.

use super::*;

pub(super) fn normalize_roots(values: &[String]) -> Vec<String> {
    values
        .iter()
        .map(|value| normalize_relative_path(value))
        .filter(|value| !value.is_empty())
        .collect()
}

pub(super) fn normalize_relative_path(value: &str) -> String {
    value
        .trim()
        .trim_start_matches("./")
        .trim_matches('/')
        .replace('\\', "/")
}

pub(super) fn relative_path(repo: &Path, path: &Path) -> String {
    path.strip_prefix(repo)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_string()
}

pub(super) fn is_excluded_relative_path(relative: &str) -> bool {
    relative
        .split('/')
        .any(|segment| DEFAULT_EXCLUDED_DIRS.contains(&segment))
}
