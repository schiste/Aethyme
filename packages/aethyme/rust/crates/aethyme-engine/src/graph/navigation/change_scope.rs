//! Symbols in the scope of a change.

use super::*;

pub(super) fn extend_change_scope(
    map: &RepositoryMap,
    anchors: &[Anchor],
    in_scope: &mut crate::model::scope::ScopeBoundary,
) {
    let current_files = in_scope
        .files
        .iter()
        .map(|item| item.value.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut additional = Vec::new();
    for anchor in anchors.iter().take(2) {
        for display in change_neighbor_displays(map, anchor).into_iter().take(4) {
            if display.contains('/')
                && !display.ends_with(".md")
                && !display.ends_with(".mdx")
                && !current_files.contains(&display)
                && !additional.contains(&display)
            {
                additional.push(display);
            }
        }
    }
    for file in additional.into_iter().take(3) {
        in_scope.files.push(crate::model::scope::ScopeItem::new(
            file,
            crate::model::scope::ScopeKind::File,
            "caller/callee/config neighbor for change task",
        ));
    }
    in_scope.symbols = scoped_change_symbols(map, &in_scope.files);
    in_scope.sort();
}

pub(super) fn extend_change_scope_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    in_scope: &mut ScopeBoundary,
) -> Result<(), GraphStoreError> {
    let current_files = in_scope
        .files
        .iter()
        .map(|item| item.value.clone())
        .collect::<std::collections::BTreeSet<_>>();
    let mut additional = Vec::new();
    for anchor in anchors.iter().take(2) {
        for display in change_neighbor_displays_redb(store, anchor)?
            .into_iter()
            .take(4)
        {
            if display.contains('/')
                && !display.ends_with(".md")
                && !display.ends_with(".mdx")
                && !current_files.contains(&display)
                && !additional.contains(&display)
            {
                additional.push(display);
            }
        }
    }
    for file in additional.into_iter().take(3) {
        in_scope.files.push(ScopeItem::new(
            file,
            ScopeKind::File,
            "caller/callee/config neighbor for change task",
        ));
    }
    in_scope.symbols = scoped_change_symbols_redb(store, &in_scope.files)?;
    in_scope.sort();
    Ok(())
}

pub(super) fn cap_change_scope(
    in_scope: &mut crate::model::scope::ScopeBoundary,
    max_files: usize,
) {
    in_scope.files.truncate(max_files);
    let allowed_files = in_scope
        .files
        .iter()
        .map(|item| item.value.clone())
        .collect::<std::collections::BTreeSet<_>>();
    in_scope.symbols.retain(|item| {
        item.value
            .split_once("::")
            .map(|value| allowed_files.contains(value.0))
            .unwrap_or(false)
    });
}
