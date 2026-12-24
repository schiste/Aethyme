//! Scores and levels.

use super::*;

pub(super) fn entrypoint_clarity(map: &RepositoryMap) -> SignalAssessment {
    let entrypoint_edges = map
        .edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter(|edge| {
            let target = map.display_for(&edge.to);
            is_code_path(target.as_str())
        })
        .collect::<Vec<_>>();
    let configs_with_entrypoints = entrypoint_edges
        .iter()
        .filter_map(|edge| config_path(map, &edge.from))
        .collect::<BTreeSet<_>>();

    let mut entrypoints_by_area = BTreeMap::<String, BTreeSet<String>>::new();
    for edge in &entrypoint_edges {
        if let Some(config_path) = config_path(map, &edge.from)
            && let Some(area_id) = map.area_id_for_target(&edge.from)
        {
            entrypoints_by_area
                .entry(area_id)
                .or_default()
                .insert(config_path);
        }
    }
    let ambiguous_areas = entrypoints_by_area
        .values()
        .filter(|configs| configs.len() > 1)
        .count();
    let score = clamp_score(
        30 + (entrypoint_edges.len() as i32 * 18) + (configs_with_entrypoints.len() as i32 * 10)
            - (ambiguous_areas as i32 * 12),
    );

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!("direct code entrypoint edges: {}", entrypoint_edges.len()),
            format!(
                "configs with entrypoints: {}",
                configs_with_entrypoints.len()
            ),
            format!("areas with ambiguous entrypoints: {ambiguous_areas}"),
        ],
    }
}

pub(super) fn entrypoint_clarity_redb(ctx: &RedbSignalContext) -> SignalAssessment {
    let entrypoint_edges = ctx
        .edges
        .iter()
        .filter(|edge| matches!(edge.kind, EdgeKind::EntrypointFor))
        .filter(|edge| is_code_path(ctx.display_for(edge.to.as_str()).as_str()))
        .collect::<Vec<_>>();
    let configs_with_entrypoints = entrypoint_edges
        .iter()
        .filter_map(|edge| ctx.config_path(edge.from.as_str()))
        .collect::<BTreeSet<_>>();

    let mut entrypoints_by_area = BTreeMap::<String, BTreeSet<String>>::new();
    for edge in &entrypoint_edges {
        if let Some(config_path) = ctx.config_path(edge.from.as_str())
            && let Some(area_id) = ctx.area_id_for_target(edge.from.as_str())
        {
            entrypoints_by_area
                .entry(area_id)
                .or_default()
                .insert(config_path);
        }
    }
    let ambiguous_areas = entrypoints_by_area
        .values()
        .filter(|configs| configs.len() > 1)
        .count();
    let score = clamp_score(
        30 + (entrypoint_edges.len() as i32 * 18) + (configs_with_entrypoints.len() as i32 * 10)
            - (ambiguous_areas as i32 * 12),
    );

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!("direct code entrypoint edges: {}", entrypoint_edges.len()),
            format!(
                "configs with entrypoints: {}",
                configs_with_entrypoints.len()
            ),
            format!("areas with ambiguous entrypoints: {ambiguous_areas}"),
        ],
    }
}
