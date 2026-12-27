//! Where definitions start and end.

use super::*;

pub(super) fn file_header_window(
    map: &RepositoryMap,
    file_path: &str,
    line_count: usize,
    window: usize,
) -> (usize, usize, String) {
    let first_def_line = definition_lines_in_file(map, file_path).into_iter().min();

    let end = match first_def_line {
        Some(line) if line > 1 => (line + 3).min(line_count).min(window),
        _ => line_count.min(window),
    };
    (1, end, "overview".to_string())
}

pub(super) fn file_header_window_redb(
    store: &ReadOnlyGraphStore,
    file_path: &str,
    line_count: usize,
    window: usize,
) -> Result<(usize, usize, String), GraphStoreError> {
    let first_def_line = definition_lines_in_file_redb(store, file_path)?
        .into_iter()
        .min();

    let end = match first_def_line {
        Some(line) if line > 1 => (line + 3).min(line_count).min(window),
        _ => line_count.min(window),
    };
    Ok((1, end, "overview".to_string()))
}
