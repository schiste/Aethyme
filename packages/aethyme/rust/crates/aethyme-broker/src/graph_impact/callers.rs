//! Walking callers outwards.

use super::*;

pub(super) fn caller_frontier(
    store: &ReadOnlyGraphStore,
    query: &GraphImpactQuery<'_>,
) -> Result<GraphImpactLookup, GraphStoreError> {
    let mut changed_files = query.changed_files.to_vec();
    changed_files.sort();
    changed_files.dedup();
    let changed_set = changed_files.iter().cloned().collect::<BTreeSet<_>>();

    let mut queue = VecDeque::new();
    let mut visited = BTreeSet::new();
    let mut truncated = false;
    let mut remaining_raw_rows = query.max_nodes;
    for changed_file in &changed_files {
        let remaining = query.max_nodes.saturating_sub(visited.len());
        let seeds = store.function_ids_for_path(changed_file, remaining)?;
        truncated |= seeds.truncated;
        for node_id in seeds.ids {
            if visited.insert(node_id.clone()) {
                queue.push_back(FrontierNode {
                    changed_file: changed_file.clone(),
                    node_id,
                    depth: 0,
                });
            }
        }
    }
    let seed_count = visited.len();

    let mut chains = Vec::new();
    let mut caller_files = HashSet::new();
    'walk: while let Some(current) = queue.pop_front() {
        let callers = callable_callers(
            store,
            &current.node_id,
            &mut remaining_raw_rows,
            &mut truncated,
        )?;
        if current.depth >= query.max_depth {
            if callers
                .iter()
                .any(|(caller_id, _)| !visited.contains(caller_id))
            {
                truncated = true;
            }
            continue;
        }

        for (caller_id, caller_file) in callers {
            if visited.contains(&caller_id) {
                continue;
            }
            if visited.len() == query.max_nodes {
                truncated = true;
                break 'walk;
            }
            visited.insert(caller_id.clone());
            let depth = current.depth + 1;
            queue.push_back(FrontierNode {
                changed_file: current.changed_file.clone(),
                node_id: caller_id,
                depth,
            });

            if changed_set.contains(&caller_file) || !caller_files.insert(caller_file.clone()) {
                continue;
            }
            if chains.len() == query.max_results {
                truncated = true;
                break 'walk;
            }
            chains.push(GraphImpactChain {
                changed_file: current.changed_file.clone(),
                caller_file,
                depth,
            });
        }
    }

    let test_targets = visited.iter().cloned().collect::<Vec<_>>();
    let mut test_paths = BTreeSet::new();
    let mut test_traversal = TestPathTraversal {
        visited_nodes: &mut visited,
        remaining_raw_rows: &mut remaining_raw_rows,
        max_nodes: query.max_nodes,
        max_results: query.max_results.saturating_sub(chains.len()),
        test_paths: &mut test_paths,
        truncated: &mut truncated,
    };
    collect_test_paths(store, &test_targets, &mut test_traversal)?;
    let explanation = format!(
        "walked incoming Calls and Tests edges from {seed_count} changed-file callable(s); returned {} caller file(s) and {} test file(s) with depth <= {}, nodes <= {}, and raw adjacency rows <= {}",
        chains.len(),
        test_paths.len(),
        query.max_depth,
        query.max_nodes,
        query.max_nodes
    );
    let mut lookup =
        GraphImpactLookup::ready_with_chains(chains, visited.len(), truncated, explanation)
            .with_mode(GraphImpactMode::Calls);
    lookup.test_paths = test_paths.into_iter().collect();
    Ok(lookup)
}
