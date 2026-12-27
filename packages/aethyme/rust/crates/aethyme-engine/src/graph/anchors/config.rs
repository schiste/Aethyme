//! Area and configuration anchors for explaining a repository.

use super::*;

pub(super) fn config_anchors(
    map: &RepositoryMap,
    task: &TaskInput,
    queries: &[String],
    limit: usize,
) -> Vec<Anchor> {
    let mut anchors = Vec::new();
    let wants_manifest = task.normalized.contains("manifest");
    let wants_project = task.normalized.contains("project");
    let wants_entrypoint =
        task.normalized.contains("entrypoint") || task.normalized.contains("main code");
    let wants_ownership = task.normalized.contains("manage")
        || task.normalized.contains("managed")
        || task.normalized.contains("controls")
        || task.normalized.contains("owner")
        || task.normalized.contains("owns");
    let matched_area_ids = map
        .areas
        .iter()
        .filter(|area| {
            let area_lower = area.name.to_ascii_lowercase();
            queries.iter().any(|query| area_lower.contains(query))
        })
        .map(|area| area.id.clone())
        .collect::<Vec<_>>();
    for config in map.configs.iter().filter(|config| config.value.is_none()) {
        let path_lower = config.path.to_ascii_lowercase();
        let area_name = config
            .area_id
            .as_deref()
            .and_then(|area_id| map.areas.iter().find(|area| area.id == area_id))
            .map(|area| area.name.to_ascii_lowercase());
        let area_matches = config
            .area_id
            .as_ref()
            .is_some_and(|area_id| matched_area_ids.iter().any(|matched| matched == area_id));

        let mut score = 0;
        score += 8;
        if queries.iter().any(|query| path_lower.contains(query)) {
            score += 6;
        }
        if area_name
            .as_deref()
            .is_some_and(|name| queries.iter().any(|query| name.contains(query)))
        {
            score += 5;
        }
        if !matched_area_ids.is_empty() && !area_matches {
            score = 0;
        }
        let config_area = config.area_id.as_deref();
        let mut direct_entrypoint_edges = 0i32;
        let mut transitive_entrypoint_edges = 0i32;
        let mut cross_package_bonus = 0i32;
        for edge in map
            .edges
            .iter()
            .filter(|edge| edge.from == config.id && matches!(edge.kind, EdgeKind::EntrypointFor))
            .filter(|edge| {
                map.files.iter().any(|file| {
                    file.id == edge.to
                        && (matched_area_ids.is_empty()
                            || file.area_id.as_ref().is_some_and(|area| {
                                matched_area_ids.iter().any(|a| a == area.as_str())
                            }))
                }) || map.functions.iter().any(|function| {
                    function.id == edge.to
                        && (matched_area_ids.is_empty()
                            || function.area_id.as_ref().is_some_and(|area| {
                                matched_area_ids.iter().any(|a| a == area.as_str())
                            }))
                })
            })
        {
            if edge.confidence >= 900 {
                direct_entrypoint_edges += 1;
                let target_area = map
                    .files
                    .iter()
                    .find(|f| f.id == edge.to)
                    .and_then(|f| f.area_id.as_deref());
                if config_area.is_some() && target_area.is_some() && config_area != target_area {
                    cross_package_bonus += 8;
                }
            } else {
                transitive_entrypoint_edges += 1;
            }
        }
        let area_configures = map
            .edges
            .iter()
            .filter(|edge| edge.from == config.id && matches!(edge.kind, EdgeKind::Configures))
            .filter(|edge| {
                matched_area_ids.is_empty()
                    || matched_area_ids.iter().any(|matched| matched == &edge.to)
            })
            .count() as i32;

        if wants_manifest {
            score += if config.config_type == "manifest" {
                12
            } else {
                -4
            };
        }
        if wants_project {
            score += if config.config_type == "project" {
                8
            } else {
                0
            };
        }
        if wants_entrypoint {
            score += direct_entrypoint_edges * 20;
            score += transitive_entrypoint_edges.min(3) * 2;
            score += cross_package_bonus;
        } else if direct_entrypoint_edges > 0 || transitive_entrypoint_edges > 0 {
            score += 3;
        }
        if wants_ownership {
            score += area_configures * 4;
        } else if area_configures > 0 {
            score += 2;
        }
        if matches!(
            config.config_type.as_str(),
            "manifest" | "project" | "runtime"
        ) {
            score += 2;
        }
        if score == 0 {
            continue;
        }

        anchors.push((
            score,
            Anchor::new(
                AnchorKind::File,
                &config.path,
                Some(&config.path),
                format!("{} config anchor (score {})", config.config_type, score),
            ),
        ));
    }
    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    anchors.into_iter().map(|(_, anchor)| anchor).collect()
}

