//! Walking importers outwards.

use super::*;

fn enqueue_import_subjects(
    store: &ReadOnlyGraphStore,
    state: &mut ImportFrontierState,
    path: &str,
    changed_file: &str,
    depth: usize,
    max_nodes: usize,
) -> Result<(), GraphStoreError> {
    if !state.expanded_files.insert(path.to_string()) {
        return Ok(());
    }
    let seeds = store.node_ids_for_path(path, max_nodes.saturating_sub(state.visited.len()))?;
    state.truncated |= seeds.truncated || seeds.ids.is_empty();
    for id in seeds.ids {
        if !state.visited.insert(id.clone()) {
            continue;
        }
        let Some(display) = store.node_display(&id)? else {
            state.truncated = true;
            continue;
        };
        if display.path.as_deref() != Some(path) {
            state.truncated = true;
            continue;
        }
        if display.kind == StoredNodeKind::Function {
            state.test_targets.insert(id.clone());
        }
        state.queue.push_back(FrontierNode {
            changed_file: changed_file.to_string(),
            node_id: id,
            depth,
        });
    }
    Ok(())
}

pub(super) fn import_frontier(
    store: &ReadOnlyGraphStore,
    query: &GraphImpactQuery<'_>,
) -> Result<GraphImpactLookup, GraphStoreError> {
    let changed_files = query.changed_files.iter().cloned().collect::<BTreeSet<_>>();
    let mut state = ImportFrontierState::default();
    for (path_index, path) in changed_files.iter().enumerate() {
        if path_index >= query.max_nodes || state.visited.len() >= query.max_nodes {
            state.truncated = true;
            break;
        }
        enqueue_import_subjects(store, &mut state, path, path, 0, query.max_nodes)?;
    }
    let seed_count = state.visited.len();
    let mut remaining_raw_rows = query.max_nodes;
    let mut chains = Vec::new();
    'walk: while let Some(current) = state.queue.pop_front() {
        let importers = file_importers(
            store,
            &current.node_id,
            &mut remaining_raw_rows,
            &mut state.truncated,
        )?;
        for (_, importer_file) in importers {
            if changed_files.contains(&importer_file)
                || state.expanded_files.contains(&importer_file)
            {
                continue;
            }
            if current.depth >= query.max_depth
                || chains.len() >= query.max_results
                || state.visited.len() >= query.max_nodes
            {
                state.truncated = true;
                if current.depth < query.max_depth {
                    break 'walk;
                }
                continue;
            }
            let depth = current.depth + 1;
            chains.push(GraphImpactChain {
                changed_file: current.changed_file.clone(),
                caller_file: importer_file.clone(),
                depth,
            });
            enqueue_import_subjects(
                store,
                &mut state,
                &importer_file,
                &current.changed_file,
                depth,
                query.max_nodes,
            )?;
        }
    }
    let mut test_paths = BTreeSet::new();
    let test_targets = state.test_targets.into_iter().collect::<Vec<_>>();
    let mut test_traversal = TestPathTraversal {
        visited_nodes: &mut state.visited,
        remaining_raw_rows: &mut remaining_raw_rows,
        max_nodes: query.max_nodes,
        max_results: query.max_results.saturating_sub(chains.len()),
        test_paths: &mut test_paths,
        truncated: &mut state.truncated,
    };
    collect_test_paths(store, &test_targets, &mut test_traversal)?;
    let explanation = format!(
        "walked incoming Imports and Tests edges from {seed_count} changed-file subjects; returned {} importer file(s) and {} test file(s) with depth <= {}, nodes <= {}, and raw adjacency rows <= {}; missing subjects or invalid endpoints require fallback",
        chains.len(),
        test_paths.len(),
        query.max_depth,
        query.max_nodes,
        query.max_nodes
    );
    let mut lookup = GraphImpactLookup::ready_with_chains(
        chains,
        state.visited.len(),
        state.truncated,
        explanation,
    )
    .with_mode(GraphImpactMode::Imports);
    lookup.test_paths = test_paths.into_iter().collect();
    Ok(lookup)
}
