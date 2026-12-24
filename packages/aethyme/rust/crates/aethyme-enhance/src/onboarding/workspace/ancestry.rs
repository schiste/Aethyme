//! Which workspace root contains a path.

use super::*;

pub(in crate::onboarding) fn path_depth(path: &str) -> usize {
    if path == "." {
        0
    } else {
        path.split('/').count()
    }
}

pub(in crate::onboarding) fn is_descendant_root(candidate: &str, root: &str) -> bool {
    root == "." || candidate.starts_with(&format!("{root}/"))
}

pub(in crate::onboarding) fn is_within_root(path: &str, root: &str) -> bool {
    root == "." || path == root || path.starts_with(&format!("{root}/"))
}

pub(in crate::onboarding) fn nearest_ancestor_root(root: &str, roots: &[String]) -> Option<String> {
    roots
        .iter()
        .filter(|candidate| **candidate != root && is_descendant_root(root, candidate))
        .max_by_key(|candidate| path_depth(candidate))
        .cloned()
}
