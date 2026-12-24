//! Test files reaching the changed files.

use super::*;

pub(super) fn collect_test_paths(
    store: &ReadOnlyGraphStore,
    target_functions: &[String],
    traversal: &mut TestPathTraversal<'_>,
) -> Result<(), GraphStoreError> {
    // The current indexer only emits Tests edges for paths accepted by its
    // `is_test_file` convention. This consumer intentionally trusts explicit
    // graph edges instead of reapplying that path heuristic.
    let mut seen_test_functions = BTreeSet::new();
    for target in target_functions {
        let edges = bounded_neighbors(
            store,
            target,
            NeighborDirection::Incoming,
            EdgeKind::Tests,
            traversal.remaining_raw_rows,
            traversal.truncated,
        )?;
        for edge in edges {
            let test_id = edge.other.as_str().to_string();
            if !seen_test_functions.insert(test_id.clone()) {
                continue;
            }
            if !traversal.visited_nodes.contains(&test_id) {
                if traversal.visited_nodes.len() >= traversal.max_nodes {
                    *traversal.truncated = true;
                    continue;
                }
                traversal.visited_nodes.insert(test_id.clone());
            }
            let Some(display) = store.node_display(&test_id)? else {
                continue;
            };
            if display.kind != StoredNodeKind::Function {
                continue;
            }
            let Some(path) = display.path else {
                continue;
            };
            if traversal.test_paths.contains(&path) {
                continue;
            }
            if traversal.test_paths.len() >= traversal.max_results {
                *traversal.truncated = true;
                continue;
            }
            traversal.test_paths.insert(path);
        }
    }
    Ok(())
}
