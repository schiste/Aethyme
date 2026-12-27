//! Reading an activation map.

use super::*;

pub fn spread_activation(
    map: &RepositoryMap,
    anchors: &[Anchor],
    profile: &HormoneProfile,
) -> ActivationMap {
    let adj = AdjacencyIndex::build(map);

    // Resolve anchor IDs to all matching graph node IDs.
    // Anchors use human-readable IDs (area names, file paths) but edges
    // reference graph node IDs with prefixes (area:X, file:X, dir:Repo:X).
    let mut seed_ids: Vec<String> = Vec::new();
    for anchor in anchors {
        let resolved = map.matching_target_ids(&anchor.id);
        for id in resolved {
            if !seed_ids.contains(&id) {
                seed_ids.push(id);
            }
        }
        // Also seed from the file path if present (anchors often carry both)
        if let Some(file) = &anchor.file {
            let file_resolved = map.matching_target_ids(file);
            for id in file_resolved {
                if !seed_ids.contains(&id) {
                    seed_ids.push(id);
                }
            }
        }
    }
    let seed_count = seed_ids.len();

    // BFS state: node_id → (best_activation, depth, source_seed)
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

        for (neighbor, edge_kind) in adj.neighbors(&node_id) {
            let weight = profile.weights[edge_kind_index(edge_kind)];
            let propagated = current_activation * weight * profile.decay;

            if propagated < profile.threshold {
                continue;
            }

            let next_depth = depth + 1;
            let is_new = match best.get(neighbor) {
                Some((existing, _, _)) => {
                    if propagated > *existing {
                        // Max collision: keep higher activation
                        best.insert(
                            neighbor.to_string(),
                            (propagated, next_depth, source.clone()),
                        );
                        true
                    } else {
                        false
                    }
                }
                None => {
                    best.insert(
                        neighbor.to_string(),
                        (propagated, next_depth, source.clone()),
                    );
                    total_visited += 1;
                    true
                }
            };

            if is_new {
                if next_depth > max_depth {
                    max_depth = next_depth;
                }
                queue.push_back((neighbor.to_string(), propagated, next_depth, source.clone()));
            }
        }
    }

    let mut activations: Vec<NodeActivation> = best
        .into_iter()
        .map(|(id, (activation, depth, source_seed))| NodeActivation {
            id,
            activation,
            depth,
            source_seed,
        })
        .collect();

    activations.sort_by(|a, b| {
        b.activation
            .partial_cmp(&a.activation)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.id.cmp(&b.id))
    });

    ActivationMap {
        activations,
        seed_count,
        total_nodes_visited: total_visited,
        max_depth_reached: max_depth,
    }
}

pub fn spread_from_seed(map: &RepositoryMap, seed_id: &str, max_hops: usize) -> ActivationMap {
    // Try resolving the seed_id and also probe with a file-path anchor
    let anchor = Anchor::new(
        crate::context_pack::AnchorKind::File,
        seed_id,
        Some(seed_id),
        "single-seed activation",
    );
    let profile = HormoneProfile {
        weights: [0.5; EDGE_KIND_COUNT],
        decay: 0.5,
        threshold: 0.05,
        max_hops,
    };
    spread_activation(map, &[anchor], &profile)
}
