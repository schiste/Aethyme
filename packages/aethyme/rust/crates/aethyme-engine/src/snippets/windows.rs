//! Where definitions start and end.

use super::*;

pub(super) fn symbol_window(
    map: &RepositoryMap,
    symbol_id: &str,
    file_path: &str,
    line_count: usize,
    window: usize,
) -> (usize, usize, String) {
    let def_line = map
        .functions
        .iter()
        .find(|f| f.id == symbol_id)
        .map(|f| f.line)
        .or_else(|| {
            map.classes
                .iter()
                .find(|c| c.id == symbol_id)
                .map(|c| c.line)
        });

    let start = match def_line {
        Some(line) if line >= 1 => line,
        _ => 1,
    };
    let end = find_symbol_end(map, file_path, start, line_count, window);
    (start, end, "definition".to_string())
}

pub(super) fn symbol_window_redb(
    store: &ReadOnlyGraphStore,
    symbol_id: &str,
    file_path: &str,
    line_count: usize,
    window: usize,
) -> Result<(usize, usize, String), GraphStoreError> {
    let def_line = match store.get_node(symbol_id)? {
        Some(StoredNode::Function(function)) => Some(function.line),
        Some(StoredNode::Class(class)) => Some(class.line),
        _ => None,
    };

    let start = match def_line {
        Some(line) if line >= 1 => line,
        _ => 1,
    };
    let end = find_symbol_end_redb(store, file_path, start, line_count, window)?;
    Ok((start, end, "definition".to_string()))
}
