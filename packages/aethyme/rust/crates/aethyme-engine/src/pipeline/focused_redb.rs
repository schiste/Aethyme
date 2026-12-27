//! The primary areas of a pack.

use super::*;

pub(super) fn focused_dependencies_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    primary_areas: &[String],
) -> Result<Vec<DependencyEdge>, GraphStoreError> {
    let mut dependencies = Vec::new();
    for anchor in anchors {
        let source_id = anchor.id.as_str();
        for edge in store.neighbors(source_id, NeighborDirection::Outgoing, None)? {
            if !matches!(
                edge.kind,
                EdgeKind::Configures
                    | EdgeKind::EntrypointFor
                    | EdgeKind::Imports
                    | EdgeKind::Calls
                    | EdgeKind::References
            ) {
                continue;
            }
            let display = display_for_redb_id(store, edge.other.as_str())?;
            if !primary_areas.is_empty()
                && !display_in_primary_area_redb(store, &display, primary_areas)?
            {
                continue;
            }
            dependencies.push(DependencyEdge {
                from: display_for_redb_id(store, source_id)?,
                to: display,
                kind: edge_kind_label(&edge.kind).to_string(),
            });
        }
        if dependencies.is_empty() {
            for dependency in dependency_frontier_redb(store, source_id)?
                .into_iter()
                .take(3)
            {
                if !primary_areas.is_empty()
                    && !display_in_primary_area_redb(store, &dependency, primary_areas)?
                {
                    continue;
                }
                dependencies.push(DependencyEdge {
                    from: display_for_redb_id(store, source_id)?,
                    to: dependency,
                    kind: "related".to_string(),
                });
            }
        }
    }
    dependencies.sort();
    dependencies.dedup();
    dependencies.truncate(6);
    Ok(dependencies)
}

pub(super) fn focused_impact_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    primary_areas: &[String],
) -> Result<Vec<ImpactItem>, GraphStoreError> {
    let mut impact = Vec::new();
    for anchor in anchors {
        let target_id = anchor.id.as_str();
        for edge in store.neighbors(target_id, NeighborDirection::Incoming, None)? {
            if !matches!(
                edge.kind,
                EdgeKind::Configures
                    | EdgeKind::EntrypointFor
                    | EdgeKind::Calls
                    | EdgeKind::References
            ) {
                continue;
            }
            let display = display_for_redb_id(store, edge.other.as_str())?;
            if !primary_areas.is_empty()
                && !display_in_primary_area_redb(store, &display, primary_areas)?
            {
                continue;
            }
            impact.push(ImpactItem {
                symbol: display.clone(),
                file: display,
                reason: format!("reverse {}", edge_kind_label(&edge.kind)),
            });
        }
        if impact.is_empty() {
            for item in impact_frontier_redb(store, target_id)?.into_iter().take(3) {
                if !primary_areas.is_empty()
                    && !display_in_primary_area_redb(store, &item, primary_areas)?
                {
                    continue;
                }
                impact.push(ImpactItem {
                    symbol: item.clone(),
                    file: item,
                    reason: "reverse dependency".to_string(),
                });
            }
        }
    }
    impact.sort();
    impact.dedup();
    impact.truncate(6);
    Ok(impact)
}
