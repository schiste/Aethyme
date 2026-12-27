//! Reading an activation map.

use super::*;

pub(super) fn spread_activation_ids_redb(
    store: &ReadOnlyGraphStore,
    seed_ids: Vec<String>,
    profile: &HormoneProfile,
) -> Result<ActivationMap, GraphStoreError> {
    let seed_count = seed_ids.len();
    let mut best: HashMap<String, (f64, usize, String)> = HashMap::new();
    let mut queue: VecDeque<(String, f64, usize, String)> = VecDeque::new();
    let mut total_visited = 0usize;
    let mut max_depth = 0usize;

    for seed in &seed_ids {
        best.insert(seed.clone(), (1.0, 0, seed.clone()));
        queue.push_back((seed.clone(), 1.0, 0, seed.clone()));
        total_visited += 1;
    }

    while let Some((node_id, current_activation, depth, source)) = queue.pop_front() {
        if depth >= profile.max_hops {
            continue;
        }

        for (neighbor, edge_kind) in activation_neighbors_redb(store, &node_id)? {
            let weight = profile.weights[edge_kind_index(&edge_kind)];
            let propagated = current_activation * weight * profile.decay;

            if propagated < profile.threshold {
                continue;
            }

            let next_depth = depth + 1;
            let is_new = match best.get(neighbor.as_str()) {
                Some((existing, _, _)) => {
                    if propagated > *existing {
                        best.insert(neighbor.clone(), (propagated, next_depth, source.clone()));
                        true
                    } else {
                        false
                    }
                }
                None => {
                    best.insert(neighbor.clone(), (propagated, next_depth, source.clone()));
                    total_visited += 1;
                    true
                }
            };

            if is_new {
                max_depth = max_depth.max(next_depth);
                queue.push_back((neighbor, propagated, next_depth, source.clone()));
            }
        }
    }

    let mut activations = best
        .into_iter()
        .map(|(id, (activation, depth, source_seed))| NodeActivation {
            id,
            activation,
            depth,
            source_seed,
        })
        .collect::<Vec<_>>();

    activations.sort_by(|a, b| {
        b.activation
            .partial_cmp(&a.activation)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });

    Ok(ActivationMap {
        activations,
        seed_count,
        total_nodes_visited: total_visited,
        max_depth_reached: max_depth,
    })
}

fn activation_neighbors_redb(
    store: &ReadOnlyGraphStore,
    node_id: &str,
) -> Result<Vec<(String, EdgeKind)>, GraphStoreError> {
    let mut neighbors = Vec::new();
    for record in store.neighbors(node_id, NeighborDirection::Outgoing, None)? {
        neighbors.push((record.other.to_string(), record.kind));
    }
    for record in store.neighbors(node_id, NeighborDirection::Incoming, None)? {
        neighbors.push((record.other.to_string(), record.kind));
    }
    for relation in [
        GraphRelation::Callers,
        GraphRelation::Callees,
        GraphRelation::Docs,
        GraphRelation::Configs,
        GraphRelation::Imports,
        GraphRelation::Importers,
        GraphRelation::References,
    ] {
        for item in store.relation_view(node_id, relation)?.items {
            neighbors.push((item.node.id, item.edge_kind));
        }
    }
    neighbors.sort_by(|left, right| left.1.cmp(&right.1).then_with(|| left.0.cmp(&right.0)));
    neighbors.dedup();
    Ok(neighbors)
}
