//! The primary areas of a pack.

use super::*;

pub(super) fn focused_dependencies(
    map: &RepositoryMap,
    anchor_targets: &[String],
    primary_areas: &[String],
) -> Vec<DependencyEdge> {
    let mut dependencies = Vec::new();
    for target in anchor_targets {
        for edge in &map.edges {
            if edge.from != *target {
                continue;
            }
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
            let display = map.display_for(&edge.to);
            if !primary_areas.is_empty() && !display_in_primary_area(map, &display, primary_areas) {
                continue;
            }
            dependencies.push(DependencyEdge {
                from: map.display_for(target),
                to: display,
                kind: edge_kind_label(&edge.kind).to_string(),
            });
        }
        if dependencies.is_empty() {
            for dependency in dependency_frontier(map, target).into_iter().take(3) {
                if !primary_areas.is_empty()
                    && !display_in_primary_area(map, &dependency, primary_areas)
                {
                    continue;
                }
                dependencies.push(DependencyEdge {
                    from: map.display_for(target),
                    to: dependency,
                    kind: "related".to_string(),
                });
            }
        }
    }
    dependencies.sort();
    dependencies.dedup();
    dependencies.truncate(6);
    dependencies
}

pub(super) fn focused_impact(
    map: &RepositoryMap,
    anchor_targets: &[String],
    primary_areas: &[String],
) -> Vec<ImpactItem> {
    let mut impact = Vec::new();
    for target in anchor_targets {
        for edge in &map.edges {
            if edge.to != *target {
                continue;
            }
            if !matches!(
                edge.kind,
                EdgeKind::Configures
                    | EdgeKind::EntrypointFor
                    | EdgeKind::Calls
                    | EdgeKind::References
            ) {
                continue;
            }
            let display = map.display_for(&edge.from);
            if !primary_areas.is_empty() && !display_in_primary_area(map, &display, primary_areas) {
                continue;
            }
            impact.push(ImpactItem {
                symbol: display.clone(),
                file: display,
                reason: format!("reverse {}", edge_kind_label(&edge.kind)),
            });
        }
        if impact.is_empty() {
            for item in impact_frontier(map, target).into_iter().take(3) {
                if !primary_areas.is_empty() && !display_in_primary_area(map, &item, primary_areas)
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
    impact
}
