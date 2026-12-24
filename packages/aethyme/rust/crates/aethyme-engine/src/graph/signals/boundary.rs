//! Scores and levels.

use super::*;

pub(super) fn boundary_clarity(map: &RepositoryMap) -> SignalAssessment {
    let semantic_edges = map
        .edges
        .iter()
        .filter(|edge| is_signal_semantic_edge(&edge.kind))
        .collect::<Vec<_>>();
    let cross_area = semantic_edges
        .iter()
        .filter(|edge| {
            let from = map.area_id_for_target(&edge.from);
            let to = map.area_id_for_target(&edge.to);
            matches!((from, to), (Some(left), Some(right)) if left != right)
        })
        .count();
    let source_files = map
        .files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source | FileRole::Test))
        .collect::<Vec<_>>();
    let assigned_sources = source_files
        .iter()
        .filter(|file| file.area_id.is_some())
        .count();
    let generic_source_names = source_files
        .iter()
        .filter(|file| is_generic_name(file.name.as_str()))
        .count();

    let semantic_total = semantic_edges.len();
    let cross_penalty = ratio_scaled(cross_area, semantic_total, 45);
    let generic_penalty = ratio_scaled(generic_source_names, source_files.len(), 20);
    let assignment_bonus = ratio_scaled(assigned_sources, source_files.len(), 15);
    let score = clamp_score(60 + assignment_bonus - cross_penalty - generic_penalty);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!("cross-area semantic edges: {cross_area}/{semantic_total}"),
            format!(
                "source files with area assignment: {assigned_sources}/{}",
                source_files.len()
            ),
            format!("generic source file names: {generic_source_names}"),
        ],
    }
}

pub(super) fn boundary_clarity_redb(ctx: &RedbSignalContext) -> SignalAssessment {
    let semantic_edges = ctx
        .edges
        .iter()
        .filter(|edge| is_signal_semantic_edge(&edge.kind))
        .collect::<Vec<_>>();
    let cross_area = semantic_edges
        .iter()
        .filter(|edge| {
            let from = ctx.area_id_for_target(edge.from.as_str());
            let to = ctx.area_id_for_target(edge.to.as_str());
            matches!((from, to), (Some(left), Some(right)) if left != right)
        })
        .count();
    let source_files = ctx
        .files
        .iter()
        .filter(|file| matches!(file.role, FileRole::Source | FileRole::Test))
        .collect::<Vec<_>>();
    let assigned_sources = source_files
        .iter()
        .filter(|file| file.area_id.is_some())
        .count();
    let generic_source_names = source_files
        .iter()
        .filter(|file| is_generic_name(file.name.as_str()))
        .count();

    let semantic_total = semantic_edges.len();
    let cross_penalty = ratio_scaled(cross_area, semantic_total, 45);
    let generic_penalty = ratio_scaled(generic_source_names, source_files.len(), 20);
    let assignment_bonus = ratio_scaled(assigned_sources, source_files.len(), 15);
    let score = clamp_score(60 + assignment_bonus - cross_penalty - generic_penalty);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!("cross-area semantic edges: {cross_area}/{semantic_total}"),
            format!(
                "source files with area assignment: {assigned_sources}/{}",
                source_files.len()
            ),
            format!("generic source file names: {generic_source_names}"),
        ],
    }
}
