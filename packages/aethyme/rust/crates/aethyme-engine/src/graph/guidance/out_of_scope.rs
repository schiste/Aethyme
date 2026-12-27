//! The primary areas of a task.

use super::*;

pub fn build_out_of_scope(
    map: &RepositoryMap,
    anchors: &[Anchor],
    task_kind: &TaskKind,
) -> ScopeBoundary {
    let mut boundary = ScopeBoundary::default();
    if matches!(task_kind, TaskKind::ExplainRepo) {
        return boundary;
    }
    let primary_areas = primary_area_names(map, anchors);
    if !primary_areas.is_empty() {
        for area in &map.areas {
            if !primary_areas.contains(&area.name) {
                boundary.areas.push(ScopeItem::new(
                    area.name.clone(),
                    ScopeKind::Area,
                    "outside the matched primary area",
                ));
            }
        }
    }
    let anchor_files: BTreeSet<String> = anchors
        .iter()
        .filter_map(|anchor| {
            anchor
                .file
                .clone()
                .or_else(|| file_for_symbol(map, &anchor.id).map(String::from))
        })
        .collect();

    for risk in &map.risk_flags {
        if matches!(risk.level, RiskLevel::Low) {
            continue;
        }
        let risk_anchor = anchor_files.iter().any(|file| risk.scope == *file);
        if !risk_anchor {
            boundary.areas.push(ScopeItem::new(
                risk.scope.clone(),
                ScopeKind::Area,
                format!("high-risk area: {}", risk.reason),
            ));
        }
    }

    boundary.sort();
    boundary
}

pub fn build_out_of_scope_activated(
    map: &RepositoryMap,
    anchors: &[Anchor],
    task_kind: &TaskKind,
    activated_set: &std::collections::HashSet<String>,
) -> ScopeBoundary {
    let mut boundary = ScopeBoundary::default();
    if matches!(task_kind, TaskKind::ExplainRepo) {
        return boundary;
    }

    let primary_areas = primary_area_names(map, anchors);

    // Only mark areas as out-of-scope if they have zero activated nodes
    if !primary_areas.is_empty() {
        for area in &map.areas {
            if primary_areas.contains(&area.name) {
                continue;
            }
            let area_has_activation = map
                .files
                .iter()
                .filter(|file| file.area_id.as_deref() == Some(area.id.as_str()))
                .any(|file| activated_set.contains(&file.id) || activated_set.contains(&file.path));

            if area_has_activation {
                // Partially activated — don't block it, but note caution
                boundary.areas.push(ScopeItem::new(
                    area.name.clone(),
                    ScopeKind::Area,
                    "partially activated — exercise caution",
                ));
            } else {
                boundary.areas.push(ScopeItem::new(
                    area.name.clone(),
                    ScopeKind::Area,
                    "outside the matched primary area",
                ));
            }
        }
    }

    // Only include risks on activated nodes
    let anchor_files: BTreeSet<String> = anchors
        .iter()
        .filter_map(|anchor| {
            anchor
                .file
                .clone()
                .or_else(|| file_for_symbol(map, &anchor.id).map(String::from))
        })
        .collect();

    for risk in &map.risk_flags {
        if matches!(risk.level, RiskLevel::Low) {
            continue;
        }
        let risk_anchor = anchor_files.iter().any(|file| risk.scope == *file);
        if risk_anchor {
            continue;
        }
        // Only include if the risk scope is on an activated node
        if activated_set.contains(&risk.scope) {
            boundary.areas.push(ScopeItem::new(
                risk.scope.clone(),
                ScopeKind::Area,
                format!("high-risk area: {}", risk.reason),
            ));
        }
    }

    boundary.sort();
    boundary
}
