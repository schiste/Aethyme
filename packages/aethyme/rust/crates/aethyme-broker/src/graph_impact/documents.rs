//! Documents that mention the changed files.

use super::*;

/// Documents are direct incoming links from persisted documentation nodes to
/// any indexed subject in a changed file. This is deliberately not an Imports
/// closure or a claim that unlinked prose is unaffected.
pub(super) fn document_frontier(
    store: &ReadOnlyGraphStore,
    query: &GraphImpactQuery<'_>,
) -> Result<GraphImpactLookup, GraphStoreError> {
    let changed = query.changed_files.iter().collect::<BTreeSet<_>>();
    let mut visited = BTreeSet::new();
    let mut documents = BTreeSet::new();
    let mut chains = Vec::new();
    let mut remaining_raw_rows = query.max_nodes;
    let mut truncated = false;
    for (path_index, path) in changed.into_iter().enumerate() {
        // Missing subjects consume no nodes, but must not permit an unlimited
        // number of store lookups before reaching an indexed path.
        if path_index >= query.max_nodes || visited.len() >= query.max_nodes {
            truncated = true;
            break;
        }
        let seeds = store.node_ids_for_path(path, query.max_nodes.saturating_sub(visited.len()))?;
        truncated |= seeds.truncated || seeds.ids.is_empty();
        for seed in seeds.ids {
            if !visited.contains(&seed) && visited.len() >= query.max_nodes {
                truncated = true;
                break;
            }
            visited.insert(seed.clone());
            let edges = bounded_neighbors(
                store,
                &seed,
                NeighborDirection::Incoming,
                EdgeKind::Documents,
                &mut remaining_raw_rows,
                &mut truncated,
            )?;
            for edge in edges {
                let id = edge.other.as_str();
                let Some(display) = store.node_display(id)? else {
                    truncated = true;
                    continue;
                };
                if display.kind != StoredNodeKind::Doc {
                    truncated = true;
                    continue;
                }
                let Some(doc_path) = display.path.filter(|path| is_safe_repo_relative(path)) else {
                    truncated = true;
                    continue;
                };
                if documents.contains(&doc_path) {
                    continue;
                }
                if query.max_depth == 0
                    || chains.len() >= query.max_results
                    || (!visited.contains(id) && visited.len() >= query.max_nodes)
                {
                    truncated = true;
                    continue;
                }
                visited.insert(id.to_string());
                documents.insert(doc_path.clone());
                chains.push(GraphImpactChain {
                    changed_file: path.clone(),
                    caller_file: doc_path,
                    depth: 1,
                });
            }
        }
    }
    let explanation = format!(
        "read direct incoming Documents links for exact changed-file subjects; returned {} document(s); missing subjects, invalid endpoints or exhausted node/row/result limits require fallback; unlinked prose is outside this profile",
        chains.len()
    );
    Ok(
        GraphImpactLookup::ready_with_chains(chains, visited.len(), truncated, explanation)
            .with_mode(GraphImpactMode::Documents),
    )
}
