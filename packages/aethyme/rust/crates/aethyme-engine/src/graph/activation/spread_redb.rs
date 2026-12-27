//! Reading an activation map.

use super::*;

pub fn spread_activation_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    profile: &HormoneProfile,
) -> Result<ActivationMap, GraphStoreError> {
    let mut seed_ids = Vec::new();
    for anchor in anchors {
        for id in resolve_activation_seed_redb(store, &anchor.id)? {
            if !seed_ids.contains(&id) {
                seed_ids.push(id);
            }
        }
        if let Some(file) = &anchor.file {
            for id in resolve_activation_seed_redb(store, file)? {
                if !seed_ids.contains(&id) {
                    seed_ids.push(id);
                }
            }
        }
    }
    spread_activation_ids_redb(store, seed_ids, profile)
}

pub fn spread_from_seed_redb(
    store: &ReadOnlyGraphStore,
    seed_id: &str,
    max_hops: usize,
) -> Result<ActivationMap, GraphStoreError> {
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
    spread_activation_redb(store, &[anchor], &profile)
}

fn resolve_activation_seed_redb(
    store: &ReadOnlyGraphStore,
    value: &str,
) -> Result<Vec<String>, GraphStoreError> {
    matching_target_ids_redb(store, value)
}
