//! Symbols in the scope of a change.

use super::*;

pub(super) fn push_unique_scope_area(boundary: &mut ScopeBoundary, value: String, reason: &str) {
    let item = ScopeItem::new(value, ScopeKind::Area, reason);
    if !boundary.areas.contains(&item) {
        boundary.areas.push(item);
    }
}

pub(crate) fn anchor_files_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
) -> Result<std::collections::BTreeSet<String>, GraphStoreError> {
    let mut files = std::collections::BTreeSet::new();
    for anchor in anchors {
        let file = match anchor.file.clone() {
            Some(file) => Some(file),
            None => file_for_redb_symbol(store, &anchor.id)?,
        };
        if let Some(file) = file {
            files.insert(file);
        }
    }
    Ok(files)
}