pub(super) fn config_anchors_redb(
    store: &ReadOnlyGraphStore,
    overview: &OverviewV2,
    task: &TaskInput,
    queries: &[String],
    limit: usize,
) -> Result<Vec<Anchor>, GraphStoreError> {
    let mut anchors = Vec::new();
    let wants_manifest = task.normalized.contains("manifest");
    let wants_project = task.normalized.contains("project");
    let wants_entrypoint =
        task.normalized.contains("entrypoint") || task.normalized.contains("main code");
    let wants_ownership = task.normalized.contains("manage")
        || task.normalized.contains("managed")
        || task.normalized.contains("controls")
        || task.normalized.contains("owner")
        || task.normalized.contains("owns");
    let matched_area_ids = overview
        .areas
        .iter()
        .filter(|area| {
            let area_lower = area.name.to_ascii_lowercase();
            queries.iter().any(|query| area_lower.contains(query))
        })
        .map(|area| area.id.clone())
        .collect::<Vec<_>>();

    for config in &overview.configs {
        let path_lower = config.path.to_ascii_lowercase();
        let area_name = config.area_id.as_deref().and_then(|area_id| {
            overview
                .areas
                .iter()
                .find(|area| area.id == area_id)
                .map(|area| area.name.to_ascii_lowercase())
        });
        let area_matches = config
            .area_id
            .as_ref()
            .is_some_and(|area_id| matched_area_ids.iter().any(|matched| matched == area_id));

        let mut score = 0;
        score += 8;
        if queries.iter().any(|query| path_lower.contains(query)) {
            score += 6;
        }
        if area_name
            .as_deref()
            .is_some_and(|name| queries.iter().any(|query| name.contains(query)))
        {
            score += 5;
        }
        if !matched_area_ids.is_empty() && !area_matches {
            score = 0;
        }

        let config_area = config.area_id.as_deref();
        let mut direct_entrypoint_edges = 0i32;
        let mut transitive_entrypoint_edges = 0i32;
        let mut cross_package_bonus = 0i32;
        for edge in store.neighbors(
            &config.id,
            NeighborDirection::Outgoing,
            Some(EdgeKind::EntrypointFor),
        )? {
            let target_area = store.area_for_node(edge.other.as_str())?;
            let target_in_area = matched_area_ids.is_empty()
                || target_area
                    .as_ref()
                    .is_some_and(|area| matched_area_ids.iter().any(|matched| matched == area));
            let target_is_code = store
                .node_display(edge.other.as_str())?
                .is_some_and(|node| {
                    matches!(node.kind, StoredNodeKind::File | StoredNodeKind::Function)
                });
            if !target_is_code || !target_in_area {
                continue;
            }
            if edge.confidence >= 900 {
                direct_entrypoint_edges += 1;
                if config_area.is_some()
                    && target_area.as_deref().is_some()
                    && config_area != target_area.as_deref()
                {
                    cross_package_bonus += 8;
                }
            } else {
                transitive_entrypoint_edges += 1;
            }
        }

        let area_configures = store
            .neighbors(
                &config.id,
                NeighborDirection::Outgoing,
                Some(EdgeKind::Configures),
            )?
            .into_iter()
            .filter(|edge| {
                matched_area_ids.is_empty()
                    || matched_area_ids
                        .iter()
                        .any(|matched| matched == edge.other.as_str())
            })
            .count() as i32;

        if wants_manifest {
            score += if config.config_type == "manifest" {
                12
            } else {
                -4
            };
        }
        if wants_project {
            score += if config.config_type == "project" {
                8
            } else {
                0
            };
        }
        if wants_entrypoint {
            score += direct_entrypoint_edges * 20;
            score += transitive_entrypoint_edges.min(3) * 2;
            score += cross_package_bonus;
        } else if direct_entrypoint_edges > 0 || transitive_entrypoint_edges > 0 {
            score += 3;
        }
        if wants_ownership {
            score += area_configures * 4;
        } else if area_configures > 0 {
            score += 2;
        }
        if matches!(
            config.config_type.as_str(),
            "manifest" | "project" | "runtime"
        ) {
            score += 2;
        }
        if score == 0 {
            continue;
        }

        anchors.push((
            score,
            Anchor::new(
                AnchorKind::File,
                &config.path,
                Some(&config.path),
                format!("{} config anchor (score {})", config.config_type, score),
            ),
        ));
    }
    anchors.sort_by(|left, right| {
        right
            .0
            .cmp(&left.0)
            .then_with(|| left.1.id.cmp(&right.1.id))
    });
    anchors.truncate(limit);
    Ok(anchors.into_iter().map(|(_, anchor)| anchor).collect())
}
