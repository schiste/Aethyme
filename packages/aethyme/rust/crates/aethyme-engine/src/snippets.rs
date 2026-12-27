use std::fs;
use std::path::Path;

use crate::context_pack::{Anchor, AnchorKind, Budget, Snippet};
use crate::map::RepositoryMap;
use crate::store::redb::graph_store::{GraphStoreError, ReadOnlyGraphStore, StoredNode};

mod definitions;
mod header;
mod windows;
use definitions::{
    definition_lines_in_file, definition_lines_in_file_redb, find_symbol_end, find_symbol_end_redb,
};
use header::{file_header_window, file_header_window_redb};
use windows::{symbol_window, symbol_window_redb};

pub fn select_snippets(
    root: &Path,
    map: &RepositoryMap,
    anchors: &[Anchor],
    budget: &Budget,
) -> Vec<Snippet> {
    let mut snippets = Vec::new();
    let window = budget.snippet_window;

    for anchor in anchors {
        let Some(file) = &anchor.file else {
            continue;
        };
        let absolute_path = root.join(file);
        let contents = fs::read_to_string(&absolute_path).unwrap_or_default();
        let line_count = contents.lines().count();
        if line_count == 0 {
            continue;
        }
        let (start_line, end_line, kind) = match anchor.kind {
            AnchorKind::Symbol => symbol_window(map, &anchor.id, file, line_count, window),
            AnchorKind::File => file_header_window(map, file, line_count, window),
            AnchorKind::Folder => (1, line_count.min(window), "overview".to_string()),
        };
        snippets.push(Snippet {
            file: file.clone(),
            start_line,
            end_line,
            kind,
        });
        if snippets.len() >= budget.max_snippets {
            break;
        }
    }

    snippets.sort();
    snippets
}

pub fn select_snippets_redb(
    root: &Path,
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    budget: &Budget,
) -> Result<Vec<Snippet>, GraphStoreError> {
    let mut snippets = Vec::new();
    let window = budget.snippet_window;

    for anchor in anchors {
        let Some(file) = &anchor.file else {
            continue;
        };
        let absolute_path = root.join(file);
        let contents = fs::read_to_string(&absolute_path).unwrap_or_default();
        let line_count = contents.lines().count();
        if line_count == 0 {
            continue;
        }
        let (start_line, end_line, kind) = match anchor.kind {
            AnchorKind::Symbol => symbol_window_redb(store, &anchor.id, file, line_count, window)?,
            AnchorKind::File => file_header_window_redb(store, file, line_count, window)?,
            AnchorKind::Folder => (1, line_count.min(window), "overview".to_string()),
        };
        snippets.push(Snippet {
            file: file.clone(),
            start_line,
            end_line,
            kind,
        });
        if snippets.len() >= budget.max_snippets {
            break;
        }
    }

    snippets.sort();
    Ok(snippets)
}
