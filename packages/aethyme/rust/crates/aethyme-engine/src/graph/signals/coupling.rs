//! Scores and levels.

use super::*;

pub(super) fn hidden_coupling(map: &RepositoryMap) -> SignalAssessment {
    let semantic_edges = map
        .edges
        .iter()
        .filter(|edge| is_signal_coupling_edge(&edge.kind))
        .collect::<Vec<_>>();
    let low_confidence = semantic_edges
        .iter()
        .filter(|edge| edge.confidence < 800)
        .count();
    let high_confidence = semantic_edges
        .iter()
        .filter(|edge| edge.confidence >= 900)
        .count();
    let cross_area = semantic_edges
        .iter()
        .filter(|edge| {
            let from = map.area_id_for_target(&edge.from);
            let to = map.area_id_for_target(&edge.to);
            matches!((from, to), (Some(left), Some(right)) if left != right)
        })
        .count();

    let low_penalty = ratio_scaled(low_confidence, semantic_edges.len(), 45);
    let cross_penalty = ratio_scaled(cross_area, semantic_edges.len(), 20);
    let high_bonus = ratio_scaled(high_confidence, semantic_edges.len(), 15);
    let score = clamp_score(65 + high_bonus - low_penalty - cross_penalty);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!(
                "low-confidence semantic edges: {low_confidence}/{}",
                semantic_edges.len()
            ),
            format!(
                "high-confidence semantic edges: {high_confidence}/{}",
                semantic_edges.len()
            ),
            format!(
                "cross-area semantic edges: {cross_area}/{}",
                semantic_edges.len()
            ),
        ],
    }
}

pub(super) fn hidden_coupling_redb(ctx: &RedbSignalContext) -> SignalAssessment {
    let semantic_edges = ctx
        .edges
        .iter()
        .filter(|edge| is_signal_coupling_edge(&edge.kind))
        .collect::<Vec<_>>();
    let low_confidence = semantic_edges
        .iter()
        .filter(|edge| edge.confidence < 800)
        .count();
    let high_confidence = semantic_edges
        .iter()
        .filter(|edge| edge.confidence >= 900)
        .count();
    let cross_area = semantic_edges
        .iter()
        .filter(|edge| {
            let from = ctx.area_id_for_target(edge.from.as_str());
            let to = ctx.area_id_for_target(edge.to.as_str());
            matches!((from, to), (Some(left), Some(right)) if left != right)
        })
        .count();

    let low_penalty = ratio_scaled(low_confidence, semantic_edges.len(), 45);
    let cross_penalty = ratio_scaled(cross_area, semantic_edges.len(), 20);
    let high_bonus = ratio_scaled(high_confidence, semantic_edges.len(), 15);
    let score = clamp_score(65 + high_bonus - low_penalty - cross_penalty);

    SignalAssessment {
        score,
        level: signal_level(score).to_string(),
        evidence: vec![
            format!(
                "low-confidence semantic edges: {low_confidence}/{}",
                semantic_edges.len()
            ),
            format!(
                "high-confidence semantic edges: {high_confidence}/{}",
                semantic_edges.len()
            ),
            format!(
                "cross-area semantic edges: {cross_area}/{}",
                semantic_edges.len()
            ),
        ],
    }
}
