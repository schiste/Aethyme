//! Coverage for a task class.

use super::*;

pub(in crate::store::redb::graph_store) fn middleware_chain_for_route_from<D: ReadableDatabase>(
    db: &D,
    route_or_file: &str,
) -> Result<FlowChain, GraphStoreError> {
    let roots = resolve_query_nodes_from(db, route_or_file, FLOW_CHAIN_ROOT_LIMIT)?;
    let mut steps = BTreeMap::new();
    let middleware_kinds = middleware_edge_kinds();
    for root in &roots {
        for step in relation_steps_for_node_from(
            db,
            &root.id,
            &[NeighborDirection::Outgoing, NeighborDirection::Incoming],
            &middleware_kinds,
            FLOW_CHAIN_STEP_LIMIT,
        )? {
            insert_chain_step(&mut steps, step);
        }

        for edge in neighbors_from(
            db,
            &root.id,
            NeighborDirection::Incoming,
            Some(EdgeKind::Exposes),
        )? {
            for step in relation_steps_for_node_from(
                db,
                edge.other.as_str(),
                &[NeighborDirection::Outgoing],
                &middleware_kinds,
                FLOW_CHAIN_STEP_LIMIT,
            )? {
                insert_chain_step(&mut steps, step);
            }
        }

        if root.kind != StoredNodeKind::File
            && let Some(path) = &root.path
            && let Some(file) = resolve_file_path_from(db, path)?
        {
            for step in relation_steps_for_node_from(
                db,
                &file.id,
                &[NeighborDirection::Outgoing],
                &middleware_kinds,
                FLOW_CHAIN_STEP_LIMIT,
            )? {
                insert_chain_step(&mut steps, step);
            }
        }
    }
    let mut out = steps.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        left.edge_kind
            .cmp(&right.edge_kind)
            .then_with(|| left.from.display.cmp(&right.from.display))
            .then_with(|| left.to.display.cmp(&right.to.display))
            .then_with(|| left.from.id.cmp(&right.from.id))
            .then_with(|| left.to.id.cmp(&right.to.id))
    });
    out.truncate(FLOW_CHAIN_STEP_LIMIT);
    Ok(FlowChain { roots, steps: out })
}

pub(in crate::store::redb::graph_store) fn forwarding_chain_for_surface_from<
    D: ReadableDatabase,
>(
    db: &D,
    surface: &str,
) -> Result<FlowChain, GraphStoreError> {
    let roots = resolve_query_nodes_from(db, surface, FLOW_CHAIN_ROOT_LIMIT)?;
    let mut steps = BTreeMap::new();
    let mut seen_nodes = BTreeSet::new();
    let mut frontier = roots.iter().map(|node| node.id.clone()).collect::<Vec<_>>();
    let forwarding_kinds = vec![EdgeKind::ForwardsTo, EdgeKind::RewritesHeader];
    for _ in 0..FLOW_CHAIN_DEPTH_LIMIT {
        let mut next = Vec::new();
        for id in frontier {
            if !seen_nodes.insert(id.clone()) {
                continue;
            }
            for step in relation_steps_for_node_from(
                db,
                &id,
                &[NeighborDirection::Outgoing],
                &forwarding_kinds,
                FLOW_CHAIN_STEP_LIMIT,
            )? {
                if step.edge_kind == EdgeKind::ForwardsTo && !seen_nodes.contains(&step.to.id) {
                    next.push(step.to.id.clone());
                }
                insert_chain_step(&mut steps, step);
                if steps.len() >= FLOW_CHAIN_STEP_LIMIT {
                    break;
                }
            }
            if steps.len() >= FLOW_CHAIN_STEP_LIMIT {
                break;
            }
        }
        if next.is_empty() || steps.len() >= FLOW_CHAIN_STEP_LIMIT {
            break;
        }
        next.sort();
        next.dedup();
        frontier = next;
    }
    let mut out = steps.into_values().collect::<Vec<_>>();
    out.sort_by(|left, right| {
        left.edge_kind
            .cmp(&right.edge_kind)
            .then_with(|| left.from.display.cmp(&right.from.display))
            .then_with(|| left.to.display.cmp(&right.to.display))
            .then_with(|| left.from.id.cmp(&right.from.id))
            .then_with(|| left.to.id.cmp(&right.to.id))
    });
    out.truncate(FLOW_CHAIN_STEP_LIMIT);
    Ok(FlowChain { roots, steps: out })
}
