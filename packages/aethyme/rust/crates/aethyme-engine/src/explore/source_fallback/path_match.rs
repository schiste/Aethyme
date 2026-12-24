//! Line references in results.

use super::*;

/// Lowercase parts of the file name (without extensions) and of the
/// directory names.
pub(super) fn path_parts(path: &str) -> (Vec<String>, Vec<String>) {
    let (dirs, name) = path.rsplit_once('/').unwrap_or(("", path));
    let name = name.split('.').next().unwrap_or(name);
    let dir_parts = dirs
        .split('/')
        .flat_map(split_identifier)
        .collect::<Vec<_>>();
    (split_identifier(name), dir_parts)
}

pub(super) fn part_matches(part: &str, stem_of_term: &str) -> bool {
    token_matches(part, stem_of_term)
}
