//! The directories a set of file paths implies.

/// Every parent path implied by `path`, in lexical order, with
/// the trailing component (the leaf) excluded.
///
/// `"a/b/c.py"` → `["a", "a/b"]`. `"top.py"` → `[]`.
///
/// Historical copy of the engine helper that produced implied parent
/// directories before the pass pipeline was deleted. Duplicated here
/// rather than hidden behind another crate split because the function
/// is small and pure.
pub(super) fn parent_directories(path: &str) -> Vec<String> {
    let parts: Vec<&str> = path.split('/').collect();
    if parts.len() < 2 {
        return Vec::new();
    }
    (0..parts.len() - 1)
        .map(|i| parts[..=i].join("/"))
        .collect()
}

/// The immediate parent of `path`, or `None` if `path` is
/// already at the repo root.
///
/// `"a/b/c"` → `Some("a/b")`. `"top.py"` → `None`.
pub(super) fn parent_path(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = path.split('/').collect();
    if parts.len() <= 1 {
        return None;
    }
    parts.pop();
    Some(parts.join("/"))
}
