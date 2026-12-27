//! Symbols in the scope of a change.

use super::*;

pub(crate) fn build_in_scope_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    max_files: usize,
) -> Result<ScopeBoundary, GraphStoreError> {
    let mut boundary = ScopeBoundary::default();
    let mut files = Vec::new();
    let primary_areas = primary_area_names_redb(store, anchors)?;
    let primary_area_set = primary_areas
        .iter()
        .cloned()
        .collect::<std::collections::BTreeSet<_>>();

    for anchor in anchors {
        match anchor.kind {
            AnchorKind::File | AnchorKind::Symbol => {
                let file = match anchor.file.clone() {
                    Some(file) => Some(file),
                    None => file_for_redb_symbol(store, &anchor.id)?,
                };
                if let Some(file) = file {
                    if !primary_area_set.is_empty()
                        && !file_in_primary_areas_redb(store, &file, &primary_area_set)?
                    {
                        continue;
                    }
                    if !files.iter().any(|f| f == &file) {
                        files.push(file);
                    }
                }
            }
            AnchorKind::Folder => {
                let area_name =
                    redb_area_display_name(store, &anchor.id)?.unwrap_or_else(|| anchor.id.clone());
                push_unique_scope_area(&mut boundary, area_name, "primary top-level area");
            }
        }
    }

    for area in &primary_areas {
        push_unique_scope_area(&mut boundary, area.clone(), "primary top-level area");
    }

    for file in files.into_iter().take(max_files) {
        boundary.files.push(ScopeItem::new(
            file.clone(),
            ScopeKind::File,
            "anchor-adjacent file",
        ));
        for node in store.nodes_under_path(&file)? {
            match node {
                StoredNode::Function(function) => {
                    let in_primary_area = match function.area_id.as_deref() {
                        Some(area_id) => redb_area_name_by_id(store, area_id)?
                            .is_some_and(|area| primary_area_set.contains(&area)),
                        None => false,
                    };
                    if !primary_area_set.is_empty() && !in_primary_area {
                        continue;
                    }
                    if function.file_path.as_str() == file {
                        boundary.symbols.push(ScopeItem::new(
                            function.qualified_name.to_string(),
                            ScopeKind::Symbol,
                            "function defined in in-scope file",
                        ));
                    }
                }
                StoredNode::Class(class) => {
                    let in_primary_area = match class.area_id.as_deref() {
                        Some(area_id) => redb_area_name_by_id(store, area_id)?
                            .is_some_and(|area| primary_area_set.contains(&area)),
                        None => false,
                    };
                    if !primary_area_set.is_empty() && !in_primary_area {
                        continue;
                    }
                    if class.file_path.as_str() == file {
                        boundary.symbols.push(ScopeItem::new(
                            class.qualified_name.to_string(),
                            ScopeKind::Symbol,
                            "class defined in in-scope file",
                        ));
                    }
                }
                _ => {}
            }
        }
    }

    boundary.sort();
    Ok(boundary)
}

pub(super) fn build_out_of_scope_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
    task_kind: &crate::model::task::TaskKind,
) -> Result<ScopeBoundary, GraphStoreError> {
    let mut boundary = ScopeBoundary::default();
    if matches!(task_kind, crate::model::task::TaskKind::ExplainRepo) {
        return Ok(boundary);
    }

    let primary_areas = primary_area_names_redb(store, anchors)?;
    if !primary_areas.is_empty() {
        for area in store.list_areas(None)? {
            if !primary_areas.contains(&area.name) {
                boundary.areas.push(ScopeItem::new(
                    area.name,
                    ScopeKind::Area,
                    "outside the matched primary area",
                ));
            }
        }
    }

    let anchor_files = anchor_files_redb(store, anchors)?;
    let overview = store.overview_v2(OverviewV2Limits {
        risk_limit: 100,
        ..OverviewV2Limits::default()
    })?;
    for risk in overview.risks {
        if matches!(risk.level, RiskLevel::Low) {
            continue;
        }
        if !anchor_files.iter().any(|file| risk.scope == *file) {
            boundary.areas.push(ScopeItem::new(
                risk.scope,
                ScopeKind::Area,
                format!("high-risk area: {}", risk.reason),
            ));
        }
    }

    boundary.sort();
    Ok(boundary)
}

pub(crate) fn primary_area_names_redb(
    store: &ReadOnlyGraphStore,
    anchors: &[Anchor],
) -> Result<Vec<String>, GraphStoreError> {
    let folder_areas = anchors
        .iter()
        .filter_map(|anchor| match anchor.kind {
            AnchorKind::Folder => Some(anchor.id.clone()),
            _ => None,
        })
        .collect::<Vec<_>>();
    if !folder_areas.is_empty() {
        let mut unique = Vec::new();
        for area in folder_areas {
            let name = redb_area_display_name(store, &area)?.unwrap_or(area);
            if !unique.contains(&name) {
                unique.push(name);
            }
        }
        return Ok(unique);
    }

    let mut areas = Vec::new();
    for anchor in anchors {
        match anchor.kind {
            AnchorKind::Folder => {}
            AnchorKind::File => {
                let file = anchor.file.as_deref().unwrap_or(&anchor.id);
                if let Some(area) = file_area_name_redb_nav(store, file)?
                    && !areas.contains(&area)
                {
                    areas.push(area);
                }
            }
            AnchorKind::Symbol => {
                let file = match anchor.file.clone() {
                    Some(file) => Some(file),
                    None => file_for_redb_symbol(store, &anchor.id)?,
                };
                if let Some(file) = file
                    && let Some(area) = file_area_name_redb_nav(store, &file)?
                    && !areas.contains(&area)
                {
                    areas.push(area);
                }
            }
        }
    }
    Ok(areas)
}

fn file_in_primary_areas_redb(
    store: &ReadOnlyGraphStore,
    file_path: &str,
    primary_areas: &std::collections::BTreeSet<String>,
) -> Result<bool, GraphStoreError> {
    Ok(
        file_area_name_redb_nav(store, file_path)?
            .is_some_and(|area| primary_areas.contains(&area)),
    )
}
