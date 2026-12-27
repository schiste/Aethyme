//! Which directions are forbidden.

use super::*;

/// The forbidden directions an edge from `from` to `to` falls in, as
/// `(from_group, to_group)`. A path in `shared` has no groups, so an import of
/// or from shared code is never forbidden.
pub(super) fn forbidden_pairs(
    policy: &BoundaryPolicy,
    from: &str,
    to: &str,
) -> Vec<(String, String)> {
    let from_groups = policy.groups_for(from);
    if from_groups.is_empty() {
        return Vec::new();
    }
    let to_groups = policy.groups_for(to);
    policy
        .forbid_imports
        .iter()
        .filter(|[a, b]| from_groups.contains(&a.as_str()) && to_groups.contains(&b.as_str()))
        .map(|[a, b]| (a.clone(), b.clone()))
        .collect()
}

/// The imports of `path` in `map`: `(target path, kind, spec)`.
pub(super) fn imports_of(map: &ImportMap, path: &str) -> Vec<(String, EdgeKind, String)> {
    let Some(index) = map.file_index(path) else {
        return Vec::new();
    };
    let mut found = Vec::new();
    for reference in &map.files[index].refs {
        if !counts_as_import(reference.kind) {
            continue;
        }
        for target in &reference.targets {
            if let Some(file) = map.files.get(*target as usize) {
                found.push((file.path.clone(), reference.kind, reference.spec.clone()));
            }
        }
    }
    found
}

pub(super) fn starts_a_forbidden_direction(policy: &BoundaryPolicy, path: &str) -> bool {
    let groups = policy.groups_for(path);
    policy
        .forbid_imports
        .iter()
        .any(|[from, _]| groups.contains(&from.as_str()))
}
