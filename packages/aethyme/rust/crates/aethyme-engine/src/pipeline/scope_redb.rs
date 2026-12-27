//! The primary areas of a pack.

use super::*;

pub(super) fn build_out_of_scope_activated_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    task_kind: &crate::model::task::TaskKind,
    activated_set: &HashSet<String>,
) -> Result<ScopeBoundary, GraphStoreError> {
    let mut boundary = ScopeBoundary::default();
    if matches!(task_kind, crate::model::task::TaskKind::ExplainRepo) {
        return Ok(boundary);
    }

    let primary_areas = primary_area_names_redb(store, anchors)?;
    if !primary_areas.is_empty() {
        let overview = overview_v2_all_redb(store)?;
        for area in overview.areas {
            if primary_areas.contains(&area.name) {
                continue;
            }
            let area_has_activation = overview
                .files
                .iter()
                .filter(|file| file.area_id.as_deref() == Some(area.id.as_str()))
                .any(|file| activated_set.contains(&file.id) || activated_set.contains(&file.path));

            if area_has_activation {
                boundary.areas.push(crate::model::scope::ScopeItem::new(
                    area.name,
                    crate::model::scope::ScopeKind::Area,
                    "partially activated — exercise caution",
                ));
            } else {
                boundary.areas.push(crate::model::scope::ScopeItem::new(
                    area.name,
                    crate::model::scope::ScopeKind::Area,
                    "outside the matched primary area",
                ));
            }
        }
    }

    let anchor_files = anchor_files_redb(store, anchors)?;
    for risk in overview_v2_all_redb(store)?.risks {
        if matches!(risk.level, RiskLevel::Low) {
            continue;
        }
        if anchor_files.iter().any(|file| risk.scope == *file) {
            continue;
        }
        if activated_set.contains(&risk.scope) {
            boundary.areas.push(crate::model::scope::ScopeItem::new(
                risk.scope,
                crate::model::scope::ScopeKind::Area,
                format!("high-risk area: {}", risk.reason),
            ));
        }
    }

    boundary.sort();
    Ok(boundary)
}

pub(super) fn filtered_risk_flags_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    activated_set: &HashSet<String>,
) -> Result<Vec<RiskFlag>, GraphStoreError> {
    let anchor_files = anchor_files_redb(store, anchors)?;
    Ok(overview_v2_all_redb(store)?
        .risks
        .into_iter()
        .filter(|risk| activated_set.contains(&risk.scope) || anchor_files.contains(&risk.scope))
        .collect())
}

pub(super) fn display_in_primary_area_redb(
    store: &ReadOnlyGraphStore,
    display: &str,
    primary_areas: &[String],
) -> Result<bool, GraphStoreError> {
    if primary_areas.is_empty() || primary_areas.iter().any(|area| area == display) {
        return Ok(true);
    }
    Ok(file_area_name_redb(store, display)?
        .map(|area| primary_areas.contains(&area))
        .unwrap_or(false))
}

fn file_area_name_redb(
    store: &ReadOnlyGraphStore,
    file_path: &str,
) -> Result<Option<String>, GraphStoreError> {
    let Some(area_id) = store.area_for_node(file_path)? else {
        return Ok(None);
    };
    Ok(store.node_display(&area_id)?.map(|node| node.name))
}
