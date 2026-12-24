//! Symbols in the scope of a change.

use super::*;

pub(super) fn scoped_change_symbols(
    map: &RepositoryMap,
    files: &[crate::model::scope::ScopeItem],
) -> Vec<crate::model::scope::ScopeItem> {
    let mut symbols = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for file in files.iter().take(2) {
        let mut file_symbols = map
            .functions
            .iter()
            .filter(|function| function.file_path == file.value)
            .map(|function| function.qualified_name.to_string())
            .collect::<Vec<_>>();
        file_symbols.sort();
        for qualified_name in file_symbols.into_iter().take(8) {
            if seen.insert(qualified_name.clone()) {
                symbols.push(crate::model::scope::ScopeItem::new(
                    qualified_name,
                    crate::model::scope::ScopeKind::Symbol,
                    "symbol defined in in-scope change file",
                ));
            }
        }
    }
    symbols
}

pub(super) fn scoped_change_symbols_redb(
    store: &ReadOnlyGraphStore,
    files: &[ScopeItem],
) -> Result<Vec<ScopeItem>, GraphStoreError> {
    let mut symbols = Vec::new();
    let mut seen = std::collections::BTreeSet::new();
    for file in files.iter().take(2) {
        let mut file_symbols = store
            .nodes_under_path(&file.value)?
            .into_iter()
            .filter_map(|node| match node {
                StoredNode::Function(function) if function.file_path.as_str() == file.value => {
                    Some(function.qualified_name.to_string())
                }
                _ => None,
            })
            .collect::<Vec<_>>();
        file_symbols.sort();
        for qualified_name in file_symbols.into_iter().take(8) {
            if seen.insert(qualified_name.clone()) {
                symbols.push(ScopeItem::new(
                    qualified_name,
                    ScopeKind::Symbol,
                    "symbol defined in in-scope change file",
                ));
            }
        }
    }
    Ok(symbols)
}
