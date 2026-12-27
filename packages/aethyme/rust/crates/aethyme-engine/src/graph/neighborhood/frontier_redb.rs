//! Matching targets and their display names.

use super::*;

pub fn dependency_frontier_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<Vec<String>, GraphStoreError> {
    let seeds = matching_target_ids_redb(store, target)?;
    let mut frontier = BTreeSet::new();
    for edge in store.all_edges()? {
        if seeds.iter().any(|seed| {
            seed == edge.from.as_str()
                || edge.from.as_str().ends_with(seed)
                || edge.to.as_str().ends_with(seed)
        }) && !seeds.iter().any(|seed| seed == edge.to.as_str())
        {
            frontier.insert(display_for_redb_id(store, edge.to.as_str())?);
        }
    }
    Ok(frontier.into_iter().collect())
}

pub fn impact_frontier_redb(
    store: &ReadOnlyGraphStore,
    target: &str,
) -> Result<Vec<String>, GraphStoreError> {
    let seeds = matching_target_ids_redb(store, target)?;
    let mut frontier = BTreeSet::new();
    for edge in store.all_edges()? {
        if seeds.iter().any(|seed| {
            seed == edge.to.as_str()
                || edge.to.as_str().ends_with(seed)
                || edge.from.as_str().ends_with(seed)
        }) && !seeds.iter().any(|seed| seed == edge.from.as_str())
        {
            frontier.insert(display_for_redb_id(store, edge.from.as_str())?);
        }
    }
    Ok(frontier.into_iter().collect())
}
