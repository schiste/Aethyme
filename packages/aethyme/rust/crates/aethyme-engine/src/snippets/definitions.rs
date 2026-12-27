//! Where definitions start and end.

use super::*;

pub(super) fn find_symbol_end(
    map: &RepositoryMap,
    file_path: &str,
    start_line: usize,
    line_count: usize,
    window: usize,
) -> usize {
    let next_def = definition_lines_in_file(map, file_path)
        .into_iter()
        .filter(|&line| line > start_line)
        .min();

    let window_end = start_line + window - 1;
    let mut end = window_end.min(line_count);
    if let Some(next) = next_def {
        end = end.min(next.saturating_sub(1));
    }
    end.max(start_line)
}

pub(super) fn find_symbol_end_redb(
    store: &ReadOnlyGraphStore,
    file_path: &str,
    start_line: usize,
    line_count: usize,
    window: usize,
) -> Result<usize, GraphStoreError> {
    let next_def = definition_lines_in_file_redb(store, file_path)?
        .into_iter()
        .filter(|&line| line > start_line)
        .min();

    let window_end = start_line + window - 1;
    let mut end = window_end.min(line_count);
    if let Some(next) = next_def {
        end = end.min(next.saturating_sub(1));
    }
    Ok(end.max(start_line))
}

pub(super) fn definition_lines_in_file(map: &RepositoryMap, file_path: &str) -> Vec<usize> {
    let mut lines: Vec<usize> = Vec::new();
    for f in &map.functions {
        if f.file_path == file_path {
            lines.push(f.line);
        }
    }
    for c in &map.classes {
        if c.file_path == file_path {
            lines.push(c.line);
        }
    }
    lines
}

pub(super) fn definition_lines_in_file_redb(
    store: &ReadOnlyGraphStore,
    file_path: &str,
) -> Result<Vec<usize>, GraphStoreError> {
    let mut lines = Vec::new();
    for node in store.nodes_under_path(file_path)? {
        match node {
            StoredNode::Function(function) if function.file_path.as_str() == file_path => {
                lines.push(function.line);
            }
            StoredNode::Class(class) if class.file_path.as_str() == file_path => {
                lines.push(class.line);
            }
            _ => {}
        }
    }
    Ok(lines)
}
