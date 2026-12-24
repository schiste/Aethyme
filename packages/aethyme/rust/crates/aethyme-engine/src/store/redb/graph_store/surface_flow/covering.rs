//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn tests_for_surface_or_symbol_from<D: ReadableDatabase>(
    db: &D,
    id: &str,
) -> Result<Vec<NodeDisplay>, GraphStoreError> {
    let roots = resolve_query_nodes_from(db, id, FLOW_CHAIN_ROOT_LIMIT)?;
    let mut tests = BTreeMap::new();
    for root in &roots {
        let mut seed_ids = vec![root.id.clone()];
        if let Some(path) = &root.path
            && let Some(file) = resolve_file_path_from(db, path)?
        {
            push_unique_string(&mut seed_ids, file.id);
        }
        for seed_id in seed_ids {
            for step in relation_steps_for_node_from(
                db,
                &seed_id,
                &[NeighborDirection::Outgoing, NeighborDirection::Incoming],
                &[EdgeKind::TestedBy],
                FLOW_CHAIN_STEP_LIMIT,
            )? {
                for node in [step.from, step.to] {
                    if node.kind == StoredNodeKind::BehaviorTestSurface {
                        tests.insert(node.id.clone(), node);
                    }
                }
            }
        }
    }
    let mut out = tests.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        left.display
            .cmp(&right.display)
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(FLOW_QUERY_LIMIT);
    Ok(out)
}

pub(in crate::store::redb::graph_store) fn behavior_tests_for_task_from<
    D: ReadableDatabase,
    S: AsRef<str>,
>(
    db: &D,
    tokens: &[S],
) -> Result<Vec<NodeDisplay>, GraphStoreError> {
    let candidates = surface_flow_candidates_from(
        db,
        tokens,
        |kind| kind == StoredNodeKind::BehaviorTestSurface,
        &[EdgeKind::TestedBy, EdgeKind::ValidatesCredential],
        generic_surface_term,
        FLOW_QUERY_LIMIT,
    )?;
    let mut tests = BTreeMap::new();
    for candidate in candidates {
        tests.insert(candidate.node.id.clone(), candidate.node);
    }
    let mut out = tests.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        left.display
            .cmp(&right.display)
            .then_with(|| left.id.cmp(&right.id))
    });
    out.truncate(FLOW_QUERY_LIMIT);
    Ok(out)
}
